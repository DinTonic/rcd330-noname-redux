//! `wcpd --translate`: wireless CarPlay towards the iPhone, wired-style AirPlay towards the radio's own
//! `carplayd` (TCP 5000). Design, sources and what is inferred: docs/translator.md.
//!
//! Per iPhone control connection (port 7000):
//! - pairing (`/pair-setup`, `/pair-verify`) with `hap.rs`, exactly as the listen test does (probe.rs);
//! - after pairing, ChaCha20-Poly1305 frames (`hap::Channel`);
//! - `/info` answered here (info.rs), `/fp-setup` refused, `disableBluetooth` answered here;
//! - everything else forwarded to the radio on one plain RTSP connection, with the session and stream
//!   SETUPs rewritten so every data path runs through the translator (media.rs, events.rs);
//! - `/auth-setup` (MFi-SAP, what replaces FairPlay in CarPlay) relayed to the radio's own `/auth-setup`,
//!   so the Apple chip stays with the radio's `mfid` (or answered with mfi.rs if `WCP_AUTH=chip`).
//!
//! Wired CarPlay always wins (radio.rs `Guard`): no connection to carplayd while a cable iPhone, `usb0` in use (link up) or
//! another client is there, or while the Wi-Fi dongle is missing; a running wireless session is torn down
//! within about 0.5 s when that changes.
pub mod audio;
pub mod audio_session;
pub mod bonjour;
pub mod codec;
pub mod events;
pub mod fastcrypto;
pub mod gaps;
pub mod iapchan;
pub mod info;
pub mod keepawake;
pub mod keys;
pub mod media;
pub mod plist;
pub mod radio;
pub mod rtsp;
pub mod skipenc;
pub mod stats;
pub mod touchfast;
pub mod transcode;
pub mod video;
pub mod videotest;
pub mod vmf;

use crate::airplay::Profile;
use media::{tcp_phone, udp_phone, udp_radio, AudioRelay, Stats};
use plist::Value;
use radio::{Block, Guard, RadioControl, RadioLink};
use rtsp::Msg;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Set when wcpd is stopping (TERM or INT, `stop`): no new wireless session starts, and a start still waiting for
/// the radio gives up (vmf.rs `wait`), so its own undo runs.
pub static STOPPING: AtomicBool = AtomicBool::new(false);
/// Set while the radio is in standby (the car switched off; power.rs, `standby`): no new wireless session starts, and
/// a start still waiting for the radio gives up, as with STOPPING. Unlike STOPPING it is cleared again on wake.
pub static STANDBY: AtomicBool = AtomicBool::new(false);
/// The running translator (set once by `start`), for `stop`.
static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();
/// (wcp-btdrop) Called after the iPhone's `disableBluetooth` was answered, with the connection's session id and
/// the plist's `params.deviceID` (the iPhone's Bluetooth address); main.rs drops the Bluetooth link. Unset = no drop.
type BtDropHook = Box<dyn Fn(u64, Option<String>) + Send + Sync>;
static BT_DROP: OnceLock<BtDropHook> = OnceLock::new();

/// Called with the iPhone's SETUP: its Bluetooth address (deviceID), Wi-Fi address (macAddress) and own name.
type NameHook = Box<dyn Fn(Option<[u8; 6]>, Option<[u8; 6]>, String) + Send + Sync>;
static NAME_HOOK: OnceLock<NameHook> = OnceLock::new();
pub fn on_phone_name(f: NameHook) {
    let _ = NAME_HOOK.set(f);
}

/// The name, deviceID and macAddress of a SETUP from the iPhone (seen on a real radio: name "Test’s Iphone", deviceID its
/// Bluetooth address as disableBluetooth names it, macAddress its Wi-Fi address).
pub fn setup_identity(req: &plist::Value) -> Option<(Option<[u8; 6]>, Option<[u8; 6]>, String)> {
    let name = req.get("name")?.str()?.to_string();
    let addr = |k: &str| req.get(k).and_then(|v| v.str()).and_then(crate::phones::parse_addr);
    Some((addr("deviceID"), addr("macAddress"), name))
}

/// Set once by main.rs when wcp-btdrop is on (WCP_BTDROP=1).
pub fn on_disable_bluetooth(f: BtDropHook) {
    let _ = BT_DROP.set(f);
}

pub fn log(m: &str) {
    crate::probe::log(&format!("[translate] {m}"));
    println!("[translate] {m}");
}

/// Control requests logged in full before only a count is kept (the iPhone's `/feedback` comes every ~2 s).
const FEEDBACK_LOGGED: u64 = 3;
/// How often the control thread wakes up with nothing from the iPhone (keep-alive duty, radio check).
const TICK: Duration = Duration::from_secs(1);
/// A 129:15 from the HMI at most this long before carplayd closed its AirPlay connection names the HMI as the
/// one that ended the session (seen on a real radio: 129:15 at 125.25, the close at 125.67).
const HMI_END_WITHIN: Duration = Duration::from_secs(5);

/// Keeping carplayd's session alive while the iPhone is idle (docs/translator.md, "Idle sessions").
/// carplayd (AirPlay 210.81) ends a session that has seen no request on its control connection and no media for
/// about 30 s. A cable iPhone keeps sending `POST /feedback`; a wireless one that was given a `keepAlivePort`
/// stops once no stream runs (the radio took the screen, e.g. FM) and sends UDP keep-alives instead, which the
/// radio never sees. So while the iPhone's control connection is open (its TCP keep-alive ends a vanished iPhone
/// after ~25 s) and the iPhone itself has been quiet for `phone_quiet`, the control thread sends `POST /feedback`
/// of its own on the radio connection whenever nothing has gone there for `every`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Idle {
    /// None = no `/feedback` of our own (WCP_FEED_SECS=0). Default 2 s, as a cable iPhone.
    pub every: Option<Duration>,
    /// Only when the iPhone has sent nothing on its control connection for this long (its own `/feedback` comes
    /// every ~2 s while streams run: ours must not double it). Fixed 4 s.
    pub phone_quiet: Duration,
    /// Some(w): our `/feedback` only while the iPhone's latest keep-alive or control data is younger than `w`
    /// (WCP_KA_WINDOW). Default None: the real iPhone's idle keep-alives are not known yet (one seen on a real radio).
    pub window: Option<Duration>,
    /// Some(l): nothing at all from the iPhone (control data or keep-alives) for `l` ends the session
    /// (WCP_IDLE_SECS). Default None (a fixed 600 s read timeout would end FM sessions longer than 10 minutes).
    pub limit: Option<Duration>,
}

impl Default for Idle {
    fn default() -> Idle {
        Idle { every: Some(Duration::from_secs(2)), phone_quiet: Duration::from_secs(4), window: None, limit: None }
    }
}

impl Idle {
    fn from_lookup(env: &impl Fn(&str) -> Option<String>) -> Idle {
        let d = Idle::default();
        let secs = |k: &str| env(k).and_then(|v| v.trim().parse::<u64>().ok());
        Idle {
            every: match secs("WCP_FEED_SECS") {
                Some(0) => None,
                Some(v) => Some(Duration::from_secs(v.min(20))),
                None => d.every,
            },
            phone_quiet: d.phone_quiet,
            window: secs("WCP_KA_WINDOW").filter(|v| *v > 0).map(Duration::from_secs).or(d.window),
            limit: secs("WCP_IDLE_SECS").filter(|v| *v > 0).map(Duration::from_secs).or(d.limit),
        }
    }

    /// Send our own `/feedback` now? `radio_quiet`: since the last request to the radio; `phone_quiet`: since the
    /// iPhone last sent control data; `phone_age`: since its latest keep-alive or control data.
    pub fn feed_due(&self, radio_quiet: Duration, phone_quiet: Duration, phone_age: Duration) -> bool {
        matches!(self.every, Some(e) if radio_quiet >= e) && phone_quiet >= self.phone_quiet && self.window.map_or(true, |w| phone_age < w)
    }
}

const PLIST: &str = "application/x-apple-binary-plist";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Auth {
    /// The iPhone's `/auth-setup` body goes to the radio's own `/auth-setup` (its `mfid` and chip answer).
    Relay,
    /// Answered here with the Apple chip through mfi.rs (fallback; contends with `mfid` for the chip).
    Chip,
}

pub struct Config {
    pub iface: String,
    pub name: String,
    pub ipv4: String,
    pub radio: SocketAddr,
    pub port: u16,
    pub auth: Auth,
    pub guard_root: PathBuf,
    pub hook: Option<String>,
    pub display: info::Display,
    /// WCP_RADIO_HOOK=vmf settings (vmf.rs).
    pub vmf: vmf::Settings,
    /// Where stats.rs reads `proc/...` (WCP_STAT_ROOT, default `/`) and how often it writes a `stat` line
    /// (WCP_STAT_SECS, 1..=60, default 2).
    pub stat_root: PathBuf,
    pub stat_every: Duration,
    /// `WCP_EARLY_SECS` (default 8, at most 9, 0 = off): see `prestart`.
    pub early_secs: u64,
    /// `WCP_SKIPENC` (default on, `0` = off; card wcp-noskipenc): video plain to the radio once the device
    /// plug-in confirms its hook for the stream (skipenc.rs).
    pub skipenc: bool,
    /// `WCP_BJLOCAL` (default on, `0` = off; card wcp-bjstock): the device plug-in registers carplayd's own
    /// `_airplay` record LocalOnly in wireless sessions, meant to keep it off our Wi-Fi (bonjour.rs; `bjlocal=1` in its
    /// flag).
    pub bjlocal: bool,
    /// The dongle's Bluetooth address for /info's bluetoothIDs (main.rs sets it; WCP_BT_ADDR otherwise).
    pub bt_mac: Option<String>,
    /// `WCP_NEIGH` (default on, `0` = off; card wcp-noneigh): the iPhone's Wi-Fi address from its SYNs into
    /// the neighbour table (neigh.rs).
    pub neigh: bool,
    /// `WCP_TOUCHFAST` (on|off|shadow), else wcp-notouchfast / wcp-touchshadow in WCP_CARD_DIR, else on
    /// (touchfast.rs): the mode and where it came from.
    pub touchfast: (touchfast::Mode, String),
    /// Audio preset (audio.rs): WCP_AUDIO_FILE, WCP_AUDIO, or `wcp-audio.txt` in WCP_CARD_DIR; default `pcm`.
    pub audio: audio::AudioConfig,
    /// Keeping the radio's session alive while the iPhone is idle.
    pub idle: Idle,
    /// Screen socket buffers (media::VideoBufs): the value, where it came from, notes on ignored lines.
    pub video: (media::VideoBufs, String, Vec<String>),
    /// `WCP_KEEPAWAKE` (ap.env, written by run.sh for the card's wcp-ap.txt `keepawake`... words, which run.sh
    /// checks and logs; keepawake.rs): None = off, the default; a value not understood = off too. Each session's
    /// keep-awake thread logs its settings.
    pub keepawake: Option<keepawake::Settings>,
}

impl Config {
    /// Defaults for the radio; the environment overrides: WCP_RADIO (127.0.0.1:5000), WCP_TRANSLATE_PORT
    /// (7000), WCP_AUTH (relay|chip), WCP_GUARD_ROOT (/), WCP_RADIO_HOOK (unset or `passive` = passive, `vmf` = the
    /// radio's own start by VMF messages (vmf.rs, WCP_VMF_* settings), anything else = a program run with begin/end).
    pub fn from_env(iface: &str) -> Config {
        Config::from_lookup(iface, |k| std::env::var(k).ok())
    }

    /// The same settings from any source (the Bluetooth flow passes its `ap.env`, then the environment).
    pub fn from_lookup(iface: &str, get: impl Fn(&str) -> Option<String>) -> Config {
        let env = |k: &str| get(k).filter(|v| !v.is_empty());
        Config {
            iface: iface.into(),
            name: env("WCP_NAME").unwrap_or_else(|| "RCD330 AIR".into()),
            ipv4: env("WCP_IP").unwrap_or_else(|| "192.168.43.1".into()),
            radio: env("WCP_RADIO").and_then(|v| v.parse().ok()).unwrap_or_else(|| SocketAddr::from(([127, 0, 0, 1], 5000))),
            port: env("WCP_TRANSLATE_PORT").and_then(|v| v.parse().ok()).unwrap_or(crate::probe::PORT),
            auth: if env("WCP_AUTH").as_deref() == Some("chip") { Auth::Chip } else { Auth::Relay },
            guard_root: env("WCP_GUARD_ROOT").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/")),
            hook: env("WCP_RADIO_HOOK"),
            display: info::Display::default(),
            vmf: vmf::Settings::from_lookup(&env),
            stat_root: env("WCP_STAT_ROOT").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/")),
            stat_every: Duration::from_secs(env("WCP_STAT_SECS").and_then(|v| v.parse().ok()).filter(|v| (1..=60).contains(v)).unwrap_or(2)),
            early_secs: env("WCP_EARLY_SECS").and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(8).min(9),
            bt_mac: env("WCP_BT_ADDR").map(|a| a.trim().to_uppercase()),
            skipenc: env("WCP_SKIPENC").map_or(true, |v| v.trim() != "0"),
            bjlocal: bonjour::parse_env(env("WCP_BJLOCAL").as_deref()),
            neigh: env("WCP_NEIGH").map_or(true, |v| v.trim() != "0"),
            touchfast: touchfast::mode_from(&|k| env(k), &|p| Path::new(p).exists()),
            audio: audio::load(&|k| env(k)),
            idle: Idle::from_lookup(&env),
            video: { let mut n = Vec::new(); let (v, from) = media::load_video_bufs(&|k| env(k), &mut n); (v, from, n) },
            keepawake: keepawake::parse(env("WCP_KEEPAWAKE").as_deref()).unwrap_or(None),
        }
    }

    fn guard(&self) -> Guard {
        Guard { root: self.guard_root.clone(), iface: self.iface.clone(), airplay_port: self.radio.port() }
    }
}

struct Active {
    id: u64,
    phone: TcpStream,
}

struct Shared {
    cfg: Config,
    /// Local ports of our own connections to carplayd's AirPlay port (never "someone else's session").
    ours: Mutex<Vec<u16>>,
    profile: Profile,
    ident: info::Identity,
    radio_info: Mutex<Option<Value>>,
    control: Mutex<Box<dyn RadioControl>>,
    active: Mutex<Option<Active>>,
    next: AtomicU64,
    /// The radio side started early, at the end of the iPhone's Bluetooth handshake (`prestart`).
    early: Mutex<Early>,
}

/// `prestart`'s state: running (RadioControl::begin in progress), ready (begun at that time, waiting for the
/// iPhone's AirPlay session to take it), or none.
#[derive(Clone, Copy, PartialEq)]
enum Early {
    None,
    Running,
    Ready(Instant),
}

impl Shared {
    /// Become the one wireless session; an older one is ended first (its connection is shut down and its
    /// thread tears its radio session down).
    fn claim(&self, id: u64, phone: &TcpStream) -> Result<(), String> {
        let start = Instant::now();
        loop {
            {
                let mut g = self.active.lock().unwrap_or_else(|e| e.into_inner());
                match g.as_ref() {
                    None => {
                        *g = Some(Active { id, phone: phone.try_clone().map_err(|e| e.to_string())? });
                        return Ok(());
                    }
                    Some(a) if a.id == id => return Ok(()),
                    Some(a) => {
                        if start.elapsed() < Duration::from_millis(60) {
                            log(&format!("session {id}: ending the older wireless session {} first", a.id));
                        }
                        let _ = a.phone.shutdown(std::net::Shutdown::Both);
                    }
                }
            }
            if start.elapsed() > Duration::from_secs(5) {
                return Err("the older session did not end".into());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn our_ports(&self) -> Vec<u16> {
        self.ours.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn release(&self, id: u64) {
        let mut g = self.active.lock().unwrap_or_else(|e| e.into_inner());
        if g.as_ref().is_some_and(|a| a.id == id) {
            *g = None;
        }
    }
}

/// Announce (mDNS, `/info` identity, as the listen test does) and serve iPhones on a background thread.
/// Returns what the Bluetooth side tells the iPhone (iAP2 0x4301: port, device ID, public key).
pub fn start(cfg: Config, profile: Profile, profile_from: &str, notes: &[String], log_path: &str) -> std::io::Result<crate::proto::AirPlayInfo> {
    // before anything writes the plug-in's flag (it carries skipenc=1 when on)
    skipenc::configure(cfg.skipenc, cfg.vmf.flag.parent().unwrap_or(Path::new("/tmp/wcp")));
    // the same flag asks the plug-in to register carplayd's own Bonjour record LocalOnly (before the announces
    // start: their listener names the state if it still sees that record on the Wi-Fi)
    bonjour::configure(cfg.bjlocal, cfg.radio.port());
    // the touch shortcut (touchfast.rs): its mode goes into the same flag, its socket listens from now on
    let (tfm, tfwhy) = cfg.touchfast.clone();
    touchfast::configure(tfm);
    let (p, adv) = crate::probe::advertise(&cfg.iface, &cfg.name, &cfg.ipv4, &profile, profile_from, notes, true, log_path);
    let ident = info::Identity { device_id: p.info.device_id.clone(), name: cfg.name.clone(), pk: adv.key, pi: adv.pi, txt: adv.txt, bt_mac: cfg.bt_mac.clone() };
    let control: Box<dyn RadioControl> = match cfg.hook.as_deref() {
        Some("vmf") => Box::new(vmf::VmfControl::start(&cfg)),
        None | Some("passive") => Box::new(radio::Passive),
        Some(h) => Box::new(radio::Hook { program: h.to_string(), timeout: Duration::from_secs(20) }),
    };
    log(&format!(
        "translator: iPhone side port {}, radio {}, auth-setup {:?}, radio control {}, guard root {} (iface {})",
        cfg.port, cfg.radio, cfg.auth, control.name(), cfg.guard_root.display(), cfg.iface
    ));
    if cfg.audio.from != "default" || !cfg.audio.notes.is_empty() {
        log(&format!("translator: audio preset {}", cfg.audio.describe()));
        for n in &cfg.audio.notes {
            log(&format!("translator: audio: {n}"));
        }
    }
    media::set_audio_nice(cfg.audio.audio_nice);
    {
        let (v, from, notes) = &cfg.video;
        log(&format!("translator: screen buffers iPhone side {} KiB, radio side {} KiB (0 = the kernel's own; from {from}); screen, touch and audio threads {}", v.phone_kb, v.radio_kb, if v.rt { "real-time when the kernel limits it (rt=off: nice values)" } else { "at nice values (rt=off)" }));
        log(&format!("translator: screen latency to the radio {}", if v.latency_ms > 0 { format!("{} ms (latency=0: the iPhone's own)", v.latency_ms) } else { "the iPhone's own (latency=0)".into() }));
        for n in notes { log(&format!("translator: wcp-video.txt: {n}")); }
        media::set_video_bufs(*v);
    }
    log(&format!("translator: touch shortcut (touchfast): {} (from {tfwhy}){}", tfm.word(), match tfm {
        touchfast::Mode::On => "; touch reports wcpd may send itself once the device plug-in connects and their requests were checked",
        touchfast::Mode::Shadow => "; every touch report through carplayd, wcpd only compares its own copy of each request",
        touchfast::Mode::Off => "; the plug-in only counts (wcp-notouchfast)",
    }));
    log(&format!("translator: skip the second video encryption (skipenc): {}", if cfg.skipenc {
        "on (video plain to the radio for each stream the device plug-in confirms; otherwise re-wrapped (AES-128-CTR))"
    } else {
        "off (wcp-noskipenc): video re-wrapped (AES-128-CTR), the plug-in's hook not asked for"
    }));
    log(&format!("translator: carplayd's own Bonjour record (_airplay, port {}): {}", cfg.radio.port(), bonjour::describe(cfg.bjlocal)));
    // the real per-frame cost of the screen re-wrap on this processor, once, in the log (radio builds only).
    // only with WCP_BENCH=1 (card: wcp-bench): it took ~0.7 s of the core during the start (measured on the radio).
    if cfg!(wcp_arm_asm) {
        if std::env::var("WCP_BENCH").ok().as_deref() == Some("1") {
            media::startup_bench();
        } else {
            log(&format!("screen crypto: {} (speed test off; wcp-bench on the card turns it on)", fastcrypto::describe()));
        }
    }
    let l = TcpListener::bind(("::", cfg.port)).or_else(|_| TcpListener::bind(("0.0.0.0", cfg.port)))?;
    let mut info = p.info;
    info.port = cfg.port as u32;
    let sh = Arc::new(Shared { cfg, ours: Mutex::new(Vec::new()), profile, ident, radio_info: Mutex::new(None), control: Mutex::new(control), active: Mutex::new(None), next: AtomicU64::new(1), early: Mutex::new(Early::None) });
    let _ = SHARED.set(sh.clone());
    log(&format!("translator: listening on port {}", sh.cfg.port));
    // the iPhone's Wi-Fi address from its SYNs straight into the neighbour table (neigh.rs; without it ~18 s were lost on a real radio)
    crate::neigh::start(&sh.cfg.iface, sh.cfg.port, sh.cfg.neigh);
    PORT_NOW.store(sh.cfg.port as u64, Ordering::SeqCst);
    // tests only (tests/sim/run_translator_vmf_e2e.py): a file that stands in for the Bluetooth handshake's end
    if let Ok(f) = std::env::var("WCP_EARLY_FILE") {
        crate::thr::spawn("tr-tick", move || loop {
            std::thread::sleep(Duration::from_millis(100));
            if std::fs::remove_file(&f).is_ok() {
                prestart("test trigger");
            }
        });
    }
    crate::thr::spawn("tr-accept", move || {
        for c in l.incoming() {
            match c {
                Ok(s) => {
                    ACCEPTED.fetch_add(1, Ordering::SeqCst);
                    let sh = sh.clone();
                    crate::thr::spawn("tr-conn", move || Conn::new(s, sh).run());
                }
                Err(e) => log(&format!("accept failed: {e}")),
            }
        }
    });
    Ok(info)
}

/// wcpd is stopping (main.rs, on TERM or INT): end the running wireless session the normal way and leave the radio as
/// the stock software expects it. The iPhone's connection is shut down, so its thread runs `end_session` (TEARDOWN to
/// carplayd, then `RadioControl::end`: with vmf, the HMI is told the phone has gone). Waits up to `max` for that,
/// then calls `end` once more (idempotent: with vmf it removes the plug-in's flag file) and lets the radio side
/// finish (vmf: the wcp-vmf program has sent everything). Nothing to do if the translator never started.
pub fn stop(max: Duration) {
    STOPPING.store(true, Ordering::SeqCst);
    let Some(sh) = SHARED.get() else { return };
    let t = Instant::now();
    let active = |sh: &Shared| sh.active.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|a| a.id);
    if let Some(id) = active(sh) {
        log(&format!("stopping: ending wireless session {id}"));
        if let Some(a) = sh.active.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let _ = a.phone.shutdown(std::net::Shutdown::Both);
        }
        while active(sh).is_some() && t.elapsed() < max {
            std::thread::sleep(Duration::from_millis(50));
        }
        match active(sh) {
            None => log(&format!("stopping: session {id} ended after {} ms", t.elapsed().as_millis())),
            Some(_) => log(&format!("stopping: session {id} did not end within {} s", max.as_secs())),
        }
    } else {
        log("stopping: no wireless session running");
    }
    // A thread stuck inside the radio control keeps its lock: then only the flag file goes (vmf), nothing is sent.
    let t = Instant::now();
    loop {
        if let Ok(mut c) = sh.control.try_lock() {
            c.end();
            c.finish();
            break;
        }
        if t.elapsed() > Duration::from_secs(1) {
            log("stopping: the radio control is busy; only the plug-in flag is removed");
            if sh.cfg.hook.as_deref() == Some("vmf") {
                let _ = std::fs::remove_file(&sh.cfg.vmf.flag);
            }
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    log("stopping: done");
}

/// The radio went to standby (`on`) or woke up again (power.rs `follow`; docs/translator.md "Standby").
/// Standby: no new session starts until the radio wakes. A running session is KEPT when `keep` is not zero,
/// as the radio keeps a cable session through standby (its HMI puts carplay_App into a standby mode; the cable
/// CarPlay screen is back at once on switch-on): power.rs ends it after `keep` (`end_for_standby`), and run.sh's
/// grace end stops wcpd anyway. With `keep` zero (`wcp-nokeep` on the card) it ends at once, the
/// normal way, as in `stop` (the iPhone's connection is shut down, its thread sends TEARDOWN to carplayd and runs
/// `RadioControl::end`), waiting up to `max`. The radio control and its VMF helper stay as they are, so the next
/// session after the wake starts as usual. Waking clears the mark and says whether the session is still running.
pub fn standby(on: bool, max: Duration, keep: Duration) {
    let was = STANDBY.swap(on, Ordering::SeqCst);
    if !on {
        if was {
            match active_session() {
                Some(id) => log(&format!("power: the radio is awake again: wireless session {id} is still running (kept through the standby)")),
                None => log("power: the radio is awake again: wireless sessions may start"),
            }
        }
        return;
    }
    if was {
        return;
    }
    let Some(id) = active_session() else {
        log("power: the radio went to standby: no new wireless session until it wakes");
        log("power: no wireless session running");
        return;
    };
    if !keep.is_zero() {
        log(&format!("power: the radio went to standby: wireless session {id} kept for up to {} s, as the radio keeps a cable session (wcp-nokeep: ended at once); no new session until it wakes", keep.as_secs()));
        return;
    }
    log("power: the radio went to standby: no new wireless session until it wakes");
    end_for_standby(max, "standby");
}

/// The iPhone has finished its Bluetooth handshake (iAP2 identification accepted): start the
/// radio side now (the plug-in flag and the VMF steps, vmf.rs `begin`), so the radio shows its "Connecting through
/// Apple CarPlay" page (a new phone: "New device detected") while the iPhone still joins Wi-Fi, instead of only once
/// its AirPlay session is there. The session takes it over (`session`). No session within `early_secs`: undone the
/// normal way (the end messages; not counted as a failed start), and the session, when it comes, begins again.
/// Nothing while a session runs, in standby, while stopping, with a guard reason (cable, dongle), or when off.
pub fn prestart(why: &str) {
    let Some(sh) = SHARED.get().cloned() else { return };
    // how long it waits for the iPhone's AirPlay session (`Config::early_secs`, 0 = no early start, card wcp-noearly),
    // counted from the HMI's start request (129:20, the end of `begin`): under carplay_App's 12 s limit for a session
    // to be set up after 129:20 (past it carplay_App gives the start up itself; seen with a cable iPhone), and so also
    // under the HMI's 20 s start timer, past which it may drop the phone's CarPlay mark (vmf.rs step 3b)
    let hold = sh.cfg.early_secs;
    if hold == 0 {
        return;
    }
    let why = why.to_string();
    crate::thr::spawn("prestart", move || {
        if STOPPING.load(Ordering::SeqCst) || STANDBY.load(Ordering::SeqCst) || active_session().is_some() {
            return;
        }
        {
            let mut g = sh.early.lock().unwrap_or_else(|e| e.into_inner());
            if *g != Early::None {
                return;
            }
            *g = Early::Running;
        }
        let set = |e: Early| *sh.early.lock().unwrap_or_else(|x| x.into_inner()) = e;
        if let Some(b) = sh.cfg.guard().check(&sh.our_ports()) {
            log(&format!("early start ({why}): not now: {b}"));
            return set(Early::None);
        }
        log(&format!("early start ({why}): starting the radio side now, so its CarPlay page shows while the iPhone joins Wi-Fi"));
        let t = Instant::now();
        let r = sh.control.lock().unwrap_or_else(|e| e.into_inner()).begin_early();
        if let Err(e) = r {
            log(&format!("early start: not started: {e}"));
            return set(Early::None);
        }
        let at = Instant::now();
        set(Early::Ready(at));
        log(&format!("early start: radio side ready after {} ms; waiting up to {hold} s for the iPhone's session", t.elapsed().as_millis()));
        while at.elapsed() < Duration::from_secs(hold) {
            std::thread::sleep(Duration::from_millis(100));
            if *sh.early.lock().unwrap_or_else(|e| e.into_inner()) != Early::Ready(at) {
                return; // taken over by the session
            }
        }
        {
            let mut g = sh.early.lock().unwrap_or_else(|e| e.into_inner());
            if *g != Early::Ready(at) {
                return;
            }
            *g = Early::None;
        }
        log(&format!("early start: no AirPlay session from the iPhone within {hold} s: radio side undone (the end messages); its session starts it again when it comes"));
        sh.control.lock().unwrap_or_else(|e| e.into_inner()).end();
    });
}

/// The longest a session waits for a running early start to finish (vmf.rs: page 115's wait is at most 600 s by
/// default, plus the steps before and after it).
const EARLY_TAKEOVER_MAX: Duration = Duration::from_secs(900);

/// Connections the iPhone opened to the translator's port since the start (netwatch: "no port-7000 connection").
pub static ACCEPTED: AtomicU64 = AtomicU64::new(0);
/// The translator's port, for the logs (0: not started).
pub static PORT_NOW: AtomicU64 = AtomicU64::new(0);

/// Why no wireless session may run now (a cable iPhone, someone else's session, the dongle gone), if any; None
/// also when the translator is not running. netwatch never restarts Wi-Fi then.
pub fn blocked() -> Option<String> {
    let sh = SHARED.get()?;
    sh.cfg.guard().check(&sh.our_ports()).map(|b| format!("{b}"))
}

/// The running wireless session, if any.
/// The session whose real end has begun (end_session's first step; 0 = none): the
/// Phones state says it ended at once, not after the TEARDOWN and the radio's end steps (else App-Connect shows an
/// empty page for 0.4-0.9 s with ui-state still "connected"). A stream TEARDOWN never sets it.
pub static ENDING: AtomicU64 = AtomicU64::new(0);

pub fn active_session() -> Option<u64> {
    let sh = SHARED.get()?;
    let id = sh.active.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|a| a.id);
    id
}

/// End the running wireless session because of standby (`why` for the log), waiting up to `max`.
pub fn end_for_standby(max: Duration, why: &str) {
    let Some(sh) = SHARED.get() else { return };
    let t = Instant::now();
    let active = |sh: &Shared| sh.active.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|a| a.id);
    let Some(id) = active(sh) else {
        log("power: no wireless session running");
        return;
    };
    log(&format!("power: ending wireless session {id} ({why})"));
    if let Some(a) = sh.active.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        let _ = a.phone.shutdown(std::net::Shutdown::Both);
    }
    while active(sh).is_some() && t.elapsed() < max {
        std::thread::sleep(Duration::from_millis(50));
    }
    match active(sh) {
        None => log(&format!("power: session {id} ended after {} ms", t.elapsed().as_millis())),
        Some(_) => log(&format!("power: session {id} did not end within {} s", max.as_secs())),
    }
}

// ---------- one iPhone control connection ----------

struct Session {
    link: RadioLink,
    alive: Arc<AtomicBool>,
    stats: Arc<Stats>,
    events_connected: Arc<AtomicBool>,
    uri: String,
    torn_down: bool,
    /// The `opus` preset's audio streams (audio_session.rs); unused otherwise.
    audio: audio_session::AudioSess,
    /// The running screen stream, and the picture test on it (videotest.rs).
    screen: Option<videotest::ScreenRun>,
    test: Option<videotest::Run>,
}

struct Conn {
    id: u64,
    sh: Arc<Shared>,
    s: TcpStream,
    peer: SocketAddr,
    chan: Option<crate::hap::Channel>,
    ikm: Option<Vec<u8>>,
    sess: Option<Session>,
    blocked: Arc<Mutex<Option<Block>>>,
    /// `/feedback` requests seen on this connection (only the first few are logged in full).
    feedback: u64,
    /// The current request is a routine one past its logging limit: its radio answer is not logged if 200.
    quiet: bool,
    /// When the iPhone last sent anything on the control connection.
    last_rx: Instant,
    /// The keep-alive duty is paused because the iPhone went quiet (logged once per pause).
    feed_paused: bool,
    /// When this connection came (a 129:15 from before it belongs to an earlier session).
    since: Instant,
    /// Video while parked (video/mod.rs); None: not offered on this connection.
    video: Option<Arc<video::Rx>>,
    /// iAP2 inside the session, for turn directions (iapchan.rs); None: the test switch is off.
    iap: Option<Arc<iapchan::Chan>>,
}

enum After {
    Nothing,
    Encrypt(crate::hap::Channel, Vec<u8>),
    EndSession,
}

fn plain_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(IpAddr::V6(v6)),
        v4 => v4,
    }
}

/// "xxxxxxxx-xxxx-..." -> 16 bytes (the radio reads `sessionUUID` as data; iOS sends a string).
fn uuid_bytes(s: &str) -> Option<Vec<u8>> {
    let h: String = s.chars().filter(|c| *c != '-').collect();
    if h.len() != 32 {
        return None;
    }
    (0..32).step_by(2).map(|i| u8::from_str_radix(&h[i..i + 2], 16).ok()).collect()
}

fn reason_of(start: &str) -> String {
    start.splitn(3, ' ').nth(2).unwrap_or("").to_string()
}

impl Conn {
    fn new(s: TcpStream, sh: Arc<Shared>) -> Conn {
        let peer = s.peer_addr().unwrap_or_else(|_| SocketAddr::from(([0, 0, 0, 0], 0)));
        let peer = SocketAddr::new(plain_ip(peer.ip()), peer.port());
        let id = sh.next.fetch_add(1, Ordering::Relaxed);
        let video = video::Rx::new(id);
        Conn { id, sh, s, peer, chan: None, ikm: None, sess: None, blocked: Arc::new(Mutex::new(None)), feedback: 0, quiet: false, last_rx: Instant::now(), feed_paused: false, since: Instant::now(), video, iap: iapchan::Chan::new(id) }
    }

    fn run(mut self) {
        log(&format!("[{}] connection from {}", self.id, self.peer));
        let _ = self.s.set_read_timeout(Some(TICK));
        keepalive(&self.s);
        let _ = self.s.set_nodelay(true);
        let mut pairing = crate::probe::pairing();
        let (mut raw, mut buf) = (Vec::new(), Vec::new());
        let mut tmp = [0u8; 16384];
        let mut requests = 0;
        // why the connection ended when it was not the iPhone closing it (without it the radio's end is
        // logged as "the iPhone closed the control connection")
        let mut ended: Option<String> = None;
        'outer: loop {
            match self.s.read(&mut tmp) {
                Ok(0) => break,
                Ok(n) => {
                    self.last_rx = Instant::now();
                    raw.extend_from_slice(&tmp[..n]);
                }
                // the read timeout (TICK); a TCP keep-alive failure is TimedOut and ends the connection below
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if let Some(why) = self.tick().or_else(|| self.videotest_step()) {
                        log(&format!("[{}] {why}; ending the wireless session", self.id));
                        let _ = self.s.shutdown(std::net::Shutdown::Both);
                        ended = Some(why);
                        break;
                    }
                    continue;
                }
                Err(e) => {
                    log(&format!("[{}] read ended: {e}", self.id));
                    ended = Some(format!("the control connection failed ({e})"));
                    break;
                }
            }
            match self.chan.as_mut() {
                Some(c) => match c.decrypt(&mut raw) {
                    Ok(p) => buf.extend_from_slice(&p),
                    Err(()) => {
                        log(&format!("[{}] control data does not decrypt; closing", self.id));
                        break;
                    }
                },
                None => buf.append(&mut raw),
            }
            loop {
                let m = match Msg::take(&mut buf) {
                    Ok(Some(m)) => m,
                    Ok(None) => break,
                    Err(e) => {
                        log(&format!("[{}] not a request ({e}); closing", self.id));
                        break 'outer;
                    }
                };
                requests += 1;
                let (reply, after) = self.handle(&m, pairing.as_mut());
                let mut out = reply.to_bytes();
                if let Some(c) = self.chan.as_mut() {
                    out = c.encrypt(&out);
                }
                if self.s.write_all(&out).is_err() {
                    break 'outer;
                }
                match after {
                    After::Nothing => {}
                    After::Encrypt(c, ikm) => {
                        log(&format!("[{}] paired; control channel encrypted from here", self.id));
                        self.chan = Some(c);
                        self.ikm = Some(ikm);
                        raw.append(&mut buf);
                        if let Some(c) = self.chan.as_mut() {
                            match c.decrypt(&mut raw) {
                                Ok(p) => buf.extend_from_slice(&p),
                                Err(()) => break 'outer,
                            }
                        }
                    }
                    After::EndSession => self.end_session("TEARDOWN from the iPhone"),
                }
            }
            if let Some(why) = self.videotest_step() {
                log(&format!("[{}] {why}; ending the wireless session", self.id));
                let _ = self.s.shutdown(std::net::Shutdown::Both);
                ended = Some(why);
                break;
            }
        }
        let block = self.blocked.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let (Some(Block::Foreign(_)), Some(s)) = (&block, self.sess.as_mut()) {
            // A wired iPhone may have taken carplayd's session over: a TEARDOWN could end ITS session.
            s.torn_down = true;
            self.sh.control.lock().unwrap_or_else(|e| e.into_inner()).yield_to_wired();
        }
        let why = match block {
            Some(b) => format!("{b}"),
            None if STOPPING.load(Ordering::SeqCst) => "wcpd is stopping".into(),
            None if STANDBY.load(Ordering::SeqCst) => "the radio went to standby".into(),
            None => ended.unwrap_or_else(|| "the iPhone closed the control connection".into()),
        };
        self.end_session(&why);
        log(&format!("[{}] closed after {requests} request(s)", self.id));
    }

    /// Every TICK with nothing from the iPhone. Returns why the session must end, if it must: the radio closed its
    /// AirPlay connection (carplayd ended the session), our own `/feedback` failed, or nothing from the iPhone for
    /// the idle limit. Runs on the control thread, so our requests never interleave with forwarded ones (one
    /// writer, one CSeq counter).
    fn tick(&mut self) -> Option<String> {
        let idle = self.sh.cfg.idle;
        let id = self.id;
        let quiet = self.last_rx.elapsed();
        let Some(s) = self.sess.as_mut() else {
            return idle.limit.filter(|l| quiet >= *l).map(|l| format!("nothing from the iPhone for {} s", l.as_secs()));
        };
        let phone_age = s.stats.keepalive_age().map_or(quiet, |a| a.min(quiet));
        if let Some(l) = idle.limit.filter(|l| phone_age >= *l) {
            return Some(format!("nothing from the iPhone for {} s (no control data, no keep-alive)", l.as_secs()));
        }
        if s.torn_down || s.uri.is_empty() {
            return None;
        }
        if s.link.peer_closed() {
            // the HMI's own disconnect (129:15) just before: the radio ended it, not carplayd by itself
            if vmf::hmi_disconnected(self.since, HMI_END_WITHIN) {
                return Some("the radio ended the session: its HMI disconnected the phone (VMF 129:15 NOTIFY_DISCONNECTED), then carplayd closed its AirPlay connection".into());
            }
            return Some("the radio closed its AirPlay connection (carplayd ended the session)".into());
        }
        if !idle.feed_due(s.link.last.elapsed(), quiet, phone_age) {
            if idle.every.is_some() && idle.window.is_some_and(|w| phone_age >= w) && !self.feed_paused {
                self.feed_paused = true;
                log(&format!("[{id}] nothing from the iPhone for {} s (keep-alives {}): no more /feedback of our own; the radio may end the session", phone_age.as_secs(), s.stats.keepalive.load(Ordering::Relaxed)));
            }
            return None;
        }
        if self.feed_paused {
            self.feed_paused = false;
            log(&format!("[{id}] the iPhone is back: /feedback of our own again"));
        }
        s.link.set_timeout(Duration::from_secs(5));
        let r = s.link.call(Msg::request("POST", "/feedback", vec![], vec![]));
        s.link.set_timeout(Duration::from_secs(15));
        match r {
            Ok(rep) => {
                let n = s.stats.feed.fetch_add(1, Ordering::Relaxed) + 1;
                if n <= FEEDBACK_LOGGED || rep.status() != 200 {
                    let more = if n == FEEDBACK_LOGGED { " (further ones only counted: feed= in the stat lines)" } else { "" };
                    log(&format!("[{id}] iPhone idle {} ms: our own POST /feedback -> radio {}{more}", self.last_rx.elapsed().as_millis(), rep.summary()));
                }
                None
            }
            Err(e) => Some(format!("our own /feedback to the radio failed ({e})")),
        }
    }

    /// With video on, a paired iPhone's requests go past video/mod.rs first (its `/info` before pairing too).
    fn handle(&mut self, m: &Msg, pairing: Option<&mut crate::hap::Pairing>) -> (Msg, After) {
        let (Some(c), Some(ikm), true) = (&self.iap, &self.ikm, self.chan.is_some()) else { return self.handle_video(m, pairing) };
        let c = c.clone();
        match c.before(m, ikm, self.peer.ip()) {
            iapchan::Before::Pass => self.handle_video(m, pairing),
            iapchan::Before::Answer(rep) => (rep, After::Nothing),
            iapchan::Before::Then(other, extra) => {
                let (mut rep, after) = self.handle_video(other.as_ref().unwrap_or(m), pairing);
                c.after(extra, &mut rep);
                (rep, after)
            }
        }
    }

    fn handle_video(&mut self, m: &Msg, pairing: Option<&mut crate::hap::Pairing>) -> (Msg, After) {
        let Some(v) = &self.video else { return self.handle_radio(m, pairing) };
        let ikm = match (&self.ikm, self.chan.is_some()) {
            (Some(k), true) => &k[..],
            _ if m.path() == "/info" => &[],
            _ => return self.handle_radio(m, pairing),
        };
        let scope = match self.s.peer_addr() { Ok(SocketAddr::V6(a)) => a.scope_id(), _ => 0 };
        let v = v.clone();
        match v.before(m, &video::Phone { ip: self.peer.ip(), scope, ikm }) {
            video::Before::Pass => self.handle_radio(m, pairing),
            video::Before::Answer(rep) => (rep, After::Nothing),
            video::Before::Then(other, extra) => {
                let (mut rep, after) = self.handle_radio(other.as_ref().unwrap_or(m), pairing);
                v.after(extra, &mut rep);
                (rep, after)
            }
        }
    }

    fn handle_radio(&mut self, m: &Msg, pairing: Option<&mut crate::hap::Pairing>) -> (Msg, After) {
        let enc = self.chan.is_some();
        let path = m.path().to_string();
        let method = m.method().to_string();
        self.quiet = false;
        if path == "/feedback" {
            self.feedback += 1;
            self.quiet = self.feedback > FEEDBACK_LOGGED;
            if let Some(s) = &self.sess {
                s.stats.feedback.fetch_add(1, Ordering::Relaxed);
            }
            if self.feedback == FEEDBACK_LOGGED {
                log(&format!("[{}] (further /feedback requests are only counted: fb= in the stat lines)", self.id));
            }
        }
        if method == "POST" && path == "/command" {
            // one short line per command (its type); the radio's 200 is not logged
            self.quiet = true;
            log(&format!("[{}] iPhone -> command {}", self.id, command_type(&m.body).unwrap_or_else(|| "?".into())));
        }
        if !self.quiet {
            log(&format!("[{}] iPhone -> {}{}", self.id, m.summary(), if enc { " (encrypted)" } else { "" }));
        }
        // (whole-session TEARDOWNs of unknown cause were seen on a real radio) what the iPhone asked for
        if method == "TEARDOWN" {
            if let Some(b) = body_note(&method, &path, &m.body) { log(&format!("[{}] {method} {path} body: {b}", self.id)); }
        }
        let r = |st: u16, reason: &str| (m.reply(st, reason, None, Vec::new()), After::Nothing);
        match (method.as_str(), path.as_str()) {
            (_, "/pair-setup") | (_, "/pair-verify") => {
                let Some(p) = pairing else { return r(500, "Internal Server Error") };
                let d = if path == "/pair-setup" { p.setup(&m.body) } else { p.verify(&m.body) };
                for l in p.log.drain(..) {
                    log(&format!("[{}] {l}", self.id));
                }
                match d {
                    crate::hap::Done::Reply(b) => (m.reply(200, "OK", Some("application/octet-stream"), b), After::Nothing),
                    crate::hap::Done::Encrypt(b, shared) => (m.reply(200, "OK", Some("application/octet-stream"), b), After::Encrypt(crate::hap::Channel::accessory(&shared), shared.to_vec())),
                    crate::hap::Done::EncryptTransient(b, key) => {
                        log(&format!("[{}] transient pairing: the media keys use the SRP key (inferred)", self.id));
                        (m.reply(200, "OK", Some("application/octet-stream"), b), After::Encrypt(crate::hap::Channel::accessory(&key), key))
                    }
                }
            }
            ("OPTIONS", _) => {
                let mut rep = m.reply(200, "OK", None, Vec::new());
                rep.set_header("Public", "ANNOUNCE, SETUP, RECORD, PAUSE, FLUSH, TEARDOWN, OPTIONS, GET_PARAMETER, SET_PARAMETER, POST, GET");
                (rep, After::Nothing)
            }
            (_, "/info") => (m.reply(200, "OK", Some(PLIST), plist::encode(&self.info(enc))), After::Nothing),
            (_, "/fp-setup") => {
                log(&format!("[{}] FairPlay /fp-setup asked: the iPhone treats us as an AirPlay video receiver, not CarPlay (check the profile). Refused.", self.id));
                r(404, "Not Found")
            }
            _ if !enc => {
                log(&format!("[{}] {method} {path} before pairing: refused (no keys for the media)", self.id));
                r(403, "Forbidden")
            }
            ("POST", "/auth-setup") if self.sh.cfg.auth == Auth::Chip => match chip_auth_setup(&m.body) {
                Ok(b) => (m.reply(200, "OK", Some("application/octet-stream"), b), After::Nothing),
                Err(e) => {
                    log(&format!("[{}] auth-setup with the chip failed: {e}", self.id));
                    r(500, "Internal Server Error")
                }
            },
            ("POST", "/command") if command_type(&m.body).as_deref() == Some("disableBluetooth") => {
                // its body says which Bluetooth device the iPhone wants dropped (cable: the radio's own Bluetooth is
                // told, seen with a cable iPhone): logged, so a car log shows it
                let n = m.body.len().min(300);
                log(&format!("[{}] disableBluetooth: answered here (the Bluetooth link is wcpd's own); body {} bytes: {}{}", self.id,
                    m.body.len(), crate::control::hex(&m.body[..n]), if m.body.len() > n { " ..." } else { "" }));
                // (wcp-btdrop) the link is dropped on another thread, after this answer
                if let Some(f) = BT_DROP.get() {
                    f(self.id, disable_bluetooth_device(&m.body));
                }
                r(200, "OK")
            }
            ("SETUP", _) => self.setup(m),
            ("FLUSH" | "FLUSHBUFFERED", _) if self.sh.cfg.audio.transcodes() => {
                // the media being flushed is ours (102); the radio answers FLUSH with 501 (native emulator),
                // so it is answered here
                self.flush_media();
                r(200, "OK")
            }
            ("RECORD", _) => {
                if let Some(s) = &self.sess {
                    let t = Instant::now();
                    while !s.events_connected.load(Ordering::Relaxed) && t.elapsed() < Duration::from_secs(5) {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    if !s.events_connected.load(Ordering::Relaxed) {
                        log(&format!("[{}] RECORD: the iPhone has not opened the event channel after 5 s; going on", self.id));
                    }
                }
                self.relay(m, m.body.clone())
            }
            ("TEARDOWN", _) => {
                let full = plist::decode(&m.body).map(|v| v.get("streams").is_none()).unwrap_or(true);
                if !full && self.sh.cfg.audio.transcodes() && self.sess.is_some() {
                    let types = plist::decode(&m.body).and_then(|v| v.get("streams").and_then(Value::array).map(|l| l.iter().filter_map(|e| e.get("type").and_then(Value::int)).collect())).unwrap_or_default();
                    return (self.teardown_streams_opus(m, types), After::Nothing);
                }
                let of = |v: Value| v.get("streams").and_then(Value::array).is_some_and(|l| l.iter().any(|e| e.get("type").and_then(Value::int) == Some(110)));
                if full || plist::decode(&m.body).is_some_and(of) {
                    self.videotest_abort("TEARDOWN from the iPhone");
                }
                let (rep, _) = self.relay(m, m.body.clone());
                if full {
                    if let Some(s) = self.sess.as_mut() {
                        s.torn_down = true;
                    }
                    (rep, After::EndSession)
                } else {
                    (rep, After::Nothing)
                }
            }
            _ => self.relay(m, m.body.clone()),
        }
    }

    /// The `/info` for the iPhone. Encrypted (after pairing): the radio's own, asked on the session
    /// connection. Before pairing: what was cached, else the emulator's values.
    fn info(&mut self, enc: bool) -> Value {
        let cached = self.sh.radio_info.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let radio = match cached {
            Some(v) => v,
            None if enc => match self.session().and_then(|s| s.link.call(Msg::request("GET", "/info", vec![], vec![])).map_err(|e| e.to_string())) {
                Ok(rep) if rep.status() == 200 => match plist::decode(&rep.body) {
                    Some(v) => {
                        log(&format!("[{}] radio /info: read ({} bytes)", self.id, rep.body.len()));
                        *self.sh.radio_info.lock().unwrap_or_else(|e| e.into_inner()) = Some(v.clone());
                        v
                    }
                    None => info::radio_fallback(),
                },
                Ok(rep) => {
                    log(&format!("[{}] radio /info: {}", self.id, rep.start));
                    info::radio_fallback()
                }
                Err(e) => {
                    log(&format!("[{}] radio /info unavailable ({e}); using the values seen in the emulator", self.id));
                    info::radio_fallback()
                }
            },
            None => info::radio_fallback(),
        };
        // the car name of connections (carname.rs: changes only while none runs)
        let ident = info::Identity { name: crate::carname::session_or(&self.sh.ident.name), ..self.sh.ident.clone() };
        crate::carname::sent(crate::carname::Out::Info, &ident.name);
        let mut v = info::build(&radio, &self.sh.profile, &ident, &self.sh.cfg.display);
        audio::apply_info(&mut v, &self.sh.cfg.audio);
        v
    }

    /// The radio session, opened on first use: guard check, claim, RadioControl::begin, connect to :5000.
    fn session(&mut self) -> Result<&mut Session, String> {
        if self.sess.is_none() {
            if STOPPING.load(Ordering::SeqCst) {
                return Err("wcpd is stopping: no new wireless session".into());
            }
            if STANDBY.load(Ordering::SeqCst) {
                return Err("the radio is in standby: no new wireless session until it wakes".into());
            }
            let guard = self.sh.cfg.guard();
            // Our own older session's connection to :5000 is not "someone else's": claim() ends it.
            if let Some(b) = guard.check(&self.sh.our_ports()) {
                log(&format!("[{}] not starting a wireless session: {b}", self.id));
                return Err(format!("{b}"));
            }
            self.sh.claim(self.id, &self.s)?;
            // the radio side may have been started at the Bluetooth handshake: take it over (wait while that
            // start is still running), else begin now. As long as it runs: its wait for Connect on page 115 has
            // no fixed end (vmf.rs, at most WCP_VMF_NEWDEV_SECS); a fixed 60 s here would let this session's own
            // begin undo an early start that was about to succeed (a late Connect). EARLY_TAKEOVER_MAX: only a backstop.
            let t = Instant::now();
            let mut said = false;
            let early = loop {
                let mut g = self.sh.early.lock().unwrap_or_else(|e| e.into_inner());
                match *g {
                    Early::Running if t.elapsed() < EARLY_TAKEOVER_MAX => {
                        if !said && t.elapsed() >= Duration::from_secs(5) {
                            said = true;
                            log(&format!("[{}] the early start is still waiting for the radio (page 115: Connect?): this session waits for it", self.id));
                        }
                    }
                    Early::Ready(at) => {
                        *g = Early::None;
                        break Some(at);
                    }
                    _ => break None,
                }
                drop(g);
                std::thread::sleep(Duration::from_millis(50));
            };
            match early {
                Some(at) => log(&format!("[{}] radio side already started at the Bluetooth handshake ({} ms ago): taken over", self.id, at.elapsed().as_millis())),
                None => {
                    if let Err(e) = self.sh.control.lock().unwrap_or_else(|e| e.into_inner()).begin() {
                        self.sh.release(self.id);
                        return Err(format!("radio control: {e}"));
                    }
                }
            }
            let link = match RadioLink::connect(self.sh.cfg.radio) {
                Ok(l) => l,
                Err(e) => {
                    self.sh.control.lock().unwrap_or_else(|e| e.into_inner()).end();
                    self.sh.release(self.id);
                    return Err(format!("radio AirPlay server {}: {e}", self.sh.cfg.radio));
                }
            };
            log(&format!("[{}] radio session open: {} (our port {})", self.id, link.addr, link.local_port()));
            self.sh.ours.lock().unwrap_or_else(|e| e.into_inner()).push(link.local_port());
            let alive = Arc::new(AtomicBool::new(true));
            self.watch(guard, alive.clone());
            let st = Arc::new(Stats::default());
            let cfg = &self.sh.cfg;
            stats::spawn(self.id, cfg.stat_root.clone(), cfg.stat_every, st.clone(), alive.clone());
            self.sess = Some(Session { link, alive, stats: st, events_connected: Arc::new(AtomicBool::new(false)), uri: String::new(), torn_down: false, audio: Default::default(), screen: None, test: None });
            let _ = ENDING.compare_exchange(self.id, 0, Ordering::Relaxed, Ordering::Relaxed); // a new SETUP after a TEARDOWN on this connection counts as running again
            if self.sh.cfg.audio.from != "default" {
                log(&format!("[{}] audio preset: {}", self.id, self.sh.cfg.audio.describe()));
            }
        }
        Ok(self.sess.as_mut().unwrap())
    }

    /// Every 0.5 s: wired CarPlay, another client on :5000, or the dongle gone -> end this session.
    fn watch(&self, guard: Guard, alive: Arc<AtomicBool>) {
        let (Ok(phone), blocked, id, sh) = (self.s.try_clone(), self.blocked.clone(), self.id, self.sh.clone()) else { return };
        crate::thr::spawn("watch", move || {
            while alive.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(500));
                if !alive.load(Ordering::Relaxed) {
                    break;
                }
                if let Some(b) = guard.check(&sh.our_ports()) {
                    log(&format!("[{id}] stopping the wireless session: {b}"));
                    *blocked.lock().unwrap_or_else(|e| e.into_inner()) = Some(b);
                    let _ = phone.shutdown(std::net::Shutdown::Both);
                    break;
                }
                // never waits: a session that is ending holds the lock in `end`
                if let Ok(mut c) = sh.control.try_lock() {
                    if alive.load(Ordering::Relaxed) {
                        c.tick();
                    }
                }
            }
        });
    }

    fn end_session(&mut self, why: &str) {
        if let Some(v) = &self.video {
            v.close();
        }
        if let Some(c) = &self.iap {
            c.close();
        }
        let Some(mut s) = self.sess.take() else { return };
        ENDING.store(self.id, Ordering::Relaxed); // the Phones state shows the end at once (ENDING)
        s.alive.store(false, Ordering::Relaxed);
        if !s.torn_down {
            let uri = if s.uri.is_empty() { "*".to_string() } else { s.uri.clone() };
            let req = Msg { start: format!("TEARDOWN {uri} RTSP/1.0"), headers: vec![], body: vec![] };
            s.link.set_timeout(Duration::from_secs(2));
            match s.link.call(req) {
                Ok(r) => log(&format!("[{}] TEARDOWN sent to the radio: {}", self.id, r.start)),
                Err(e) => log(&format!("[{}] TEARDOWN to the radio failed: {e}", self.id)),
            }
        }
        s.link.shutdown();
        let port = s.link.local_port();
        self.sh.ours.lock().unwrap_or_else(|e| e.into_inner()).retain(|p| *p != port);
        self.sh.control.lock().unwrap_or_else(|e| e.into_inner()).end();
        self.sh.release(self.id);
        let st = &s.stats;
        log(&format!("[{}] {}", self.id, stats::format_summary(st)));
        // the frame timing totals (the counters since the reporter's last line folded in first)
        let _ = st.timing.take();
        log(&format!("[{}] stat timing: {}", self.id, st.timing.summary()));
        log(&format!(
            "[{}] wireless session ended ({why}): screen {} video frames, {} other, {} bad; audio {} in, {} bad, {} mic out",
            self.id,
            st.screen_frames.load(Ordering::Relaxed),
            st.screen_other.load(Ordering::Relaxed),
            st.screen_bad.load(Ordering::Relaxed),
            st.audio_down.load(Ordering::Relaxed),
            st.audio_bad.load(Ordering::Relaxed),
            st.audio_up.load(Ordering::Relaxed)
        ));
    }

    /// Send `m` (with `body`) to the radio and return its answer, as a reply to the iPhone's request.
    fn forward(&mut self, m: &Msg, body: Vec<u8>) -> Result<Msg, String> {
        let id = self.id;
        let s = self.session()?;
        let uri = m.start.split(' ').nth(1).unwrap_or("*").to_string();
        let headers: Vec<(String, String)> = m.headers.iter().filter(|(k, _)| !k.eq_ignore_ascii_case("cseq") && !k.eq_ignore_ascii_case("content-length")).cloned().collect();
        let req = Msg { start: format!("{} {uri} RTSP/1.0", m.method()), headers, body };
        let rep = s.link.call(req).map_err(|e| format!("radio: {e}"))?;
        if !self.quiet || rep.status() != 200 {
            log(&format!("[{id}] radio -> {}", rep.summary()));
        }
        let mut out = m.reply(rep.status(), &reason_of(&rep.start), rep.header("Content-Type"), rep.body.clone());
        for h in ["Audio-Latency", "Session", "Transport"] {
            if let Some(v) = rep.header(h) {
                out.set_header(h, v);
            }
        }
        Ok(out)
    }

    fn relay(&mut self, m: &Msg, body: Vec<u8>) -> (Msg, After) {
        match self.forward(m, body) {
            Ok(r) => (r, After::Nothing),
            Err(e) => {
                log(&format!("[{}] {} {}: {e}", self.id, m.method(), m.path()));
                (m.reply(503, "Service Unavailable", None, Vec::new()), After::Nothing)
            }
        }
    }

    fn setup(&mut self, m: &Msg) -> (Msg, After) {
        let Some(req) = plist::decode(&m.body) else {
            log(&format!("[{}] SETUP body is not a binary plist; forwarded as is", self.id));
            return self.relay(m, m.body.clone());
        };
        log(&format!("[{}] SETUP from the iPhone: {}", self.id, streams_note(&req)));
        if let (Some((bt, wifi, name)), Some(f)) = (setup_identity(&req), NAME_HOOK.get()) {
            f(bt, wifi, name);
        }
        let r = if req.get("streams").is_some() { self.setup_streams(m, req) } else { self.setup_session(m, req) };
        match r {
            Ok(x) => (x, After::Nothing),
            Err(e) => {
                log(&format!("[{}] SETUP failed: {e}", self.id));
                (m.reply(503, "Service Unavailable", None, Vec::new()), After::Nothing)
            }
        }
    }

    fn setup_session(&mut self, m: &Msg, req: Value) -> Result<Msg, String> {
        let ikm = self.ikm.clone().ok_or("no pairing keys")?;
        let peer_ip = self.peer.ip();
        // `peer` lost the IPv6 scope (plain_ip); keep-awake needs it for a fe80:: iPhone
        let peer_scope = match self.s.peer_addr() { Ok(SocketAddr::V6(a)) => a.scope_id(), _ => 0 };
        let id = self.id;
        let s = self.session()?;
        s.uri = m.start.split(' ').nth(1).unwrap_or("*").to_string();
        let radio_ip = s.link.addr.ip();
        let e = |x: std::io::Error| x.to_string();
        let phone_timing = udp_phone().map_err(e)?;
        let radio_timing = udp_radio(radio_ip).map_err(e)?;
        let events = tcp_phone().map_err(e)?;
        let mut out = req.clone();
        let iphone_tp = req.get("timingPort").and_then(Value::int).filter(|p| (1..=65535).contains(p));
        out.set("timingPort", Value::Int(radio_timing.local_addr().map_err(e)?.port() as i64));
        if let Some(u) = req.get("sessionUUID").and_then(Value::str).and_then(uuid_bytes) {
            out.set("sessionUUID", Value::Data(u));
        }
        for k in ["et", "ekey", "eiv", "timingProtocol", "timingPeerInfo", "timingPeerList"] {
            out.remove(k);
        }
        let rep = self.forward(m, plist::encode(&out))?;
        if rep.status() != 200 {
            return Ok(rep);
        }
        let rv = plist::decode(&rep.body).ok_or("radio SETUP reply is not a plist")?;
        log(&format!("[{id}] radio SETUP reply: {}", rv.brief()));
        let ep = rv.get("eventPort").and_then(Value::int).ok_or("radio gave no eventPort")?;
        let radio_ev = TcpStream::connect_timeout(&SocketAddr::new(radio_ip, ep as u16), Duration::from_secs(3)).map_err(|x| format!("radio event port {ep}: {x}"))?;
        let s = self.sess.as_mut().ok_or("session gone")?;
        let mut reply = rv.clone();
        reply.remove("timingPort");
        reply.set("eventPort", Value::Int(events.local_addr().map_err(e)?.port() as i64));
        reply.set("timingPort", Value::Int(phone_timing.local_addr().map_err(e)?.port() as i64));
        if req.get("keepAliveLowPower") == Some(&Value::Bool(true)) {
            let ka = udp_phone().map_err(e)?;
            reply.set("keepAlivePort", Value::Int(ka.local_addr().map_err(e)?.port() as i64));
            media::spawn_drain(ka, s.stats.clone(), s.alive.clone());
        }
        events::spawn(events, radio_ev, ikm, s.events_connected.clone(), s.stats.clone(), s.alive.clone());
        media::spawn_timing(phone_timing, radio_timing, iphone_tp.map(|p| SocketAddr::new(peer_ip, p as u16)), s.alive.clone()).map_err(e)?;
        if let Some(k) = self.sh.cfg.keepawake {
            keepawake::spawn(k, peer_ip, peer_scope, &self.sh.cfg.iface, s.stats.clone(), s.alive.clone());
        }
        log(&format!("[{id}] SETUP reply to the iPhone: {}", reply.brief()));
        Ok(m.reply(200, "OK", Some(PLIST), plist::encode(&reply)))
    }

    fn setup_streams(&mut self, m: &Msg, req: Value) -> Result<Msg, String> {
        if self.sh.cfg.audio.transcodes() {
            return self.setup_streams_opus(m, req);
        }
        let ikm = self.ikm.clone().ok_or("no pairing keys")?;
        let peer_ip = self.peer.ip();
        let id = self.id;
        let radio_ip = self.session()?.link.addr.ip();
        enum Plan {
            // the stream key published for the plug-in (skipenc.rs), its nonce
            Screen(TcpListener, u64, Option<String>),
            Audio(AudioRelay, Option<SocketAddr>, u64),
        }
        let e = |x: std::io::Error| x.to_string();
        let mut to_radio = Vec::new();
        let mut screen_entry = None;
        let mut plans: Vec<(i64, Plan)> = Vec::new();
        for st in req.get("streams").and_then(Value::array).cloned().unwrap_or_default() {
            let ty = st.get("type").and_then(Value::int).unwrap_or(-1);
            let scid = st.get("streamConnectionID").and_then(Value::int).unwrap_or(0) as u64;
            match ty {
                110 => {
                    media::screen_restart("screen stream SETUP (type 110)");
                    self.videotest_abort("a new screen stream from the iPhone");
                    plans.push((ty, Plan::Screen(media::tcp_phone_screen().map_err(e)?, scid, skipenc::publish(scid))));
                    let r = media::screen_stream_to_radio(&st, id);
                    screen_entry = Some(r.clone());
                    to_radio.push(r);
                }
                100 | 101 => {
                    let relay = AudioRelay::new(radio_ip, ty).map_err(e)?;
                    let input = st.get("input") == Some(&Value::Bool(true));
                    let up = if input { st.get("dataPort").and_then(Value::int).map(|p| SocketAddr::new(peer_ip, p as u16)) } else { None };
                    let mut r = st.clone();
                    if input {
                        r.set("dataPort", Value::Int(relay.radio_port() as i64));
                    } else {
                        r.remove("dataPort");
                    }
                    r.remove("controlPort");
                    to_radio.push(r);
                    plans.push((ty, Plan::Audio(relay, up, scid)));
                }
                _ => log(&format!("[{id}] stream type {ty} ({}) is not supported by the radio: left out", st.get("audioType").and_then(Value::str).unwrap_or("-"))),
            }
        }
        if to_radio.is_empty() {
            return Ok(m.reply(200, "OK", Some(PLIST), plist::encode(&Value::dict(vec![("streams", Value::Array(vec![]))]))));
        }
        let mut out = req.clone();
        out.set("streams", Value::Array(to_radio));
        let rep = self.forward(m, plist::encode(&out))?;
        if rep.status() != 200 {
            return Ok(rep);
        }
        let rv = plist::decode(&rep.body).ok_or("radio SETUP reply is not a plist")?;
        log(&format!("[{id}] radio stream SETUP reply: {}", streams_note(&rv)));
        let mut radio_streams: Vec<Option<Value>> = rv.get("streams").and_then(Value::array).cloned().unwrap_or_default().into_iter().map(Some).collect();
        let s = self.sess.as_mut().ok_or("session gone")?;
        let mut back = Vec::new();
        for (ty, plan) in plans {
            let Some(rs) = radio_streams.iter_mut().find(|x| x.as_ref().and_then(|v| v.get("type")).and_then(Value::int) == Some(ty)).and_then(Option::take) else {
                log(&format!("[{id}] the radio did not set up stream type {ty}"));
                continue;
            };
            let Some(dp) = rs.get("dataPort").and_then(Value::int) else {
                log(&format!("[{id}] radio stream {ty} has no dataPort"));
                continue;
            };
            let radio_data = SocketAddr::new(radio_ip, dp as u16);
            let mut b = rs.clone();
            b.remove("controlPort");
            match plan {
                Plan::Screen(l, scid, se) => {
                    let (output, _) = keys::stream_keys(&ikm, scid);
                    b.set("dataPort", Value::Int(l.local_addr().map_err(e)?.port() as i64));
                    let run = videotest::ScreenRun::new(screen_entry.take().unwrap_or(Value::Bool(false)));
                    media::spawn_screen(l, radio_data, scid, output, se, s.stats.clone(), s.alive.clone(), run.tap.clone());
                    s.screen = Some(run);
                }
                Plan::Audio(relay, up, scid) => {
                    b.set("dataPort", Value::Int(relay.phone_port() as i64));
                    if b.get("streamConnectionID").is_none() {
                        // the captured head unit echoed it in its 100/101 replies (docs 27 of the reference)
                        b.set("streamConnectionID", Value::Int(scid as i64));
                    }
                    relay.start(radio_data, up, keys::stream_keys(&ikm, scid), s.stats.clone(), s.alive.clone()).map_err(e)?;
                }
            }
            back.push(b);
        }
        let reply = Value::dict(vec![("streams", Value::Array(back))]);
        log(&format!("[{id}] stream SETUP reply to the iPhone: {}", streams_note(&reply)));
        Ok(m.reply(200, "OK", Some(PLIST), plist::encode(&reply)))
    }
}

/// TCP keep-alive on the iPhone's control connection: a phone that leaves Wi-Fi without closing is noticed
/// after about 25 s instead of the 600 s read timeout (Linux socket options).
fn keepalive(s: &TcpStream) {
    use std::os::fd::AsRawFd;
    let fd = s.as_raw_fd();
    let set = |level: libc::c_int, opt: libc::c_int, v: libc::c_int| unsafe {
        libc::setsockopt(fd, level, opt, &v as *const _ as *const libc::c_void, std::mem::size_of::<libc::c_int>() as libc::socklen_t);
    };
    set(libc::SOL_SOCKET, libc::SO_KEEPALIVE, 1);
    set(libc::IPPROTO_TCP, libc::TCP_KEEPIDLE, 10);
    set(libc::IPPROTO_TCP, libc::TCP_KEEPINTVL, 5);
    set(libc::IPPROTO_TCP, libc::TCP_KEEPCNT, 3);
}

/// The body of a TEARDOWN or POST /command, short, for the log: the property list's keys and plain values
/// (data only as its length), at most BODY_NOTE_MAX characters; None for other requests or an empty body.
const BODY_NOTE_MAX: usize = 240;
fn body_note(method: &str, path: &str, body: &[u8]) -> Option<String> {
    if !(method == "TEARDOWN" || (method == "POST" && path == "/command")) || body.is_empty() { return None; }
    let t = match plist::decode(body) { Some(v) => v.brief(), None => format!("{} bytes, not a property list", body.len()) };
    Some(if t.chars().count() > BODY_NOTE_MAX { format!("{}...", t.chars().take(BODY_NOTE_MAX).collect::<String>()) } else { t })
}

/// A SETUP body in short: its stream types, or "session" when it has none.
pub(crate) fn streams_note(v: &Value) -> String {
    match v.get("streams").and_then(Value::array) {
        Some(a) => format!("streams {:?}", a.iter().map(|s| s.get("type").and_then(Value::int).unwrap_or(-1)).collect::<Vec<_>>()),
        None => "session".into(),
    }
}

fn command_type(body: &[u8]) -> Option<String> {
    plist::decode(body)?.get("type")?.str().map(String::from)
}

/// `disableBluetooth`'s `params.deviceID` (the Bluetooth address of the device to drop, e.g. "02:00:00:00:00:13").
fn disable_bluetooth_device(body: &[u8]) -> Option<String> {
    plist::decode(body)?.get("params")?.get("deviceID")?.str().map(String::from)
}

// ---------- MFi-SAP (/auth-setup) answered with the chip (WCP_AUTH=chip) ----------

/// `/auth-setup` reply: `[our X25519 pub 32][cert len u32 BE][cert][sig len u32 BE][AES-CTR(sig)]`, the chip
/// signing SHA1(our pub | their pub), AES key/IV = SHA1("AES-KEY"/"AES-IV" | shared)[..16]. Layout from
/// lvalen91/carplayd receiver_core `mfi/src/sap.rs` and the radio's own reply in our emulator.
pub fn sap_reply(m1: &[u8], secret: [u8; 32], cert: &[u8], sign: impl FnOnce(&[u8]) -> Result<Vec<u8>, String>) -> Result<Vec<u8>, String> {
    use aes::cipher::{KeyIvInit, StreamCipher};
    use sha1::{Digest, Sha1};
    if m1.len() != 33 || m1[0] != 1 {
        return Err(format!("unexpected auth-setup body ({} bytes)", m1.len()));
    }
    let peer: [u8; 32] = m1[1..].try_into().unwrap();
    let sk = x25519_dalek::StaticSecret::from(secret);
    let ours = x25519_dalek::PublicKey::from(&sk);
    let shared = sk.diffie_hellman(&x25519_dalek::PublicKey::from(peer));
    let h = |a: &[u8], b: &[u8]| -> [u8; 20] {
        let mut d = Sha1::new();
        d.update(a);
        d.update(b);
        d.finalize().into()
    };
    let (k, iv) = (h(b"AES-KEY", shared.as_bytes()), h(b"AES-IV", shared.as_bytes()));
    let mut sig = sign(&h(ours.as_bytes(), &peer))?;
    keys::Aes128Ctr::new_from_slices(&k[..16], &iv[..16]).map_err(|e| e.to_string())?.apply_keystream(&mut sig);
    let mut o = ours.as_bytes().to_vec();
    o.extend_from_slice(&(cert.len() as u32).to_be_bytes());
    o.extend_from_slice(cert);
    o.extend_from_slice(&(sig.len() as u32).to_be_bytes());
    o.extend_from_slice(&sig);
    Ok(o)
}

fn chip_auth_setup(m1: &[u8]) -> Result<Vec<u8>, String> {
    let mut secret = [0u8; 32];
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut secret)).map_err(|e| e.to_string())?;
    let cert = crate::mfi::certificate().map_err(|e| format!("chip certificate: {e}"))?;
    sap_reply(m1, secret, &cert, |digest| crate::mfi::sign(digest).map_err(|e| format!("chip signature: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TEARDOWN / POST /command bodies in the log: short, data only as a length; nothing for other requests
    #[test]
    fn body_notes() {
        let td = plist::encode(&Value::dict(vec![("streams", Value::Array(vec![Value::dict(vec![("type", Value::Int(110))])]))]));
        assert_eq!(body_note("TEARDOWN", "rtsp://x/1", &td).unwrap(), "{streams: [{type: 110}]}");
        let cmd = plist::encode(&Value::dict(vec![("type", Value::String("requestUI".into())), ("key", Value::Data(vec![7; 32]))]));
        assert_eq!(body_note("POST", "/command", &cmd).unwrap(), "{type: \"requestUI\", key: <32 bytes>}");
        assert!(body_note("POST", "/feedback", &cmd).is_none() && body_note("TEARDOWN", "x", &[]).is_none());
        assert_eq!(body_note("TEARDOWN", "x", b"junk").unwrap(), "4 bytes, not a property list");
        let long = plist::encode(&Value::dict(vec![("type", Value::String("x".repeat(500)))]));
        assert_eq!(body_note("POST", "/command", &long).unwrap().chars().count(), BODY_NOTE_MAX + 3);
    }

    /// the device to drop, from a disableBluetooth body shaped like a real iPhone's (radio log): {type, params: {deviceID}}
    #[test]
    fn disable_bluetooth_device_id() {
        let body = plist::encode(&Value::dict(vec![
            ("type", Value::String("disableBluetooth".into())),
            ("params", Value::dict(vec![("deviceID", Value::String("02:00:00:aa:bb:cc".into()))])),
        ]));
        assert_eq!(command_type(&body).as_deref(), Some("disableBluetooth"));
        assert_eq!(disable_bluetooth_device(&body).as_deref(), Some("02:00:00:aa:bb:cc"));
        let bare = plist::encode(&Value::dict(vec![("type", Value::String("disableBluetooth".into()))]));
        assert_eq!(disable_bluetooth_device(&bare), None);
        assert_eq!(disable_bluetooth_device(b"junk"), None);
    }

    /// A case seen on a real radio: streams torn down, the iPhone sends only keep-alives. Our own /feedback is due every
    /// 2 s while its keep-alives are younger than the window, never more often, and stops when they stop.
    #[test]
    fn idle_feed_rules() {
        let s = Duration::from_secs;
        let d = Idle::default();
        assert_eq!((d.every, d.phone_quiet, d.window, d.limit), (Some(s(2)), s(4), None, None));
        assert!(!d.feed_due(Duration::from_millis(1999), s(10), s(1)), "not more often than a cable iPhone");
        assert!(!d.feed_due(s(3), Duration::from_millis(2100), s(1)), "the iPhone's own /feedback is still coming: none of ours");
        assert!(d.feed_due(s(2), s(4), s(1)));
        assert!(d.feed_due(s(2), s(3600), s(3600)), "default: no keep-alive needed, the open control connection is enough");
        let w = Idle { window: Some(s(60)), ..d };
        assert!(w.feed_due(s(29), s(59), s(59)), "keep-alives still arriving");
        assert!(!w.feed_due(s(29), s(60), s(60)), "keep-alives stopped: let the radio time out");
        let off = Idle::from_lookup(&|k: &str| (k == "WCP_FEED_SECS").then(|| "0".to_string()));
        assert_eq!(off.every, None);
        assert!(!off.feed_due(s(100), s(100), s(0)), "WCP_FEED_SECS=0: no feed");
        let env = |k: &str| match k {
            "WCP_FEED_SECS" => Some("3".to_string()),
            "WCP_KA_WINDOW" => Some("10".to_string()),
            "WCP_IDLE_SECS" => Some("junk".to_string()),
            _ => None,
        };
        let c = Idle::from_lookup(&env);
        assert_eq!((c.every, c.window, c.limit), (Some(s(3)), Some(s(10)), None));
        let big = Idle::from_lookup(&|k: &str| (k == "WCP_FEED_SECS").then(|| "99".to_string()));
        assert_eq!(big.every, Some(s(20)), "never slower than 20 s (the radio gives up after ~30 s)");
    }

    #[test]
    fn uuid_to_bytes() {
        assert_eq!(uuid_bytes("00112233-4455-6677-8899-AABBCCDDEEFF").unwrap(), (0..16).map(|i| i * 0x11).collect::<Vec<u8>>());
        assert!(uuid_bytes("nope").is_none());
    }

    #[test]
    fn mapped_addresses_become_ipv4() {
        let ip: IpAddr = "::ffff:192.168.43.10".parse().unwrap();
        assert_eq!(plain_ip(ip), "192.168.43.10".parse::<IpAddr>().unwrap());
        let ll: IpAddr = "fe80::1".parse().unwrap();
        assert_eq!(plain_ip(ll), ll);
    }

    /// The reply decrypts on the iPhone's side to the chip's signature of SHA1(server pub | client pub).
    #[test]
    fn sap_reply_layout_and_signature() {
        use aes::cipher::{KeyIvInit, StreamCipher};
        use sha1::{Digest, Sha1};
        let client = x25519_dalek::StaticSecret::from([9u8; 32]);
        let cpub = x25519_dalek::PublicKey::from(&client);
        let mut m1 = vec![1u8];
        m1.extend_from_slice(cpub.as_bytes());
        let cert = vec![0xCE; 608];
        let mut signed = Vec::new();
        let r = sap_reply(&m1, [3u8; 32], &cert, |d| {
            signed = d.to_vec();
            Ok(vec![0x5A; 128])
        })
        .unwrap();
        assert_eq!(r.len(), 32 + 4 + 608 + 4 + 128);
        let spub: [u8; 32] = r[..32].try_into().unwrap();
        assert_eq!(u32::from_be_bytes(r[32..36].try_into().unwrap()), 608);
        let mut want = Sha1::new();
        want.update(spub);
        want.update(cpub.as_bytes());
        assert_eq!(signed, want.finalize().to_vec());
        let shared = client.diffie_hellman(&x25519_dalek::PublicKey::from(spub));
        let h = |l: &[u8]| -> Vec<u8> {
            let mut d = Sha1::new();
            d.update(l);
            d.update(shared.as_bytes());
            d.finalize()[..16].to_vec()
        };
        let mut sig = r[32 + 4 + 608 + 4..].to_vec();
        keys::Aes128Ctr::new_from_slices(&h(b"AES-KEY"), &h(b"AES-IV")).unwrap().apply_keystream(&mut sig);
        assert_eq!(sig, vec![0x5A; 128]);
        assert!(sap_reply(&m1[..20], [3u8; 32], &cert, |_| Ok(vec![])).is_err());
    }
}
