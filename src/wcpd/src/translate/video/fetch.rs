//! Fetching a video through the iPhone: TCP to its proxy, TLS with the shared key (tls13.rs), `CONNECT host:port`, then
//! HTTP/1.1 range requests. Never a connection of our own to anywhere else: without the iPhone's proxy there is no
//! video, so an address in a video link can never reach the radio itself.
use super::tls13::Tls;
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::net::{IpAddr, Ipv6Addr, SocketAddr, SocketAddrV6, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const CONNECT_MAX: Duration = Duration::from_secs(10);
/// Nothing at all from the other side for this long ends a connection.
const IDLE_MAX: Duration = Duration::from_secs(15);
/// From the TCP connect to the end of the answer's head.
const HEAD_TIME: Duration = Duration::from_secs(30);
const HEAD_MAX: usize = 16 * 1024;
const REDIRECTS: usize = 5;
pub const MAX_URL: usize = 8192;

pub fn bad(m: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidData, m.into())
}
/// An answer that trying again cannot change.
pub fn never(m: impl Into<String>) -> Error {
    Error::new(ErrorKind::Unsupported, m.into())
}

// ---------- the URL ----------

#[derive(Clone, PartialEq)]
pub struct Url {
    pub https: bool,
    pub host: String,
    pub port: u16,
    /// path and query
    pub path: String,
}

impl Url {
    /// http and https only. Nothing that could break out of a request line or a header gets through.
    pub fn parse(u: &str) -> Option<Url> {
        if u.len() > MAX_URL || !u.bytes().all(|b| (0x21..0x7f).contains(&b)) {
            return None;
        }
        let (scheme, rest) = u.split_once("://")?;
        let https = match scheme.to_ascii_lowercase().as_str() {
            "https" => true,
            "http" => false,
            _ => return None,
        };
        let rest = rest.split('#').next()?;
        let end = rest.find(['/', '?']).unwrap_or(rest.len());
        let (auth, path) = rest.split_at(end);
        // no user:password@
        if auth.contains('@') {
            return None;
        }
        let (host, port) = match auth.strip_prefix('[') {
            Some(a) => {
                let (h, p) = a.split_once(']')?;
                h.parse::<Ipv6Addr>().ok()?;
                (format!("[{h}]"), if p.is_empty() { None } else { Some(p.strip_prefix(':')?) })
            }
            None => match auth.split_once(':') {
                Some((h, p)) => (h.to_string(), Some(p)),
                None => (auth.to_string(), None),
            },
        };
        let plain = host.starts_with('[') || host.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b));
        if host.is_empty() || host.len() > 253 || !plain {
            return None;
        }
        let port = match port {
            Some(p) if p.bytes().all(|b| b.is_ascii_digit()) => p.parse().ok().filter(|p| *p > 0)?,
            Some(_) => return None,
            None if https => 443,
            None => 80,
        };
        Some(Url { https, host, port, path: if path.starts_with('/') { path.to_string() } else { format!("/{path}") } })
    }

    /// A redirect's Location, as seen from this URL.
    pub fn join(&self, to: &str) -> Option<Url> {
        if to.contains("://") {
            return Url::parse(to);
        }
        let base = format!("{}://{}:{}", if self.https { "https" } else { "http" }, self.host, self.port);
        if let Some(r) = to.strip_prefix("//") {
            return Url::parse(&format!("{}://{r}", if self.https { "https" } else { "http" }));
        }
        if to.starts_with('/') {
            return Url::parse(&format!("{base}{to}"));
        }
        let dir = self.path.split('?').next()?.rsplit_once('/')?.0;
        Url::parse(&format!("{base}{dir}/{to}"))
    }
}

// ---------- the iPhone's proxy ----------

/// What the iPhone's setProxyParameters says. In RAM only, never in a file or a log.
#[derive(Clone)]
pub struct Proxy {
    addr: SocketAddr,
    psk: Vec<u8>,
    identity: Vec<u8>,
    auth: Option<String>,
}

impl Proxy {
    /// `peer`: the iPhone of this session. Its proxy must be on it: that very address, or a link-local one.
    pub fn new(url: &str, port: i64, psk: &[u8], identity: &[u8], auth: Option<&str>, peer: IpAddr, scope: u32) -> std::result::Result<Proxy, &'static str> {
        let rest = url.split_once("://").map_or(url, |x| x.1);
        let host = match rest.strip_prefix('[') {
            Some(r) => r.split(']').next().unwrap_or(""),
            None => rest.split([':', '/']).next().unwrap_or(""),
        };
        let ip: IpAddr = host.split('%').next().unwrap_or("").parse().map_err(|_| "its address is not an IP address")?;
        let port = u16::try_from(port).ok().filter(|p| *p > 0).ok_or("it has no port")?;
        let local = matches!(ip, IpAddr::V6(a) if a.segments()[0] & 0xffc0 == 0xfe80);
        if ip != peer && !local {
            return Err("its address is not the iPhone's");
        }
        if psk.is_empty() || psk.len() > 64 || identity.is_empty() || identity.len() > 1024 {
            return Err("its key or identity is missing");
        }
        if auth.is_some_and(|a| a.len() > 1024 || !a.bytes().all(|b| (0x20..0x7f).contains(&b))) {
            return Err("its login is not usable");
        }
        let addr = match ip {
            IpAddr::V6(a) => SocketAddr::V6(SocketAddrV6::new(a, port, 0, if local { scope } else { 0 })),
            v4 => SocketAddr::new(v4, port),
        };
        Ok(Proxy { addr, psk: psk.to_vec(), identity: identity.to_vec(), auth: auth.filter(|a| !a.is_empty()).map(String::from) })
    }
}

/// A TCP connection that gives up when told to, when nothing comes, or at a deadline.
pub struct Sock {
    s: TcpStream,
    stop: Arc<AtomicBool>,
    deadline: Option<Instant>,
}

impl Sock {
    fn wait<T>(&self, mut f: impl FnMut(&TcpStream) -> Result<T>) -> Result<T> {
        let t = Instant::now();
        loop {
            if self.stop.load(Ordering::Relaxed) {
                return Err(Error::new(ErrorKind::ConnectionAborted, "stopped"));
            }
            match f(&self.s) {
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
                r => return r,
            }
            if t.elapsed() > IDLE_MAX || self.deadline.is_some_and(|d| Instant::now() > d) {
                return Err(Error::new(ErrorKind::TimedOut, "no answer in time"));
            }
        }
    }
}
impl Read for Sock {
    fn read(&mut self, b: &mut [u8]) -> Result<usize> {
        if self.deadline.is_some_and(|d| Instant::now() > d) {
            return Err(Error::new(ErrorKind::TimedOut, "no answer in time"));
        }
        self.wait(|mut s| s.read(b))
    }
}
impl Write for Sock {
    fn write(&mut self, b: &[u8]) -> Result<usize> {
        self.wait(|mut s| s.write(b))
    }
    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}

/// A byte stream to a web server.
pub trait Stream: Read + Write + Send {
    /// The head has come: from here only the idle limit counts.
    fn no_deadline(&mut self) {}
}
impl Stream for Tls<Sock> {
    fn no_deadline(&mut self) {
        self.get_mut().deadline = None;
    }
}

/// Opens streams to web servers.
pub trait Dial: Send {
    fn dial(&self, host: &str, port: u16, https: bool) -> Result<Box<dyn Stream>>;
}

pub struct ViaPhone {
    pub proxy: Proxy,
    pub stop: Arc<AtomicBool>,
}

impl Dial for ViaPhone {
    fn dial(&self, host: &str, port: u16, https: bool) -> Result<Box<dyn Stream>> {
        if https {
            // A second TLS layer to the web site, with its certificate checked, goes here (docs/parked-video.md). Until
            // there is one, https is refused: never fetched unchecked.
            return Err(never("an https video: this build cannot check a web site's certificate"));
        }
        let what = |w: &str, e: Error| Error::new(e.kind(), format!("{w}: {e}"));
        let s = TcpStream::connect_timeout(&self.proxy.addr, CONNECT_MAX).map_err(|e| what("the iPhone's proxy", e))?;
        s.set_read_timeout(Some(Duration::from_millis(250)))?;
        s.set_write_timeout(Some(Duration::from_millis(250)))?;
        let _ = s.set_nodelay(true);
        let sock = Sock { s, stop: self.stop.clone(), deadline: Some(Instant::now() + HEAD_TIME) };
        let mut random = [0u8; 96];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut random)?;
        let mut t = Tls::connect(sock, &self.proxy.psk, &self.proxy.identity, &random).map_err(|e| what("the iPhone's proxy", e))?;
        connect_through(&mut t, host, port, self.proxy.auth.as_deref())?;
        Ok(Box::new(t))
    }
}

/// CONNECT; the proxy says 200 at once and opens the way when the first bytes go through.
fn connect_through(s: &mut (impl Read + Write), host: &str, port: u16, auth: Option<&str>) -> Result<()> {
    let login = auth.map(|a| format!("Proxy-Authorization: {a}\r\n")).unwrap_or_default();
    s.write_all(format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n{login}Proxy-Connection: keep-alive\r\n\r\n").as_bytes())?;
    let (h, rest) = read_head(s)?;
    if h.status != 200 {
        return Err(bad(format!("the iPhone's proxy answered {}", h.status)));
    }
    // we speak first on http, so nothing may be here yet
    if !rest.is_empty() {
        return Err(bad("the iPhone's proxy sent data before the request"));
    }
    Ok(())
}

// ---------- HTTP ----------

pub struct Head {
    pub status: u16,
    headers: Vec<(String, String)>,
}

impl Head {
    fn parse(b: &[u8]) -> Option<Head> {
        let t = String::from_utf8_lossy(b);
        let mut l = t.split("\r\n");
        let mut first = l.next()?.split(' ');
        if !first.next()?.starts_with("HTTP/1.") {
            return None;
        }
        let status = first.next()?.parse().ok().filter(|s| (100..600).contains(s))?;
        Some(Head { status, headers: l.filter_map(|x| x.split_once(':')).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).collect() })
    }
    pub fn get(&self, k: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(k)).map(|(_, v)| v.as_str())
    }
    fn length(&self) -> Option<u64> {
        self.get("Content-Length")?.parse().ok()
    }
    /// Content-Range: (first byte, the whole file's length if told).
    fn range(&self) -> Option<(u64, Option<u64>)> {
        let (span, all) = self.get("Content-Range")?.strip_prefix("bytes ")?.split_once('/')?;
        Some((span.split_once('-')?.0.trim().parse().ok()?, all.trim().parse().ok()))
    }
}

/// An answer's head and what came after it in the same read.
fn read_head(s: &mut impl Read) -> Result<(Head, Vec<u8>)> {
    let mut b = Vec::new();
    let mut tmp = [0u8; 4096];
    loop {
        let n = s.read(&mut tmp)?;
        if n == 0 {
            return Err(Error::new(ErrorKind::UnexpectedEof, "closed before an answer"));
        }
        let from = b.len().saturating_sub(3);
        b.extend_from_slice(&tmp[..n]);
        if let Some(i) = b[from..].windows(4).position(|w| w == b"\r\n\r\n") {
            let end = from + i;
            let h = Head::parse(&b[..end]).ok_or_else(|| bad("not an HTTP answer"))?;
            return Ok((h, b.split_off(end + 4)));
        }
        if b.len() > HEAD_MAX {
            return Err(bad("an HTTP head too long"));
        }
    }
}

/// The body of one answer: ends exactly at the length the server gave; earlier is an error.
struct Body {
    s: Box<dyn Stream>,
    first: std::io::Cursor<Vec<u8>>,
    left: Option<u64>,
}
impl Read for Body {
    fn read(&mut self, out: &mut [u8]) -> Result<usize> {
        let max = self.left.map_or(out.len(), |l| l.min(out.len() as u64) as usize);
        if max == 0 {
            return Ok(0);
        }
        let mut n = self.first.read(&mut out[..max])?;
        if n == 0 {
            n = self.s.read(&mut out[..max])?;
        }
        if let Some(l) = self.left.as_mut() {
            if n == 0 {
                return Err(Error::new(ErrorKind::UnexpectedEof, "the server closed too early"));
            }
            *l -= n as u64;
        }
        Ok(n)
    }
}

/// A file that can be read from any place.
pub trait Source: Send {
    /// From byte `from` to the end.
    fn open(&mut self, from: u64) -> Result<Box<dyn Read + Send>>;
    /// The whole length, once known.
    fn len(&self) -> Option<u64>;
}

pub struct Http {
    url: Url,
    dial: Box<dyn Dial>,
    len: Option<u64>,
    moved: usize,
}

impl Http {
    pub fn new(url: Url, dial: Box<dyn Dial>) -> Http {
        Http { url, dial, len: None, moved: 0 }
    }
}

impl Source for Http {
    fn open(&mut self, from: u64) -> Result<Box<dyn Read + Send>> {
        loop {
            let u = &self.url;
            let mut s = self.dial.dial(&u.host, u.port, u.https)?;
            let host = if u.port == if u.https { 443 } else { 80 } { u.host.clone() } else { format!("{}:{}", u.host, u.port) };
            s.write_all(format!("GET {} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: AppleCoreMedia/1.0.0\r\nAccept: */*\r\nAccept-Encoding: identity\r\nRange: bytes={from}-\r\nConnection: close\r\n\r\n", u.path).as_bytes())?;
            let (h, first) = read_head(&mut s)?;
            s.no_deadline();
            if matches!(h.status, 301 | 302 | 303 | 307 | 308) {
                // counted over the whole video, so a server cannot send us round in circles
                self.moved += 1;
                let to = h.get("Location").and_then(|l| self.url.join(l)).ok_or_else(|| never("a redirect to nowhere usable"))?;
                if self.moved > REDIRECTS {
                    return Err(never("too many redirects"));
                }
                if self.url.https && !to.https {
                    return Err(never("a redirect from https to http"));
                }
                self.url = to;
                continue;
            }
            let left = match h.status {
                // a body in chunks is not taken apart here
                200 | 206 if h.get("Transfer-Encoding").is_some() => return Err(never("a server that does not say how long the video is")),
                206 => {
                    let (at, all) = h.range().ok_or_else(|| bad("an answer without its range"))?;
                    if at != from {
                        return Err(bad("another range than asked for"));
                    }
                    self.known(all)?;
                    h.length()
                }
                // the whole file: fine from its start
                200 if from == 0 => {
                    self.known(h.length())?;
                    h.length()
                }
                200 => return Err(never("a server without range requests")),
                n if n < 500 => return Err(never(format!("the server answered {n}"))),
                n => return Err(bad(format!("the server answered {n}"))),
            };
            return Ok(Box::new(Body { s, first: std::io::Cursor::new(first), left }));
        }
    }
    fn len(&self) -> Option<u64> {
        self.len
    }
}

impl Http {
    /// The file must stay the same length for the whole video.
    fn known(&mut self, len: Option<u64>) -> Result<()> {
        match (self.len, len) {
            (Some(a), Some(b)) if a != b => Err(never("the video changed while it was read")),
            (None, l) => {
                self.len = l;
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    #[test]
    fn urls() {
        let u = Url::parse("HTTPS://example.com/a/b.mp4?x=1#t").unwrap();
        assert_eq!((u.https, u.host.as_str(), u.port, u.path.as_str()), (true, "example.com", 443, "/a/b.mp4?x=1"));
        let u = Url::parse("http://[2001:db8::1]:8080?q").unwrap();
        assert_eq!((u.host.as_str(), u.port, u.path.as_str()), ("[2001:db8::1]", 8080, "/?q"));
        for b in ["file:///etc/passwd", "ftp://a/b", "http://", "http:///x", "http://a:0/", "http://a:99999/", "http://a:+80/", "http://u:p@a/", "http://a/\r\nX: y", "http://a b/", "http://[::1", "http://[x]/", "nothing"] {
            assert!(Url::parse(b).is_none(), "{b}");
        }
        let u = Url::parse("http://a.b:81/x/y.mp4?z=/q").unwrap();
        let j = |to: &str| u.join(to).map(|v| (v.https, v.host, v.port, v.path));
        assert_eq!(j("z.mp4"), Some((false, "a.b".into(), 81, "/x/z.mp4".into())));
        assert_eq!(j("/z.mp4"), Some((false, "a.b".into(), 81, "/z.mp4".into())));
        assert_eq!(j("//c/z"), Some((false, "c".into(), 80, "/z".into())));
        assert!(u.join("file://x/y").is_none());
    }

    #[test]
    fn the_proxy_must_be_the_iphone() {
        let peer: IpAddr = "fe80::1".parse().unwrap();
        let p = |url: &str, port, auth: Option<&str>| Proxy::new(url, port, &[1; 32], &[2; 16], auth, peer, 7);
        let ok = p("https://[fe80::2]", 4000, Some("Basic eA==")).ok().unwrap();
        assert_eq!(ok.addr, SocketAddr::V6(SocketAddrV6::new("fe80::2".parse().unwrap(), 4000, 0, 7)));
        for (url, port, auth) in [("https://[::1]", 5000, None), ("https://127.0.0.1", 5000, None), ("https://192.168.43.1", 80, None), ("https://example.com", 443, None),
            ("https://[fe80::2]", 0, None), ("https://[fe80::2]", 70000, None), ("https://[fe80::2]", 4000, Some("x\r\nHost: y"))] {
            assert!(p(url, port, auth).is_err(), "{url} {port}");
        }
        assert!(Proxy::new("https://[fe80::2]", 4000, &[], &[2; 16], None, peer, 7).is_err());
    }

    /// Answers by the start offset asked for; what was sent is thrown away.
    struct Canned(Vec<u8>, usize);
    impl Read for Canned {
        fn read(&mut self, b: &mut [u8]) -> Result<usize> {
            // small pieces: heads and bodies arrive cut anywhere
            let n = b.len().min(7).min(self.0.len() - self.1);
            b[..n].copy_from_slice(&self.0[self.1..self.1 + n]);
            self.1 += n;
            Ok(n)
        }
    }
    impl Write for Canned {
        fn write(&mut self, b: &[u8]) -> Result<usize> {
            Ok(b.len())
        }
        fn flush(&mut self) -> Result<()> {
            Ok(())
        }
    }
    impl Stream for Canned {}
    struct Script(std::sync::Mutex<Vec<String>>);
    impl Dial for Script {
        fn dial(&self, _: &str, _: u16, https: bool) -> Result<Box<dyn Stream>> {
            assert!(!https);
            Ok(Box::new(Canned(self.0.lock().unwrap().remove(0).into_bytes(), 0)))
        }
    }

    fn get(from: u64, answers: &[&str]) -> Result<String> {
        let s = Script(std::sync::Mutex::new(answers.iter().map(|a| a.replace('\n', "\r\n")).collect()));
        let mut o = String::new();
        Http::new(Url::parse("http://a/v.mp4").unwrap(), Box::new(s)).open(from)?.read_to_string(&mut o)?;
        Ok(o)
    }

    #[test]
    fn http_answers() {
        assert_eq!(get(2, &["HTTP/1.1 206 Partial Content\nContent-Range: bytes 2-5/6\nContent-Length: 4\n\ncdefJUNK"]).unwrap(), "cdef");
        assert_eq!(get(0, &["HTTP/1.1 302 Found\nLocation: http://b/w.mp4\n\n", "HTTP/1.1 200 OK\ncontent-length: 3\n\nabc"]).unwrap(), "abc");
        for (from, a) in [
            (2, "HTTP/1.1 200 OK\nContent-Length: 3\n\nabc"),
            (2, "HTTP/1.1 206 P\nContent-Range: bytes 0-5/6\nContent-Length: 6\n\nabcdef"),
            (0, "HTTP/1.1 206 P\n\nabc"),
            (0, "HTTP/1.1 206 P\nContent-Range: bytes 0-2/3\nTransfer-Encoding: chunked\n\n3\nabc\n0\n\n"),
            (0, "HTTP/1.1 200 OK\nContent-Length: 9\n\nabc"),
            (0, "HTTP/1.1 302 Found\nLocation: file:///etc/passwd\n\n"),
            (0, "HTTP/1.1 404 Not Found\n\n"),
            (0, "HTTP/1.1 2x0 OK\n\n"),
            (0, "SSH-2.0-x\n\n"),
            (0, "HTTP/1.1 200 OK\nX: y"),
        ] {
            assert!(get(from, &[a]).is_err(), "{a}");
        }
        assert!(get(0, &["HTTP/1.1 302 Found\nLocation: /v.mp4\n\n"; 9]).is_err(), "a circle ends");
        assert!(get(0, &[&format!("HTTP/1.1 200 OK\n{}", "X: y\n".repeat(9000))]).is_err(), "a head without end");
    }
}
