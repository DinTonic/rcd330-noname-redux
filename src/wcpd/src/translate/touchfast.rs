//! The touch shortcut ("touchfast", wireless sessions only).
//!
//! Without it every touch report the radio sends to the iPhone is built by carplayd's main thread (a dictionary, a binary
//! plist, an HTTP request), sent to us over loopback TCP, decoded here, encrypted and sent on; the iPhone's answer
//! goes back the same way and carplayd parses it. That costs carplayd about 2-2.6 ms of CPU per report on the radio.
//! The device plug-in inside carplayd (src/plugin/wcpdev.c, "touchfast" block) catches each report where carplayd queues
//! it and hands it to us over a local socket; we build the request carplayd would have built and send it ourselves.
//!
//! What the iPhone gets stays the same:
//!   - **bytes:** a request is never made up. For each (device, report length) we keep, per session, the first real
//!     request carplayd sends for a report the plug-in told us about (`Template`), check it against the next real
//!     ones byte for byte (only the report bytes differ), and only then let the plug-in send that device and length
//!     to us ("live");
//!   - **order:** reports still going through carplayd are announced by the plug-in with a number ("notice"); a
//!     report it sends to us directly waits here until every earlier announced report has come through carplayd;
//!   - **one request in flight:** carplayd's HTTP sender writes the next request only after the previous answer [code,
//!     build/re/touchfast/NOTES.md]. Once anything is live, `Gate` keeps that rule for the mix of its requests and
//!     ours, and an exact list says whose answer is whose (ours are dropped here, carplayd's go to carplayd).
//! Any doubt -> "sticky stock" for the rest of the session (the plug-in is told; everything goes through carplayd).
//!
//! Wire format (both directions, one message per SOCK_SEQPACKET packet, little-endian), header 16 bytes:
//!   magic "WTF1", kind u8, 0 u8, length u16, seq u32, dev u32, then the payload (`length` bytes for reports)
//!   plug-in -> wcpd: HELLO (payload: pid u32 + nonce, ASCII), FAST, NOTICE (report bytes), OFF (payload: reason)
//!   wcpd -> plug-in: LIVE (dev, length), STOP (payload: reason)
use super::log;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The abstract unix socket name wcpd listens on (no file; "\0" + this).
pub const SOCK_NAME: &[u8] = b"wcp-touchfast";
pub const MAGIC: &[u8; 4] = b"WTF1";
pub const HDR: usize = 16;
pub const K_HELLO: u8 = 1;
pub const K_FAST: u8 = 2;
pub const K_NOTICE: u8 = 3;
pub const K_OFF: u8 = 4;
pub const K_LIVE: u8 = 0x11;
pub const K_STOP: u8 = 0x12;
/// Longest report taken (the plug-in sends longer ones stock and stops for the session).
pub const MAX_REPORT: usize = 255;
/// Real requests that must equal the template (after the one it was made from) before a device and length go live.
pub const LEARN_CHECKS: u32 = 2;
/// An announced report whose request never came through carplayd is given up after this.
pub const NOTICE_MAX: Duration = Duration::from_millis(1500);
/// One of our requests unanswered this long: sticky stock (the iPhone answers a touch in ~5-70 ms in radio logs).
pub const ANSWER_MAX: Duration = Duration::from_secs(5);

// ---------------------------------------------------------------- settings

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// no shortcut; the plug-in only counts (cards: wcp-notouchfast)
    Off,
    /// the shortcut
    On,
    /// everything through carplayd; wcpd builds its copy of each touch request and compares (cards: wcp-touchshadow)
    Shadow,
}

impl Mode {
    pub fn word(self) -> &'static str {
        match self {
            Mode::Off => "off",
            Mode::On => "on",
            Mode::Shadow => "shadow",
        }
    }
}

static MODE: AtomicU8 = AtomicU8::new(0); // 0 = not configured (no flag lines: an older plug-in setup)
static NONCE: Mutex<String> = Mutex::new(String::new());

/// The mode and where it came from: WCP_TOUCHFAST=on|off|shadow, else `wcp-notouchfast` / `wcp-touchshadow` in
/// WCP_CARD_DIR (the card, or in normal mode the stored settings run.sh copies there), else on.
pub fn mode_from(get: &dyn Fn(&str) -> Option<String>, exists: &dyn Fn(&str) -> bool) -> (Mode, String) {
    if let Some(v) = get("WCP_TOUCHFAST").map(|v| v.trim().to_ascii_lowercase()).filter(|v| !v.is_empty()) {
        return match v.as_str() {
            "0" | "off" => (Mode::Off, "WCP_TOUCHFAST=off".into()),
            "shadow" => (Mode::Shadow, "WCP_TOUCHFAST=shadow".into()),
            _ => (Mode::On, format!("WCP_TOUCHFAST={v}")),
        };
    }
    let dirs: Vec<String> = get("WCP_CARD_DIR").into_iter().map(|d| d.trim_end_matches('/').to_string()).collect();
    for d in &dirs {
        if exists(&format!("{d}/wcp-notouchfast")) {
            return (Mode::Off, format!("{d}/wcp-notouchfast"));
        }
    }
    for d in &dirs {
        if exists(&format!("{d}/wcp-touchshadow")) {
            return (Mode::Shadow, format!("{d}/wcp-touchshadow"));
        }
    }
    (Mode::On, "default".into())
}

/// At the translator's start, before the plug-in's flag is written: the mode, a fresh nonce, and (on/shadow) the socket.
pub fn configure(mode: Mode) {
    *NONCE.lock().unwrap() = new_nonce();
    MODE.store(match mode { Mode::Off => 1, Mode::On => 2, Mode::Shadow => 3 }, Ordering::Relaxed);
    if mode != Mode::Off {
        link::listen();
    }
}

fn new_nonce() -> String {
    use std::io::Read;
    let mut b = [0u8; 8];
    if std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).is_err() {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
        b = (t ^ (std::process::id() as u64) << 32).to_le_bytes();
    }
    hexs(&b)
}

pub fn mode() -> Option<Mode> {
    match MODE.load(Ordering::Relaxed) {
        1 => Some(Mode::Off),
        2 => Some(Mode::On),
        3 => Some(Mode::Shadow),
        _ => None,
    }
}

pub fn nonce() -> String {
    NONCE.lock().unwrap().clone()
}

/// Lines for the plug-in's flag file (vmf.rs): `touchfast=<mode>` and `tfnonce=<nonce>`. Empty when not configured.
pub fn flag_lines() -> String {
    match mode() {
        Some(m) => format!("touchfast={}\ntfnonce={}\n", m.word(), nonce()),
        None => String::new(),
    }
}

// ---------------------------------------------------------------- framing

#[derive(Debug, PartialEq)]
pub enum In {
    Hello { pid: u32, nonce: String },
    Report { fast: bool, seq: u32, dev: u32, bytes: Vec<u8> },
    Off { seq: u32, reason: String },
}

pub fn parse(b: &[u8]) -> Result<In, &'static str> {
    if b.len() < HDR || &b[..4] != MAGIC {
        return Err("not a touchfast message");
    }
    let len = u16::from_le_bytes([b[6], b[7]]) as usize;
    let seq = u32::from_le_bytes([b[8], b[9], b[10], b[11]]);
    let dev = u32::from_le_bytes([b[12], b[13], b[14], b[15]]);
    let pl = &b[HDR..];
    match b[4] {
        K_HELLO if pl.len() >= 4 => Ok(In::Hello { pid: u32::from_le_bytes([pl[0], pl[1], pl[2], pl[3]]), nonce: String::from_utf8_lossy(&pl[4..]).trim_end_matches('\0').to_string() }),
        K_FAST | K_NOTICE if pl.len() == len && len > 0 && len <= MAX_REPORT => Ok(In::Report { fast: b[4] == K_FAST, seq, dev, bytes: pl.to_vec() }),
        K_FAST | K_NOTICE => Err("report length does not match"),
        K_OFF => Ok(In::Off { seq, reason: String::from_utf8_lossy(pl).trim_end_matches('\0').to_string() }),
        _ => Err("unknown kind"),
    }
}

pub fn encode(kind: u8, seq: u32, dev: u32, len: u16, payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(HDR + payload.len());
    v.extend_from_slice(MAGIC);
    v.push(kind);
    v.push(0);
    v.extend_from_slice(&len.to_le_bytes());
    v.extend_from_slice(&seq.to_le_bytes());
    v.extend_from_slice(&dev.to_le_bytes());
    v.extend_from_slice(payload);
    v
}

// ---------------------------------------------------------------- templates

/// carplayd's own request for one report, with the place of the report bytes: what the iPhone gets for another report
/// of the same device and length is `pre + report + post`.
#[derive(Clone, Debug, PartialEq)]
pub struct Template {
    pre: Vec<u8>,
    post: Vec<u8>,
    len: usize,
    pub uuid: String,
    /// later real requests that matched / did not
    pub checks: u32,
    pub misses: u32,
}

fn find_all(h: &[u8], n: &[u8]) -> Vec<usize> {
    if n.is_empty() || h.len() < n.len() {
        return Vec::new();
    }
    (0..=h.len() - n.len()).filter(|&i| &h[i..i + n.len()] == n).collect()
}

impl Template {
    /// From `raw` (the whole request as it goes to the iPhone: start line, headers, body) and the report it carries.
    /// Checks: a `POST /command` with a binary plist body that is exactly {type: hidSendReport, uuid: <string>,
    /// hidReport: <these bytes>}, and the report's data object found exactly once in the body.
    pub fn learn(raw: &[u8], report: &[u8]) -> Result<Template, &'static str> {
        let n = report.len();
        if n == 0 || n > MAX_REPORT {
            return Err("report length out of range");
        }
        let end = find_all(raw, b"\r\n\r\n").first().copied().ok_or("no end of the head")?;
        if !raw.starts_with(b"POST /command ") {
            return Err("not POST /command");
        }
        let body0 = end + 4;
        let body = &raw[body0..];
        let v = super::plist::decode(body).ok_or("body is not a binary plist")?;
        let super::plist::Value::Dict(d) = &v else { return Err("body is not a dictionary") };
        if d.len() != 3 || v.get("type").and_then(|t| t.str()) != Some("hidSendReport") {
            return Err("not exactly {type hidSendReport, uuid, hidReport}");
        }
        let uuid = v.get("uuid").and_then(|u| u.str()).ok_or("no uuid string")?.to_string();
        match v.get("hidReport") {
            Some(super::plist::Value::Data(r)) if r.as_slice() == report => {}
            _ => return Err("hidReport is not the announced report"),
        }
        // the data object: marker 0x4N then the bytes (N < 15), else 0x4F, an integer object (1 byte: 0x10 + value)
        let mut marker = if n < 15 { vec![0x40 | n as u8] } else if n < 256 { vec![0x4F, 0x10, n as u8] } else { return Err("report too long") };
        marker.extend_from_slice(report);
        let hits = find_all(body, &marker);
        if hits.len() != 1 {
            return Err(if hits.is_empty() { "report bytes not found as a data object" } else { "report bytes found more than once" });
        }
        let at = body0 + hits[0] + marker.len() - n;
        Ok(Template { pre: raw[..at].to_vec(), post: raw[at + n..].to_vec(), len: n, uuid, checks: 0, misses: 0 })
    }

    pub fn fill(&self, report: &[u8]) -> Option<Vec<u8>> {
        if report.len() != self.len {
            return None;
        }
        let mut v = Vec::with_capacity(self.pre.len() + self.len + self.post.len());
        v.extend_from_slice(&self.pre);
        v.extend_from_slice(report);
        v.extend_from_slice(&self.post);
        Some(v)
    }
}

/// The request carries a touch/button report (quick byte search first: every radio request passes here).
pub fn hid_report(body: &[u8]) -> Option<Vec<u8>> {
    if find_all(body, b"hidSendReport").is_empty() {
        return None;
    }
    let v = super::plist::decode(body)?;
    if v.get("type").and_then(|t| t.str()) != Some("hidSendReport") {
        return None;
    }
    match v.get("hidReport") {
        Some(super::plist::Value::Data(r)) => Some(r.clone()),
        _ => Some(Vec::new()), // a hidSendReport without bytes: counted, never matched
    }
}

// ---------------------------------------------------------------- the session state

#[derive(Debug)]
struct Notice {
    seq: u32,
    dev: u32,
    bytes: Vec<u8>,
    at: Instant,
}

#[derive(Debug)]
struct Fast {
    seq: u32,
    plain: Vec<u8>,
}

/// What the event bridge must do after a call (in this order): control messages to the plug-in, log lines.
#[derive(Debug, Default, PartialEq)]
pub struct Acts {
    pub control: Vec<Vec<u8>>,
    pub logs: Vec<String>,
}

#[derive(Debug, Default, Clone)]
pub struct Counts {
    pub fast: u64,
    pub notices: u64,
    pub matched: u64,
    pub foreign: u64,
    pub vanished: u64,
    pub held_max: usize,
    pub checks_ok: u64,
    pub checks_bad: u64,
    pub lost: u64,
    pub templates: u64,
    pub live: u64,
}

/// One event bridge's (one session's) shortcut state. No I/O: the bridge feeds it what arrives and does what it says.
pub struct Tf {
    pub mode: Mode,
    notices: VecDeque<Notice>,
    held: VecDeque<Fast>,
    templates: HashMap<(u32, usize), Template>,
    bad: HashSet<(u32, usize)>,
    live: HashSet<(u32, usize)>,
    next_seq: Option<u32>,
    /// sticky stock: why
    pub off: Option<String>,
    pub n: Counts,
    said_foreign: bool,
    said_vanished: bool,
    said_learn: u32,
    /// the latest moment one of carplayd's requests waited at the gate or for its answer: carplayd writes its next
    /// request only after that answer, so an announced report's time-out counts from here, not from its notice
    radio_busy_at: Option<Instant>,
}

impl Tf {
    pub fn new(mode: Mode) -> Tf {
        Tf { mode, notices: VecDeque::new(), held: VecDeque::new(), templates: HashMap::new(), bad: HashSet::new(), live: HashSet::new(), next_seq: None, off: None, n: Counts::default(), said_foreign: false, said_vanished: false, said_learn: 0, radio_busy_at: None }
    }

    /// Anything live (the bridge then keeps one request in flight).
    pub fn any_live(&self) -> bool {
        !self.live.is_empty()
    }

    pub fn held(&self) -> usize {
        self.held.len()
    }

    fn stop(&mut self, why: &str, a: &mut Acts) {
        if self.off.is_none() {
            self.off = Some(why.to_string());
            a.logs.push(format!("events: touch shortcut OFF for this session (everything through carplayd from now on): {why}"));
            a.control.push(encode(K_STOP, 0, 0, 0, why.as_bytes()));
        }
    }

    /// A new connection from the plug-in (a new wireless decision: its numbering and device ids start again, nothing of
    /// it is live yet, templates are learned again).
    pub fn new_link(&mut self) -> Acts {
        let mut a = Acts::default();
        if !self.notices.is_empty() || !self.held.is_empty() {
            a.logs.push(format!("events: touch shortcut: the plug-in connected again; {} announced reports forgotten, {} held reports released", self.notices.len(), self.held.len()));
        }
        self.notices.clear();
        self.live.clear();
        self.templates.clear();
        self.bad.clear();
        self.next_seq = None;
        a
    }

    /// The connection to the plug-in ended: everything goes through carplayd now (held reports are released).
    pub fn link_lost(&mut self, why: &str) -> Acts {
        let mut a = Acts::default();
        self.notices.clear();
        self.live.clear();
        if self.mode != Mode::Off {
            self.stop(&format!("the plug-in's connection ended ({why})"), &mut a);
        }
        a.control.clear(); // nobody to tell
        a
    }

    /// A message from the plug-in.
    pub fn on_link(&mut self, m: In, now: Instant) -> Acts {
        let mut a = Acts::default();
        match m {
            In::Hello { .. } => {}
            In::Off { seq, reason } => {
                self.check_seq(seq, &mut a);
                if self.off.is_none() {
                    self.off = Some(format!("the plug-in stopped: {reason}"));
                    a.logs.push(format!("events: touch shortcut OFF for this session: the plug-in stopped ({reason})"));
                }
                self.live.clear();
            }
            In::Report { fast, seq, dev, bytes } => {
                self.check_seq(seq, &mut a);
                if fast {
                    // the plug-in returned "queued" to carplayd: this report exists only here now
                    match self.templates.get(&(dev, bytes.len())).and_then(|t| t.fill(&bytes)) {
                        Some(plain) => {
                            self.n.fast += 1;
                            self.held.push_back(Fast { seq, plain });
                            self.n.held_max = self.n.held_max.max(self.held.len());
                        }
                        None => {
                            self.n.lost += 1;
                            a.logs.push(format!("events: touch shortcut: a report of device {dev} ({} bytes) came without a template: LOST", bytes.len()));
                            self.stop("a report came without a template", &mut a);
                        }
                    }
                } else {
                    self.n.notices += 1;
                    self.notices.push_back(Notice { seq, dev, bytes, at: now });
                }
            }
        }
        a
    }

    fn check_seq(&mut self, seq: u32, a: &mut Acts) {
        if let Some(x) = self.next_seq {
            if seq != x {
                a.logs.push(format!("events: touch shortcut: the plug-in's numbering jumped from {x} to {seq} (a message lost)"));
                // order can no longer be guaranteed against announced reports we never saw: held reports go at once
                self.notices.clear();
                self.stop("a message from the plug-in was lost", a);
            }
        }
        self.next_seq = Some(seq.wrapping_add(1));
    }

    /// A hidSendReport request from carplayd (`raw` = exactly what goes to the iPhone, `report` its hidReport), before
    /// it is queued. Matches the oldest announced report; learns and checks templates; may grant "live".
    pub fn stock_hid(&mut self, raw: &[u8], report: &[u8]) -> Acts {
        let mut a = Acts::default();
        let Some(front) = self.notices.front() else {
            self.foreign(report.len(), &mut a);
            return a;
        };
        if front.bytes != report {
            self.foreign(report.len(), &mut a);
            return a;
        }
        let nt = self.notices.pop_front().unwrap();
        self.n.matched += 1;
        let key = (nt.dev, report.len());
        if self.bad.contains(&key) {
            return a;
        }
        match self.templates.get_mut(&key) {
            None => match Template::learn(raw, report) {
                Ok(t) => {
                    a.logs.push(format!(
                        "events: touch shortcut: template for device {} ({} bytes, uuid {}, request {} bytes){}",
                        nt.dev,
                        report.len(),
                        t.uuid,
                        raw.len(),
                        if self.n.templates == 0 { format!(": {}", hexs(raw)) } else { String::new() }
                    ));
                    self.n.templates += 1;
                    self.templates.insert(key, t);
                }
                Err(e) => {
                    if self.said_learn < 3 {
                        self.said_learn += 1;
                        a.logs.push(format!("events: touch shortcut: no template from a report of device {} ({} bytes): {e}; request {}", nt.dev, report.len(), hexs(raw)));
                    }
                    self.bad.insert(key);
                }
            },
            Some(t) => {
                if t.fill(report).as_deref() == Some(raw) {
                    t.checks += 1;
                    self.n.checks_ok += 1;
                } else {
                    t.misses += 1;
                    self.n.checks_bad += 1;
                    let exp = t.fill(report).unwrap_or_default();
                    a.logs.push(format!("events: touch shortcut: carplayd's request differs from the template (device {}, {} bytes): carplayd {} ours {}", nt.dev, report.len(), hexs(raw), hexs(&exp)));
                    self.bad.insert(key);
                    if self.live.contains(&key) {
                        self.stop("carplayd's request no longer matches a live template", &mut a);
                    }
                }
            }
        }
        if self.mode == Mode::On && self.off.is_none() && !self.bad.contains(&key) && !self.live.contains(&key) {
            if let Some(t) = self.templates.get(&key) {
                if t.checks >= LEARN_CHECKS {
                    self.live.insert(key);
                    self.n.live += 1;
                    a.control.push(encode(K_LIVE, 0, key.0, key.1 as u16, &[]));
                    a.logs.push(format!("events: touch shortcut LIVE for device {} ({} bytes; {} requests of carplayd matched the template byte for byte)", key.0, key.1, t.checks + 1));
                }
            }
        }
        a
    }

    /// A hidSendReport the plug-in did not announce (posted past carplayd's import slot, or after NOTICE_MAX): its
    /// place among the numbered reports is unknown, so in mode on the shortcut stops (in shadow: counted).
    fn foreign(&mut self, len: usize, a: &mut Acts) {
        self.n.foreign += 1;
        if !self.said_foreign {
            self.said_foreign = true;
            a.logs.push(format!(
                "events: touch shortcut: a hidSendReport ({len} bytes) from carplayd that the plug-in did not announce (posted elsewhere, or after a time-out); sent on in arrival order (further ones only counted)"
            ));
        }
        if self.mode == Mode::On {
            self.stop("a touch/button report the plug-in did not announce", a);
        }
    }

    /// Our own requests that may go now (the oldest announced report still to come through carplayd is later).
    pub fn release(&mut self) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        while let Some(f) = self.held.front() {
            if self.notices.front().is_some_and(|n| seq_before(n.seq, f.seq)) {
                break;
            }
            out.push(self.held.pop_front().unwrap().plain);
        }
        out
    }

    /// Announced reports whose request never came (NOTICE_MAX): given up, so held reports do not wait for ever.
    /// `radio_busy`: one of carplayd's requests is queued at the gate or waits for its answer; carplayd cannot send
    /// the next one before that answer, so no notice runs out meanwhile (the time counts from the end of that wait).
    pub fn expire(&mut self, now: Instant, radio_busy: bool) -> Acts {
        let mut a = Acts::default();
        if radio_busy {
            self.radio_busy_at = Some(now);
            return a;
        }
        let from = |at: Instant, busy: Option<Instant>| busy.map_or(at, |b| b.max(at));
        let busy = self.radio_busy_at;
        while self.notices.front().is_some_and(|n| now.saturating_duration_since(from(n.at, busy)) > NOTICE_MAX) {
            let n = self.notices.pop_front().unwrap();
            self.n.vanished += 1;
            if !self.said_vanished {
                self.said_vanished = true;
                a.logs.push(format!("events: touch shortcut: an announced report of device {} never came through carplayd in {} ms (given up; further ones only counted)", n.dev, NOTICE_MAX.as_millis()));
            }
        }
        a
    }

    pub fn summary(&self) -> String {
        let n = &self.n;
        let shadow = if self.mode == Mode::Shadow { format!(", shadow comparisons {} identical, {} different", n.checks_ok, n.checks_bad) } else { String::new() };
        format!(
            "events: touch shortcut ({}) at the end: {} reports sent by wcpd, {} announced and {} matched through carplayd, {} not announced, {} given up, {} lost, at most {} held; templates {} (checks {} ok, {} bad), live {}{}{}",
            self.mode.word(),
            n.fast,
            n.notices,
            n.matched,
            n.foreign,
            n.vanished,
            n.lost,
            n.held_max,
            n.templates,
            n.checks_ok,
            n.checks_bad,
            n.live,
            shadow,
            self.off.as_deref().map(|w| format!("; stopped: {w}")).unwrap_or_default()
        )
    }
}

/// a < b in the plug-in's (wrapping) numbering
fn seq_before(a: u32, b: u32) -> bool {
    (b.wrapping_sub(a) as i32) > 0
}

fn hexs(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

// ---------------------------------------------------------------- one request in flight

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    Radio,
    Ours,
    /// video/mod.rs's messages to the iPhone.
    Video,
}

pub struct Item {
    pub plain: Vec<u8>,
    pub owner: Owner,
    pub hid: bool,
}

/// The requests on their way to the iPhone. With `on` (anything live), the next request goes only once the previous
/// one was answered, as carplayd's own sender does; without it, at once (today's behaviour). `inflight` is exact: an
/// answer always belongs to its front entry (the iPhone answers in order; no CSeq on this channel).
#[derive(Default)]
pub struct Gate {
    pub on: bool,
    queue: VecDeque<Item>,
    inflight: VecDeque<(Owner, Instant, bool)>,
    pub queued_max: usize,
}

impl Gate {
    pub fn push(&mut self, it: Item) {
        self.queue.push_back(it);
        self.queued_max = self.queued_max.max(self.queue.len());
    }
    /// The next request to write now, if the rule allows (recorded as in flight).
    pub fn next(&mut self, now: Instant) -> Option<Item> {
        if self.on && !self.inflight.is_empty() {
            return None;
        }
        let it = self.queue.pop_front()?;
        if !self.on && self.inflight.len() >= 64 {
            // without the rule (nothing live) an answer that never came must not shift every later match
            self.inflight.pop_front();
        }
        self.inflight.push_back((it.owner, now, it.hid));
        Some(it)
    }
    /// An answer arrived: whose request it was (None: nothing was in flight).
    pub fn answered(&mut self) -> Option<(Owner, Instant, bool)> {
        self.inflight.pop_front()
    }
    /// Our request at the front waits too long for its answer.
    pub fn stuck(&self, now: Instant) -> bool {
        self.inflight.front().is_some_and(|(o, t, _)| *o != Owner::Radio && now.duration_since(*t) > ANSWER_MAX)
    }
    pub fn waiting(&self) -> usize {
        self.queue.len()
    }
    /// One of carplayd's requests is queued here or waits for its answer.
    pub fn radio_busy(&self) -> bool {
        self.queue.iter().any(|i| i.owner == Owner::Radio) || self.inflight.iter().any(|(o, _, _)| *o == Owner::Radio)
    }
}

// ---------------------------------------------------------------- the socket

pub mod link {
    //! The listening socket (abstract, SOCK_SEQPACKET) and the latest checked connection from the plug-in.
    use super::*;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use std::sync::Once;

    static LISTEN: Once = Once::new();
    static SLOT: Mutex<Option<OwnedFd>> = Mutex::new(None);
    /// counts accepted connections; the bridge takes the slot when it changed
    pub static GEN: AtomicU64 = AtomicU64::new(0);

    fn addr(name: &[u8]) -> (libc::sockaddr_un, libc::socklen_t) {
        let mut a: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        a.sun_family = libc::AF_UNIX as libc::sa_family_t;
        for (i, b) in name.iter().enumerate() {
            a.sun_path[i + 1] = *b as libc::c_char; // sun_path[0] = 0: abstract
        }
        (a, (std::mem::size_of::<libc::sa_family_t>() + 1 + name.len()) as libc::socklen_t)
    }

    pub fn seqpacket() -> std::io::Result<OwnedFd> {
        let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    pub fn bind_listen(name: &[u8]) -> std::io::Result<OwnedFd> {
        let s = seqpacket()?;
        let (a, n) = addr(name);
        if unsafe { libc::bind(s.as_raw_fd(), &a as *const _ as *const libc::sockaddr, n) } != 0 || unsafe { libc::listen(s.as_raw_fd(), 4) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(s)
    }

    pub fn connect(name: &[u8]) -> std::io::Result<OwnedFd> {
        let s = seqpacket()?;
        let (a, n) = addr(name);
        if unsafe { libc::connect(s.as_raw_fd(), &a as *const _ as *const libc::sockaddr, n) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(s)
    }

    /// One packet, waiting at most `ms` (0 = do not wait). Ok(None) = nothing yet; Err = the connection ended.
    pub fn recv(fd: RawFd, ms: i32, buf: &mut [u8]) -> std::io::Result<Option<usize>> {
        let mut p = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        let r = unsafe { libc::poll(&mut p, 1, ms) };
        if r == 0 {
            return Ok(None);
        }
        let n = unsafe { libc::recv(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len(), libc::MSG_DONTWAIT) };
        if n > 0 {
            return Ok(Some(n as usize));
        }
        if n == 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "closed"));
        }
        let e = std::io::Error::last_os_error();
        if e.raw_os_error() == Some(libc::EAGAIN) || e.raw_os_error() == Some(libc::EINTR) {
            return Ok(None);
        }
        Err(e)
    }

    pub fn send(fd: RawFd, b: &[u8]) -> bool {
        unsafe { libc::send(fd, b.as_ptr() as *const libc::c_void, b.len(), libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL) == b.len() as isize }
    }

    /// Once per process: bind, and accept on a thread. A connection counts once its HELLO carries our nonce.
    pub fn listen() {
        LISTEN.call_once(|| match bind_listen(SOCK_NAME) {
            Err(e) => log(&format!("touchfast: cannot listen on the plug-in's socket: {e} (touch reports go through carplayd)")),
            Ok(l) => drop(crate::thr::spawn("touchfast-acc", move || loop {
                let fd = unsafe { libc::accept(l.as_raw_fd(), std::ptr::null_mut(), std::ptr::null_mut()) }; // (not accept4: older ARM kernels)
                if fd < 0 {
                    std::thread::sleep(Duration::from_millis(200));
                    continue;
                }
                let c = unsafe { OwnedFd::from_raw_fd(fd) };
                unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
                let mut b = [0u8; 128];
                match recv(c.as_raw_fd(), 2000, &mut b).ok().flatten().map(|n| parse(&b[..n])) {
                    Some(Ok(In::Hello { pid, nonce: n })) if n == super::nonce() => {
                        *SLOT.lock().unwrap() = Some(c);
                        GEN.fetch_add(1, Ordering::SeqCst);
                        log(&format!("touchfast: the device plug-in in carplayd (pid {pid}) connected"));
                    }
                    Some(Ok(In::Hello { pid, .. })) => log(&format!("touchfast: a connection from pid {pid} with another nonce (an older translator's flag?): closed")),
                    other => log(&format!("touchfast: a connection without a proper hello ({other:?}): closed")),
                }
            })),
        });
    }

    /// The latest connection, if one came since `seen` (the bridge's last GEN).
    pub fn take(seen: &mut u64) -> Option<OwnedFd> {
        let g = GEN.load(Ordering::SeqCst);
        if g == *seen {
            return None;
        }
        *seen = g;
        SLOT.lock().unwrap().take()
    }
}

#[cfg(test)]
mod tests {
    use super::super::plist::{encode as pl, Value};
    use super::*;

    fn req(uuid: &str, r: &[u8]) -> Vec<u8> {
        let body = pl(&Value::Dict(vec![("type".into(), Value::String("hidSendReport".into())), ("uuid".into(), Value::String(uuid.into())), ("hidReport".into(), Value::Data(r.to_vec()))]));
        let m = super::super::rtsp::Msg { start: "POST /command RTSP/1.0".into(), headers: vec![("Content-Type".into(), "application/x-apple-binary-plist".into())], body };
        m.to_bytes()
    }
    const U: &str = "6A8B3C1D-0000-4000-8000-0123456789AB";

    #[test]
    fn framing_round_trip() {
        let m = encode(K_FAST, 7, 3, 5, &[1, 2, 3, 4, 5]);
        assert_eq!(parse(&m), Ok(In::Report { fast: true, seq: 7, dev: 3, bytes: vec![1, 2, 3, 4, 5] }));
        let m = encode(K_NOTICE, 8, 3, 5, &[1, 2, 3, 4, 5]);
        assert!(matches!(parse(&m), Ok(In::Report { fast: false, seq: 8, .. })));
        let mut h = 4321u32.to_le_bytes().to_vec();
        h.extend_from_slice(b"00ff00ff00ff00ff");
        assert_eq!(parse(&encode(K_HELLO, 0, 0, 0, &h)), Ok(In::Hello { pid: 4321, nonce: "00ff00ff00ff00ff".into() }));
        assert_eq!(parse(&encode(K_OFF, 9, 0, 0, b"full")), Ok(In::Off { seq: 9, reason: "full".into() }));
        assert!(parse(&encode(K_FAST, 7, 3, 6, &[1, 2, 3, 4, 5])).is_err(), "length mismatch");
        assert!(parse(b"XXXX0000000000000000").is_err());
        assert!(parse(&encode(K_FAST, 1, 1, 0, &[])).is_err(), "empty report");
    }

    #[test]
    fn template_fills_byte_for_byte() {
        let a = req(U, &[1, 0x20, 0x03, 0x40, 0x01]);
        let t = Template::learn(&a, &[1, 0x20, 0x03, 0x40, 0x01]).unwrap();
        assert_eq!(t.uuid, U);
        for r in [[0u8, 0, 0, 0, 0], [1, 2, 3, 4, 5], [0x45, 0x45, 0x45, 0x45, 0x45], [1, 0x20, 0x03, 0x40, 0x01]] {
            assert_eq!(t.fill(&r).unwrap(), req(U, &r), "{r:?}");
        }
        assert!(t.fill(&[1, 2, 3]).is_none(), "another length");
        // longer reports (two fingers), the 0x4F form
        let r16: Vec<u8> = (0..16).collect();
        let t = Template::learn(&req(U, &r16), &r16).unwrap();
        let r2: Vec<u8> = (100..116).collect();
        assert_eq!(t.fill(&r2).unwrap(), req(U, &r2));
    }

    #[test]
    fn template_refuses_what_it_cannot_prove() {
        let r = [1u8, 2, 3, 4, 5];
        assert!(Template::learn(&req(U, &r), &[9, 9, 9, 9, 9]).is_err(), "not the announced report");
        let body = pl(&Value::Dict(vec![("type".into(), Value::String("hidSendReport".into())), ("uuid".into(), Value::String(U.into())), ("hidReport".into(), Value::Data(r.to_vec())), ("x".into(), Value::Int(1))]));
        let m = super::super::rtsp::Msg { start: "POST /command RTSP/1.0".into(), headers: vec![], body };
        assert!(Template::learn(&m.to_bytes(), &r).is_err(), "a fourth key");
        let mut g = req(U, &r);
        g[0] = b'G';
        assert!(Template::learn(&g, &r).is_err(), "not POST /command");
    }

    #[test]
    fn hid_report_quick_check() {
        let a = req(U, &[1, 2, 3, 4, 5]);
        let body = &a[a.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4..];
        assert_eq!(hid_report(body), Some(vec![1, 2, 3, 4, 5]));
        let other = pl(&Value::Dict(vec![("type".into(), Value::String("requestUI".into()))]));
        assert_eq!(hid_report(&other), None);
    }

    fn notice(seq: u32, dev: u32, r: &[u8]) -> In {
        In::Report { fast: false, seq, dev, bytes: r.to_vec() }
    }
    fn fast(seq: u32, dev: u32, r: &[u8]) -> In {
        In::Report { fast: true, seq, dev, bytes: r.to_vec() }
    }

    /// Learns device 1 (5 bytes) from three stock reports; returns the state with it live.
    fn learned(mode: Mode) -> (Tf, Instant) {
        let now = Instant::now();
        let mut tf = Tf::new(mode);
        for (i, r) in [[1u8, 10, 0, 10, 0], [1, 11, 0, 10, 0], [0, 11, 0, 10, 0]].iter().enumerate() {
            tf.on_link(notice(i as u32 + 1, 1, r), now);
            let a = tf.stock_hid(&req(U, r), r);
            if i == 2 && mode == Mode::On {
                assert_eq!(a.control, vec![encode(K_LIVE, 0, 1, 5, &[])], "live after 1 + {LEARN_CHECKS} matches");
            } else {
                assert!(a.control.is_empty(), "{i}: {a:?}");
            }
        }
        (tf, now)
    }

    #[test]
    fn learning_and_live() {
        let (mut tf, now) = learned(Mode::On);
        assert!(tf.any_live());
        let r = [1u8, 50, 0, 60, 0];
        tf.on_link(fast(4, 1, &r), now);
        assert_eq!(tf.release(), vec![req(U, &r)], "the iPhone gets exactly what carplayd would have sent");
        assert_eq!(tf.n.fast, 1);
        // shadow never goes live but compares every report
        let (tf, _) = learned(Mode::Shadow);
        assert!(!tf.any_live());
        assert_eq!((tf.n.checks_ok, tf.n.checks_bad), (2, 0));
        assert!(tf.summary().contains("shadow comparisons 2 identical, 0 different"), "{}", tf.summary());
    }

    #[test]
    fn a_fast_report_never_overtakes_an_announced_one() {
        let (mut tf, now) = learned(Mode::On);
        // the knob (device 2, never learned) is announced as 4, then a touch goes fast as 5
        tf.on_link(notice(4, 2, &[7, 1]), now);
        tf.on_link(fast(5, 1, &[1, 1, 1, 1, 1]), now);
        assert!(tf.release().is_empty(), "held: the knob's request has not come through carplayd yet");
        assert_eq!(tf.held(), 1);
        // the knob's request comes: queued first by the bridge, then the touch is released
        let a = tf.stock_hid(&req("KNOB", &[7, 1]), &[7, 1]);
        assert!(a.control.is_empty());
        assert_eq!(tf.release(), vec![req(U, &[1, 1, 1, 1, 1])]);
        // a later notice does not hold back an earlier fast report
        tf.on_link(fast(6, 1, &[2, 2, 2, 2, 2]), now);
        tf.on_link(notice(7, 2, &[7, 2]), now);
        assert_eq!(tf.release().len(), 1);
    }

    #[test]
    fn given_up_and_foreign_reports() {
        let (mut tf, now) = learned(Mode::On);
        tf.on_link(notice(4, 2, &[7, 1]), now);
        tf.on_link(fast(5, 1, &[1, 1, 1, 1, 1]), now);
        assert!(tf.release().is_empty());
        assert!(tf.expire(now + Duration::from_millis(100), false).logs.is_empty());
        let a = tf.expire(now + NOTICE_MAX + Duration::from_millis(1), false);
        assert_eq!(a.logs.len(), 1);
        assert_eq!(tf.release().len(), 1, "released after the time-out");
        assert_eq!(tf.n.vanished, 1);
        assert!(tf.off.is_none());
        // its request comes late: not announced any more = foreign, sent on in arrival order; its place is unknown: stop
        let a = tf.stock_hid(&req("KNOB", &[7, 1]), &[7, 1]);
        assert_eq!(tf.n.foreign, 1);
        assert!(tf.off.is_some() && a.control.iter().any(|c| c[4] == K_STOP), "{a:?}");
        // shadow only counts
        let (mut tf, _) = learned(Mode::Shadow);
        tf.stock_hid(&req("KNOB", &[7, 1]), &[7, 1]);
        assert!(tf.off.is_none() && tf.n.foreign == 1);
    }

    #[test]
    fn no_time_out_while_carplayd_waits_at_the_gate() {
        // carplayd's previous request waits behind ours: its next (announced) report cannot come yet; the fast report
        // after it must keep waiting however long that takes
        let (mut tf, now) = learned(Mode::On);
        tf.on_link(notice(4, 2, &[7, 1]), now);
        tf.on_link(fast(5, 1, &[1, 1, 1, 1, 1]), now);
        let mut g = Gate { on: true, ..Default::default() };
        g.push(Item { plain: vec![1], owner: Owner::Ours, hid: true });
        g.push(Item { plain: vec![2], owner: Owner::Radio, hid: true });
        assert!(g.radio_busy());
        let t2 = now + NOTICE_MAX * 2;
        assert!(tf.expire(t2, g.radio_busy()).logs.is_empty());
        assert!(tf.release().is_empty(), "still held");
        // the gate clears; the time counts again from the end of the wait
        g.next(t2);
        g.answered();
        g.next(t2);
        g.answered();
        assert!(!g.radio_busy());
        assert!(tf.expire(t2 + Duration::from_millis(10), g.radio_busy()).logs.is_empty());
        assert!(tf.release().is_empty(), "the clock restarted at the end of the wait");
        let a = tf.expire(t2 + NOTICE_MAX + Duration::from_millis(1), false);
        assert_eq!(a.logs.len(), 1);
        assert_eq!(tf.release().len(), 1);
    }

    #[test]
    fn sticky_stock_cases() {
        // a gap in the numbering
        let (mut tf, now) = learned(Mode::On);
        let a = tf.on_link(fast(9, 1, &[1, 1, 1, 1, 1]), now);
        assert!(tf.off.is_some());
        assert_eq!(a.control.len(), 1, "the plug-in is told: {a:?}");
        assert_eq!(a.control[0][4], K_STOP);
        assert_eq!(tf.release().len(), 1, "the report itself still goes (the plug-in already said 'queued')");
        // a template that stops matching while live
        let (mut tf, now) = learned(Mode::On);
        tf.on_link(notice(4, 1, &[3, 3, 3, 3, 3]), now);
        let mut odd = req(U, &[3, 3, 3, 3, 3]);
        odd.splice(0..0, b"X".iter().copied());
        let a = tf.stock_hid(&odd, &[3, 3, 3, 3, 3]);
        assert!(tf.off.is_some() && a.control.iter().any(|c| c[4] == K_STOP), "{a:?}");
        // the plug-in's own stop
        let (mut tf, now) = learned(Mode::On);
        tf.on_link(In::Off { seq: 4, reason: "send failed (EAGAIN)".into() }, now);
        assert!(tf.off.is_some() && !tf.any_live());
        // a fast report without a template
        let mut tf = Tf::new(Mode::On);
        let a = tf.on_link(fast(1, 5, &[1, 2]), now);
        assert_eq!(tf.n.lost, 1);
        assert!(tf.off.is_some() && !a.logs.is_empty());
        // the connection ends: held reports go, nothing more to wait for
        let (mut tf, now) = learned(Mode::On);
        tf.on_link(notice(4, 2, &[7, 1]), now);
        tf.on_link(fast(5, 1, &[1, 1, 1, 1, 1]), now);
        let a = tf.link_lost("EOF");
        assert!(a.control.is_empty() && tf.off.is_some());
        assert_eq!(tf.release().len(), 1);
    }

    #[test]
    fn gate_keeps_one_in_flight() {
        let now = Instant::now();
        let it = |o, n: u8| Item { plain: vec![n], owner: o, hid: o == Owner::Ours };
        let mut g = Gate::default();
        // off: everything at once (today)
        g.push(it(Owner::Radio, 1));
        g.push(it(Owner::Radio, 2));
        assert_eq!(g.next(now).unwrap().plain, vec![1]);
        assert_eq!(g.next(now).unwrap().plain, vec![2]);
        assert_eq!(g.answered().unwrap().0, Owner::Radio);
        assert_eq!(g.answered().unwrap().0, Owner::Radio);
        // on: one at a time, answers go to their owner in order
        g.on = true;
        g.push(it(Owner::Ours, 3));
        g.push(it(Owner::Radio, 4));
        g.push(it(Owner::Ours, 5));
        assert_eq!(g.next(now).unwrap().plain, vec![3]);
        assert!(g.next(now).is_none(), "waits for the answer");
        assert!(!g.stuck(now + Duration::from_secs(1)));
        assert!(g.stuck(now + ANSWER_MAX + Duration::from_millis(1)));
        assert_eq!(g.answered().unwrap().0, Owner::Ours);
        assert_eq!(g.next(now).unwrap().plain, vec![4]);
        assert_eq!(g.answered().unwrap().0, Owner::Radio);
        assert_eq!(g.next(now).unwrap().plain, vec![5]);
        assert_eq!(g.answered().unwrap().0, Owner::Ours);
        assert!(g.answered().is_none());
        assert_eq!(g.queued_max, 3);
    }

    #[test]
    fn settings() {
        let none = |_: &str| -> Option<String> { None };
        let no = |_: &str| false;
        assert_eq!(mode_from(&none, &no).0, Mode::On);
        let env = |k: &str| (k == "WCP_TOUCHFAST").then(|| "shadow".to_string());
        assert_eq!(mode_from(&env, &no).0, Mode::Shadow);
        let card = |k: &str| (k == "WCP_CARD_DIR").then(|| "/card/".to_string());
        let off = |p: &str| p == "/card/wcp-notouchfast";
        assert_eq!(mode_from(&card, &off), (Mode::Off, "/card/wcp-notouchfast".into()));
        let shadow = |p: &str| p == "/card/wcp-touchshadow";
        assert_eq!(mode_from(&card, &shadow).0, Mode::Shadow);
        assert_eq!(mode_from(&none, &shadow).0, Mode::On, "no card folder: only the environment");
        let env0 = |k: &str| (k == "WCP_TOUCHFAST").then(|| "0".to_string());
        assert_eq!(mode_from(&env0, &shadow).0, Mode::Off, "the environment decides first");
    }

    #[test]
    fn socket_round_trip() {
        // abstract SOCK_SEQPACKET on the build machine (Linux only)
        let name = format!("wcp-touchfast-test-{}", std::process::id());
        let l = link::bind_listen(name.as_bytes()).unwrap();
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
        let c = link::connect(name.as_bytes()).unwrap();
        let s = unsafe { OwnedFd::from_raw_fd(libc::accept(l.as_raw_fd(), std::ptr::null_mut(), std::ptr::null_mut())) };
        for i in 0..100u32 {
            assert!(link::send(c.as_raw_fd(), &encode(K_NOTICE, i, 1, 5, &[1, 2, 3, 4, i as u8])), "{i}: no room (seqpacket: bytes, not a 10-packet queue)");
        }
        let mut b = [0u8; 300];
        for i in 0..100u32 {
            let n = link::recv(s.as_raw_fd(), 100, &mut b).unwrap().unwrap();
            assert_eq!(parse(&b[..n]), Ok(In::Report { fast: false, seq: i, dev: 1, bytes: vec![1, 2, 3, 4, i as u8] }), "boundaries kept");
        }
        assert!(link::recv(s.as_raw_fd(), 0, &mut b).unwrap().is_none());
        drop(c);
        assert!(link::recv(s.as_raw_fd(), 100, &mut b).is_err(), "end seen");
        assert!(!link::send(s.as_raw_fd(), b"x"), "no SIGPIPE, just false");
    }
}
