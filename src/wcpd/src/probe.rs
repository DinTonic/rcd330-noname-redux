//! Phase 1 "listen" test: a stand-in for the CarPlay receiver on the Wi-Fi side.
//!
//! - The car's long-term Ed25519 pairing key, created once and kept on /pss2.
//! - A TCP server on the AirPlay port that logs every request the iPhone sends, answers `GET /info`,
//!   does HomeKit pairing (/pair-setup, /pair-verify, hap.rs) and replies 404 to the rest, so the log
//!   shows whether the phone asks for pairing or the older wired-style security (/auth-setup).
//! - An mDNS responder over IPv6 (the radio's kernel has no IPv4 multicast) announcing
//!   `_airplay._tcp`, logging every name the phone asks for or announces.
//! - What it advertises (features, flags, model, srcvers) is an `airplay::Profile`, chosen on the SD card
//!   (`wcp-airplay.txt`, see airplay.rs); the default is the `carplay` preset.
//! - A packet summary of what the phone sends on the Wi-Fi interface.
//!
//! Everything is written to one log; nothing here changes the radio.
use crate::airplay::Profile;
use crate::proto::AirPlayInfo;
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::net::{Ipv6Addr, SocketAddrV6, TcpListener, TcpStream, UdpSocket};
use std::os::fd::FromRawFd;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const PORT: u16 = 7000;
/// Kept on the radio's persistent partition; WCP_STATE_DIR moves it (tests).
fn state(name: &str) -> String {
    format!("{}/{name}", std::env::var("WCP_STATE_DIR").unwrap_or_else(|_| "/pss2/wcp".into()))
}
static ID: Mutex<String> = Mutex::new(String::new());
static PIN: Mutex<String> = Mutex::new(String::new());
/// The `GET /info` reply and the `Server:` header, fixed at start.
static INFO: Mutex<Vec<u8>> = Mutex::new(Vec::new());
static SERVER: Mutex<String> = Mutex::new(String::new());
static LOG: Mutex<Option<File>> = Mutex::new(None);
/// Bytes written to the log file (translate/stats.rs: log bytes per second in the stat line)
pub static LOG_BYTES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn log(m: &str) {
    let up = fs::read_to_string("/proc/uptime").unwrap_or_default();
    let up = up.split_whitespace().next().unwrap_or("?").to_string();
    if let Ok(mut g) = LOG.lock() {
        if let Some(f) = g.as_mut() {
            LOG_BYTES.fetch_add((up.len() + m.len() + 4) as u64, std::sync::atomic::Ordering::Relaxed);
            let _ = writeln!(f, "[{up}] {m}");
        }
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The car's pairing key: 32 random bytes made once, then reused so a paired phone recognises the car.
pub fn car_public_key() -> io::Result<[u8; 32]> {
    Ok(ed25519_dalek::SigningKey::from_bytes(&car_seed()?).verifying_key().to_bytes())
}

fn car_seed() -> io::Result<[u8; 32]> {
    let seed: [u8; 32] = match fs::read(state("car-key")) {
        Ok(s) if s.len() == 32 => s.try_into().unwrap(),
        _ => {
            let mut s = [0u8; 32];
            File::open("/dev/urandom")?.read_exact(&mut s)?;
            crate::bt::private_write(&state("car-key"), &s)?;
            s
        }
    };
    Ok(seed)
}

/// A UUID made once and kept with the car key (`pi`, `gid`), so the phone sees the same receiver.
fn kept_uuid(name: &str) -> String {
    if let Ok(s) = fs::read_to_string(state(name)) {
        let s = s.trim();
        if s.len() == 36 && s.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-') {
            return s.to_string();
        }
    }
    let mut b = [0u8; 16];
    random(&mut b);
    let u = crate::airplay::uuid(b);
    if let Err(e) = crate::bt::private_write(&state(name), format!("{u}\n").as_bytes()) {
        log(&format!("cannot keep {name}: {e}"));
    }
    u
}

fn random(b: &mut [u8]) {
    if let Ok(mut f) = File::open("/dev/urandom") {
        let _ = f.read_exact(b);
    }
}

/// Phones that finished pair-setup: one line per phone, "<identifier> <public key hex>".
fn known_phone(id: &[u8]) -> Option<[u8; 32]> {
    let id = String::from_utf8_lossy(id);
    fs::read_to_string(state("paired-iphones")).ok()?.lines().find_map(|l| {
        let (i, k) = l.rsplit_once(' ')?;
        if i != id {
            return None;
        }
        let v: Vec<u8> = (0..k.len()).step_by(2).filter_map(|j| u8::from_str_radix(k.get(j..j + 2)?, 16).ok()).collect();
        v.try_into().ok()
    })
}

fn remember_phone(id: &[u8], pk: &[u8; 32]) {
    let id = String::from_utf8_lossy(id).replace(['\n', ' '], "_");
    let mut lines: Vec<String> = fs::read_to_string(state("paired-iphones")).unwrap_or_default().lines().filter(|l| !l.starts_with(&format!("{id} "))).map(String::from).collect();
    lines.push(format!("{id} {}", hex(pk)));
    let _ = crate::bt::private_write(&state("paired-iphones"), (lines.join("\n") + "\n").as_bytes());
}

/// The Apple chip signs a challenge: older 2.0 chips (certificate around 900 bytes) sign a 20-byte SHA-1 digest.
fn mfi_sign(challenge: &[u8]) -> Result<(Vec<u8>, Vec<u8>), String> {
    let cert = crate::mfi::certificate().map_err(|e| e.to_string())?;
    let input: Vec<u8> = if cert.len() > 800 {
        use sha1::Digest;
        sha1::Sha1::digest(challenge).to_vec()
    } else {
        challenge.to_vec()
    };
    let sig = crate::mfi::sign(&input).map_err(|e| e.to_string())?;
    Ok((sig, cert))
}

fn mac_of(iface: &str) -> String {
    fs::read_to_string(format!("/sys/class/net/{iface}/address")).unwrap_or_default().trim().to_uppercase()
}

fn ifindex(iface: &str) -> u32 {
    let c = CString::new(iface).unwrap();
    unsafe { libc::if_nametoindex(c.as_ptr()) }
}

pub struct Probe {
    pub info: AirPlayInfo,
    iface: String,
    name: String,
    ipv4: String,
}

/// Start the listeners. `with_key` false leaves the key out, to see whether the phone still connects.
/// `notes` are what the profile parser had to say about the card file; they go into the log.
pub fn start(iface: &str, name: &str, ipv4: &str, profile: &Profile, profile_from: &str, notes: &[String], with_key: bool, log_path: &str) -> Probe {
    let (p, _) = advertise(iface, name, ipv4, profile, profile_from, notes, with_key, log_path);
    crate::thr::spawn("airplay-port", || if let Err(e) = serve() { log(&format!("AirPlay port unavailable: {e}")) });
    p
}

/// What `advertise` announced, for a receiver that answers port 7000 itself (the translator).
pub struct Advert {
    pub key: Option<[u8; 32]>,
    pub pi: String,
    pub txt: Vec<String>,
}

/// Everything `start` does except serving port 7000: the log, the car key, the identity, `/info`, mDNS
/// and the packet log. The translator (src/translate) uses it with its own port-7000 server.
#[allow(clippy::too_many_arguments)]
pub fn advertise(iface: &str, name: &str, ipv4: &str, profile: &Profile, profile_from: &str, notes: &[String], with_key: bool, log_path: &str) -> (Probe, Advert) {
    if let Ok(f) = OpenOptions::new().create(true).append(true).open(log_path) {
        *LOG.lock().unwrap() = Some(f);
    }
    log(&format!("AirPlay profile {} (from {profile_from})", profile.describe()));
    for n in notes {
        log(&format!("AirPlay profile: {n}"));
    }
    let key = if with_key {
        match car_public_key() {
            Ok(k) => Some(k),
            Err(e) => {
                log(&format!("cannot make the car key: {e}"));
                None
            }
        }
    } else {
        None
    };
    let public_key = key.map(|k| hex(&k)).unwrap_or_default();
    let info = AirPlayInfo { port: PORT as u32, device_id: mac_of(iface), public_key, source_version: profile.srcvers.clone() };
    *ID.lock().unwrap() = info.device_id.clone();
    *PIN.lock().unwrap() = std::env::var("WCP_PIN").unwrap_or_else(|_| "3939".into());
    let pi = if key.is_some() && profile.with_pi { kept_uuid("pi") } else { String::new() };
    let gid = if profile.airplay2_keys { kept_uuid("gid") } else { String::new() };
    let txt = profile.txt(&info.device_id, &info.public_key, &pi, &gid);
    *INFO.lock().unwrap() = profile.info_plist(name, &info.device_id, key.as_ref(), &pi, &txt);
    *SERVER.lock().unwrap() = format!("AirTunes/{}", profile.srcvers);
    log(&format!("probe: deviceid={} pk={} srcvers={}", info.device_id, if info.public_key.is_empty() { "none" } else { &info.public_key }, info.source_version));
    log(&format!("TXT: {}", txt.join(" ")));
    let p = Probe { info, iface: iface.into(), name: name.into(), ipv4: ipv4.into() };
    {
        let (iface, name, ipv4, txt) = (p.iface.clone(), p.name.clone(), p.ipv4.clone(), txt.clone());
        crate::thr::spawn("sniff", move || retry_until_up("packet log", || sniff(&iface, &name, &ipv4, &txt)));
    }
    {
        let (iface, name, ipv4) = (p.iface.clone(), p.name.clone(), p.ipv4.clone());
        let txt = txt.clone();
        crate::thr::spawn("mdns", move || retry_until_up("mDNS", || mdns(&iface, &name, &ipv4, &txt)));
    }
    (p, Advert { key, pi, txt })
}

/// wcpd may start before the access point has brought wlan0 up; a helper that fails then is tried again every
/// 2 s for up to 60 s (not left off after one failure).
fn retry_until_up(what: &str, mut f: impl FnMut() -> io::Result<()>) {
    for n in 1..=30 {
        match f() {
            Ok(()) => return,
            Err(e) if n < 30 => {
                if n == 1 { log(&format!("{what} not ready yet ({e}): trying again every 2 s")); }
                std::thread::sleep(Duration::from_secs(2));
            }
            Err(e) => log(&format!("{what} unavailable after {n} tries: {e}")),
        }
    }
}

/// One connection's pairing state, exactly as the listen test makes it (car key, PIN, phone store, chip).
pub fn pairing() -> Option<crate::hap::Pairing> {
    let id = ID.lock().unwrap().clone();
    let pin = PIN.lock().unwrap().clone();
    car_seed().ok().map(|seed| crate::hap::Pairing::new(&id, seed, &pin, known_phone, remember_phone, Some(mfi_sign), random))
}

// ---------- AirPlay port ----------

fn serve() -> io::Result<()> {
    let l = TcpListener::bind(("::", PORT)).or_else(|_| TcpListener::bind(("0.0.0.0", PORT)))?;
    log(&format!("listening on port {PORT}"));
    for c in l.incoming() {
        match c {
            Ok(s) => {
                crate::thr::spawn("airplay-conn", move || connection(s));
            }
            Err(e) => log(&format!("accept failed: {e}")),
        }
    }
    Ok(())
}

/// A request line: an upper-case method, a path, and RTSP or HTTP.
fn is_request(b: &[u8]) -> bool {
    let line = b.split(|&c| c == b'\r').next().unwrap_or(&[]);
    let s = String::from_utf8_lossy(line);
    let mut w = s.split(' ');
    let m = w.next().unwrap_or("");
    !m.is_empty() && m.bytes().all(|c| c.is_ascii_uppercase() || c == b'_' || c == b'-')
        && w.next().is_some_and(|p| p.starts_with('/') || p.starts_with('*') || p.contains("://"))
        && w.next().is_some_and(|v| v.starts_with("RTSP/") || v.starts_with("HTTP/"))
}

/// The request's path without any `?query`.
fn request_path(head: &str) -> &str {
    let p = head.split(' ').nth(1).unwrap_or("");
    p.split('?').next().unwrap_or(p)
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

pub fn content_length(head: &str) -> usize {
    head.lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.trim().parse().ok())
        .unwrap_or(0)
}

fn header(head: &str, name: &str) -> Option<String> {
    head.lines().filter_map(|l| l.split_once(':')).find(|(k, _)| k.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string())
}

fn connection(mut s: TcpStream) {
    let peer = s.peer_addr().map(|a| a.to_string()).unwrap_or_default();
    log(&format!("connection from {peer}"));
    let _ = s.set_read_timeout(Some(Duration::from_secs(120)));
    let start = Instant::now();
    let mut raw: Vec<u8> = Vec::new(); // as received
    let mut buf: Vec<u8> = Vec::new(); // plain text
    let mut tmp = [0u8; 8192];
    let mut requests = 0;
    let id = ID.lock().unwrap().clone();
    let pin = PIN.lock().unwrap().clone();
    let mut pairing = car_seed().ok().map(|seed| crate::hap::Pairing::new(&id, seed, &pin, known_phone, remember_phone, Some(mfi_sign), random));
    let mut channel: Option<crate::hap::Channel> = None;
    loop {
        match s.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => raw.extend_from_slice(&tmp[..n]),
            Err(e) => {
                log(&format!("{peer}: read ended: {e}"));
                break;
            }
        }
        match channel.as_mut() {
            Some(c) => match c.decrypt(&mut raw) {
                Ok(p) => buf.extend_from_slice(&p),
                Err(()) => {
                    log(&format!("{peer}: encrypted data does not decrypt: {}", hex(&raw[..raw.len().min(64)])));
                    break;
                }
            },
            None => buf.append(&mut raw),
        }
        loop {
            if buf.is_empty() {
                break;
            }
            if !is_request(&buf) {
                log(&format!("{peer}: {} bytes that are not a plain request (encrypted?): {}", buf.len(), hex(&buf[..buf.len().min(96)])));
                buf.clear();
                break;
            }
            let Some(end) = find(&buf, b"\r\n\r\n") else { break };
            let head = String::from_utf8_lossy(&buf[..end]).to_string();
            let total = end + 4 + content_length(&head);
            if buf.len() < total {
                break;
            }
            let body = buf[end + 4..total].to_vec();
            buf.drain(..total);
            requests += 1;
            let enc = if channel.is_some() { " (decrypted)" } else { "" };
            log(&format!("{peer}: request {requests}{enc} after {} ms:\n{}\n  body {} bytes: {}", start.elapsed().as_millis(), head, body.len(), hex(&body[..body.len().min(512)])));
            // `GET /info?txtAirPlay&txtRAOP` is answered like `GET /info` (as test/airplay-pair-test does).
            let path = request_path(&head);
            let proto = if head.contains("HTTP/1.1") { "HTTP/1.1" } else { "RTSP/1.0" };
            let mut switch: Option<crate::hap::Channel> = None;
            let (status, out_body): (&str, Vec<u8>) = match (path, pairing.as_mut()) {
                ("/pair-setup", Some(p)) | ("/pair-verify", Some(p)) => {
                    let d = if path == "/pair-setup" { p.setup(&body) } else { p.verify(&body) };
                    for l in p.log.drain(..) {
                        log(&format!("{peer}: {l}"));
                    }
                    match d {
                        crate::hap::Done::Reply(b) => ("200 OK", b),
                        crate::hap::Done::Encrypt(b, shared) => {
                            switch = Some(crate::hap::Channel::accessory(&shared));
                            ("200 OK", b)
                        }
                        crate::hap::Done::EncryptTransient(b, key) => {
                            switch = Some(crate::hap::Channel::accessory(&key));
                            ("200 OK", b)
                        }
                    }
                }
                ("/info", _) if head.starts_with("GET ") || head.starts_with("POST ") => {
                    log(&format!("{peer}: /info answered{enc}"));
                    ("200 OK", INFO.lock().unwrap().clone())
                }
                _ => ("404 Not Found", Vec::new()),
            };
            let server = SERVER.lock().unwrap().clone();
            let mut reply = format!("{proto} {status}\r\nContent-Length: {}\r\nServer: {server}\r\n", out_body.len());
            if !out_body.is_empty() {
                let ty = if path == "/info" { "application/x-apple-binary-plist" } else { "application/octet-stream" };
                reply.push_str(&format!("Content-Type: {ty}\r\n"));
            }
            if let Some(c) = header(&head, "CSeq") {
                reply.push_str(&format!("CSeq: {c}\r\n"));
            }
            reply.push_str("\r\n");
            let mut out = reply.into_bytes();
            out.extend_from_slice(&out_body);
            let out = match channel.as_mut() {
                Some(c) => c.encrypt(&out),
                None => out,
            };
            let _ = s.write_all(&out);
            if let Some(c) = switch {
                log(&format!("{peer}: switching to the encrypted channel"));
                channel = Some(c);
                // Anything already received after the pairing reply is encrypted.
                raw.append(&mut buf);
                if let Some(c) = channel.as_mut() {
                    match c.decrypt(&mut raw) {
                        Ok(p) => buf.extend_from_slice(&p),
                        Err(()) => log(&format!("{peer}: encrypted data does not decrypt")),
                    }
                }
            }
        }
    }
    log(&format!("{peer}: closed after {requests} request(s), {} ms", start.elapsed().as_millis()));
}

// ---------- mDNS over IPv6 ----------

const MDNS: Ipv6Addr = Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 0xfb);

/// A DNS name from a packet, following compression pointers.
pub fn read_name(p: &[u8], mut i: usize) -> Option<(String, usize)> {
    let mut parts = Vec::new();
    let mut next = None;
    for _ in 0..64 {
        let n = *p.get(i)? as usize;
        if n == 0 {
            return Some((parts.join("."), next.unwrap_or(i + 1)));
        }
        if n & 0xc0 == 0xc0 {
            let off = ((n & 0x3f) << 8) | *p.get(i + 1)? as usize;
            next.get_or_insert(i + 2);
            i = off;
            continue;
        }
        parts.push(String::from_utf8_lossy(p.get(i + 1..i + 1 + n)?).to_string());
        i += 1 + n;
    }
    None
}

/// Question names, and the names of any answers the sender included.
/// Called with an iPhone's mDNS host name ("Tests-Iphone.local") when one is announced on our access point.
type HostHook = Box<dyn Fn(String) + Send + Sync>;
static HOST_HOOK: std::sync::OnceLock<HostHook> = std::sync::OnceLock::new();
pub fn on_host_name(f: HostHook) {
    let _ = HOST_HOOK.set(f);
}

/// The host name in a packet's answers: the name of an A (1) or AAAA (28) record ending in ".local", not ours.
pub fn host_of(ans: &[String]) -> Option<String> {
    ans.iter().find_map(|a| {
        let (n, t) = a.rsplit_once(" type ")?;
        (t == "1" || t == "28").then_some(n)?;
        crate::phones::host_name(n).map(|_| n.to_string())
    })
}

pub fn names(p: &[u8]) -> Option<(Vec<String>, Vec<String>)> {
    if p.len() < 12 {
        return None;
    }
    let qd = u16::from_be_bytes([p[4], p[5]]) as usize;
    let an = u16::from_be_bytes([p[6], p[7]]) as usize + u16::from_be_bytes([p[8], p[9]]) as usize + u16::from_be_bytes([p[10], p[11]]) as usize;
    let mut i = 12;
    let mut q = Vec::new();
    for _ in 0..qd {
        let (n, j) = read_name(p, i)?;
        q.push(n);
        i = j + 4;
    }
    let mut a = Vec::new();
    for _ in 0..an.min(32) {
        let (n, j) = read_name(p, i)?;
        let t = u16::from_be_bytes([*p.get(j)?, *p.get(j + 1)?]);
        let len = u16::from_be_bytes([*p.get(j + 8)?, *p.get(j + 9)?]) as usize;
        a.push(format!("{n} type {t}"));
        i = j + 10 + len;
    }
    Some((q, a))
}

fn put_name(o: &mut Vec<u8>, name: &str) {
    // A name made by instance_name: its first label as it is (dots and all), then the service's labels
    let (first, rest) = match name.split_once(INSTANCE_END) {
        Some((f, r)) => (Some(f), r),
        None => (None, name),
    };
    if let Some(f) = first {
        o.push(f.len() as u8);
        o.extend_from_slice(f.as_bytes());
    }
    for l in rest.split('.').filter(|l| !l.is_empty()) {
        o.push(l.len().min(63) as u8);
        o.extend_from_slice(&l.as_bytes()[..l.len().min(63)]);
    }
    o.push(0);
}

/// Marks where an instance label ends inside a name string (a character no typed name keeps: carname.rs drops
/// control characters).
const INSTANCE_END: char = '\u{1}';

/// "<label>" + the service, the label kept whole (<= 63 bytes, cut on a whole character).
fn instance_name(label: &str, service: &str) -> String {
    let clean: String = label.chars().filter(|c| *c != INSTANCE_END).collect();
    let mut n = clean.len().min(63);
    while !clean.is_char_boundary(n) { n -= 1; }
    format!("{}{INSTANCE_END}{service}", &clean[..n])
}

fn record(o: &mut Vec<u8>, name: &str, ty: u16, flush: bool, data: &[u8]) {
    put_name(o, name);
    o.extend_from_slice(&ty.to_be_bytes());
    o.extend_from_slice(&(if flush { 0x8001u16 } else { 1 }).to_be_bytes());
    o.extend_from_slice(&120u32.to_be_bytes());
    o.extend_from_slice(&(data.len() as u16).to_be_bytes());
    o.extend_from_slice(data);
}

/// Announcement of `_airplay._tcp` with its TXT, host name and addresses.
pub fn announcement(name: &str, port: u16, txt: &[String], v6: &[Ipv6Addr], v4: Option<[u8; 4]>) -> Vec<u8> {
    let service = "_airplay._tcp.local";
    // The car name is ONE label (it may hold dots: our own car name), at most 63 bytes on a whole character
    let instance = instance_name(name, service);
    let host = "rcd330air.local";
    let mut o = vec![0, 0, 0x84, 0, 0, 0];
    let count = 3 + v6.len() + v4.is_some() as usize;
    o.extend_from_slice(&(count as u16).to_be_bytes());
    o.extend_from_slice(&[0, 0, 0, 0]);
    let mut d = Vec::new();
    put_name(&mut d, &instance);
    record(&mut o, service, 12, false, &d);
    let mut d = vec![0, 0, 0, 0];
    d.extend_from_slice(&port.to_be_bytes());
    put_name(&mut d, host);
    record(&mut o, &instance, 33, true, &d);
    let mut d = Vec::new();
    for t in txt {
        d.push(t.len().min(255) as u8);
        d.extend_from_slice(&t.as_bytes()[..t.len().min(255)]);
    }
    record(&mut o, &instance, 16, true, &d);
    for a in v6 {
        record(&mut o, host, 28, true, &a.octets());
    }
    if let Some(a) = v4 {
        record(&mut o, host, 1, true, &a);
    }
    o
}

/// A packet's source is this host: the loopback, or one of the interface's own IPv6 addresses.
fn from_us(ip: &std::net::IpAddr, iface: &str) -> bool {
    match ip {
        std::net::IpAddr::V4(a) => a.is_loopback(),
        std::net::IpAddr::V6(a) => a.is_loopback() || a.to_ipv4_mapped().is_some_and(|m| m.is_loopback()) || link_local(iface).contains(a),
    }
}

fn link_local(iface: &str) -> Vec<Ipv6Addr> {
    fs::read_to_string("/proc/net/if_inet6").unwrap_or_default().lines().filter_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        if f.len() < 6 || f[5] != iface || f[0].len() != 32 {
            return None;
        }
        u128::from_str_radix(f[0], 16).ok().map(Ipv6Addr::from)
    }).collect()
}

/// The quick retries of a failed start announce: every 500 ms, at most 60 (30 s)
const RETRY: Duration = Duration::from_millis(500);
const RETRY_MAX: u32 = 60;

fn mdns(iface: &str, name: &str, ipv4: &str, txt: &[String]) -> io::Result<()> {
    let idx = ifindex(iface);
    let fd = unsafe { libc::socket(libc::AF_INET6, libc::SOCK_DGRAM, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let sock = unsafe { UdpSocket::from_raw_fd(fd) };
    let one: libc::c_int = 1;
    unsafe { libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_REUSEADDR, &one as *const _ as *const libc::c_void, 4) };
    let mut a: libc::sockaddr_in6 = unsafe { std::mem::zeroed() };
    a.sin6_family = libc::AF_INET6 as u16;
    a.sin6_port = 5353u16.to_be();
    if unsafe { libc::bind(fd, &a as *const _ as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_in6>() as u32) } < 0 {
        return Err(io::Error::last_os_error());
    }
    sock.join_multicast_v6(&MDNS, idx)?;
    unsafe { libc::setsockopt(fd, libc::IPPROTO_IPV6, libc::IPV6_MULTICAST_IF, &idx as *const _ as *const libc::c_void, 4) };
    let v4: Option<[u8; 4]> = ipv4.parse::<std::net::Ipv4Addr>().ok().map(|a| a.octets());
    let dest = SocketAddrV6::new(MDNS, 5353, 0, idx);
    log(&format!("mDNS over IPv6 on {iface} (index {idx})"));
    // Quiet: a failure not logged (the quick retries after the start, below)
    let send = |why: &str, quiet: bool| -> bool {
        let v6 = link_local(iface);
        let cn = crate::carname::session_or(name);
        crate::carname::sent(crate::carname::Out::Mdns, &cn);
        let p = announcement(&cn, PORT, txt, &v6, v4);
        match sock.send_to(&p, dest) {
            Ok(_) => { log(&format!("mDNS: announced ({why}), {} IPv6 address(es)", v6.len())); true }
            Err(e) => { if !quiet { log(&format!("mDNS: announce failed: {e}")); } false }
        }
    };
    // (Seen on the radio: the phone joined the access point after our announces and did not ask for _airplay itself: no
    // AirPlay connection for 20-30 s) a station's Wi-Fi key exchange starts a burst of announces (join_watch)
    if std::env::var("WCP_MDNS_JOIN").map_or(true, |v| v.trim() != "0") {
        match sock.try_clone() {
            Ok(s2) => {
                let (i, n, t) = (iface.to_string(), name.to_string(), txt.to_vec());
                let _ = std::thread::Builder::new().name("mdns-join".into()).spawn(move || {
                    if let Err(e) = join_watch(&i, s2, dest, &n, &t, v4) {
                        log(&format!("mDNS: no announce on a phone's join: {e}"));
                    }
                });
            }
            Err(e) => log(&format!("mDNS: no announce on a phone's join: {e}")),
        }
    }
    // (Seen on the radio: the start's announce failed every time with "Address not available" (os error 99: the IPv6
    // link-local address still tentative) and the next came 20 s later) after a failed start announce: again every
    // RETRY until one goes out (at most RETRY_MAX tries, then the 20 s rhythm as before)
    let mut retry = if send("start", false) { 0 } else { 1 };
    let period = |r: u32| if r > 0 { RETRY } else { Duration::from_secs(20) };
    let _ = sock.set_read_timeout(Some(period(retry)));
    let mut b = [0u8; 9000];
    let mut last = Instant::now();
    let mut logged = 0;
    let mut summ = MdnsSummary::new("IPv6");
    let mut last_host: Option<String> = None;
    loop {
        if retry > 0 && last.elapsed() >= RETRY {
            let ok = send(&format!("start, try {} after {} ms", retry + 1, retry as u128 * RETRY.as_millis()), retry < RETRY_MAX);
            if ok || retry >= RETRY_MAX {
                if !ok { log(&format!("mDNS: still failing after {} quick tries: every 20 s from now", retry + 1)); }
                retry = 0;
                let _ = sock.set_read_timeout(Some(period(0)));
            } else {
                retry += 1;
            }
            last = Instant::now();
        } else if retry == 0 && last.elapsed() > Duration::from_secs(20) {
            send("periodic", false);
            last = Instant::now();
        }
        let (n, from) = match sock.recv_from(&mut b) {
            Ok(x) => x,
            Err(_) => continue,
        };
        let Some((q, ans)) = names(&b[..n]) else { continue };
        // Carplayd's own _airplay record still on this interface (sent from our own address): at most once a minute
        if let Some(l) = crate::translate::bonjour::observe(&b[..n], || from_us(&from.ip(), iface), &crate::carname::session_or(name), PORT, &from, iface) {
            log(&l);
        }
        // The iPhone's host name (an address record for "<name>.local"): a name for the phones list
        if let Some(h) = host_of(&ans) {
            if last_host.as_deref() != Some(h.as_str()) {
                last_host = Some(h.clone());
                if let Some(f) = HOST_HOOK.get() { f(h); }
            }
        }
        if logged < 300 && (mdns_ours(&q, &ans) || mdns_full_lines()) {
            logged += 1;
            log(&format!("mDNS from {from}: asks {q:?} tells {ans:?}"));
        } else {
            summ.count(&q, &ans);
        }
        if let Some(l) = summ.due(Duration::from_secs(60)) { log(&l); }
        if q.iter().any(|x| x.contains("_airplay._tcp") || x.contains("rcd330air") || x.contains("_services._dns-sd")) {
            if send("answer", false) && retry > 0 {
                retry = 0;
                let _ = sock.set_read_timeout(Some(period(0)));
            }
            last = Instant::now();
        }
        // The log page's name, car.local (logserve.rs)
        if let Some(r) = crate::logserve::alias_reply(&b[..n], v4) {
            let x = sock.send_to(&r, dest);
            if logged < 300 {
                log(&format!("mDNS: answered {}: {:?}", crate::logserve::ALIAS, x.map(|_| "ok")));
            }
        }
    }
}


// ---------- mDNS log volume ----------
// The iPhone's queries every ~2 s (_spotify-connect, _remotepairing, _companion-link, ...) logged per
// packet, over IPv6 and IPv4, made most of a ~600 KB translate.log. So: a full line only for packets about our own names
// (the CarPlay service, the log page's car.local) or before this start's first CarPlay session (pairing and the
// first connection); everything else is counted per service and summed up once a minute.

/// The service part of an mDNS name: "x._remotepairing._tcp.local" -> "_remotepairing._tcp"; else the name as it is
/// (host names and reverse-address names are folded into "(host)" / "(address)").
pub fn service_of(n: &str) -> String {
    let n = n.split(" type ").next().unwrap_or(n);
    let labels: Vec<&str> = n.trim_end_matches('.').split('.').collect();
    if let Some(i) = labels.iter().position(|l| *l == "_tcp" || *l == "_udp") {
        if i >= 1 { return format!("{}.{}", labels[i - 1], labels[i]); }
    }
    if n.ends_with(".arpa") { return "(address)".into(); }
    "(host)".into()
}

/// A packet about one of our own names (always logged in full).
pub fn mdns_ours(q: &[String], ans: &[String]) -> bool {
    q.iter().chain(ans.iter()).any(|x| x.contains("_airplay._tcp") || x.contains("rcd330air") || x.contains(crate::logserve::ALIAS))
}

/// Counts per service for the once-a-minute summary.
pub struct MdnsSummary {
    what: &'static str,
    since: Instant,
    packets: u32,
    asks: Vec<(String, u32)>,
    tells: u32,
}

impl MdnsSummary {
    pub fn new(what: &'static str) -> Self { MdnsSummary { what, since: Instant::now(), packets: 0, asks: Vec::new(), tells: 0 } }

    /// Count one packet that was not logged in full.
    pub fn count(&mut self, q: &[String], ans: &[String]) {
        self.packets += 1;
        self.tells += ans.len() as u32;
        for x in q {
            let s = service_of(x);
            if let Some(e) = self.asks.iter_mut().find(|(k, _)| *k == s) {
                e.1 += 1;
            } else if self.asks.len() < 64 {
                self.asks.push((s, 1));
            }
        }
    }

    /// The summary line once `every` has passed since the last one (and something was counted), else None.
    pub fn due(&mut self, every: Duration) -> Option<String> {
        if self.since.elapsed() < every { return None; }
        let line = (self.packets > 0).then(|| self.line());
        self.since = Instant::now();
        self.packets = 0;
        self.asks.clear();
        self.tells = 0;
        line
    }

    fn line(&self) -> String {
        let mut a = self.asks.clone();
        a.sort_by(|x, y| y.1.cmp(&x.1).then(x.0.cmp(&y.0)));
        let shown: Vec<String> = a.iter().take(10).map(|(k, n)| format!("{k} x{n}")).collect();
        let more = if a.len() > 10 { format!(", +{} more", a.len() - 10) } else { String::new() };
        format!("mDNS summary ({}, {} s): {} packet(s) not shown; asks: {}{}; {} answer record(s)",
            self.what, self.since.elapsed().as_secs(), self.packets, if shown.is_empty() { "-".into() } else { shown.join(", ") }, more, self.tells)
    }
}

/// Before this start's first CarPlay session (pairing, the first connection): full lines. After it: summaries.
fn mdns_full_lines() -> bool {
    static HAD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    use std::sync::atomic::Ordering::Relaxed;
    if HAD.load(Relaxed) { return false; }
    if crate::translate::active_session().is_some() { HAD.store(true, Relaxed); return false; }
    true
}

// ---------- packet summary ----------

/// IPv4 socket on port 5353 for answering. The radio's kernel has no IPv4 multicast receive, so the
/// packet log spots the queries and the answers go straight back to the asking phone.
fn mdns4_socket() -> io::Result<UdpSocket> {
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let sock = unsafe { UdpSocket::from_raw_fd(fd) };
    let one: libc::c_int = 1;
    unsafe { libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_REUSEADDR, &one as *const _ as *const libc::c_void, 4) };
    let mut a: libc::sockaddr_in = unsafe { std::mem::zeroed() };
    a.sin_family = libc::AF_INET as u16;
    a.sin_port = 5353u16.to_be();
    if unsafe { libc::bind(fd, &a as *const _ as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_in>() as u32) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(sock)
}

/// For an incoming IPv4 UDP packet to port 5353: the sender and the DNS payload.
pub fn mdns4_query(p: &[u8]) -> Option<(std::net::SocketAddrV4, &[u8])> {
    if p.len() < 14 + 28 || u16::from_be_bytes([p[12], p[13]]) != 0x0800 {
        return None;
    }
    let l = &p[14..];
    let hl = ((l[0] & 15) as usize) * 4;
    if l[9] != 17 || l.len() < hl + 8 {
        return None;
    }
    let u = &l[hl..];
    if u16::from_be_bytes([u[2], u[3]]) != 5353 {
        return None;
    }
    let src = std::net::Ipv4Addr::new(l[12], l[13], l[14], l[15]);
    Some((std::net::SocketAddrV4::new(src, u16::from_be_bytes([u[0], u[1]])), &u[8..]))
}

/// Classic BPF for "IPv4, UDP, not a fragment, destination port 5353" on Ethernet frames (what `tcpdump -dd 'ip and udp
/// dst port 5353'` prints): once the packet log is full only these still matter to `sniff` (the IPv4 mDNS answers).
const MDNS4_FILTER: [(u16, u8, u8, u32); 11] = [
    (0x28, 0, 0, 12),     // ldh [12]            EtherType
    (0x15, 0, 8, 0x0800), // jeq IPv4 else drop
    (0x30, 0, 0, 23),     // ldb [23]            IP protocol
    (0x15, 0, 6, 17),     // jeq UDP else drop
    (0x28, 0, 0, 20),     // ldh [20]            flags + fragment offset
    (0x45, 4, 0, 0x1fff), // jset fragment -> drop
    (0xb1, 0, 0, 14),     // ldxb 4*([14]&0xf)   IP header length
    (0x48, 0, 0, 16),     // ldh [x + 16]        UDP destination port
    (0x15, 0, 1, 5353),   // jeq 5353 else drop
    (0x06, 0, 0, 0x40000),// ret: keep the packet
    (0x06, 0, 0, 0),      // ret: drop
];

/// From now on the kernel hands this packet socket only IPv4 mDNS: before, every packet on the Wi-Fi interface
/// in both directions (every video and audio packet) was copied to wcpd and thrown away after the first 600.
fn mdns4_only(fd: libc::c_int) -> io::Result<()> {
    let mut prog: Vec<libc::sock_filter> = MDNS4_FILTER.iter().map(|&(code, jt, jf, k)| libc::sock_filter { code, jt, jf, k }).collect();
    let fp = libc::sock_fprog { len: prog.len() as u16, filter: prog.as_mut_ptr() };
    let r = unsafe { libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_ATTACH_FILTER, &fp as *const _ as *const libc::c_void, std::mem::size_of::<libc::sock_fprog>() as libc::socklen_t) };
    if r < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// A station's EAPOL frame (Wi-Fi key exchange, ethertype 0x888E) sent TO us: its address. Frames we send
/// (source = our own address) are not a join.
pub fn eapol_station(p: &[u8], own: Option<[u8; 6]>) -> Option<[u8; 6]> {
    if p.len() < 14 || u16::from_be_bytes([p[12], p[13]]) != 0x888e {
        return None;
    }
    let src: [u8; 6] = p[6..12].try_into().ok()?;
    if Some(src) == own || src[0] & 1 == 1 {
        return None;
    }
    Some(src)
}

/// One announce burst per join: a station counts again after STATION_GAP (its key exchange sends several
/// frames; a later rejoin is a new join), and bursts are at least BURST_GAP apart (a flapping station cannot spam).
pub struct JoinGate {
    seen: Vec<([u8; 6], Instant)>,
    last: Option<Instant>,
}
pub const STATION_GAP: Duration = Duration::from_secs(10);
pub const BURST_GAP: Duration = Duration::from_secs(3);
impl JoinGate {
    pub fn new() -> JoinGate {
        JoinGate { seen: Vec::new(), last: None }
    }
    pub fn admit(&mut self, mac: [u8; 6], now: Instant) -> bool {
        self.seen.retain(|(_, t)| now.saturating_duration_since(*t) < STATION_GAP);
        if let Some(e) = self.seen.iter_mut().find(|(m, _)| *m == mac) {
            e.1 = now; // still the same key exchange (or a flap inside the gap): no new burst
            return false;
        }
        self.seen.push((mac, now));
        if self.last.is_some_and(|l| now.saturating_duration_since(l) < BURST_GAP) {
            return false;
        }
        self.last = Some(now);
        true
    }
}

/// When a station joins the access point (its first EAPOL frame): our full announcement at once, then about
/// 1 s and 3 s later (the IPv6 address may still be tentative at the first). One log line per join.
fn join_watch(iface: &str, sock: UdpSocket, dest: SocketAddrV6, name: &str, txt: &[String], v4: Option<[u8; 4]>) -> io::Result<()> {
    const ETH_P_PAE: u16 = 0x888e;
    let fd = unsafe { libc::socket(libc::AF_PACKET, libc::SOCK_RAW, (ETH_P_PAE).to_be() as libc::c_int) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let _owner = unsafe { File::from_raw_fd(fd) };
    let mut sll: libc::sockaddr_ll = unsafe { std::mem::zeroed() };
    sll.sll_family = libc::AF_PACKET as u16;
    sll.sll_protocol = ETH_P_PAE.to_be();
    sll.sll_ifindex = ifindex(iface) as i32;
    if unsafe { libc::bind(fd, &sll as *const _ as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_ll>() as u32) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let own: Option<[u8; 6]> = fs::read_to_string(format!("/sys/class/net/{iface}/address")).ok().and_then(|t| {
        let v: Vec<u8> = t.trim().split(':').filter_map(|x| u8::from_str_radix(x, 16).ok()).collect();
        v.try_into().ok()
    });
    let mut gate = JoinGate::new();
    let mut b = [0u8; 512];
    loop {
        let mut from: libc::sockaddr_ll = unsafe { std::mem::zeroed() };
        let mut fl = std::mem::size_of::<libc::sockaddr_ll>() as u32;
        let n = unsafe { libc::recvfrom(fd, b.as_mut_ptr() as *mut libc::c_void, b.len(), 0, &mut from as *mut _ as *mut libc::sockaddr, &mut fl) };
        if n <= 0 || from.sll_pkttype == 4 {
            continue;
        }
        let Some(mac) = eapol_station(&b[..n as usize], own) else { continue };
        if !gate.admit(mac, Instant::now()) {
            continue;
        }
        let t0 = Instant::now();
        let mut sent = Vec::new();
        for at in [0u64, 1000, 3000] {
            std::thread::sleep(Duration::from_millis(at).saturating_sub(t0.elapsed()));
            let v6 = link_local(iface);
            let cn = crate::carname::session_or(name);
            crate::carname::sent(crate::carname::Out::Mdns, &cn);
            let p = announcement(&cn, PORT, txt, &v6, v4);
            sent.push(match sock.send_to(&p, dest) { Ok(_) => "ok".to_string(), Err(e) => format!("failed ({e})") });
            if at == 0 {
                let m = mac.iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(":");
                // wall clock too: hostapd.log stamps its lines with it, so a leave/join there lines up with this log
                let wall = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
                log(&format!("mDNS: announced (phone joined: {m}, wall clock {wall:.3}), {} IPv6 address(es): {}; again in 1 s and 3 s", v6.len(), sent[0]));
            }
        }
        if sent.iter().any(|x| x != "ok") {
            log(&format!("mDNS: the join's announces: {}", sent.join(", ")));
        }
    }
}

/// Set when a screen stream starts (media.rs spawn_screen): the packet log ends and the IPv4-mDNS
/// kernel filter goes on at the next packet. Never reset: sniff only fails before its loop, so it is not restarted
/// after a screen stream started in this process (a restart then would end its packet log at its first packet).
pub static SCREEN_STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn sniff(iface: &str, name: &str, ipv4: &str, txt: &[String]) -> io::Result<()> {
    let m4 = match mdns4_socket() {
        Ok(s) => Some(s),
        Err(e) => {
            log(&format!("IPv4 mDNS answers unavailable: {e}"));
            None
        }
    };
    let v4: Option<[u8; 4]> = ipv4.parse::<std::net::Ipv4Addr>().ok().map(|a| a.octets());
    let mut answered = 0;
    let mut summ4 = MdnsSummary::new("IPv4");
    const ETH_P_ALL: u16 = 0x0003;
    let fd = unsafe { libc::socket(libc::AF_PACKET, libc::SOCK_RAW, (ETH_P_ALL).to_be() as libc::c_int) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let _owner = unsafe { File::from_raw_fd(fd) };
    let mut sll: libc::sockaddr_ll = unsafe { std::mem::zeroed() };
    sll.sll_family = libc::AF_PACKET as u16;
    sll.sll_protocol = ETH_P_ALL.to_be();
    sll.sll_ifindex = ifindex(iface) as i32;
    if unsafe { libc::bind(fd, &sll as *const _ as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_ll>() as u32) } < 0 {
        return Err(io::Error::last_os_error());
    }
    log(&format!("packet log on {iface}"));
    let mut b = [0u8; 2048];
    let mut shown = 0;
    loop {
        let mut from: libc::sockaddr_ll = unsafe { std::mem::zeroed() };
        let mut fl = std::mem::size_of::<libc::sockaddr_ll>() as u32;
        let n = unsafe { libc::recvfrom(fd, b.as_mut_ptr() as *mut libc::c_void, b.len(), 0, &mut from as *mut _ as *mut libc::sockaddr, &mut fl) };
        if n <= 0 {
            continue;
        }
        let dir = if from.sll_pkttype == 4 { "out" } else { "in" };
        if dir == "in" {
            if let Some((src, dns)) = mdns4_query(&b[..n as usize]) {
                if let Some((q, a)) = names(dns) {
                    // As in the IPv6 listener (the emulator's loopback copies arrive here, from 127.0.0.1)
                    let us = std::net::IpAddr::V4(*src.ip());
                    if let Some(l) = crate::translate::bonjour::observe(dns, || from_us(&us, iface) || v4.is_some_and(|x| src.ip().octets() == x), &crate::carname::session_or(name), PORT, &src, iface) {
                        log(&l);
                    }
                    if answered < 300 && (mdns_ours(&q, &a) || mdns_full_lines()) {
                        log(&format!("mDNS (IPv4) from {src}: asks {q:?} tells {a:?}"));
                    } else {
                        summ4.count(&q, &a);
                    }
                    if let Some(l) = summ4.due(Duration::from_secs(60)) { log(&l); }
                    // The log page's name, car.local (logserve.rs): to the asker and the group, as below
                    if let (Some(s), Some(r)) = (&m4, crate::logserve::alias_reply(dns, v4)) {
                        let to = std::net::SocketAddrV4::new(*src.ip(), 5353);
                        let (r1, r2) = (s.send_to(&r, to), s.send_to(&r, "224.0.0.251:5353"));
                        if answered < 300 {
                            log(&format!("mDNS (IPv4): answered {} to {to}: {:?}, multicast: {:?}", crate::logserve::ALIAS, r1.map(|_| "ok"), r2.map(|_| "ok")));
                        }
                    }
                    if q.iter().any(|x| x.contains("_airplay._tcp") || x.contains("rcd330air") || x.contains("_services._dns-sd")) {
                        if let Some(s) = &m4 {
                            let cn = crate::carname::session_or(name);
                            crate::carname::sent(crate::carname::Out::Mdns, &cn);
                            let reply = announcement(&cn, PORT, txt, &link_local(iface), v4);
                            let to = std::net::SocketAddrV4::new(*src.ip(), 5353);
                            let r1 = s.send_to(&reply, to);
                            let r2 = s.send_to(&reply, "224.0.0.251:5353");
                            answered += 1;
                            if answered < 300 {
                                log(&format!("mDNS (IPv4): answered {to}: {:?}, multicast: {:?}", r1.map(|_| "ok"), r2.map(|_| "ok")));
                            }
                        }
                    }
                }
            }
        }
        // only the first 600 packets are logged; then the kernel filter keeps every other packet away.
        // Or sooner: as soon as a screen stream starts (measured: ~460 of the 600 lines fell into the first
        // second of video at every wcpd start, 5.5-7 % of the core); the join, DHCP and pairing lines come before it.
        // One try only (shown = 600 either way).
        if shown < 600 && SCREEN_STARTED.load(std::sync::atomic::Ordering::Relaxed) {
            let k = shown;
            shown = 600;
            match mdns4_only(fd) {
                Ok(()) => log(&format!("packet log: the screen stream started, {k} packets logged; from now on only IPv4 mDNS reaches wcpd (kernel filter)")),
                Err(e) => log(&format!("packet log: the screen stream started, {k} packets logged; the kernel filter failed ({e}): every packet still comes (not logged)")),
            }
        }
        if shown < 600 {
            if let Some(s) = summary(&b[..n as usize]) {
                shown += 1;
                log(&format!("pkt {dir} {s}"));
                if shown == 600 {
                    match mdns4_only(fd) {
                        Ok(()) => log("packet log: 600 packets logged; from now on only IPv4 mDNS reaches wcpd (kernel filter)"),
                        Err(e) => log(&format!("packet log: 600 packets logged; the kernel filter failed ({e}): every packet still comes")),
                    }
                }
            }
        }
    }
}

/// One line per packet: addresses, protocol, ports and length.
pub fn summary(p: &[u8]) -> Option<String> {
    if p.len() < 14 {
        return None;
    }
    let mac = |o: usize| p[o..o + 6].iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(":");
    let et = u16::from_be_bytes([p[12], p[13]]);
    let l = &p[14..];
    let ports = |q: &[u8]| if q.len() >= 4 { format!(" {}>{}", u16::from_be_bytes([q[0], q[1]]), u16::from_be_bytes([q[2], q[3]])) } else { String::new() };
    let proto = |n: u8| match n { 6 => "tcp".to_string(), 17 => "udp".into(), 58 => "icmp6".into(), 1 => "icmp".into(), x => format!("proto{x}") };
    let s = match et {
        0x0800 if l.len() >= 20 => {
            let hl = ((l[0] & 15) as usize) * 4;
            format!("ipv4 {}.{}.{}.{} > {}.{}.{}.{} {}{}", l[12], l[13], l[14], l[15], l[16], l[17], l[18], l[19], proto(l[9]), ports(l.get(hl..).unwrap_or(&[])))
        }
        0x86dd if l.len() >= 40 => {
            let a = |o: usize| Ipv6Addr::from(<[u8; 16]>::try_from(&l[o..o + 16]).unwrap()).to_string();
            format!("ipv6 {} > {} {}{}", a(8), a(24), proto(l[6]), ports(&l[40..]))
        }
        0x0806 => "arp".into(),
        0x888e => "eapol (Wi-Fi key exchange)".into(),
        x => format!("ethertype 0x{x:04x}"),
    };
    Some(format!("{} > {} {s} len {}", mac(6), mac(0), p.len()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn join_announce_gate() {
        use super::*;
        let own = [0x00, 0xe0, 0x4c, 1, 2, 3];
        let ph = [0x5a, 1, 2, 3, 4, 5];
        let mut f = vec![0u8; 60];
        f[0..6].copy_from_slice(&own);
        f[6..12].copy_from_slice(&ph);
        f[12..14].copy_from_slice(&[0x88, 0x8e]);
        assert_eq!(eapol_station(&f, Some(own)), Some(ph));
        let mut out = f.clone();
        out[6..12].copy_from_slice(&own);
        assert_eq!(eapol_station(&out, Some(own)), None, "our own frames are not a join");
        f[12] = 0x08;
        assert_eq!(eapol_station(&f, Some(own)), None, "not EAPOL");
        let t = Instant::now();
        let mut g = JoinGate::new();
        assert!(g.admit(ph, t));
        assert!(!g.admit(ph, t + Duration::from_millis(50)), "the same key exchange: one burst");
        assert!(!g.admit(ph, t + Duration::from_secs(9)), "a flap inside the gap");
        assert!(!g.admit([9; 6], t + Duration::from_secs(1)), "another station inside BURST_GAP");
        assert!(g.admit(ph, t + Duration::from_secs(20)), "a later rejoin: a new burst");
    }

    #[test]
    fn mdns_summary() {
        use super::*;
        assert_eq!(service_of("BF8F._remotepairing._tcp.local"), "_remotepairing._tcp");
        assert_eq!(service_of("_spotify-connect._tcp.local type 12"), "_spotify-connect._tcp");
        assert_eq!(service_of("Tests-Iphone.local type 28"), "(host)");
        assert_eq!(service_of("1.43.168.192.in-addr.arpa"), "(address)");
        let q = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
        assert!(mdns_ours(&q(&["CarPlay._airplay._tcp.local"]), &[]));
        assert!(mdns_ours(&[], &q(&["car.local type 1"])));
        assert!(!mdns_ours(&q(&["_spotify-connect._tcp.local"]), &[]));
        let mut m = MdnsSummary::new("IPv6");
        assert_eq!(m.due(Duration::from_secs(0)), None); // nothing counted: no line
        m.count(&q(&["a._remotepairing._tcp.local", "_spotify-connect._tcp.local"]), &q(&["x.local type 1"]));
        m.count(&q(&["b._remotepairing._tcp.local"]), &[]);
        assert_eq!(m.due(Duration::from_secs(3600)), None); // not yet
        let l = m.due(Duration::from_secs(0)).unwrap();
        assert!(l.starts_with("mDNS summary (IPv6, 0 s): 2 packet(s) not shown; asks: _remotepairing._tcp x2, _spotify-connect._tcp x1; 1 answer record(s)"), "{l}");
        assert_eq!(m.due(Duration::from_secs(0)), None); // reset
    }

    use super::*;
    /// The few classic-BPF instructions MDNS4_FILTER uses, run on a frame: the length it keeps (0 = dropped).
    fn bpf(p: &[u8]) -> u32 {
        let (mut a, mut x, mut pc) = (0u32, 0u32, 0usize);
        let h = |o: usize| if o + 2 <= p.len() { Some(u16::from_be_bytes([p[o], p[o + 1]]) as u32) } else { None };
        loop {
            let (code, jt, jf, k) = MDNS4_FILTER[pc];
            pc += 1;
            match code {
                0x28 => match h(k as usize) { Some(v) => a = v, None => return 0 },
                0x30 => match p.get(k as usize) { Some(v) => a = *v as u32, None => return 0 },
                0x48 => match h((x + k) as usize) { Some(v) => a = v, None => return 0 },
                0xb1 => match p.get(k as usize) { Some(v) => x = 4 * (*v as u32 & 15), None => return 0 },
                0x15 => pc += if a == k { jt } else { jf } as usize,
                0x45 => pc += if a & k != 0 { jt } else { jf } as usize,
                0x06 => return k,
                c => panic!("opcode {c:#x}"),
            }
        }
    }

    fn frame(ethertype: u16, proto: u8, frag: u16, dport: u16, ihl: u8) -> Vec<u8> {
        let mut f = vec![0u8; 14];
        f[12..14].copy_from_slice(&ethertype.to_be_bytes());
        let mut ip = vec![0u8; ihl as usize * 4];
        ip[0] = 0x40 | ihl;
        ip[6..8].copy_from_slice(&frag.to_be_bytes());
        ip[9] = proto;
        f.extend_from_slice(&ip);
        let mut udp = vec![0u8; 8];
        udp[0..2].copy_from_slice(&5353u16.to_be_bytes());
        udp[2..4].copy_from_slice(&dport.to_be_bytes());
        f.extend_from_slice(&udp);
        f.extend_from_slice(&[0u8; 12]);
        f
    }

    #[test]
    fn mdns4_filter_keeps_only_ipv4_mdns() {
        let q = frame(0x0800, 17, 0, 5353, 5);
        assert!(bpf(&q) > 0 && mdns4_query(&q).is_some());
        assert!(bpf(&frame(0x0800, 17, 0x4000, 5353, 6)) > 0, "IP options and don't-fragment are fine");
        assert_eq!(bpf(&frame(0x0800, 17, 0, 7000, 5)), 0, "other UDP (audio)");
        assert_eq!(bpf(&frame(0x0800, 6, 0, 5353, 5)), 0, "TCP (video)");
        assert_eq!(bpf(&frame(0x86dd, 17, 0, 5353, 5)), 0, "IPv6 (its mDNS has its own socket)");
        assert_eq!(bpf(&frame(0x0800, 17, 0x2001, 5353, 5)), 0, "a later fragment");
        assert_eq!(bpf(&q[..20]), 0, "too short");
    }

    #[test]
    fn recognises_requests() {
        assert!(is_request(b"POST /pair-verify RTSP/1.0\r\nCSeq: 0\r\n\r\n"));
        assert!(is_request(b"GET /info HTTP/1.1\r\n"));
        assert!(!is_request(&[0x11, 0x00, 0x9a, 0x44]));
        assert_eq!(content_length("POST /x RTSP/1.0\r\nContent-Length: 37\r\nCSeq: 1"), 37);
        assert_eq!(request_path("GET /info?txtAirPlay&txtRAOP RTSP/1.0\r\nCSeq: 1"), "/info");
        assert_eq!(request_path("POST /pair-setup RTSP/1.0"), "/pair-setup");
    }
    #[test]
    fn announcement_parses_back() {
        let p = announcement("RCD330 AIR", 7000, &["deviceid=AA".into(), "pk=00".into()], &["fe80::1".parse().unwrap()], Some([192, 168, 43, 1]));
        let (q, a) = names(&p).unwrap();
        assert!(q.is_empty());
        assert_eq!(a.len(), 5);
        assert_eq!(a[0], "_airplay._tcp.local type 12");
        assert_eq!(a[1], "RCD330 AIR._airplay._tcp.local type 33");
        assert_eq!(a[4], "rcd330air.local type 1");
    }
    #[test]
    fn dotted_car_name_is_one_label() {
        // Our own car name may hold dots: still one DNS label, the service labels after it
        let p = announcement("Test's car.test", 7000, &["deviceid=AA".into()], &[], None);
        let mut want = vec![15u8];
        want.extend_from_slice(b"Test's car.test");
        want.extend_from_slice(&[8]);
        want.extend_from_slice(b"_airplay");
        assert!(p.windows(want.len()).any(|w| w == want.as_slice()), "one 15-byte label then _airplay");
        let (_, a) = names(&p).unwrap();
        assert_eq!(a[1], "Test's car.test._airplay._tcp.local type 33");
        // a label over 63 bytes is cut on a whole character
        let long = "€".repeat(30);
        let n = instance_name(&long, "_airplay._tcp.local");
        let mut o = Vec::new();
        put_name(&mut o, &n);
        assert_eq!(o[0], 63);
        assert!(std::str::from_utf8(&o[1..64]).is_ok());
    }
    #[test]
    fn follows_name_compression() {
        // query for _airplay._tcp.local with a second question pointing back at "_tcp.local"
        let mut p = vec![0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0];
        put_name(&mut p, "_airplay._tcp.local");
        p.extend_from_slice(&[0, 12, 0, 1]);
        p.extend_from_slice(&[4, b'_', b'r', b'a', b'p', 0xc0, 21, 0, 12, 0, 1]);
        let (q, _) = names(&p).unwrap();
        assert_eq!(q, vec!["_airplay._tcp.local", "_rap._tcp.local"]);
    }
    #[test]
    fn summarises_ipv4_tcp() {
        let mut p = vec![0u8; 14 + 20 + 4];
        p[12] = 8;
        p[14] = 0x45;
        p[14 + 9] = 6;
        p[14 + 12..14 + 16].copy_from_slice(&[192, 168, 43, 10]);
        p[14 + 16..14 + 20].copy_from_slice(&[192, 168, 43, 1]);
        p[34..38].copy_from_slice(&[0xc0, 0x00, 0x1b, 0x58]);
        assert!(summary(&p).unwrap().contains("ipv4 192.168.43.10 > 192.168.43.1 tcp 49152>7000"));
    }
}
