//! CarPlay video while parked: the iPhone's side (docs/parked-video.md). The iPhone hands over a link and commands
//! (play, pause, seek, stop); the video is fetched through the iPhone and split into H.264 and AAC units (play.rs).
//! What becomes of the units is out.rs's business: so far they are counted, nothing is shown.
//!
//! Offered to every iPhone. If connections with the offer keep failing, it is left out until wcpd starts again: then
//! `Rx::new` gives None, and mod.rs and events.rs do exactly what they do without this module.
//!
//! The message formats follow video_probe.c of mofman/vw-rcd330-desay-b-version-air (Copyright Andrew Moffett, GPL-3.0),
//! which found them in the car; written anew here. See THIRD-PARTY.md.
mod fetch;
mod gate;
mod mp4;
mod out;
mod play;
mod settings;
mod tls13;

use super::plist::{self, Value};
use super::rtsp::Msg;
use super::{log, media, PLIST};
use out::Output;
use play::{Ctl, End};
use std::collections::VecDeque;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const FEATURE: &str = "videoPlayback";
const REMOTE_STREAM: i64 = 130;
/// What the type 130 streams are for (their clientTypeUUID).
const FOR_SETTINGS: &str = "BB493F61-A6B8-4769-8D74-80C23A9F71C4";
const FOR_VIDEO: &str = "A6B27562-B43A-4F2D-B75F-82391E250194";
const FOR_OVERLAY: &str = "E3DC3EA6-E6C3-4B30-847C-B7ACFEBEA654";
const SETTINGS_ID: i64 = 2;
/// The codes Apple's receiver reports (CoreMedia's).
const ERR_NETWORK: i64 = -17221;
const ERR_INCOMPATIBLE: i64 = -12927;
/// Messages of a kind we do not know, named in the log per connection.
const UNKNOWN_LOGGED: usize = 10;

/// Connections in a row that got the offer and did not last: CarPlay itself matters more than video.
static FAILED: AtomicU32 = AtomicU32::new(0);
const FAILED_MAX: u32 = 2;
/// A CarPlay session that lived this long took the offer well.
const LASTED: Duration = Duration::from_secs(30);

// ---------- our messages to the iPhone, on the event channel (events.rs) ----------

/// The connection whose messages these are (its id + 1); 0: video is off.
static ON: AtomicU64 = AtomicU64::new(0);
static OUT: Mutex<VecDeque<Vec<u8>>> = Mutex::new(VecDeque::new());
const OUT_MAX: usize = 64;

fn queue() -> MutexGuard<'static, VecDeque<Vec<u8>>> {
    OUT.lock().unwrap_or_else(|e| e.into_inner())
}

/// Requests waiting to go to the iPhone. Nothing, without a lock, while video is off.
pub fn outgoing() -> Vec<Vec<u8>> {
    if ON.load(Ordering::Relaxed) == 0 {
        return Vec::new();
    }
    queue().drain(..).collect()
}

// ---------- one iPhone connection ----------

/// Who the iPhone is and the pairing's secret.
pub struct Phone<'a> {
    pub ip: IpAddr,
    pub scope: u32,
    pub ikm: &'a [u8],
}

/// What to do with a request from the iPhone.
pub enum Before {
    /// Not ours: as always.
    Pass,
    /// Ours: this is the answer.
    Answer(Msg),
    /// As always, with this request instead (if any); its answer then goes through `after`.
    Then(Option<Msg>, Extra),
}
pub enum Extra {
    None,
    Info,
    Features,
    Streams(Vec<Value>),
}

struct Player {
    ctl: Arc<Ctl>,
    thread: JoinHandle<()>,
}

#[derive(Default)]
struct State {
    /// the video remote-control stream: our messages carry its id
    stream: Option<i64>,
    last_id: i64,
    uuid: Option<Value>,
    playing: bool,
    proxy: Option<fetch::Proxy>,
    player: Option<Player>,
    /// the player before, told to stop
    old: Option<JoinHandle<()>>,
    settings: Option<Arc<AtomicBool>>,
    /// `/info` with the offer went out; the iPhone got past pairing
    offered: bool,
    paired: bool,
    /// the first streams were set up
    since: Option<Instant>,
    unknown: Vec<String>,
}

pub struct Rx {
    id: u64,
    m: Mutex<State>,
}

impl Rx {
    /// For a new iPhone connection. None: video is not offered on it.
    pub fn new(id: u64) -> Option<Arc<Rx>> {
        if FAILED.load(Ordering::Relaxed) >= FAILED_MAX {
            return None;
        }
        Some(Arc::new(Rx { id, m: Mutex::new(State { last_id: SETTINGS_ID, ..State::default() }) }))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.m.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn say(&self, m: &str) {
        log(&format!("[{}] video: {m}", self.id));
    }

    /// A paired iPhone's request, before anything else sees (or logs) it.
    pub fn before(self: &Arc<Rx>, m: &Msg, phone: &Phone) -> Before {
        let body = || plist::decode(&m.body);
        if !phone.ikm.is_empty() {
            self.state().paired = true;
        }
        match (m.method(), m.path()) {
            (_, "/info") => Before::Then(None, Extra::Info),
            ("POST", "/command") => match body() {
                Some(b) if self.command(&b, phone) => Before::Answer(m.reply(200, "OK", None, Vec::new())),
                _ => Before::Pass,
            },
            ("SETUP", _) => match body() {
                Some(b) if b.get("streams").is_some() => {
                    self.state().since.get_or_insert_with(Instant::now);
                    self.streams(m, b, phone)
                }
                Some(b) if b.get("features").and_then(Value::array).is_some_and(|l| l.iter().any(|f| f.str() == Some(FEATURE))) => Before::Then(None, Extra::Features),
                _ => Before::Pass,
            },
            ("TEARDOWN", _) => self.teardown(m, body()),
            _ => Before::Pass,
        }
    }

    /// Our part added to the answer of a request `before` let through.
    pub fn after(&self, extra: Extra, rep: &mut Msg) {
        if rep.status() != 200 || matches!(extra, Extra::None) {
            return;
        }
        let Some(mut v) = plist::decode(&rep.body) else { return };
        match extra {
            Extra::None => {}
            Extra::Info => {
                offer(&mut v);
                self.state().offered = true;
            }
            Extra::Features => {
                let mut l = v.get("enabledFeatures").and_then(Value::array).cloned().unwrap_or_default();
                l.push(Value::String(FEATURE.into()));
                v.set("enabledFeatures", Value::Array(l));
                queue().clear();
                ON.store(self.id + 1, Ordering::Relaxed);
                self.say("the iPhone proposed it: enabled in the session SETUP");
            }
            Extra::Streams(ours) => {
                let mut l = v.get("streams").and_then(Value::array).cloned().unwrap_or_default();
                l.extend(ours);
                v.set("streams", Value::Array(l));
            }
        }
        rep.body = plist::encode(&v);
    }

    /// The connection is over (also when it never became a session).
    pub fn close(&self) {
        self.stop_player();
        let mut s = self.state();
        if let Some(a) = s.settings.take() {
            a.store(false, Ordering::Relaxed);
        }
        let (offered, since) = (s.offered && s.paired, s.since);
        *s = State { last_id: SETTINGS_ID, ..State::default() };
        drop(s);
        if since.is_some_and(|t| t.elapsed() >= LASTED) {
            FAILED.store(0, Ordering::Relaxed);
        } else if offered && FAILED.fetch_add(1, Ordering::Relaxed) + 1 == FAILED_MAX {
            self.say("CarPlay did not last on the last connections: video is not offered again until wireless restarts");
        }
        // a newer connection may have taken over already
        if ON.compare_exchange(self.id + 1, 0, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
            queue().clear();
        }
    }

    // ---------- the type 130 streams ----------

    fn streams(&self, m: &Msg, mut body: Value, phone: &Phone) -> Before {
        let all = body.get("streams").and_then(Value::array).cloned().unwrap_or_default();
        let (ours, rest): (Vec<_>, Vec<_>) = all.into_iter().partition(is_ours);
        if ours.is_empty() {
            return Before::Pass;
        }
        let back: Vec<Value> = ours.iter().filter_map(|s| self.stream(s, phone)).collect();
        if rest.is_empty() {
            let v = Value::dict(vec![("streams", Value::Array(back))]);
            return Before::Answer(m.reply(200, "OK", Some(PLIST), plist::encode(&v)));
        }
        body.set("streams", Value::Array(rest));
        Before::Then(Some(Msg { body: plist::encode(&body), ..m.clone() }), Extra::Streams(back))
    }

    fn stream(&self, st: &Value, phone: &Phone) -> Option<Value> {
        let what = st.get("clientTypeUUID").and_then(Value::str).unwrap_or("").to_ascii_uppercase();
        let entry = |id: i64| Value::dict(vec![("type", Value::Int(REMOTE_STREAM)), ("streamID", Value::Int(id))]);
        match what.as_str() {
            FOR_SETTINGS => {
                let seed = st.get("seed").and_then(Value::int)?;
                let alive = Arc::new(AtomicBool::new(true));
                let port = match settings::open(self.id, phone.ikm, seed as u64, phone.ip, alive.clone()) {
                    Ok(p) => p,
                    Err(e) => {
                        self.say(&format!("no port for the settings stream: {e}"));
                        return None;
                    }
                };
                if let Some(old) = self.state().settings.replace(alive) {
                    old.store(false, Ordering::Relaxed);
                }
                self.say("settings stream set up");
                let mut r = entry(SETTINGS_ID);
                r.set("dataPort", Value::Int(port as i64));
                if let Some(c) = st.get("streamConnectionID") {
                    r.set("streamConnectionID", c.clone());
                }
                Some(r)
            }
            FOR_VIDEO | FOR_OVERLAY if st.get("controlType").and_then(Value::int) == Some(1) => {
                let mut s = self.state();
                s.last_id += 1;
                let id = s.last_id;
                if what == FOR_VIDEO {
                    s.stream = Some(id);
                }
                drop(s);
                self.say(if what == FOR_VIDEO { "video stream set up" } else { "overlay stream set up" });
                Some(entry(id))
            }
            _ => {
                self.say("a type 130 stream of an unknown kind: not answered");
                None
            }
        }
    }

    fn teardown(&self, m: &Msg, body: Option<Value>) -> Before {
        let Some(mut body) = body else { return Before::Pass };
        let Some(all) = body.get("streams").and_then(Value::array).cloned() else { return Before::Pass };
        let (ours, rest): (Vec<_>, Vec<_>) = all.into_iter().partition(is_ours);
        if ours.is_empty() {
            return Before::Pass;
        }
        for id in ours.iter().filter_map(|s| s.get("streamID").and_then(Value::int)) {
            if id == SETTINGS_ID {
                if let Some(a) = self.state().settings.take() {
                    a.store(false, Ordering::Relaxed);
                }
            } else if self.state().stream == Some(id) {
                self.stop_player();
                let mut s = self.state();
                (s.stream, s.uuid, s.playing) = (None, None, false);
                drop(s);
                self.say("video stream closed by the iPhone");
            }
        }
        if rest.is_empty() {
            return Before::Answer(m.reply(200, "OK", None, Vec::new()));
        }
        body.set("streams", Value::Array(rest));
        Before::Then(Some(Msg { body: plist::encode(&body), ..m.clone() }), Extra::None)
    }

    // ---------- commands ----------

    /// true: ours (answered with an empty 200). The proxy's details and the playback messages, which have no `type`
    /// of their own but a property list in `params.data`; everything else is the radio's.
    fn command(self: &Arc<Rx>, b: &Value, phone: &Phone) -> bool {
        let params = b.get("params");
        match (b.get("type").and_then(Value::str), params) {
            (Some("setProxyParameters"), p) => {
                self.proxy(p.unwrap_or(b), phone);
                true
            }
            (None, Some(p)) => {
                if let Some(Value::Data(d)) = p.get("data") {
                    if let Some(msg) = plist::decode(d) {
                        self.message(&msg);
                    }
                }
                true
            }
            _ => false,
        }
    }

    fn proxy(&self, p: &Value, phone: &Phone) {
        let data = |k: &str| match p.get(k) {
            Some(Value::Data(d)) => &d[..],
            _ => &[],
        };
        let text = |k: &str| p.get(k).and_then(Value::str);
        let port = p.get("proxyPort").and_then(Value::int).unwrap_or(0);
        match fetch::Proxy::new(text("proxyUrl").unwrap_or(""), port, data("proxyPsk"), data("proxyPskIdentity"), text("proxyAuthorization"), phone.ip, phone.scope) {
            Ok(x) => {
                self.state().proxy = Some(x);
                self.say("the iPhone's proxy is known");
            }
            Err(w) => {
                self.state().proxy = None;
                self.say(&format!("the iPhone's proxy cannot be used: {w}"));
            }
        }
    }

    fn message(self: &Arc<Rx>, m: &Value) {
        let request = m.get("kind").and_then(Value::str) == Some("request");
        let id = m.get("messageID");
        match m.get("type").and_then(Value::str).unwrap_or("") {
            "insertPlayQueueItem" => self.insert(m.get("item").unwrap_or(m)),
            "setRate" => {
                let on = number(m.get("rate")).is_some_and(|r| r > 0.0);
                let mut s = self.state();
                s.playing = on;
                if let Some(p) = &s.player {
                    p.ctl.play(on);
                }
                drop(s);
                self.say(if on { "play" } else { "pause" });
            }
            "seek" => {
                let to = time_us(m.get("time"));
                if let Some(p) = &self.state().player {
                    p.ctl.seek(to);
                }
                self.say(&format!("seek to {} s", to / 1_000_000));
                if request {
                    self.answer("seek", id, vec![]);
                }
            }
            "playbackInfo" if request => self.answer("playbackInfo", id, vec![("info", self.playback_info())]),
            "property" if request => {
                let key = m.get("property").cloned();
                let value = match key.as_ref().and_then(Value::str) {
                    Some("hasEnabledAudio") => Some(Value::Bool(true)),
                    Some("muted") => Some(Value::Bool(false)),
                    // a property list has no null: a property we do not have gets no value
                    _ => None,
                };
                self.answer("property", id, key.map(|k| ("key", k)).into_iter().chain(value.map(|v| ("value", v))).collect());
            }
            "stop" | "removePlayQueueItem" => self.stop_player(),
            // a FairPlay key is wanted: never here
            "streamingKey" | "authorizeItem" => {
                self.say("protected video (DRM): refused");
                self.stop_player();
                self.error(ERR_INCOMPATIBLE);
            }
            "playbackInfo" | "property" | "setProperty" => {}
            other => {
                let name: String = other.chars().filter(char::is_ascii_alphanumeric).take(40).collect();
                let mut s = self.state();
                if s.unknown.len() < UNKNOWN_LOGGED && !s.unknown.contains(&name) {
                    s.unknown.push(name.clone());
                    drop(s);
                    self.say(&format!("a message we do not know: {name:?}"));
                }
            }
        }
    }

    // ---------- the player ----------

    fn insert(self: &Arc<Rx>, item: &Value) {
        self.stop_player();
        self.state().uuid = item.get("uuid").cloned();
        let mut out = out::Count::default();
        if let Err(w) = gate::video_allowed(out.shows()) {
            self.say(&format!("refused: {w}"));
            // as a finished video: an error could make the iPhone start the CarPlay session again
            return self.ended();
        }
        let Some(url) = item.get("Content-Location").and_then(Value::str).and_then(fetch::Url::parse) else {
            self.say("a video without a usable http or https link: refused");
            return self.error(ERR_INCOMPATIBLE);
        };
        let Some(proxy) = self.state().proxy.clone() else {
            self.say("the iPhone sent no proxy in this session, so nothing can be fetched (reconnect CarPlay)");
            return self.error(ERR_NETWORK);
        };
        let start = time_us(item.get("Start-Position-Seconds").or(item.get("Start-Position")));
        self.say(&format!("new video over {}, from {} s", if url.https { "https" } else { "http" }, start / 1_000_000));
        let ctl = Arc::new(Ctl::default());
        let mut s = self.state();
        ctl.play(s.playing);
        let old = s.old.take();
        let (rx, c) = (self.clone(), ctl.clone());
        let thread = crate::thr::spawn("video", move || {
            // one at a time: the output of the one before is closed first
            if let Some(t) = old {
                let _ = t.join();
            }
            // after the screen, touch and sound of CarPlay itself
            let _ = media::thread_nice(5);
            let dial = fetch::ViaPhone { proxy, stop: c.stop.clone() };
            let mut src = fetch::Http::new(url, Box::new(dial));
            let shows = out.shows();
            let end = play::run(&mut src, &mut out, &c, start, &|| gate::video_allowed(shows), &|l| rx.say(l));
            rx.finished(&c, end);
        });
        s.player = Some(Player { ctl, thread });
    }

    /// The player's thread ended: the iPhone is told, unless it asked for that or has a newer video.
    fn finished(&self, ctl: &Arc<Ctl>, end: End) {
        {
            let mut s = self.state();
            if !s.player.as_ref().is_some_and(|p| Arc::ptr_eq(&p.ctl, ctl)) {
                return;
            }
            s.player = None;
        }
        match end {
            End::Stopped => {}
            End::Ended | End::NotAllowed(_) => self.ended(),
            End::Network(_) => self.error(ERR_NETWORK),
            End::Media(_) => self.error(ERR_INCOMPATIBLE),
        }
    }

    fn stop_player(&self) {
        let mut s = self.state();
        if let Some(p) = s.player.take() {
            p.ctl.stop.store(true, Ordering::Relaxed);
            s.old = Some(p.thread);
        }
    }

    // ---------- to the iPhone ----------

    fn send(&self, msg: Value) {
        let Some(id) = self.state().stream else { return };
        if ON.load(Ordering::Relaxed) != self.id + 1 {
            return;
        }
        let body = plist::encode(&Value::dict(vec![("params", Value::dict(vec![("data", Value::Data(plist::encode(&msg)))]))]));
        let req = Msg::request("POST", "/command", vec![("Content-Type".into(), PLIST.into()), ("X-Apple-StreamID".into(), id.to_string())], body);
        let mut q = queue();
        // an event channel that is stuck: the oldest answers are worth the least
        if q.len() >= OUT_MAX {
            q.pop_front();
        }
        q.push_back(req.to_bytes());
    }

    fn answer(&self, ty: &str, id: Option<&Value>, more: Vec<(&str, Value)>) {
        let mut l = vec![("type", text(ty)), ("kind", text("response"))];
        l.extend(id.map(|i| ("messageID", i.clone())));
        l.extend(more);
        self.send(Value::dict(l));
    }
    fn ended(&self) {
        self.send(Value::dict(vec![("type", text("playbackState")), ("name", text("stopped")), ("reason", text("ended"))]));
    }
    fn error(&self, code: i64) {
        let mut v = Value::dict(vec![("type", text("error")), ("error", Value::dict(vec![("domain", text("")), ("code", Value::Int(code))]))]);
        if let Some(u) = self.state().uuid.clone() {
            v.set("uuid", u);
        }
        self.send(v);
    }

    fn playback_info(&self) -> Value {
        let s = self.state();
        let st = s.player.as_ref().map(|p| p.ctl.status()).unwrap_or_default();
        let playing = s.playing && s.player.is_some();
        let time = |us: i64| Value::dict(vec![("value", Value::Int(us / 1000)), ("timescale", Value::Int(1000)), ("flags", Value::Int(1)), ("epoch", Value::Int(0))]);
        let range = |us: i64| Value::Array(vec![Value::dict(vec![("start", time(0)), ("duration", time(us))])]);
        let mut v = Value::dict(vec![
            ("item", Value::dict(s.uuid.iter().map(|u| ("uuid", u.clone())).collect())),
            ("rate", Value::Int(playing as i64)),
            ("readyToPlay", Value::Bool(st.ready)),
            ("playbackLikelyToKeepUp", Value::Bool(st.ready)),
            ("droppedVideoFrames", Value::Int(0)),
            ("totalVideoFrames", Value::Int(0)),
            ("decodedFrameCount", Value::Int(0)),
            ("playbackState", text(if !st.ready { "loading" } else if playing { "playing" } else { "paused" })),
            ("interstitialInfo", Value::dict(vec![])),
        ]);
        if st.ready {
            v.set("position", time(st.pos_us));
            v.set("duration", time(st.dur_us));
            v.set("seekableTimeRanges", range(st.dur_us));
            v.set("loadedTimeRanges", range(st.pos_us));
        }
        v
    }
}

fn is_ours(s: &Value) -> bool {
    s.get("type").and_then(Value::int) == Some(REMOTE_STREAM)
}
fn text(s: &str) -> Value {
    Value::String(s.into())
}
fn number(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Real(f) => Some(*f),
        Value::Int(i) => Some(*i as f64),
        _ => None,
    }
    .filter(|f| f.is_finite())
}
/// Seconds, or a CMTime dictionary, in microseconds; nothing usable or negative is 0, and a week is the most.
fn time_us(v: Option<&Value>) -> i64 {
    let s = number(v).or_else(|| {
        let v = v?;
        let scale = number(v.get("timescale")).filter(|t| *t > 0.0)?;
        Some(number(v.get("value"))? / scale)
    });
    (s.unwrap_or(0.0).clamp(0.0, 604_800.0) * 1e6) as i64
}

/// `/info`: we play videos, without DRM and without what we do not do.
fn offer(v: &mut Value) {
    let mut bits = (v.get("features").and_then(Value::int).unwrap_or(0) as u64).to_le_bytes().to_vec();
    // the feature bits again, with bits 0 and 64
    bits[0] |= 1;
    bits.push(1);
    let mut caps: Vec<_> = ["supportsOfflineHLS", "supportsAirPlayVideoWithSharePlay", "supportsInterstitials", "supportsIntegratedTimeline", "supportsAVMetrics", "supportsFPSSecureStop"]
        .into_iter()
        .map(|k| (k, Value::Bool(false)))
        .collect();
    caps.push(("supportsUIForAudioOnlyContent", Value::Bool(true)));
    v.set("videoPlaybackInfo", Value::dict(vec![("videoPlaybackAllowed", Value::Bool(true)), ("featuresEx", Value::String(base64(&bits))), ("playbackCapabilities", Value::dict(caps))]));
}

fn base64(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    b.chunks(3)
        .flat_map(|c| {
            let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
            (0..4).map(move |i| if i <= c.len() { A[(n >> (18 - 6 * i)) as usize & 63] as char } else { '=' })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; 32] = [7; 32];
    fn phone() -> Phone<'static> {
        Phone { ip: "fe80::1".parse().unwrap(), scope: 3, ikm: &KEY }
    }
    fn req(start: &str, v: &Value) -> Msg {
        Msg { start: format!("{start} RTSP/1.0"), headers: vec![("CSeq".into(), "4".into())], body: plist::encode(v) }
    }
    fn rx() -> Arc<Rx> {
        Arc::new(Rx { id: 1, m: Mutex::new(State { last_id: SETTINGS_ID, ..State::default() }) })
    }
    fn body(b: Before) -> Value {
        match b {
            Before::Answer(m) if m.status() == 200 => plist::decode(&m.body).unwrap_or(Value::dict(vec![])),
            _ => panic!("not answered"),
        }
    }

    /// Nothing waits for the event channel without a session, and an iPhone that keeps dropping gets no more offers.
    #[test]
    fn left_out_after_failures() {
        queue().push_back(vec![1]);
        assert!(outgoing().is_empty());
        queue().clear();
        for _ in 0..FAILED_MAX {
            let r = Rx::new(1).expect("offered");
            let info = req("GET /info", &Value::dict(vec![]));
            let Before::Then(None, extra) = r.before(&info, &phone()) else { panic!() };
            r.after(extra, &mut info.reply(200, "OK", Some(PLIST), info.body.clone()));
            r.close();
            r.close();
        }
        assert!(Rx::new(1).is_none());
        FAILED.store(0, Ordering::Relaxed);
    }

    /// On, the radio's own requests still go through untouched.
    #[test]
    fn other_requests_pass() {
        let r = rx();
        let ty = |t: &str| Value::dict(vec![("type", text(t)), ("params", Value::dict(vec![("data", Value::Data(vec![1]))]))]);
        let streams = |t: i64| Value::dict(vec![("streams", Value::Array(vec![Value::dict(vec![("type", Value::Int(t))])]))]);
        for m in [req("POST /command", &ty("iAPSendMessage")), req("POST /command", &ty("modesChanged")), req("POST /feedback", &ty("x")), req("RECORD x", &ty("x")),
            req("SETUP x", &streams(110)), req("TEARDOWN x", &streams(110)), req("TEARDOWN x", &Value::dict(vec![])), req("SETUP x", &Value::dict(vec![("name", text("x"))]))] {
            assert!(matches!(r.before(&m, &phone()), Before::Pass), "{}", m.start);
        }
    }

    #[test]
    fn offer_streams_and_teardown() {
        let r = rx();
        let mut v = Value::dict(vec![("features", Value::Int(0x61_0000_0000))]);
        offer(&mut v);
        assert_eq!(v.get("videoPlaybackInfo").unwrap().get("featuresEx").unwrap().str(), Some("AQAAAGEAAAAB"));
        let st = |t: i64, k: &str, x: Value| Value::dict(vec![("type", Value::Int(t)), (k, x), ("controlType", Value::Int(1)), ("streamID", Value::Int(3))]);
        let mixed = Value::dict(vec![("streams", Value::Array(vec![st(130, "clientTypeUUID", text(FOR_VIDEO)), st(110, "a", Value::Int(1))]))]);
        let Before::Then(Some(m), extra) = r.before(&req("SETUP x", &mixed), &phone()) else { panic!() };
        assert_eq!(plist::decode(&m.body).unwrap().get("streams").unwrap().array().unwrap().len(), 1, "the radio never sees type 130");
        let mut rep = m.reply(200, "OK", Some(PLIST), m.body.clone());
        r.after(extra, &mut rep);
        let l = plist::decode(&rep.body).unwrap().get("streams").unwrap().array().unwrap().clone();
        assert_eq!((l.len(), l[1].get("streamID").and_then(Value::int)), (2, Some(3)));
        assert_eq!(r.state().stream, Some(3));
        let only = Value::dict(vec![("streams", Value::Array(vec![st(130, "a", Value::Int(1))]))]);
        body(r.before(&req("TEARDOWN x", &only), &phone()));
        assert_eq!(r.state().stream, None);
    }

    /// Whatever the messages hold: answered, never a panic, and a video without a proxy is refused.
    #[test]
    fn odd_messages() {
        let r = rx();
        let wrap = |v: Value| req("POST /command", &Value::dict(vec![("params", Value::dict(vec![("data", Value::Data(plist::encode(&v)))]))]));
        for t in ["insertPlayQueueItem", "setRate", "seek", "playbackInfo", "property", "stop", "streamingKey", "", "\n%s"] {
            for x in [text("x"), Value::Int(i64::MIN), Value::Real(f64::NAN), Value::Data(vec![]), Value::dict(vec![("value", Value::Int(i64::MAX)), ("timescale", Value::Int(0))])] {
                let m = Value::dict(vec![("type", text(t)), ("kind", text("request")), ("time", x.clone()), ("rate", x.clone()), ("item", x.clone()), ("property", x)]);
                body(r.before(&wrap(m), &phone()));
            }
        }
        assert!(r.state().player.is_none());
        body(r.before(&req("POST /command", &Value::dict(vec![("params", Value::dict(vec![("data", Value::Data(vec![0xff; 40]))]))])), &phone()));
        body(r.before(&req("POST /command", &Value::dict(vec![("type", text("setProxyParameters"))])), &phone()));
        assert!(r.state().proxy.is_none());
        let link = |l: &str| Value::dict(vec![("type", text("insertPlayQueueItem")), ("item", Value::dict(vec![("Content-Location", text(l)), ("uuid", text("u"))]))]);
        body(r.before(&wrap(link("http://a/b.mp4")), &phone()));
        assert!(r.state().player.is_none(), "no proxy");
        assert!(gate::video_allowed(true).is_err(), "no picture without a speed");
        assert_eq!(time_us(Some(&Value::dict(vec![("value", Value::Int(1500)), ("timescale", Value::Int(1000))]))), 1_500_000);
        assert_eq!((time_us(Some(&Value::Real(-1.0))), time_us(Some(&Value::Real(1e300)))), (0, 604_800_000_000));
    }
}
