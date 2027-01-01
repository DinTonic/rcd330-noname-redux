//! The iAP2 link inside a wireless CarPlay session (AirPlay feature "iAPChannel"), used only to ask the iPhone for
//! turn directions. Off unless the card's test switch says "wifi" (routeinfo.rs): then the feature is never enabled
//! and nothing here runs. Written from public descriptions of the protocol; not seen working on this radio yet.
//!
//! - the iPhone proposes the feature in the session SETUP; we enable it in the answer;
//! - iPhone -> car: a stream of type 130 (its packages carry raw iAP2), or `POST /command` iAPSendMessage;
//! - car -> iPhone: `POST /command` iAPSendMessage on the event channel, one iAP2 packet each;
//! - the car begins, shortly after RECORD.
use super::keys::{self, Framed};
use super::media::{is_timeout, tcp_phone};
use super::plist::{self, Value};
use super::rtsp::Msg;
use super::{plain_ip, PLIST};
use crate::proto::AirPlayInfo;
use crate::routeinfo;
use crate::session::{Config, Platform, Session, Transport};
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

const FEATURE: &str = "iAPChannel";
const COMMAND: &str = "iAPSendMessage";
const STREAM_TYPE: i64 = 130;
const STREAM_UUID: &str = "E9459FD0-BCAD-4C45-820F-1E72447EF2F2";
/// The video streams' ids start at 2.
const STREAM_ID: i64 = 1;
const AFTER_RECORD: Duration = Duration::from_millis(100);
const ACCEPT_MAX: Duration = Duration::from_secs(60);

static CFG: OnceLock<Arc<Config>> = OnceLock::new();
/// The names for the identification; called only with the switch on "wifi".
pub fn configure(c: Arc<Config>) {
    let _ = CFG.set(c);
}

// ---------- our messages, on the event channel (events.rs) ----------

/// The connection whose channel is in use (its id + 1); 0: none.
static ON: AtomicU64 = AtomicU64::new(0);
static OUT: Mutex<VecDeque<Vec<u8>>> = Mutex::new(VecDeque::new());
const OUT_MAX: usize = 64;

fn out() -> MutexGuard<'static, VecDeque<Vec<u8>>> {
    OUT.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn active() -> bool {
    ON.load(Ordering::Relaxed) != 0
}

/// Requests waiting to go to the iPhone. Nothing, without a lock, while the channel is not in use.
pub fn outgoing() -> Vec<Vec<u8>> {
    if !active() {
        return Vec::new();
    }
    out().drain(..).collect()
}

/// One iAP2 packet as a request on the event channel.
fn wrap(packet: &[u8]) -> Msg {
    let params = Value::dict(vec![("data", Value::Data(packet.to_vec()))]);
    let body = Value::dict(vec![("type", Value::String(COMMAND.into())), ("params", params)]);
    Msg::request("POST", "/command", vec![("Content-Type".into(), PLIST.into())], plist::encode(&body))
}

/// The iAP2 bytes of an iAPSendMessage command; None: another command.
fn unwrap(body: &[u8]) -> Option<Vec<u8>> {
    let v = plist::decode(body)?;
    if v.get("type").and_then(Value::str) != Some(COMMAND) {
        return None;
    }
    match v.get("params").and_then(|p| p.get("data")) {
        Some(Value::Data(d)) => Some(d.clone()),
        _ => Some(Vec::new()),
    }
}

// ---------- the stream's packages ----------

/// 32 bytes: whole length (big-endian), type, command, sequence number.
const HEAD: usize = 32;
const MAX_PACKAGE: usize = 1 << 20;

#[derive(Debug, PartialEq)]
struct Package {
    /// a sync's sequence number: it wants an empty reply
    sync: Option<[u8; 8]>,
    /// iAP2 bytes (command `comm`)
    data: Option<Vec<u8>>,
}

/// The package at the front, once it is whole.
fn take_package(b: &mut Vec<u8>) -> Result<Option<Package>, String> {
    if b.len() < HEAD {
        return Ok(None);
    }
    let len = u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize;
    if !(HEAD..=MAX_PACKAGE).contains(&len) {
        return Err(format!("a package with a wrong length ({len})"));
    }
    if b.len() < len {
        return Ok(None);
    }
    let p: Vec<u8> = b.drain(..len).collect();
    let mut seq = [0; 8];
    seq.copy_from_slice(&p[20..28]);
    Ok(Some(Package { sync: (&p[4..8] == b"sync").then_some(seq), data: (&p[16..20] == b"comm").then(|| p[HEAD..].to_vec()) }))
}

fn reply(seq: [u8; 8]) -> [u8; HEAD] {
    let mut h = [0; HEAD];
    h[3] = HEAD as u8;
    h[4..8].copy_from_slice(b"rply");
    h[20..28].copy_from_slice(&seq);
    h
}

// ---------- the iAP2 session's transport ----------

const IN_MAX: usize = 1 << 20;

/// Bytes from the iPhone, whichever way they came.
#[derive(Default)]
struct Inbox {
    bytes: Mutex<VecDeque<u8>>,
    more: Condvar,
    stop: AtomicBool,
}

impl Inbox {
    fn push(&self, d: &[u8]) {
        let mut b = self.bytes.lock().unwrap_or_else(|e| e.into_inner());
        if b.len() + d.len() <= IN_MAX {
            b.extend(d);
            self.more.notify_all();
        }
    }
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

struct Pipe {
    conn: u64,
    inbox: Arc<Inbox>,
}

impl Transport for Pipe {
    fn recv(&mut self, buf: &mut [u8], ms: i32) -> io::Result<Option<usize>> {
        let b = self.inbox.bytes.lock().unwrap_or_else(|e| e.into_inner());
        let wait = Duration::from_millis(ms.max(0) as u64);
        let (mut b, _) = self.inbox.more.wait_timeout_while(b, wait, |b| b.is_empty() && !self.inbox.stopped()).unwrap_or_else(|e| e.into_inner());
        if b.is_empty() {
            return Ok(if self.inbox.stopped() { Some(0) } else { None });
        }
        let n = b.len().min(buf.len());
        buf.iter_mut().zip(b.drain(..n)).for_each(|(to, x)| *to = x);
        Ok(Some(n))
    }
    fn send(&mut self, data: &[u8]) -> io::Result<()> {
        if ON.load(Ordering::Relaxed) != self.conn + 1 {
            return Err(io::Error::other("the session is over"));
        }
        let mut q = out();
        if q.len() >= OUT_MAX {
            return Err(io::Error::other("the event channel takes nothing"));
        }
        q.push_back(wrap(data).to_bytes());
        Ok(())
    }
}

struct Chip;
impl Platform for Chip {
    fn certificate(&mut self) -> Result<Vec<u8>, String> {
        crate::mfi::certificate().map_err(|e| e.to_string())
    }
    fn sign(&mut self, challenge: &[u8]) -> Result<Vec<u8>, String> {
        crate::mfi::sign(challenge).map_err(|e| e.to_string())
    }
    fn start_airplay(&mut self) -> Result<AirPlayInfo, String> {
        Err("AirPlay runs already".into())
    }
}

// ---------- one iPhone connection ----------

/// What becomes of a request.
pub enum Before {
    Pass,
    Answer(Msg),
    /// goes on (changed if Some); then `after` gets the answer
    Then(Option<Msg>, Extra),
}

pub enum Extra {
    Feature,
    Streams(Vec<Value>),
    Record,
    None,
}

#[derive(Default)]
struct State {
    /// when the iPhone's session got the feature
    since: Option<Instant>,
    lasted: bool,
    started: bool,
    commands: u64,
    stream: Option<Arc<AtomicBool>>,
}

pub struct Chan {
    id: u64,
    inbox: Arc<Inbox>,
    state: Mutex<State>,
}

fn is_ours(s: &Value) -> bool {
    s.get("type").and_then(Value::int) == Some(STREAM_TYPE) && s.get("clientTypeUUID").and_then(Value::str).is_some_and(|u| u.eq_ignore_ascii_case(STREAM_UUID))
}

fn is_our_id(s: &Value) -> bool {
    s.get("type").and_then(Value::int) == Some(STREAM_TYPE) && s.get("streamID").and_then(Value::int) == Some(STREAM_ID)
}

impl Chan {
    /// None: the switch is not on "wifi", or this mode has stopped itself.
    pub fn new(id: u64) -> Option<Arc<Chan>> {
        (CFG.get().is_some() && routeinfo::mode() == routeinfo::Mode::Wifi).then(|| Chan::make(id))
    }

    fn make(id: u64) -> Arc<Chan> {
        Arc::new(Chan { id, inbox: Arc::default(), state: Mutex::default() })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Looks at a request of the paired iPhone before anything else does.
    pub fn before(&self, m: &Msg, ikm: &[u8], peer: IpAddr) -> Before {
        let on = {
            let mut s = self.state();
            if !s.lasted && s.since.is_some_and(|t| t.elapsed() >= routeinfo::SHORT) {
                s.lasted = true;
                routeinfo::short_lasted();
            }
            s.since.is_some()
        };
        match (m.method(), m.path()) {
            ("SETUP", _) => {
                let Some(body) = plist::decode(&m.body) else { return Before::Pass };
                let Some(all) = body.get("streams").and_then(Value::array).cloned() else {
                    let proposed = body.get("features").and_then(Value::array).is_some_and(|l| l.iter().any(|f| f.str() == Some(FEATURE)));
                    if !on {
                        routeinfo::note(&format!("session {}: the iPhone {} {FEATURE}", self.id, if proposed { "proposes" } else { "does not propose" }));
                    }
                    return if proposed && !on && !self.inbox.stopped() && routeinfo::short_ok() { Before::Then(None, Extra::Feature) } else { Before::Pass };
                };
                if !on {
                    return Before::Pass;
                }
                let (ours, rest): (Vec<_>, Vec<_>) = all.into_iter().partition(is_ours);
                if ours.is_empty() {
                    return Before::Pass;
                }
                let back: Vec<Value> = ours.iter().filter_map(|s| self.stream(s, ikm, peer)).collect();
                without(m, body, rest, back)
            }
            ("RECORD", _) if on => Before::Then(None, Extra::Record),
            ("POST", "/command") if on => match unwrap(&m.body) {
                Some(d) => {
                    let mut s = self.state();
                    s.commands += 1;
                    if s.commands == 1 {
                        routeinfo::note(&format!("first {COMMAND} from the iPhone ({} bytes)", d.len()));
                    }
                    drop(s);
                    self.inbox.push(&d);
                    Before::Answer(m.reply(200, "OK", None, Vec::new()))
                }
                None => Before::Pass,
            },
            ("TEARDOWN", _) if on => {
                let Some(body) = plist::decode(&m.body) else { return Before::Pass };
                let Some(all) = body.get("streams").and_then(Value::array).cloned() else { return Before::Pass };
                let (ours, rest): (Vec<_>, Vec<_>) = all.into_iter().partition(is_our_id);
                if ours.is_empty() {
                    return Before::Pass;
                }
                if let Some(a) = self.state().stream.take() {
                    a.store(false, Ordering::Relaxed);
                }
                routeinfo::note("the iPhone closed the stream");
                if rest.is_empty() { Before::Answer(m.reply(200, "OK", None, Vec::new())) } else { without(m, body, rest, Vec::new()) }
            }
            _ => Before::Pass,
        }
    }

    /// Our part of the answer to a request `before` let through.
    pub fn after(&self, extra: Extra, rep: &mut Msg) {
        if rep.status() != 200 {
            return;
        }
        match extra {
            Extra::None => {}
            Extra::Record => self.start(),
            Extra::Feature => {
                let Some(mut v) = plist::decode(&rep.body) else { return };
                push(&mut v, "enabledFeatures", vec![Value::String(FEATURE.into())]);
                rep.body = plist::encode(&v);
                out().clear();
                ON.store(self.id + 1, Ordering::Relaxed);
                self.state().since = Some(Instant::now());
                routeinfo::short_begin();
                routeinfo::note(&format!("{FEATURE} enabled in the answer"));
            }
            Extra::Streams(ours) => {
                let Some(mut v) = plist::decode(&rep.body) else { return };
                push(&mut v, "streams", ours);
                rep.body = plist::encode(&v);
            }
        }
    }

    /// A stream we cannot serve: our side does not begin, and the channel is not offered again until the next start.
    fn unserved(&self, why: &str) {
        routeinfo::give_up(why);
        self.inbox.stop.store(true, Ordering::Relaxed);
        self.inbox.more.notify_all();
    }

    /// The iPhone's stream to us: opens its port and returns the answer's entry.
    fn stream(&self, st: &Value, ikm: &[u8], peer: IpAddr) -> Option<Value> {
        let Some(seed) = st.get("seed").and_then(Value::int) else {
            self.unserved("the iPhone's stream has no seed");
            return None;
        };
        let (l, port) = match tcp_phone().and_then(|l| l.set_nonblocking(true).and_then(|_| l.local_addr()).map(|a| (l, a.port()))) {
            Ok(x) => x,
            Err(e) => {
                self.unserved(&format!("no port for the stream: {e}"));
                return None;
            }
        };
        let (output, input) = keys::stream_keys(ikm, seed as u64);
        let alive = Arc::new(AtomicBool::new(true));
        if let Some(old) = self.state().stream.replace(alive.clone()) {
            old.store(false, Ordering::Relaxed);
        }
        let inbox = self.inbox.clone();
        crate::thr::spawn("iap-stream", move || match receive(&l, Framed::new(&output, &input), peer, &inbox, &alive) {
            Ok(n) => routeinfo::note(&format!("stream over, {n} packages")),
            Err(e) => routeinfo::note(&format!("stream ended: {e}")),
        });
        routeinfo::note("stream 130 set up");
        let mut r = Value::dict(vec![("type", Value::Int(STREAM_TYPE)), ("streamID", Value::Int(STREAM_ID)), ("dataPort", Value::Int(port.into()))]);
        if let Some(c) = st.get("streamConnectionID") {
            r.set("streamConnectionID", c.clone());
        }
        Some(r)
    }

    /// The session runs: our iAP2 side begins.
    fn start(&self) {
        let Some(cfg) = CFG.get().cloned().filter(|_| !self.inbox.stopped()) else { return };
        if std::mem::replace(&mut self.state().started, true) {
            return;
        }
        let (conn, inbox) = (self.id, self.inbox.clone());
        crate::thr::spawn("iap-nav", move || {
            std::thread::sleep(AFTER_RECORD);
            routeinfo::note("iAP2 inside the session: begins");
            let mut t = Pipe { conn, inbox: inbox.clone() };
            let mut chip = Chip;
            let mut s = Session::new(&mut t, &mut chip, &cfg).in_airplay_tunnel().with_guidance();
            s.log = Box::new(|m| routeinfo::note(&format!("iap2: {m}")));
            let r = s.run(&inbox.stop);
            drop(s);
            routeinfo::note(&match r {
                Ok(()) => "iAP2 inside the session: over".to_string(),
                Err(e) => format!("iAP2 inside the session: {e}"),
            });
        });
    }

    /// The connection is over.
    pub fn close(&self) {
        let s = std::mem::take(&mut *self.state());
        if let Some(a) = s.stream {
            a.store(false, Ordering::Relaxed);
        }
        self.inbox.stop.store(true, Ordering::Relaxed);
        self.inbox.more.notify_all();
        // a newer connection may have taken over already
        if ON.compare_exchange(self.id + 1, 0, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
            out().clear();
        }
        if let Some(t) = s.since {
            if !s.lasted && t.elapsed() >= routeinfo::SHORT {
                routeinfo::short_lasted();
            }
            routeinfo::note(&format!("session {} over after {} s, {} {COMMAND} received", self.id, t.elapsed().as_secs(), s.commands));
        }
    }
}

/// The request goes on with the other streams only, or is answered here when there are none.
fn without(m: &Msg, mut body: Value, rest: Vec<Value>, back: Vec<Value>) -> Before {
    if rest.is_empty() {
        let v = Value::dict(vec![("streams", Value::Array(back))]);
        return Before::Answer(m.reply(200, "OK", Some(PLIST), plist::encode(&v)));
    }
    body.set("streams", Value::Array(rest));
    Before::Then(Some(Msg { body: plist::encode(&body), ..m.clone() }), if back.is_empty() { Extra::None } else { Extra::Streams(back) })
}

fn push(v: &mut Value, key: &str, more: Vec<Value>) {
    let mut l = v.get(key).and_then(Value::array).cloned().unwrap_or_default();
    l.extend(more);
    v.set(key, Value::Array(l));
}

/// Waits for the iPhone's connection, then hands its iAP2 bytes on until the stream ends. Returns the package count.
fn receive(l: &TcpListener, mut chan: Framed, peer: IpAddr, inbox: &Inbox, alive: &AtomicBool) -> Result<u64, String> {
    let t = Instant::now();
    let mut s: TcpStream = loop {
        match l.accept() {
            Ok((s, from)) if plain_ip(from.ip()) == peer => break s,
            Ok(_) => routeinfo::note("stream: a connection that is not the iPhone's, closed"),
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
        if !alive.load(Ordering::Relaxed) {
            return Ok(0);
        }
        if t.elapsed() > ACCEPT_MAX {
            return Err("the iPhone never opened it".into());
        }
    };
    routeinfo::note("stream: the iPhone is connected");
    let e = |e: io::Error| e.to_string();
    s.set_nonblocking(false).map_err(e)?;
    s.set_read_timeout(Some(Duration::from_millis(500))).map_err(e)?;
    s.set_write_timeout(Some(Duration::from_secs(5))).map_err(e)?;
    let (mut raw, mut plain, mut n) = (Vec::new(), Vec::new(), 0);
    let mut tmp = [0u8; 8192];
    while alive.load(Ordering::Relaxed) {
        match s.read(&mut tmp) {
            Ok(0) => break,
            Ok(k) => raw.extend_from_slice(&tmp[..k]),
            Err(x) if is_timeout(&x) => continue,
            Err(x) => return Err(x.to_string()),
        }
        plain.extend(chan.decrypt(&mut raw).map_err(|_| "it does not decrypt with this stream's keys")?);
        while let Some(p) = take_package(&mut plain)? {
            n += 1;
            if n == 1 {
                routeinfo::note(&format!("stream: first package, {} iAP2 bytes", p.data.as_ref().map_or(0, Vec::len)));
            }
            if let Some(seq) = p.sync {
                s.write_all(&chan.encrypt(&reply(seq))).map_err(e)?;
            }
            if let Some(d) = p.data {
                inbox.push(&d);
            }
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(kind: &[u8; 4], command: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut p = ((HEAD + data.len()) as u32).to_be_bytes().to_vec();
        p.extend_from_slice(kind);
        p.extend([0; 8]);
        p.extend_from_slice(command);
        p.extend([0, 0, 0, 0, 0, 0, 0, 7, 0, 0, 0, 0]);
        p.extend_from_slice(data);
        p
    }

    #[test]
    fn packages_come_out_whole() {
        let mut b = package(b"sync", b"comm", &[0xff, 0x5a, 1]);
        b.extend(package(b"rply", b"\0\0\0\0", &[]));
        let last = b.pop().unwrap();
        assert_eq!(take_package(&mut b), Ok(Some(Package { sync: Some([0, 0, 0, 0, 0, 0, 0, 7]), data: Some(vec![0xff, 0x5a, 1]) })));
        assert_eq!(take_package(&mut b), Ok(None));
        b.push(last);
        assert_eq!(take_package(&mut b), Ok(Some(Package { sync: None, data: None })));
        assert!(b.is_empty());
        assert!(take_package(&mut vec![0; 40]).is_err());
        assert_eq!(take_package(&mut reply([1, 2, 3, 4, 5, 6, 7, 8]).to_vec()), Ok(Some(Package { sync: None, data: None })));
    }

    #[test]
    fn a_packet_goes_out_as_one_command_and_back() {
        let m = wrap(&[1, 2, 3]);
        let mut b = m.to_bytes();
        let m = Msg::take(&mut b).unwrap().unwrap();
        assert_eq!((m.start.as_str(), m.header("Content-Type")), ("POST /command RTSP/1.0", Some(PLIST)));
        assert_eq!(unwrap(&m.body), Some(vec![1, 2, 3]));
        let other = Value::dict(vec![("type", Value::String("disableBluetooth".into()))]);
        assert_eq!(unwrap(&plist::encode(&other)), None);
    }

    #[test]
    fn a_stream_without_a_seed_stops_our_side() {
        let c = Chan::make(8);
        assert!(c.stream(&Value::dict(vec![("type", Value::Int(130))]), &[9; 32], "127.0.0.1".parse().unwrap()).is_none());
        assert!(c.inbox.stopped());
    }

    /// One whole session against a stand-in iPhone; the only test that uses the shared outgoing queue.
    #[test]
    fn a_session_offers_the_channel_and_asks() {
        let _one = routeinfo::TEST.lock().unwrap_or_else(|e| e.into_inner());
        use carplay_iap2_core::link::{self, Link};
        let text = |s: &str| Value::String(s.into());
        let setup = |v: Value| Msg::request("SETUP", "rtsp://car/1", vec![("CSeq".into(), "1".into())], plist::encode(&v));
        let peer: IpAddr = "127.0.0.1".parse().unwrap();
        let (c, ikm) = (Chan::make(7), [9u8; 32]);

        // nothing is ours before the feature is enabled
        let st = Value::dict(vec![("type", Value::Int(130)), ("clientTypeUUID", text(STREAM_UUID)), ("seed", Value::Int(5))]);
        let with = |l: Vec<Value>| setup(Value::dict(vec![("streams", Value::Array(l))]));
        assert!(matches!(c.before(&with(vec![st.clone()]), &ikm, peer), Before::Pass));

        let old = Value::dict(vec![("enabledFeatures", Value::Array(vec![text("videoPlayback")])), ("eventPort", Value::Int(1))]);
        let mut rep = setup(Value::dict(vec![])).reply(200, "OK", Some(PLIST), plist::encode(&old));
        c.after(Extra::Feature, &mut rep);
        let v = plist::decode(&rep.body).unwrap();
        assert_eq!(v.get("enabledFeatures"), Some(&Value::Array(vec![text("videoPlayback"), text(FEATURE)])));

        // mixed streams: ours is taken out and comes back in the answer
        let screen = Value::dict(vec![("type", Value::Int(110))]);
        let Before::Then(Some(m), extra) = c.before(&with(vec![screen.clone(), st]), &ikm, peer) else { panic!("not split") };
        assert_eq!(plist::decode(&m.body).unwrap().get("streams"), Some(&Value::Array(vec![screen.clone()])));
        let mut rep = m.reply(200, "OK", Some(PLIST), plist::encode(&Value::dict(vec![("streams", Value::Array(vec![screen]))])));
        c.after(extra, &mut rep);
        let v = plist::decode(&rep.body).unwrap();
        let ours = v.get("streams").and_then(Value::array).unwrap()[1].clone();
        assert!(is_our_id(&ours));
        let port = ours.get("dataPort").and_then(Value::int).unwrap() as u16;

        // the iPhone's bytes: one part on the stream, one as a command
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let (output, input) = keys::stream_keys(&ikm, 5);
        let mut ph = Framed::new(&input, &output);
        let wire = ph.encrypt(&package(b"sync", b"comm", &[1, 2]));
        s.write_all(&wire).unwrap();
        let mut ack = [0u8; HEAD + 18];
        s.read_exact(&mut ack).unwrap();
        assert_eq!(ph.decrypt(&mut ack.to_vec()).unwrap(), reply([0, 0, 0, 0, 0, 0, 0, 7]));
        let mut t = Pipe { conn: 7, inbox: c.inbox.clone() };
        let mut buf = [0u8; 64];
        assert_eq!(t.recv(&mut buf, 5000).unwrap(), Some(2));
        assert!(matches!(c.before(&wrap(&[3]), &ikm, peer), Before::Answer(r) if r.status() == 200));
        assert_eq!((t.recv(&mut buf, 5000).unwrap(), buf[0]), (Some(1), 3));
        assert_eq!(t.recv(&mut buf, 1).unwrap(), None);

        // the iAP2 session itself
        struct Key;
        impl Platform for Key {
            fn certificate(&mut self) -> Result<Vec<u8>, String> { Ok(vec![1; 10]) }
            fn sign(&mut self, _: &[u8]) -> Result<Vec<u8>, String> { Ok(vec![2; 10]) }
            fn start_airplay(&mut self) -> Result<AirPlayInfo, String> { panic!("CarPlay runs already") }
        }
        let ap = crate::proto::Ap { ssid: "S".into(), psk: "password".into(), channel: 36, ips: vec![] };
        let inbox = c.inbox.clone();
        let h = std::thread::spawn(move || {
            let cfg = Config { name: "Car".into(), bt_mac: [1; 6], ap, ap_ready: None };
            let (stop, mut t) = (AtomicBool::new(false), Pipe { conn: 7, inbox });
            Session::new(&mut t, &mut Key, &cfg).in_airplay_tunnel().with_guidance().run(&stop).unwrap();
        });
        let t0 = Instant::now();
        let next = || loop {
            assert!(t0.elapsed() < Duration::from_secs(20), "nothing came");
            if let Some(mut b) = outgoing().into_iter().next() {
                return unwrap(&Msg::take(&mut b).unwrap().unwrap().body).unwrap();
            }
            std::thread::sleep(Duration::from_millis(1));
        };
        assert_eq!(next(), link::DETECT);
        let syn = next();
        assert_eq!((syn[4], &syn[9..19]), (link::CTL_SYN, &[1, 4, 0x10, 0, 0, 0, 0, 0, 0, 0][..]));
        let mut l = Link::new();
        l.peer_seq = syn[5];
        let mut a = vec![link::SOP1, link::SOP2, 0, 26, 0xC0, 0x40, syn[5], 0];
        a.push(link::cks(&a));
        a.extend_from_slice(&syn[9..]);
        l.my_seq = 0x41;
        c.inbox.push(&a);
        assert_eq!(next().len(), 9, "the handshake's acknowledgement");
        let mut say = |id: u16, body: &[u8]| c.inbox.push(&l.build_msg(1, id, body));
        let id_of = |p: Vec<u8>| link::parse_msg_id(&p[9..]).unwrap();
        say(crate::proto::REQ_WIFI, &[]); // never answered here
        say(crate::proto::START_ID, &[]);
        assert_eq!(id_of(next()), crate::proto::ID_INFO);
        say(crate::proto::ID_ACCEPTED, &[]);
        assert_eq!(id_of(next()), routeinfo::START);
        say(routeinfo::UPDATE, &[0, 5, 0, 1, 1]);
        while routeinfo::snapshot().route_state != Some(1) {
            assert!(t0.elapsed() < Duration::from_secs(20), "the update did not arrive");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(routeinfo::snapshot().live);
        c.close();
        h.join().unwrap();
        assert!(!active() && outgoing().is_empty() && !routeinfo::snapshot().live);
    }
}
