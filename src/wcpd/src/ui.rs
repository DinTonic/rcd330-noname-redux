//! Several phones, and the App-Connect screen (background: docs/how-it-works.md in mofman's upstream repository). Based on mofman's wcp (https://github.com/mofman/vw-rcd330-desay-b-version-air, GPL-3.0); modified for the RCD 330 Noname.
//!
//! - Publishes /tmp/run/wcp/ui-state (phones::ui_state) whenever the phone, its state or a name changes. The
//!   App-Connect preload shows the name from it and lists the phones in its "Phones" pop-up.
//! - Serves /tmp/run/wcp/ui.sock, one line per request: `list`, `select <addr>`, `pair`, `forget <addr>`,
//!   `connect` (try the phone again now), `pair-cancel` (no longer visible for a new phone).
//! - ui-state's `state=`: `connected` (a wireless session runs), `adding` (a phone that is not in the list is
//!   pairing or was just paired: until its session starts, at most ADDING_MAX), `connecting` (a phone opened iAP2, or
//!   our calls to the known phones are running), `notfound` (our calls have all failed for NOTFOUND_AFTER since they
//!   began: the start, a session's end, a wake, `connect`, a switch), `failed` with `retry=<s>` (the radio's
//!   CarPlay start failed and is not tried again by itself for that long; `connect` drops the wait), else `idle`
//!   (no phone known, or nothing to do).
//!   `pair_left=` while the car is visible for pairing, `added=<name>` for ADDED_FOR after a new phone was stored.
//!   Names: the AirPlay session's own (SETUP "name"), else the iPhone's mDNS host name, a Bluetooth remote name
//!   request, BlueZ's stored names; "iPhone" if none, never an address.
//! - `select` hands the car to another phone: the session stops, and for HOLD the car only accepts the chosen
//!   phone. The previous phone is also kept off the access point (hostapd DENY_ACL by the Wi-Fi address it
//!   used before), because it would otherwise rejoin the known network at once.
use crate::phones::{fmt_addr, parse_addr, parse_command, ui_view, Command, Registry, Shown, State, View, PHONES};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixDatagram, UnixListener, UnixStream};
use std::process::{Command as Cmd, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const UI_STATE: &str = "/tmp/run/wcp/ui-state";

/// When the iPhone last asked to pair (the pairing agent's confirm request). While a pairing runs, iAP2 is not
/// dialled: seen on the radio, a dial 0.1 s after the new link key was refused and the iPhone kept "loading".
static PAIRING_ASKED: Mutex<Option<Instant>> = Mutex::new(None);
/// The phone that last asked to pair, and when (for "adding" and its name).
static PAIRING_PEER: Mutex<Option<([u8; 6], Instant)>> = Mutex::new(None);
/// The hub, for the pairing agent's note.
static HUB: std::sync::OnceLock<std::sync::Weak<Hub>> = std::sync::OnceLock::new();
/// State=notfound once our calls have all failed for this long since they began (the start, a session's end,
/// a wake, `connect`, a switch). 30 s: the car's start to CarPlay took 28-33 s, and the iPhone answers a known
/// car within the first few calls when it is in the car with Bluetooth on.
pub const NOTFOUND_AFTER: Duration = Duration::from_secs(30);
/// "adding" lasts until the new phone's session starts, at most this long.
pub const ADDING_MAX: Duration = Duration::from_secs(90);
/// `added=<name>` stays in ui-state this long after a new phone was stored.
pub const ADDED_FOR: Duration = Duration::from_secs(120);
/// After a new link key: dial from `.0` on, every second, until `.1`.
static FRESH: Mutex<Option<(Instant, Instant)>> = Mutex::new(None);
/// How long a pairing may run before it counts as given up (no link key came).
const PAIRING_MAX: Duration = Duration::from_secs(10);
/// After a new link key: wait this long, then try every second for FRESH_FOR.
const FRESH_SETTLE: Duration = Duration::from_secs(1);
const FRESH_FOR: Duration = Duration::from_secs(20);

/// Our own call to a known phone (bt::connect_phone) is running. Seen on the radio: every pairing request but none came
/// while one of our calls ran (the call's link makes the iPhone pair again when it has dropped the radio).
static DIALING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn set_dialing(on: bool) { DIALING.store(on, std::sync::atomic::Ordering::Relaxed); }

/// The radio's CarPlay start failed (carplayd's AirPlay server did not listen, vmf.rs): until when the
/// translator does not try that phone again by itself (its retry block). The screen shows state=failed meanwhile,
/// never "connecting". `connect` ("Try again" on the screen) clears it and asks the translator to try at once.
static RADIO_FAIL: Mutex<Option<Instant>> = Mutex::new(None);
static RADIO_RETRY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// vmf.rs: a start failed; it is not tried again by itself before `until`.
pub fn radio_failed(until: Instant) {
    *RADIO_FAIL.lock().unwrap() = Some(until);
    if let Some(h) = HUB.get().and_then(|w| w.upgrade()) { h.publish(); }
}
/// vmf.rs: a start went through (the failure is over).
pub fn radio_ok() {
    let had = RADIO_FAIL.lock().unwrap().take().is_some();
    if had { if let Some(h) = HUB.get().and_then(|w| w.upgrade()) { h.publish(); } }
}
/// vmf.rs, at each start: true once after `connect` asked to try again now (the retry block is then dropped).
pub fn take_radio_retry() -> bool { RADIO_RETRY.swap(false, std::sync::atomic::Ordering::SeqCst) }
/// `connect`: a failed start's retry block goes, the translator is asked to try at once. True if there was one.
fn radio_try_again() -> bool {
    let had = RADIO_FAIL.lock().unwrap().take().is_some();
    if had { RADIO_RETRY.store(true, std::sync::atomic::Ordering::SeqCst); }
    had
}
/// Seconds left of the retry block at `now` (None: no failure, or its block is over).
pub fn radio_fail_left(now: Instant, until: Option<Instant>) -> Option<u64> {
    let d = until?.checked_duration_since(now)?;
    let s = d.as_secs() + u64::from(d.subsec_nanos() > 0);
    (s > 0).then_some(s)
}

/// The screen add-on's heartbeat on ui.sock (`addon add=<0|1> p115=<0|1>`, every second; wcpui full.c): when it
/// last came, whether its Add phone is reachable (its native Phones button in, not tripped, drawing not failed), and
/// whether the radio's page 115 ("New device detected", Connect) is up for a wireless start (the plug-in flag set).
static ADDON: Mutex<Option<(Instant, bool, bool)>> = Mutex::new(None);
/// The heartbeat counts this long after it last came (the add-on sends it every second).
pub const ADDON_STALE: Duration = Duration::from_secs(10);
/// Vmf.rs waits for the user's Connect on page 115: ui-state says `pressconnect=1`.
static PRESS_CONNECT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static IOS_ADD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static HMI_NAME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
fn addon_now() -> Option<(bool, bool)> {
    let v = *ADDON.lock().unwrap();
    v.filter(|(t, _, _)| t.elapsed() < ADDON_STALE).map(|(_, a, p)| (a, p))
}
/// The screen add-on runs (its heartbeat is fresh).
pub fn addon_alive() -> bool { addon_now().is_some() }
/// The screen add-on runs and its Add phone is reachable: new phones only through Add phone (`want_scan`).
pub fn addon_add_ok() -> bool { addon_now().is_some_and(|(a, _)| a) }
/// The radio's page 115 is up for our wireless start, as the add-on sees it (false without a fresh heartbeat).
pub fn page115_up() -> bool { addon_now().is_some_and(|(_, p)| p) }
/// Vmf.rs: the HMI counts the session's device as an iPhone (the iOS add; its page shows no phone name).
pub fn ios_add(on: bool) {
    let was = IOS_ADD.swap(on, std::sync::atomic::Ordering::SeqCst);
    if was != on { if let Some(h) = HUB.get().and_then(|w| w.upgrade()) { h.publish(); } }
}
/// (stock routes) vmf.rs: our 42:2 iPod name reached the HMI (its own App-Connect tile shows the name: none of ours).
pub fn hmi_name(on: bool) {
    let was = HMI_NAME.swap(on, std::sync::atomic::Ordering::SeqCst);
    if was != on { if let Some(h) = HUB.get().and_then(|w| w.upgrade()) { h.publish(); } }
}
/// Vmf.rs: page 115 waits for the user's Connect (true), or no longer (false).
pub fn press_connect(on: bool) {
    let was = PRESS_CONNECT.swap(on, std::sync::atomic::Ordering::SeqCst);
    if was != on { if let Some(h) = HUB.get().and_then(|w| w.upgrade()) { h.publish(); } }
}
/// Vmf.rs, while it waits on page 115: is the iPhone still here? Its Bluetooth/iAP2 link or its session (state
/// connecting or connected), or a station on our access point. True when hostapd does not answer (not known: wait on).
pub fn phone_here() -> bool {
    let Some(h) = HUB.get().and_then(|w| w.upgrade()) else { return true };
    if h.now.lock().unwrap().state != State::Idle { return true; }
    !matches!(h.first_station(), Ok(None))
}

/// The pairing agent saw a confirm (or PIN) request. One the iPhone started itself (no call of ours running) holds
/// our calls until it is stored (gate). One that our own call caused: inside the fast window after a new pairing it
/// means the iPhone dropped the radio again, so the fast tries stop (each would show the iPhone a new pairing request).
pub fn note_pairing_request(addr: Option<[u8; 6]>) {
    if let Some(a) = addr {
        *PAIRING_PEER.lock().unwrap() = Some((a, Instant::now()));
        if let Some(h) = HUB.get().and_then(|w| w.upgrade()) { h.pairing_seen(a); }
    }
    if DIALING.load(std::sync::atomic::Ordering::Relaxed) {
        let mut f = FRESH.lock().unwrap();
        if f.is_some_and(|(_, until)| Instant::now() < until) {
            *f = None;
            log("pairing request during our call inside the fast window: the iPhone dropped the radio again; fast tries stopped");
        } else {
            log("pairing request during our own call to the phone");
        }
        return;
    }
    log("pairing request from the iPhone itself: our calls wait until it is stored");
    *PAIRING_ASKED.lock().unwrap() = Some(Instant::now());
}

/// What the dialling loop should do now.
#[derive(Debug, PartialEq, Eq)]
pub enum Gate {
    /// A pairing is running: do not dial yet, look again in this long.
    Pairing(Duration),
    /// A new pairing was stored: dial in this long (it is settling).
    Settle(Duration),
    /// Inside the window after a new pairing: dial now, again 1 s after a failure; `u64` = seconds left.
    Fresh(u64),
    /// Ordinary: dial now, back off on failures.
    Normal,
}

/// The decision, from the two notes (pure, for the tests).
pub fn gate_at(now: Instant, asked: Option<Instant>, fresh: Option<(Instant, Instant)>) -> Gate {
    let fresh_start = fresh.map(|f| f.0);
    // A pairing asked for after the last stored key (or with none yet), not too long ago, is still running.
    if let Some(a) = asked {
        let after_fresh = fresh_start.map_or(true, |f| a + FRESH_SETTLE > f);
        if after_fresh && now < a + PAIRING_MAX {
            return Gate::Pairing(Duration::from_millis(500));
        }
    }
    if let Some((from, until)) = fresh {
        if now < from { return Gate::Settle(from - now); }
        if now < until { return Gate::Fresh((until - now).as_secs()); }
    }
    Gate::Normal
}

pub fn gate() -> Gate { gate_at(Instant::now(), *PAIRING_ASKED.lock().unwrap(), *FRESH.lock().unwrap()) }
const UI_SOCK: &str = "/tmp/run/wcp/ui.sock";
const HOSTAPD_DIR: &str = "/tmp/run/wcp/hostapd";
const HOLD: Duration = Duration::from_secs(120);

fn log(m: &str) { println!("[ui] {m}"); }

struct Now { state: State, current: Option<[u8; 6]> }
struct Hold { phone: [u8; 6], until: Instant, denied: Vec<[u8; 6]> }
/// Our calls to the known phones: since when they fail (None: not calling, a phone is on), how many failed,
/// the phone called last; `retry`: `connect` asked for a try now (main.rs's back-off starts again).
#[derive(Default)]
struct Dial { since: Option<Instant>, failures: u32, target: Option<[u8; 6]>, retry: bool }

pub struct Hub {
    reg: Mutex<Registry>,
    now: Mutex<Now>,
    hold: Mutex<Option<Hold>>,
    wake: (Mutex<bool>, Condvar),
    pair_gen: Mutex<u64>,
    hci: String,
    iface: String,
    discoverable: u64,
    /// See the module notes
    dial: Mutex<Dial>,
    visible_until: Mutex<Option<Instant>>,
    added: Mutex<Option<([u8; 6], Instant)>>,
    new_phone: Mutex<Option<([u8; 6], Instant)>>,
    /// a name learnt for a phone not (yet) in the list (a phone being added)
    pending_name: Mutex<Option<([u8; 6], String)>>,
    last_text: Mutex<String>,
    /// one hostapd request at a time (its reply socket is one path per process)
    hostapd_lock: Mutex<()>,
    /// Bluetooth quiet during a wireless session (see `want_scan`): on unless WCP_BTQUIET=0 (card wcp-btvisible);
    /// a session running; the pairing window was opened on the screen (Add phone; not the start's own window); the
    /// scan setting last sent (3 at the bring-up; the adapter's own flags are read first when they can be); one change
    /// at a time
    quiet: bool,
    /// (On by default) visible to new phones only while Add phone is open (with the screen add-on
    /// answering). WCP_ADDONLY=0 (card wcp-alwaysvisible): the open rule (see `want_scan`).
    addonly: bool,
    in_session: std::sync::atomic::AtomicBool,
    add_open: std::sync::atomic::AtomicBool,
    scan_now: Mutex<u8>,
    scan_lock: Mutex<()>,
    /// A wireless session ended and the dongle's coexistence page is still to be read (`coex_note`): read
    /// after the session, never during one (the page's USB register reads share the link with the video)
    coex_due: std::sync::atomic::AtomicBool,
    /// Netwatch.rs gave this attempt up (the automatic restart was done and the iPhone still opened no CarPlay):
    /// "notfound" ("<phone> did not answer", Try again) over "connecting", until a new attempt or a session
    gave_up: std::sync::atomic::AtomicBool,
    /// The visibility rule applied last (`strict`: the add-on's Add phone is reachable, new phones only through it)
    strict_now: std::sync::atomic::AtomicBool,
    /// The phones file was read without error at the start (or later, see `save`): only then is it written
    phones_ok: std::sync::atomic::AtomicBool,
    /// Phones forgotten in this run (kept out of a later merge with the file)
    forgotten: Mutex<Vec<[u8; 6]>>,
}

/// The Bluetooth scan setting wanted. No phone known, or Add phone open on the screen: page and inquiry scan
/// (3, discoverable; a second iPhone can pair during a session). Else a wireless session running (and quiet on): none
/// (0: the iPhone is on Wi-Fi, its Bluetooth link already dropped at disableBluetooth; seen on the radio: picture stutters in
/// bursts early in each session, the RTL8821CU's Bluetooth scans sharing the antenna with Wi-Fi suspected); the
/// start's own pairing window (5 min after the start) does NOT hold the quiet off. Else that start window: 3; else
/// page scan only (2: known phones can connect).
/// `strict`: the screen add-on runs and its Add phone is reachable (`addon_add_ok`): the car
/// is discoverable (3) ONLY while Add phone is open, also with no phone known and never in the start's window; else
/// page scan only (2: known phones still connect, and we dial them), or none in a quiet session. Without the add-on (off,
/// tripped, not installed, its heartbeat stale) the rule above, so pairing never becomes impossible.
pub fn want_scan(start_window: bool, add_phone: bool, known: bool, session: bool, quiet: bool, strict: bool) -> u8 {
    if add_phone { 3 } else if strict { if session && quiet { 0 } else { 2 } }
    else if !known { 3 } else if session && quiet { 0 } else if start_window { 3 } else { 2 }
}

pub fn scan_text(m: u8) -> &'static str {
    match m {
        0 => "off (not discoverable, not connectable: quiet for the wireless session)",
        1 => "inquiry scan only",
        2 => "page scan only (known phones can connect, not discoverable)",
        3 => "page and inquiry scan (discoverable for pairing)",
        _ => "?",
    }
}

impl Hub {
    pub fn new(hci: &str, iface: &str, discoverable: u64) -> Arc<Hub> {
        // A failed read (not a missing file) is never saved over: the file keeps its names and
        // order; this run saves only once the file can be read again (`save`)
        let (mut reg, phones_ok) = match Registry::try_load_from(PHONES) {
            Ok(r) => (r, true),
            Err(e) => { log(&format!("cannot read {PHONES}: {e}; the list is not saved until it can be read again")); (Registry::default(), false) }
        };
        // Before this registry, only the last phone was kept.
        if let Some(a) = crate::bt::last_phone() {
            if reg.get(&a).is_none() { reg.touch(&a); }
        }
        let paired = crate::bt::paired_phones();
        if !paired.is_empty() {
            for a in &paired { reg.add(a); }
            reg.keep_only(&paired);
        }
        if phones_ok { let _ = reg.save_to(PHONES); }
        log(&format!("{} known phone(s)", reg.phones.len()));
        let h = Arc::new(Hub {
            reg: Mutex::new(reg),
            now: Mutex::new(Now { state: State::Idle, current: None }),
            hold: Mutex::new(None),
            wake: (Mutex::new(false), Condvar::new()),
            pair_gen: Mutex::new(0),
            hci: hci.into(),
            iface: iface.into(),
            discoverable,
            dial: Mutex::new(Dial::default()),
            visible_until: Mutex::new(None),
            added: Mutex::new(None),
            new_phone: Mutex::new(None),
            pending_name: Mutex::new(None),
            last_text: Mutex::new(String::new()),
            hostapd_lock: Mutex::new(()),
            quiet: std::env::var("WCP_BTQUIET").as_deref() != Ok("0"),
            addonly: std::env::var("WCP_ADDONLY").map_or(true, |v| v.trim() != "0"),
            in_session: std::sync::atomic::AtomicBool::new(false),
            add_open: std::sync::atomic::AtomicBool::new(false),
            scan_now: Mutex::new(3),
            scan_lock: Mutex::new(()),
            coex_due: std::sync::atomic::AtomicBool::new(false),
            gave_up: std::sync::atomic::AtomicBool::new(false),
            strict_now: std::sync::atomic::AtomicBool::new(false),
            phones_ok: std::sync::atomic::AtomicBool::new(phones_ok),
            forgotten: Mutex::new(Vec::new()),
        });
        let _ = HUB.set(Arc::downgrade(&h));
        if !h.addonly { log("visibility rule: the open one (card wcp-alwaysvisible): visible for new phones after each start and with no phone known"); }
        if h.known() { h.dial.lock().unwrap().since = Some(Instant::now()); }
        // Names BlueZ kept for phones that have none (weak: only fills)
        let bluez = bluez_names();
        {
            let mut r = h.reg.lock().unwrap();
            let unnamed: Vec<[u8; 6]> = r.phones.iter().filter(|p| p.name.is_empty()).map(|p| p.addr).collect();
            for a in unnamed {
                if let Some(n) = bluez.iter().find_map(|t| crate::phones::bluez_name(t, &a)) {
                    if r.fill_name(&a, &n) { log(&format!("{} is \"{n}\" (BlueZ's stored name)", fmt_addr(&a))); }
                }
            }
        }
        h.save();
        h.publish();
        // Names of phones paired before names were kept.
        let unnamed: Vec<[u8; 6]> = h.reg.lock().unwrap().phones.iter().filter(|p| p.name.is_empty()).map(|p| p.addr).collect();
        for a in unnamed { h.resolve_name(a); }
        // The time-driven parts (pair_left, connecting -> notfound, adding/added running out): once a second,
        // written only when the text changes
        let w = Arc::downgrade(&h);
        crate::thr::spawn("ui-tick", move || loop {
            std::thread::sleep(Duration::from_secs(1));
            match w.upgrade() { Some(h) => { h.strict_check(); h.publish() } None => return }
        });
        h
    }

    /// New phones only through Add phone: the screen add-on runs and its Add phone is reachable.
    pub fn strict(&self) -> bool { self.addonly && addon_add_ok() }

    /// Once a second (and at each heartbeat): the rule changed (the add-on's heartbeat came, went stale, or its
    /// Add phone became reachable or not) -> logged once, the scans set again.
    pub fn strict_check(self: &Arc<Self>) {
        let now = self.strict();
        if self.strict_now.swap(now, std::sync::atomic::Ordering::Relaxed) == now { return; }
        let why = if now {
            "the screen add-on runs with its Add phone: new phones only while Add phone is open"
        } else if addon_alive() {
            "the screen add-on runs but its Add phone is not reachable (its buttons are out): the start's own rule"
        } else {
            "the screen add-on does not answer (off, tripped or not installed): the start's own rule, so a new phone can still pair"
        };
        log(&format!("visibility rule: {why}"));
        self.apply_scan(why);
        self.publish();
    }

    /// The Bluetooth scans at the bring-up (before the first `apply_scan`): the rule now.
    pub fn bringup_scan(&self) -> u8 {
        let strict = self.strict();
        self.strict_now.store(strict, std::sync::atomic::Ordering::Relaxed);
        let m = want_scan(true, false, self.known(), false, self.quiet, strict);
        *self.scan_now.lock().unwrap() = m;
        log(&format!("Bluetooth scans at the bring-up: {} ({})", scan_text(m), if strict {
            "the screen add-on runs with its Add phone: new phones only while Add phone is open"
        } else {
            "no word from the screen add-on yet: the start's own rule"
        }));
        m
    }

    /// The add-on's heartbeat came.
    fn addon_beat(self: &Arc<Self>, add: bool, p115: bool) {
        let old = ADDON.lock().unwrap().replace((Instant::now(), add, p115));
        let fresh = old.filter(|(t, _, _)| t.elapsed() < ADDON_STALE);
        match fresh {
            None => log(&format!("the screen add-on answers (Add phone {}, page 115 {})", if add { "reachable" } else { "not reachable" }, if p115 { "up" } else { "not up" })),
            Some((_, a, p)) => {
                if a != add { log(&format!("the screen add-on: Add phone {}", if add { "reachable again" } else { "no longer reachable" })); }
                if p != p115 { log(&format!("the screen add-on: the radio's page 115 (New device detected) {}", if p115 { "is up for our wireless start" } else { "is gone" })); }
            }
        }
        self.strict_check();
    }

    /// What the screen shows now.
    fn view(&self) -> View {
        let now = Instant::now();
        let (state, current) = { let n = self.now.lock().unwrap(); (n.state, n.current) };
        // With the add-on's Add phone reachable only its window makes the car visible (and counts down): the
        // start's own window would say "visible" while it is not
        let shows_window = !self.strict() || self.add_open.load(std::sync::atomic::Ordering::Relaxed);
        let pair_left = self.visible_until.lock().unwrap().filter(|_| shows_window).and_then(|u| u.checked_duration_since(now))
            .map(|d| d.as_secs() + u64::from(d.subsec_nanos() > 0)).filter(|s| *s > 0);
        let added_addr = {
            let mut a = self.added.lock().unwrap();
            if a.is_some_and(|(_, t)| now.duration_since(t) >= ADDED_FOR) { *a = None; }
            a.map(|(addr, _)| addr)
        };
        let added = added_addr.map(|a| self.label_any(&a));
        let press_connect = PRESS_CONNECT.load(std::sync::atomic::Ordering::SeqCst);
        let ios_add = IOS_ADD.load(std::sync::atomic::Ordering::SeqCst);
        let hmi_name = ios_add && HMI_NAME.load(std::sync::atomic::Ordering::SeqCst);
        let mut v = View { pair_left, added, press_connect, ios_add, hmi_name, addonly: self.addonly, ..Default::default() };
        let adding = {
            let mut np = self.new_phone.lock().unwrap();
            if np.is_some_and(|(_, t)| now.duration_since(t) >= ADDING_MAX) { *np = None; }
            *np
        };
        let known = !self.reg.lock().unwrap().phones.is_empty();
        let last = self.reg.lock().unwrap().last().map(|p| p.addr);
        let fail_left = radio_fail_left(now, *RADIO_FAIL.lock().unwrap());
        if state == State::Connected && current.is_some() {
            v.shown = Some(Shown::Connected);
            v.phone = current;
            v.retry = fail_left;    // the radio's CarPlay start in the session failed: asked again in so many s
        } else if let Some(left) = fail_left.filter(|_| known) {
            // The radio's start failed: say so (with the seconds until it is tried again), never "connecting"
            v.shown = Some(Shown::Failed);
            v.retry = Some(left);
            v.phone = current.or(self.dial.lock().unwrap().target).or(last);
        } else if let Some((a, _)) = adding {
            v.shown = Some(Shown::Adding);
            v.phone = Some(a);
            v.name = Some(self.label_any(&a));
        } else if known && self.gave_up.load(std::sync::atomic::Ordering::Relaxed) {
            // The safety net's restart was done and the iPhone still did not open CarPlay: never "connecting"
            v.shown = Some(Shown::NotFound);
            v.gave_up = true;   // the screen must not say "keeps trying by itself" here
            v.phone = current.or(self.dial.lock().unwrap().target).or(last);
        } else if state == State::Connecting && current.is_some() {
            v.shown = Some(Shown::Connecting);
            v.phone = current;
        } else {
            let d = self.dial.lock().unwrap();
            match d.since {
                Some(t) if known => {
                    v.shown = Some(if d.failures > 0 && now.duration_since(t) >= NOTFOUND_AFTER { Shown::NotFound } else { Shown::Connecting });
                    v.phone = d.target.or(last);
                }
                _ => v.shown = Some(Shown::Idle),
            }
        }
        v
    }

    /// A phone's name for the screen, also for one not yet in the list (its pending name), else "iPhone".
    fn label_any(&self, a: &[u8; 6]) -> String {
        {
            let r = self.reg.lock().unwrap();
            if r.get(a).is_some_and(|p| !p.name.is_empty()) { return r.label(a); }
        }
        match &*self.pending_name.lock().unwrap() {
            Some((p, n)) if p == a => n.clone(),
            _ => crate::phones::NO_NAME.to_string(),
        }
    }

    fn text(&self) -> String {
        let v = self.view();
        let r = self.reg.lock().unwrap();
        ui_view(&r, &v)
    }

    fn publish(&self) {
        let text = self.text();
        let mut last = self.last_text.lock().unwrap();
        if *last == text { return; }
        let first_line = |t: &str| t.lines().next().unwrap_or("").to_string();
        if first_line(&last) != first_line(&text) {
            log(&format!("screen state: {}", first_line(&text)));
        }
        let tmp = format!("{UI_STATE}.tmp");
        if fs::write(&tmp, &text).and_then(|_| fs::rename(&tmp, UI_STATE)).is_err() {
            log("cannot write ui-state");
            return;
        }
        *last = text;
    }

    // ---- our calls to the known phones (main.rs's dialling loop) ----

    /// A call to `phone` begins.
    pub fn dialing(&self, phone: [u8; 6]) {
        {
            let mut d = self.dial.lock().unwrap();
            d.target = Some(phone);
            if d.since.is_none() { d.since = Some(Instant::now()); }
        }
        self.publish();
    }

    /// A round of calls reached no phone.
    pub fn dial_failed(&self) {
        {
            let mut d = self.dial.lock().unwrap();
            d.failures += 1;
            if d.since.is_none() { d.since = Some(Instant::now()); }
        }
        self.publish();
    }

    /// Calls begin again from now (the start, a session's end, a wake, `connect`, a switch): "connecting" first,
    /// "notfound" only after NOTFOUND_AFTER more of failed calls.
    pub fn new_attempt(&self, why: &str) {
        {
            let mut d = self.dial.lock().unwrap();
            d.since = Some(Instant::now());
            d.failures = 0;
        }
        log(&format!("calls to the phone begin again: {why}"));
        self.publish();
    }

    /// `connect` asked for a try now: main.rs's back-off starts from the beginning (true once).
    pub fn take_retry(&self) -> bool { std::mem::take(&mut self.dial.lock().unwrap().retry) }

    /// True if the safety net had given up (the caller then closes the iPhone's open iAP2 link, so it is called again).
    pub fn connect_now(&self) -> bool {
        // Also after a failed radio start: its retry block goes, the next start is tried at once
        if radio_try_again() {
            log("\"Try again\": the failed radio start is tried again at once (retry block dropped)");
        }
        let gave_up = self.fresh_attempt("\"Try again now\" on the screen");
        self.dial.lock().unwrap().retry = true;
        self.new_attempt("\"Try again now\" on the screen");
        self.wake_up();
        gave_up
    }

    /// Netwatch.rs: the automatic restart was done (or could not be) and the iPhone still opened no CarPlay.
    pub fn net_gave_up(&self, why: &str) {
        self.gave_up.store(true, std::sync::atomic::Ordering::Relaxed);
        log(&format!("screen: the phone did not answer ({why})"));
        self.publish();
    }

    /// A new attempt by the user or a new situation (Try again, another phone, Forget, a new pairing, the wake):
    /// "did not answer" goes, the safety net's automatic restart is allowed again. True if it had given up.
    pub fn fresh_attempt(&self, why: &str) -> bool {
        let was = self.gave_up.swap(false, std::sync::atomic::Ordering::Relaxed);
        crate::netwatch::new_attempt(why);
        if was { self.publish(); }
        was
    }

    /// A phone not in the list is being added (netwatch does not count its not joining Wi-Fi).
    pub fn adding_phone(&self) -> bool {
        self.new_phone.lock().unwrap().is_some_and(|(_, t)| t.elapsed() < ADDING_MAX)
    }

    /// The phone being called has had a CarPlay session with this radio: its Wi-Fi address is in
    /// our list (learnt only from a session's SETUP or its start). False for a first pairing (netwatch never fires).
    pub fn had_session_phone(&self) -> bool {
        let Some(p) = self.current().or(self.dial.lock().unwrap().target) else { return false };
        self.reg.lock().unwrap().get(&p).is_some_and(|x| x.wifi.is_some())
    }

    /// The first station on our access point (Ok(None): none; Err: hostapd did not answer).
    pub fn first_station(&self) -> Result<Option<[u8; 6]>, ()> {
        let r = self.hostapd("STA-FIRST").ok_or(())?;
        Ok(r.lines().next().and_then(parse_addr))
    }

    // ---- names ----

    /// The AirPlay session's SETUP from the iPhone: its own name, Bluetooth address (deviceID) and Wi-Fi address
    /// (macAddress). The name always wins over the weaker sources.
    pub fn setup_name(&self, bt: Option<[u8; 6]>, wifi: Option<[u8; 6]>, name: &str) {
        let listed = bt.filter(|a| self.reg.lock().unwrap().get(a).is_some());
        let Some(phone) = listed.or_else(|| self.current()) else {
            log(&format!("the iPhone's session says its name is \"{}\", but no phone of the list is on", crate::phones::clean_name(name)));
            return;
        };
        let (named, wifi_set) = {
            let mut r = self.reg.lock().unwrap();
            if r.get(&phone).is_none() { r.add(&phone); }
            let a = r.set_name(&phone, name);
            let b = wifi.is_some_and(|w| r.set_wifi(&phone, w));
            (a, b)
        };
        let label = self.reg.lock().unwrap().label(&phone);
        crate::translate::vmf::note_bt_name(phone, &label);
        if named || wifi_set {
            log(&format!("{} is \"{label}\" (the AirPlay session's own name){}", fmt_addr(&phone),
                if wifi_set { format!(", Wi-Fi {}", wifi.map(|w| fmt_addr(&w)).unwrap_or_default()) } else { String::new() }));
            self.save();
        }
        self.publish();
    }

    /// The iPhone's mDNS host name on our access point: a name for the phone on it, if it has none yet.
    pub fn host_name(&self, host: &str) {
        let Some(n) = crate::phones::host_name(host) else { return };
        let np = self.new_phone.lock().unwrap().map(|x| x.0);
        let Some(phone) = self.current().or(np) else { return };
        self.weak_name(phone, &n, "its mDNS host name");
    }

    fn weak_name(&self, phone: [u8; 6], n: &str, from: &str) {
        let filled = self.reg.lock().unwrap().fill_name(&phone, n);
        let listed = self.reg.lock().unwrap().get(&phone).is_some();
        if filled {
            log(&format!("{} is \"{n}\" ({from})", fmt_addr(&phone)));
            let name = self.reg.lock().unwrap().label(&phone);
            crate::translate::vmf::note_bt_name(phone, &name);
            self.save();
        } else if !listed {
            let mut pn = self.pending_name.lock().unwrap();
            if pn.as_ref().map_or(true, |(a, _)| *a != phone) {
                *pn = Some((phone, crate::phones::clean_name(n)));
                log(&format!("{} (being added) is \"{n}\" ({from})", fmt_addr(&phone)));
            }
        }
        self.publish();
    }

    fn save(&self) {
        use std::sync::atomic::Ordering::SeqCst;
        // The first read failed: read again; only once that works, the file's list (plus this run's news, minus
        // what was forgotten in it) is saved, never this run's partial list over the file
        if !self.phones_ok.load(SeqCst) {
            match Registry::try_load_from(PHONES) {
                Ok(file) => {
                    let mut r = self.reg.lock().unwrap();
                    *r = Registry::merged_after_failed_read(&file, &r, &self.forgotten.lock().unwrap());
                    self.phones_ok.store(true, SeqCst);
                    log(&format!("{PHONES} can be read again: {} phone(s) after the merge", r.phones.len()));
                }
                Err(e) => { log(&format!("phones not saved: {PHONES} still cannot be read ({e})")); return; }
            }
        }
        if let Err(e) = self.reg.lock().unwrap().save_to(PHONES) { log(&format!("cannot save phones: {e}")); }
    }

    pub fn known(&self) -> bool { !self.reg.lock().unwrap().phones.is_empty() }

    pub fn set_state(&self, state: State, phone: Option<[u8; 6]>) {
        {
            let mut n = self.now.lock().unwrap();
            if phone.is_some() { n.current = phone; }
            if n.state == state && phone.is_none() { return; }
            n.state = state;
        }
        self.publish();
    }

    pub fn current(&self) -> Option<[u8; 6]> { self.now.lock().unwrap().current }

    /// A phone opened iAP2 with the car: it is now the one used last.
    pub fn phone_connected(self: &Arc<Self>, addr: [u8; 6]) {
        { let mut d = self.dial.lock().unwrap(); d.since = None; d.failures = 0; d.target = Some(addr); }
        self.reg.lock().unwrap().touch(&addr);
        if let Some(p) = self.reg.lock().unwrap().get(&addr) {
            crate::translate::vmf::note_bt_name(addr, &p.name); // for the App-Connect tile (VMF 201:3)
        }
        self.save();
        self.set_state(State::Connecting, Some(addr));
        self.resolve_name(addr);
        let mut h = self.hold.lock().unwrap();
        if h.as_ref().map(|h| h.phone) == Some(addr) {
            log(&format!("{} connected as chosen", fmt_addr(&addr)));
            if let Some(h) = h.as_mut() { h.until = h.until.max(Instant::now() + Duration::from_secs(30)); }
        }
    }

    /// A new pairing (link key) was stored.
    pub fn paired(self: &Arc<Self>, addr: [u8; 6]) {
        let now = Instant::now();
        *FRESH.lock().unwrap() = Some((now + FRESH_SETTLE, now + FRESH_SETTLE + FRESH_FOR));
        log(&format!("new pairing with {}: trying its iAP2 in {} s, then every second for {} s", fmt_addr(&addr),
            FRESH_SETTLE.as_secs(), FRESH_FOR.as_secs()));
        self.fresh_attempt("a new pairing");
        self.wake_up();
        let was_new = self.reg.lock().unwrap().get(&addr).is_none();
        self.reg.lock().unwrap().add(&addr);
        // A name learnt while it was pairing
        let pend = self.pending_name.lock().unwrap().take().filter(|(a, _)| *a == addr);
        if let Some((_, n)) = pend { self.reg.lock().unwrap().fill_name(&addr, &n); }
        if was_new {
            let now = Instant::now();
            {
                let mut np = self.new_phone.lock().unwrap();
                if np.map_or(true, |(a, _)| a != addr) { *np = Some((addr, now)); }
            }
            *self.added.lock().unwrap() = Some((addr, now));
            // visible for pairing only as long as it takes: the new phone is stored (it pages the car from now on)
            let was_visible = self.visible_until.lock().unwrap().take().is_some();
            self.add_open.store(false, std::sync::atomic::Ordering::Relaxed);
            if was_visible {
                *self.pair_gen.lock().unwrap() += 1;
                self.apply_scan("a new phone was stored");
                log("a new phone was stored: no longer visible for pairing");
            }
        }
        self.save();
        self.publish();
        self.resolve_name(addr);
    }

    /// A pairing request came (the pairing agent): a phone not in the list shows as "adding".
    pub fn pairing_seen(self: &Arc<Self>, addr: [u8; 6]) {
        if self.reg.lock().unwrap().get(&addr).is_some() { return; }
        {
            let mut np = self.new_phone.lock().unwrap();
            if np.map_or(true, |(a, _)| a != addr) { *np = Some((addr, Instant::now())); }
        }
        self.publish();
        // its name while the link is up (the remote name request needs the link)
        self.resolve_name(addr);
    }

    /// The AirPlay session is up: note the Wi-Fi address the phone joined with, and end any hold.
    /// Send the scan setting `want_scan` asks for now, if it changed (in the background: the caller may be
    /// answering the screen). Each change logged with the uptime. After a session ended: the dongle's
    /// coexistence state read (read only) once the scans are set, if no new session started meanwhile.
    /// The adapter's scans are read back (HCIGETDEVINFO) before and after: the log says what it has, a change it
    /// already has is not sent, and a way back from the quiet (2 or 3) that did not take is sent up to 3 times.
    pub fn apply_scan(self: &Arc<Self>, why: &str) {
        use std::sync::atomic::Ordering::Relaxed;
        let (h, why) = (self.clone(), why.to_string());
        crate::thr::spawn("ui-scan", move || {
            let _g = h.scan_lock.lock().unwrap();
            let m = want_scan(h.visible_until.lock().unwrap().is_some(), h.add_open.load(Relaxed), h.known(), h.in_session.load(Relaxed), h.quiet, h.strict());
            let idx: u16 = h.hci.trim_start_matches("hci").parse().unwrap_or(0);
            let was = crate::hci::scan_flags(idx).unwrap_or(*h.scan_now.lock().unwrap());
            // The coexistence page only after a session (read 90 s into the quiet, its USB register
            // reads would share the link with the video)
            let coex_after = || if !h.in_session.load(Relaxed) && h.coex_due.swap(false, Relaxed) { h.coex_note("after the wireless session"); };
            if m == was { *h.scan_now.lock().unwrap() = m; coex_after(); return; }
            let mut tries = 0;
            let (r, got) = loop {
                tries += 1;
                let r = crate::hci::scan_mode(idx, m);
                let got = crate::hci::scan_flags(idx).ok();
                if m == 0 || tries >= 3 || (r.is_ok() && got.map_or(true, |g| g == m)) { break (r, got); }
                std::thread::sleep(Duration::from_millis(500));
            };
            if r.is_ok() { *h.scan_now.lock().unwrap() = got.unwrap_or(m); }
            let said = match got { Some(g) if g == m => "the adapter has it".to_string(), Some(g) => format!("the adapter has {g}: {}", scan_text(g)), None => "the adapter not readable".into() };
            log(&format!("Bluetooth scans at up={}: {} ({why}); {said}{}{}", crate::sigdiag::uptime(), scan_text(m),
                if tries > 1 { format!(" after {tries} tries") } else { String::new() },
                r.err().map(|e| format!("; FAILED: {e}")).unwrap_or_default()));
            coex_after();
        });
    }

    /// The dongle driver's Bluetooth coexistence page (`/proc/net/rtl8821cu/<iface>/btcoex`, read only), its
    /// lines that say what the Wi-Fi/Bluetooth sharing does now; or that the driver does not show it.
    fn coex_note(&self, when: &str) {
        let p = format!("/proc/net/rtl8821cu/{}/btcoex", self.iface);
        let t0 = Instant::now();
        match fs::read(&p) {
            Ok(b) => {
                let ms = t0.elapsed().as_millis();
                let t = String::from_utf8_lossy(&b[..b.len().min(8192)]).into_owned();
                let keep: Vec<&str> = t.lines().map(|l| l.trim()).filter(|l| !l.is_empty()).take(60).collect();
                log(&format!("Bluetooth coexistence ({when}; {p}, up={}, read in {ms} ms): {}", crate::sigdiag::uptime(), keep.join(" | ")));
            }
            Err(e) => log(&format!("Bluetooth coexistence: {p} not readable ({e}): the driver does not show it")),
        }
    }

    /// At a wake with no session running: the quiet is lifted if it was still on.
    pub fn session_ended_if_quiet(self: &Arc<Self>) {
        let was = self.in_session.swap(false, std::sync::atomic::Ordering::Relaxed);
        if was { self.coex_due.store(true, std::sync::atomic::Ordering::Relaxed); }
        if was || *self.scan_now.lock().unwrap() == 0 {
            self.apply_scan("wake: no wireless session running");
        }
    }

    pub fn session_started(self: &Arc<Self>) {
        self.in_session.store(true, std::sync::atomic::Ordering::Relaxed);
        if self.quiet {
            if self.add_open.load(std::sync::atomic::Ordering::Relaxed) {
                log(&format!("Bluetooth scans at up={}: kept discoverable while Add phone is open; quiet once it closes", crate::sigdiag::uptime()));
            } else if !self.known() && !self.strict() {
                log(&format!("Bluetooth scans at up={}: kept discoverable: no phone known", crate::sigdiag::uptime()));
            }
            self.apply_scan("a wireless session started");
        }
        *self.new_phone.lock().unwrap() = None;
        radio_ok();
        self.gave_up.store(false, std::sync::atomic::Ordering::Relaxed);
        { let mut d = self.dial.lock().unwrap(); d.since = None; d.failures = 0; }
        self.set_state(State::Connected, None);
        // (the SETUP's macAddress usually gave it already; else the only station on the access point)
        let cur = self.current();
        let has_wifi = cur.and_then(|c| self.reg.lock().unwrap().get(&c).and_then(|p| p.wifi)).is_some();
        if !has_wifi {
            if let (Some(phone), Some(wifi)) = (cur, self.only_station()) {
                let set = self.reg.lock().unwrap().set_wifi(&phone, wifi);
                if set { self.save(); }
            }
        }
        self.end_hold("the chosen phone's session started");
    }

    pub fn session_ended(self: &Arc<Self>, bt_busy: bool) {
        // The coexistence page once per session (both session-end paths may call here)
        if self.in_session.swap(false, std::sync::atomic::Ordering::Relaxed) { self.coex_due.store(true, std::sync::atomic::Ordering::Relaxed); }
        self.apply_scan("the wireless session ended");
        if !bt_busy { self.new_attempt("the wireless session ended"); }
        self.set_state(if bt_busy { State::Connecting } else { State::Idle }, None);
    }

    pub fn bt_ended(&self, airplay: bool) {
        if !airplay {
            self.new_attempt("the Bluetooth link ended");
            self.set_state(State::Idle, None);
        }
    }

    /// May this phone use the car now? Only the chosen one while a hold lasts.
    pub fn allowed(&self, addr: &[u8; 6]) -> bool {
        self.expire_hold();
        match &*self.hold.lock().unwrap() { Some(h) => h.phone == *addr, None => true }
    }

    /// Phones to try, in order: the chosen one during a hold, else the most recently used first.
    pub fn candidates(&self) -> Vec<[u8; 6]> {
        self.expire_hold();
        if let Some(h) = &*self.hold.lock().unwrap() { return vec![h.phone]; }
        self.reg.lock().unwrap().by_recent().iter().map(|p| p.addr).collect()
    }

    /// Hand the car to `phone`. `stop` ends the running session, if any (its argument: the end reason for the logs).
    pub fn select(&self, phone: [u8; 6], stop: &dyn Fn(&str)) -> Result<(), String> {
        if self.reg.lock().unwrap().get(&phone).is_none() { return Err("unknown phone".into()); }
        let (state, current) = { let n = self.now.lock().unwrap(); (n.state, n.current) };
        if state != State::Idle && current == Some(phone) {
            // The phone that "did not answer" chosen again: as Try again (its iAP2 link closed, called again)
            // (only after a give-up: else the open attempt and its safety-net clock are left alone)
            if self.gave_up.load(std::sync::atomic::Ordering::Relaxed) && self.fresh_attempt("the same phone chosen again") {
                stop("the phone that did not answer was chosen again");
                self.wake_up();
            }
            return Ok(());
        }
        self.fresh_attempt("another phone was chosen");
        self.end_hold("another phone was chosen");
        let mut denied = Vec::new();
        if state != State::Idle {
            if let Some(w) = current.and_then(|c| self.reg.lock().unwrap().get(&c).and_then(|p| p.wifi)) {
                let m = fmt_addr(&w);
                self.hostapd(&format!("DENY_ACL ADD_MAC {m}"));
                self.hostapd(&format!("DEAUTHENTICATE {m}"));
                denied.push(w);
            }
            stop("another phone was chosen on the Phones button");
        }
        log(&format!("switching to {} ({})", self.reg.lock().unwrap().label(&phone), fmt_addr(&phone)));
        self.reg.lock().unwrap().touch(&phone);
        self.save();
        *self.hold.lock().unwrap() = Some(Hold { phone, until: Instant::now() + HOLD, denied });
        { let mut d = self.dial.lock().unwrap(); d.target = Some(phone); d.retry = true; }
        self.new_attempt("another phone was chosen");
        self.set_state(State::Idle, None);
        // Set_state does nothing when already idle: publish anyway, so the bar ("last=") and
        // the list order show the chosen phone at once, not only after the next state change
        self.publish();
        self.wake_up();
        Ok(())
    }

    /// Remove `phone` from the car: its session ends, its pairing and record go, and with no phone left the car
    /// becomes visible for a new one. `stop` ends the running session, if any.
    pub fn forget(self: &Arc<Self>, phone: [u8; 6], stop: &dyn Fn(&str)) -> Result<(), String> {
        let Some(wifi) = self.reg.lock().unwrap().get(&phone).map(|p| p.wifi) else { return Err("unknown phone".into()) };
        log(&format!("forgetting {} ({})", self.reg.lock().unwrap().label(&phone), fmt_addr(&phone)));
        self.fresh_attempt("a phone was forgotten");
        let (state, current) = { let n = self.now.lock().unwrap(); (n.state, n.current) };
        let in_use = state != State::Idle && current == Some(phone);
        if in_use {
            if let Some(w) = wifi { self.hostapd(&format!("DEAUTHENTICATE {}", fmt_addr(&w))); }
            // Its own end reason (else translate.log says "another phone was chosen" after a Forget)
            stop("the phone was forgotten on the Phones pop-up (Forget)");
        }
        if self.hold.lock().unwrap().as_ref().map(|h| h.phone) == Some(phone) { self.end_hold("the phone was forgotten"); }
        // Kept off the access point by another phone's hold: let the address go now, it belongs to no one.
        let mut held = self.hold.lock().unwrap();
        if let (Some(h), Some(w)) = (held.as_mut(), wifi) {
            if let Some(i) = h.denied.iter().position(|d| *d == w) {
                h.denied.remove(i);
                drop(held);
                self.hostapd(&format!("DENY_ACL DEL_MAC {}", fmt_addr(&w)));
            }
        } else { drop(held); }
        let index = self.hci.trim_start_matches("hci").parse().unwrap_or(0);
        crate::bt::forget(index, &phone);
        self.forgotten.lock().unwrap().push(phone);
        self.reg.lock().unwrap().remove(&phone);
        self.save();
        {
            let mut n = self.now.lock().unwrap();
            if n.current == Some(phone) { n.current = None; }
            if in_use { n.state = State::Idle; }
        }
        self.publish();
        if !self.known() {
            // With the add-on's Add phone: no window by itself (new phones only through Add phone)
            if self.strict() { log("no phone left: a new one pairs through Add phone"); } else { self.pair(); }
        }
        self.wake_up();
        Ok(())
    }

    fn expire_hold(&self) {
        let over = matches!(&*self.hold.lock().unwrap(), Some(h) if Instant::now() >= h.until);
        if over { self.end_hold("time is up"); }
    }

    fn end_hold(&self, why: &str) {
        let Some(h) = self.hold.lock().unwrap().take() else { return };
        for w in h.denied { self.hostapd(&format!("DENY_ACL DEL_MAC {}", fmt_addr(&w))); }
        log(&format!("hold for {} ended: {why}", fmt_addr(&h.phone)));
    }

    /// Make the car visible to new phones for the usual time.
    pub fn pair(self: &Arc<Self>) {
        *self.added.lock().unwrap() = None;
        self.visible(self.discoverable, true);
    }

    /// Visible for pairing for `secs` (`scan_on`: switch inquiry scan on first; the start's own window is
    /// already on); then off if a phone is known. pair_left counts it down.
    pub fn visible(self: &Arc<Self>, secs: u64, scan_on: bool) {
        let gen = { let mut g = self.pair_gen.lock().unwrap(); *g += 1; *g };
        *self.visible_until.lock().unwrap() = Some(Instant::now() + Duration::from_secs(secs));
        // Only a window opened on the screen holds a session's Bluetooth quiet off
        self.add_open.store(scan_on, std::sync::atomic::Ordering::Relaxed);
        self.publish();
        let h = self.clone();
        // In the background, so the request is answered at once: right after a phone's link is dropped (forget),
        // hciconfig's scan-enable waited the kernel's 10 s request timeout (HCI_INIT_TIMEOUT) and App-Connect, which
        // waits 3 s, logged "no answer" (car, 29 November 2026).
        crate::thr::spawn("ui-visible", move || {
            if scan_on {
                // Through apply_scan: also during a wireless session (its quiet is lifted for the window)
                h.apply_scan("Add phone: pairing window open");
                log(&format!("discoverable for {secs} s to pair a phone"));
            }
            std::thread::sleep(Duration::from_secs(secs));
            let mine = *h.pair_gen.lock().unwrap() == gen;
            if mine {
                *h.visible_until.lock().unwrap() = None;
                h.add_open.store(false, std::sync::atomic::Ordering::Relaxed);
                if h.known() || h.strict() {
                    h.apply_scan("the pairing window is over");
                    log("no longer discoverable; known phones can still connect");
                }
                h.publish();
            }
        });
    }

    /// `pair-cancel`: no longer visible for a new phone (with no phone known the car stays visible: nothing
    /// could ever connect otherwise, but pair_left goes).
    pub fn pair_cancel(self: &Arc<Self>) {
        *self.pair_gen.lock().unwrap() += 1;
        let was = self.visible_until.lock().unwrap().take().is_some();
        self.add_open.store(false, std::sync::atomic::Ordering::Relaxed);
        if self.known() || self.strict() {
            self.apply_scan("pairing cancelled on the screen");
            log(&format!("pairing cancelled on the screen{}", if was { ": no longer discoverable" } else { "" }));
        } else {
            log("pairing cancelled on the screen; no phone known, so the car stays visible");
        }
        self.publish();
    }

    pub fn wake_up(&self) {
        *self.wake.0.lock().unwrap() = true;
        self.wake.1.notify_all();
    }

    /// Sleep for `d`, or less if a switch asks for an immediate try.
    pub fn sleep(&self, d: Duration) {
        let g = self.wake.0.lock().unwrap();
        let (mut g, _) = self.wake.1.wait_timeout_while(g, d, |woken| !*woken).unwrap();
        *g = false;
    }

    /// Ask the phone for its name (Bluetooth remote name request), in the background: our own HCI request first
    /// (on the radio `hcitool name` gave nothing), then hcitool. Weak: only fills a phone without a name.
    fn resolve_name(self: &Arc<Self>, addr: [u8; 6]) {
        let h = self.clone();
        crate::thr::spawn("ui-name", move || {
            let idx: u16 = h.hci.trim_start_matches("hci").parse().unwrap_or(0);
            let (name, how) = match crate::hci::remote_name(idx, &addr, Duration::from_secs(10)) {
                Ok(n) if !crate::phones::clean_name(&n).is_empty() => (Some(n), "Bluetooth remote name"),
                r => {
                    if let Err(e) = r { log(&format!("{}: no Bluetooth remote name ({e}); hcitool tries", fmt_addr(&addr))); }
                    (remote_name(&h.hci, &addr), "hcitool name")
                }
            };
            match name {
                Some(n) => h.weak_name(addr, &n, how),
                None => log(&format!("{}: no name from Bluetooth", fmt_addr(&addr))),
            }
        });
    }

    /// The station on the access point, if exactly one.
    fn only_station(&self) -> Option<[u8; 6]> {
        let first = self.hostapd("STA-FIRST")?;
        let a = parse_addr(first.lines().next()?)?;
        let next = self.hostapd(&format!("STA-NEXT {}", fmt_addr(&a).to_lowercase())).unwrap_or_default();
        if parse_addr(next.lines().next().unwrap_or("")).is_some() { return None; }
        Some(a)
    }

    /// One request on hostapd's control socket.
    fn hostapd(&self, cmd: &str) -> Option<String> {
        let _one = self.hostapd_lock.lock().unwrap_or_else(|e| e.into_inner());
        let local = format!("/tmp/run/wcp/wcpd-hostapd.{}", std::process::id());
        let _ = fs::remove_file(&local);
        let s = UnixDatagram::bind(&local).ok()?;
        let r = (|| {
            s.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
            s.connect(format!("{HOSTAPD_DIR}/{}", self.iface)).ok()?;
            s.send(cmd.as_bytes()).ok()?;
            let mut b = [0u8; 4096];
            let n = s.recv(&mut b).ok()?;
            Some(String::from_utf8_lossy(&b[..n]).into_owned())
        })();
        let _ = fs::remove_file(&local);
        log(&format!("hostapd {cmd} -> {}", r.as_deref().map(|x| x.lines().next().unwrap_or("")).unwrap_or("no answer")));
        r
    }

    /// Serve the App-Connect preload. `stop` ends the running session.
    pub fn serve(self: Arc<Self>, stop: Arc<dyn Fn(&str) + Send + Sync>) {
        let _ = fs::remove_file(UI_SOCK);
        let l = match UnixListener::bind(UI_SOCK) {
            Ok(l) => l,
            Err(e) => return log(&format!("cannot serve {UI_SOCK}: {e}")),
        };
        for c in l.incoming().flatten() {
            let (h, stop) = (self.clone(), stop.clone());
            crate::thr::spawn("ui-client", move || h.client(c, &*stop));
        }
    }

    fn client(self: &Arc<Self>, c: UnixStream, stop: &dyn Fn(&str)) {
        let _ = c.set_read_timeout(Some(Duration::from_secs(30)));
        let Ok(mut w) = c.try_clone() else { return };
        for line in BufReader::new(c).lines() {
            let Ok(line) = line else { return };
            let cmd = parse_command(&line);
            // The add-on's heartbeat: every second, so only its changes are logged (addon_beat)
            if let Some(Command::Addon { add, p115 }) = cmd {
                self.addon_beat(add, p115);
                if w.write_all(b"ok\n").is_err() { return; }
                continue;
            }
            let reply = match cmd {
                Some(Command::Addon { .. }) => "ok\n".into(),
                Some(Command::List) => self.text() + "end\n",
                Some(Command::Select(a)) => match self.select(a, stop) {
                    Ok(()) => "ok\n".into(),
                    Err(e) => format!("err {e}\n"),
                },
                Some(Command::Pair) => { self.pair(); "ok\n".into() }
                Some(Command::PairCancel) => { self.pair_cancel(); "ok\n".into() }
                Some(Command::Connect) => {
                    // After "did not answer": the iPhone's open iAP2 link is closed, so it is called (and given
                    // the Wi-Fi details) again; the safety net may restart once more
                    if self.connect_now() { stop("Try again after the iPhone did not answer"); }
                    "ok\n".into()
                }
                Some(Command::Forget(a)) => match self.forget(a, stop) {
                    Ok(()) => "ok\n".into(),
                    Err(e) => format!("err {e}\n"),
                },
                None => "err unknown request\n".into(),
            };
            log(&format!("request \"{}\" -> {}", line.trim(), reply.lines().next().unwrap_or("")));
            if w.write_all(reply.as_bytes()).is_err() { return; }
        }
    }
}

/// `hcitool name` from the radio's BlueZ 4.101, given 10 s.
fn remote_name(hci: &str, addr: &[u8; 6]) -> Option<String> {
    let mut child = Cmd::new("hcitool").args(["-i", hci, "name", &fmt_addr(addr)])
        .stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < Duration::from_secs(10) => std::thread::sleep(Duration::from_millis(200)),
            _ => { let _ = child.kill(); let _ = child.wait(); return None; }
        }
    }
    let mut out = String::new();
    std::io::Read::read_to_string(&mut child.stdout.take()?, &mut out).ok()?;
    let n = crate::phones::clean_name(out.lines().next().unwrap_or(""));
    (!n.is_empty()).then_some(n)
}

/// BlueZ 4's stored names files (`/var/lib/bluetooth/<adapter>/names`), if any.
fn bluez_names() -> Vec<String> {
    let mut v = Vec::new();
    if let Ok(rd) = fs::read_dir("/var/lib/bluetooth") {
        for e in rd.flatten().take(8) {
            if let Ok(t) = fs::read_to_string(e.path().join("names")) {
                if t.len() <= 65536 { v.push(t); }
            }
        }
    }
    v
}

#[cfg(test)]
mod gate_tests {
    use super::*;
    #[test]
    fn bluetooth_quiet_in_a_session() {
        // (start window, Add phone, known, session, quiet, strict); strict false = without the screen add-on
        // no session: page scan for known phones; discoverable in the start window, with Add phone, with no phone known
        assert_eq!(want_scan(false, false, true, false, true, false), 2);
        assert_eq!(want_scan(true, false, true, false, true, false), 3);
        assert_eq!(want_scan(true, true, true, false, true, false), 3);
        assert_eq!(want_scan(false, false, false, false, true, false), 3);
        // a session: no scans, also within the start's own window (a known phone's session ~30 s after the start)
        assert_eq!(want_scan(false, false, true, true, true, false), 0);
        assert_eq!(want_scan(true, false, true, true, true, false), 0);
        // Add phone during it: discoverable again (a second iPhone can pair); no phone known: always discoverable
        assert_eq!(want_scan(true, true, true, true, true, false), 3);
        assert_eq!(want_scan(false, false, false, true, true, false), 3);
        // wcp-btvisible (quiet off): no quiet rule
        assert_eq!(want_scan(false, false, true, true, false, false), 2);
        assert_eq!(want_scan(true, false, true, true, false, false), 3);
        // Strict (the add-on's Add phone reachable): discoverable only with Add phone open, whatever else
        for (sw, known, sess, quiet) in [(false, true, false, true), (true, true, false, true), (true, false, false, true), (false, false, false, false), (true, true, true, false)] {
            assert_eq!(want_scan(sw, false, known, sess, quiet, true), 2, "{sw} {known} {sess} {quiet}");
            assert_eq!(want_scan(sw, true, known, sess, quiet, true), 3, "{sw} {known} {sess} {quiet}");
        }
        // quiet sessions stay quiet without Add phone, also with no phone known
        assert_eq!(want_scan(true, false, true, true, true, true), 0);
        assert_eq!(want_scan(false, false, false, true, true, true), 0);
        assert_eq!(want_scan(false, true, false, true, true, true), 3);
        assert!(scan_text(0).starts_with("off") && scan_text(2).starts_with("page scan only") && scan_text(3).starts_with("page and inquiry"));
    }
    #[test]
    fn radio_fail_left_counts_down() {
        let t = Instant::now();
        let s = |n: u64| Duration::from_millis(n);
        // no failure: nothing; blocked: the seconds left (rounded up); over: nothing
        assert_eq!(radio_fail_left(t, None), None);
        assert_eq!(radio_fail_left(t, Some(t + s(119_200))), Some(120));
        assert_eq!(radio_fail_left(t + s(119_000), Some(t + s(120_000))), Some(1));
        assert_eq!(radio_fail_left(t + s(120_000), Some(t + s(120_000))), None);
        assert_eq!(radio_fail_left(t + s(130_000), Some(t + s(120_000))), None);
    }
    #[test]
    fn failed_shown_then_try_again_clears() {
        // the globals as vmf.rs and `connect` use them (only this test touches them)
        let t = Instant::now();
        radio_failed(t + Duration::from_secs(120));
        assert!(radio_fail_left(Instant::now(), *RADIO_FAIL.lock().unwrap()).is_some(), "failed shown while blocked");
        assert!(!take_radio_retry(), "no retry asked yet");
        // "Try again": the block goes and the translator is asked once
        assert!(radio_try_again() && !radio_try_again());
        assert_eq!(radio_fail_left(Instant::now(), *RADIO_FAIL.lock().unwrap()), None, "gone after Try again");
        assert!(take_radio_retry() && !take_radio_retry(), "taken once");
        radio_failed(t + Duration::from_secs(120));
        radio_ok();
        assert_eq!(*RADIO_FAIL.lock().unwrap(), None, "a start that went through clears it");
    }
    #[test]
    fn pairing_then_fresh_window() {
        let t = Instant::now();
        let s = |n: u64| Duration::from_millis(n);
        // nothing known: ordinary dialling
        assert_eq!(gate_at(t, None, None), Gate::Normal);
        // a pairing asked 2 s ago, no key yet: wait
        assert!(matches!(gate_at(t + s(2000), Some(t), None), Gate::Pairing(_)));
        // asked long ago, no key came: given up, ordinary again
        assert_eq!(gate_at(t + s(11000), Some(t), None), Gate::Normal);
        // key stored at 2 s: settle until 3 s, then fresh until 23 s, then ordinary
        let f = Some((t + s(3000), t + s(23000)));
        assert!(matches!(gate_at(t + s(2100), Some(t), f), Gate::Settle(_)));
        assert_eq!(gate_at(t + s(3000), Some(t), f), Gate::Fresh(20));
        assert_eq!(gate_at(t + s(22500), Some(t), f), Gate::Fresh(0));
        assert_eq!(gate_at(t + s(23000), Some(t), f), Gate::Normal);
        // the iPhone asks again (re-pairing) inside the window: wait for that pairing first
        assert!(matches!(gate_at(t + s(10000), Some(t + s(9000)), f), Gate::Pairing(_)));
    }
}
