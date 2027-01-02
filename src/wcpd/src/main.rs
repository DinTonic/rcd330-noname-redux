//! wcpd - wireless CarPlay accessory daemon. Hardware-unverified candidate; see the project README. Based on mofman's wcp (https://github.com/mofman/vw-rcd330-desay-b-version-air, GPL-3.0); modified for the RCD 330 Noname.

// Every log line, ours and the reused carplayd modules' (declared below, so they see this macro instead of
// std's), starts with the uptime in seconds, as wcp-init's and the CarPlay hook's lines do. Lines up the
// three logs against the kernel log when reading a run from the radio.
macro_rules! println {
    () => { $crate::stamped(String::new()) };
    ($($arg:tt)*) => { $crate::stamped(format!($($arg)*)) };
}
pub(crate) fn stamped(line: String) {
    use std::io::Write;
    let up = std::fs::read_to_string("/proc/uptime").unwrap_or_default();
    let up = up.split_whitespace().next().unwrap_or("?");
    let _ = writeln!(std::io::stdout().lock(), "[{up}] {line}");
}

mod airplay;
mod bt;
mod carname;
mod chipecho;
mod control;
mod gz;
mod hap;
mod hci;
mod logserve;
mod mfi;
mod nav;
mod neigh;
mod netwatch;
mod phones;
mod power;
mod probe;
mod proto;
mod nowplaying;
mod calls;
mod routeinfo;
mod session;
mod sigdiag;
mod thr;
mod translate;
mod ui;

// Bluetooth modules reused unchanged from the pinned public-domain carplayd checkout.
#[allow(dead_code)]
#[path = "../../../carplayd/rust/carplayd/crates/wireless/src/bt_bringup.rs"]
mod bt_bringup;
#[allow(dead_code)]
#[path = "../../../carplayd/rust/carplayd/crates/wireless/src/rfcomm.rs"]
mod rfcomm;
#[allow(dead_code)]
#[path = "../../../carplayd/rust/carplayd/crates/wireless/src/sdp_server.rs"]
mod sdp_server;
#[allow(dead_code)]
mod ssp_agent; // our copy (src/wcp/src/ssp_agent.rs): numeric comparison and registered UUIDs

use control::Control;
use proto::Ap;
use session::{Config, FdTransport, Session};
use std::collections::HashMap;
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixListener;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const CONTROL_SOCK: &str = "/tmp/run/wcp/carplay.sock";
const TO_IAP: &str = "/tmp/run/wcp/pipe_wifiToiap";
const FROM_IAP: &str = "/tmp/run/wcp/pipe_iapTowifi";
const RFCOMM_CHANNEL: u8 = 1;
const BT_RELEASE_AFTER: Duration = Duration::from_secs(8);

/// Wait before the next try to open iAP2 to the known phone (15 s is too long). In the first
/// 2 minutes after the start (the driver just got in): 1, 2, 3 s, then every 3 s. Later (a phone that is away
/// is not paged constantly): 2, 4, 8 s, then every 10 s. `failures` 0 = the last try opened (session ended).
fn reconnect_delay(failures: usize, since_start: Duration) -> Duration {
    let early = since_start < Duration::from_secs(120);
    Duration::from_secs(match (early, failures) {
        (true, 0) => 3, (true, 1) => 1, (true, 2) => 2, (true, _) => 3,
        (false, 0) => 10, (false, 1) => 2, (false, 2) => 4, (false, 3) => 8, (false, _) => 10,
    })
}

fn log(m: &str) {
    println!("[wcpd] {m}");
}

fn read_env(path: &str) -> HashMap<String, String> {
    let mut m = HashMap::new();
    for l in fs::read_to_string(path).unwrap_or_default().lines() {
        if let Some((k, v)) = l.split_once('=') {
            m.insert(k.trim().to_string(), v.trim().trim_matches('"').to_string());
        }
    }
    m
}

/// Settings that some parts of wcpd read from the process environment only (std::env), while run.sh writes
/// them into ap.env (the file): copied from the file into the environment at the start (a value already in the
/// environment wins). Every key such a part reads must be listed here, or e.g.
/// the card switch wcp-btvisible (WCP_BTQUIET=0) would never reach ui.rs. The source scan in the tests keeps this list
/// complete.
const ENV_FROM_FILE: [&str; 8] = ["WCP_ADDONLY", "WCP_MDNS_JOIN", "WCP_BTQUIET", "WCP_HITCHLOG", "WCP_PIN", "WCP_CRYPTO", "WCP_NAME_LIVE", "WCP_VIDEOCLIPS"];
/// Read from the process environment only, on purpose: never in ap.env (other modes, tests, or set on run.sh's
/// command line: WCP_BENCH).
#[cfg(test)]
const ENV_ONLY: [&str; 10] = ["WCP_AIRPLAY_FILE", "WCP_AIRPLAY", "WCP_VMF_HELPER", "WCP_POWER_FILE", "WCP_STANDBY_KEEP", "WCP_STATE_DIR",
    "WCP_LOAD_ROOT", "WCP_LOGSERVE_TEST_ADDR", "WCP_EARLY_FILE", "WCP_BENCH"];

/// The (key, value) pairs to put into the environment: listed keys found in the file and not already set.
fn env_from_file(file: &HashMap<String, String>, set: impl Fn(&str) -> bool) -> Vec<(&'static str, String)> {
    ENV_FROM_FILE.iter().filter_map(|k| file.get(*k).filter(|_| !set(k)).map(|v| (*k, v.clone()))).collect()
}

fn parse_mac(s: &str) -> Option<[u8; 6]> {
    let v: Vec<u8> = s.trim().split(':').filter_map(|x| u8::from_str_radix(x, 16).ok()).collect();
    v.try_into().ok()
}

/// Link-local IPv6 addresses of `iface` from /proc/net/if_inet6, when IPv6 is loaded.
fn link_local(table: &str, iface: &str) -> Vec<String> {
    table.lines().filter_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        if f.len() < 6 || f[5] != iface || f[3] != "20" || f[0].len() != 32 {
            return None;
        }
        let groups: Vec<&str> = (0..8).map(|i| &f[0][i * 4..i * 4 + 4]).collect();
        Some(groups.join(":"))
    }).collect()
}

/// The listen test's AirPlay profile: the file named by WCP_AIRPLAY_FILE (copied from the SD card's
/// wcp-airplay.txt by run.sh), else the text of WCP_AIRPLAY (e.g. `appletv`), else the default preset.
/// Only the first 4 KiB of the file are read; anything not understood falls back (airplay::parse).
fn airplay_profile(file: Option<&str>, text: Option<&str>) -> (airplay::Profile, String, Vec<String>) {
    use std::io::Read;
    let mut notes = Vec::new();
    if let Some(f) = file.filter(|f| !f.is_empty()) {
        let mut b = Vec::new();
        match File::open(f).and_then(|h| h.take(4096).read_to_end(&mut b)) {
            Ok(_) => return (airplay::parse(&String::from_utf8_lossy(&b), &mut notes), format!("file {f}"), notes),
            Err(e) => notes.push(format!("cannot read {f}: {e}")),
        }
    }
    if let Some(t) = text.filter(|t| !t.is_empty()) {
        return (airplay::parse(t, &mut notes), "WCP_AIRPLAY".into(), notes);
    }
    (airplay::parse("", &mut notes), "default".into(), notes)
}

fn mkfifo(path: &str) {
    let c = CString::new(path).unwrap();
    unsafe { libc::mkfifo(c.as_ptr(), 0o660) };
}

/// Opened read-write so neither side blocks waiting for the stock AirPlay thread.
fn open_fifo(path: &str) -> std::io::Result<File> {
    OpenOptions::new().read(true).write(true).open(path)
}

fn tunnel(ctl: Control, cfg: Arc<Config>, stop: Arc<AtomicBool>) {
    crate::thr::spawn("iap-tunnel", move || {
        let r = open_fifo(TO_IAP).and_then(|r| Ok((r, open_fifo(FROM_IAP)?)));
        let (r, w) = match r {
            Ok(x) => x,
            Err(e) => return log(&format!("iAP FIFO open failed: {e}")),
        };
        log("Wi-Fi iAP tunnel started");
        let mut t = FdTransport { r, w };
        let mut p = ctl;
        if let Err(e) = Session::new(&mut t, &mut p, &cfg).in_airplay_tunnel().run(&stop) {
            log(&format!("Wi-Fi iAP tunnel error: {e}"));
        }
        log("Wi-Fi iAP tunnel ended");
    });
}

struct Shared {
    ctl: Control,
    cfg: Arc<Config>,
    airplay: Arc<AtomicBool>,
    bt_stop: Arc<AtomicBool>,
    bt_busy: Arc<AtomicBool>,
    hub: Arc<ui::Hub>,
    /// Wcp-btdrop (WCP_BTDROP=1): Bluetooth dropped after the iPhone's disableBluetooth (bt_drop).
    btdrop: bool,
    /// Set while Bluetooth is dropped for a wireless session: our calls leave the iPhone alone until it ends.
    bt_dropped: Arc<AtomicBool>,
    /// Counts drops, so only the newest drop's watcher acts.
    bt_drop_gen: AtomicU64,
    /// The phone on the current Bluetooth iAP2 link.
    bt_phone: Mutex<Option<[u8; 6]>>,
    hci_index: u16,
}

fn serve(mut t: FdTransport, s: &Shared) {
    s.bt_stop.store(false, Ordering::Relaxed);
    let mut p = s.ctl.clone();
    let mut session = Session::new(&mut t, &mut p, &s.cfg);
    if routeinfo::mode() == routeinfo::Mode::Bluetooth {
        session = session.with_guidance();
    }
    if let Err(e) = session.run(&s.bt_stop) {
        log(&format!("session error: {e}"));
    }
    let started = session.carplay_started;
    drop(session);
    // After 0x4301 the phone may leave Bluetooth before it has joined the access point.
    if started {
        for _ in 0..60 {
            if s.airplay.load(Ordering::Relaxed) {
                return;
            }
            // The wake-up's new call (wake_redial) closes this link: no 30 s wait for a session then
            if s.bt_stop.load(Ordering::Relaxed) {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }
    if !s.airplay.load(Ordering::Relaxed) {
        let _ = s.ctl.request("stop");
    }
}

/// Follow the AirPlay session: run iAP2 inside it, then release the Bluetooth iAP2 link.
fn follow_airplay(events: std::sync::mpsc::Receiver<bool>, s: Arc<Shared>) {
    let mut stop = Arc::new(AtomicBool::new(true));
    for on in events {
        stop.store(true, Ordering::Relaxed);
        s.airplay.store(on, Ordering::Relaxed);
        if on { s.hub.session_started(); } else { s.hub.session_ended(s.bt_busy.load(Ordering::Relaxed)); }
        if on {
            stop = Arc::new(AtomicBool::new(false));
            tunnel(s.ctl.clone(), s.cfg.clone(), stop.clone());
            let (bt, session) = (s.bt_stop.clone(), s.airplay.clone());
            crate::thr::spawn("airplay-follow", move || {
                std::thread::sleep(BT_RELEASE_AFTER);
                if session.load(Ordering::Relaxed) {
                    log("releasing Bluetooth iAP2 link");
                    bt.store(true, Ordering::Relaxed);
                }
            });
        } else {
            let _ = s.ctl.request("stop");
        }
    }
}

/// (wcp-btdrop) The iPhone said its wireless session runs and asked the car to drop Bluetooth (disableBluetooth;
/// Apple's rule, the commercial dongles do it). Our iAP2 link to it is closed (through bt_stop, like the wake's new
/// call), then its Bluetooth connection (mgmt Disconnect). The adapter stays up with page scan on. No calls of ours to the iPhone while the session runs;
/// once it has ended (not in standby: then the wake's new call, wake_redial, clears it) they go again at once.
fn bt_drop(s: &Arc<Shared>, conn: u64, device: Option<String>) {
    let ours = *s.bt_phone.lock().unwrap_or_else(|e| e.into_inner());
    let asked = device.as_deref().and_then(phones::parse_addr);
    let fmt = |a: Option<[u8; 6]>| a.map(|a| phones::fmt_addr(&a)).unwrap_or_else(|| "?".into());
    if let (Some(a), Some(o)) = (asked, ours) {
        if a != o {
            log(&format!("(wcp-btdrop) disableBluetooth names {} but our iAP2 link is to {}: nothing dropped", fmt(Some(a)), fmt(Some(o))));
            return;
        }
    }
    let phone = ours.or(asked);
    let gen = s.bt_drop_gen.fetch_add(1, Ordering::SeqCst) + 1;
    s.bt_dropped.store(true, Ordering::SeqCst);
    s.hub.set_state(phones::State::Connected, None);
    let t = std::time::Instant::now();
    if s.bt_busy.load(Ordering::Relaxed) {
        log(&format!("(wcp-btdrop) wireless session {conn}: disableBluetooth from {}: closing our iAP2 link", fmt(phone)));
        s.bt_stop.store(true, Ordering::Relaxed);
        while s.bt_busy.load(Ordering::Relaxed) && t.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(50));
        }
        if s.bt_busy.load(Ordering::Relaxed) {
            log("(wcp-btdrop) the iAP2 link did not close within 3 s");
        }
    } else {
        log(&format!("(wcp-btdrop) wireless session {conn}: disableBluetooth from {}: no iAP2 link open", fmt(phone)));
    }
    match phone {
        Some(p) => log(&format!("(wcp-btdrop) Bluetooth connection to {}: {} ({} ms after disableBluetooth); the adapter stays on",
            fmt(Some(p)), bt::disconnect(s.hci_index, &p), t.elapsed().as_millis())),
        None => log("(wcp-btdrop) no phone address known: no Bluetooth connection dropped"),
    }
    // Until the wireless session is over: it ended (none for 3 s; up to 30 s for this one to show), not in standby
    // (the wake's new call takes over), wcpd stopping, or a newer drop.
    let mut seen = false;
    let mut idle = 0u32;
    loop {
        std::thread::sleep(Duration::from_millis(500));
        if s.bt_drop_gen.load(Ordering::SeqCst) != gen || !s.bt_dropped.load(Ordering::SeqCst) || translate::STOPPING.load(Ordering::SeqCst) {
            return;
        }
        if translate::STANDBY.load(Ordering::SeqCst) {
            idle = 0;
            continue;
        }
        if translate::active_session().is_some() {
            seen = true;
            idle = 0;
            continue;
        }
        idle += 1;
        if (seen && idle >= 6) || (!seen && t.elapsed() > Duration::from_secs(30)) {
            break;
        }
    }
    if s.bt_drop_gen.load(Ordering::SeqCst) != gen || !s.bt_dropped.swap(false, Ordering::SeqCst) {
        return;
    }
    log(&format!("(wcp-btdrop) {}: our calls to the iPhone go again",
        if seen { "the wireless session has ended" } else { "no wireless session within 30 s of disableBluetooth" }));
    if !s.bt_busy.load(Ordering::Relaxed) {
        s.hub.set_state(phones::State::Idle, None);
    }
    s.hub.wake_up();
}

/// Bring-up tries: on the radio the first HCIDEVUP right after the firmware load fails with EINTR
/// (seen in every test; 1 s later it does not happen); so it is retried instead of ending wcpd.
const BT_UP_TRIES: u32 = 10;
const BT_UP_GAP: Duration = Duration::from_millis(500);

/// The radio woke up (power.rs `on_wake`). A session kept through the standby: nothing to do, but it is
/// watched for 5 s (the radio may still end it). No session (or it ended): the iPhone is called again at once, as
/// at a start, instead of a restart of Wi-Fi and Bluetooth (run.sh still does that restart if no session
/// has come about 10 s after the wake). A Bluetooth iAP2 link the iPhone kept open is closed first: over it the
/// iPhone never starts a new session by itself (seen on the radio, a 3 s off/on).
fn wake_redial(s: &Shared) {
    // The translator's own session counts (`airplay` is only set by the hook mode, never in translator mode).
    // Without this, at a wake with the session kept wcpd would close the iPhone's Bluetooth link and call it again.
    let running = || s.airplay.load(Ordering::Relaxed) || translate::active_session().is_some();
    let t = std::time::Instant::now();
    while running() && t.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(100));
    }
    if running() {
        log("wake: the wireless session kept through the standby is still running 5 s after the wake");
        return;
    }
    if s.bt_dropped.swap(false, Ordering::SeqCst) {
        log("wake: Bluetooth was dropped for the wireless session (wcp-btdrop) and that session has ended: our calls may go again");
    }
    // No session after the wake: the Bluetooth scans as without one (a missed session end must not leave the
    // car unreachable)
    s.hub.session_ended_if_quiet();
    if s.bt_busy.load(Ordering::Relaxed) {
        log("wake: no wireless session, but the iPhone's Bluetooth iAP2 link is still open: closing it to call again");
        s.bt_stop.store(true, Ordering::Relaxed);
        let t2 = std::time::Instant::now();
        while s.bt_busy.load(Ordering::Relaxed) && t2.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(50));
        }
        if s.bt_busy.load(Ordering::Relaxed) {
            log("wake: the Bluetooth iAP2 link did not close within 3 s");
        }
    }
    log(&format!("wake: no wireless session: calling the iPhone again now ({} ms after the wake)", t.elapsed().as_millis()));
    s.hub.fresh_attempt("the radio woke up");
    s.hub.new_attempt("the radio woke up");
    s.hub.wake_up();
}

fn bluetooth(s: Arc<Shared>, hci: String, hci_index: u16, name: String, discoverable: u64) {
    {
        let s2 = s.clone();
        power::on_wake(move || wake_redial(&s2));
    }
    let mut tries = 0;
    // The scans the rule wants now (with the screen add-on's Add phone: page scan only, not discoverable)
    let first_scan = s.hub.bringup_scan();
    loop {
        tries += 1;
        let step = hci::up(hci_index).map_err(|e| ("up (HCIDEVUP)", e))
            .and_then(|_| hci::scan_mode(hci_index, first_scan).map_err(|e| ("scan setting", e)));
        let step = step.map_err(|(what, e)| {
            // Right away, before anything else can change it: what was pending for this thread
            let sig = sigdiag::thread_signals();
            log(&format!("Bluetooth bring-up try {tries}: {what} failed at up={}: {e}", sigdiag::uptime()));
            log(&format!("  {sig}"));
            if tries == 1 || tries >= BT_UP_TRIES { // the kernel log: first and last try only
                for l in sigdiag::kernel_tail(15) { log(&format!("  kernel: {l}")); }
            }
            e
        });
        match step {
            Ok(()) => {
                if tries > 1 { log(&format!("Bluetooth up after {tries} tries")); }
                break;
            }
            Err(e) if tries < BT_UP_TRIES && !STOP_SIGNAL.load(Ordering::SeqCst) => {
                // The first retry after 100 ms (on the radio try 1 is always EINTR, try 2 fine), then BT_UP_GAP
                let gap = if tries == 1 { Duration::from_millis(100) } else { BT_UP_GAP };
                log(&format!("Bluetooth bring-up try {tries} of {BT_UP_TRIES} failed: {e}; again in {} ms", gap.as_millis()));
                std::thread::sleep(gap);
            }
            Err(e) => {
                log(&format!("Bluetooth bring-up failed after {tries} tries: {e}"));
                std::process::exit(4);
            }
        }
    }
    let hub = s.hub.clone();
    if let Err(e) = bt::keep_link_keys(hci_index, move |a| hub.paired(a)) {
        log(&format!("pairing storage unavailable: {e}"));
    }
    static NEVER: AtomicBool = AtomicBool::new(false);
    let name_at_start = name.clone();
    crate::thr::spawn("bt-ready", move || {
        let ready = move || {
            // The car's name now (it may have changed since the start)
            let advertised = carname::wanted_or(&name_at_start);
            match hci::advertise(hci_index, &advertised, &bt_bringup::eir_bytes(&advertised)) {
                Ok(()) => carname::sent(carname::Out::Bluetooth, &advertised),
                Err(e) => log(&format!("cannot set the name: {e}")),
            }
            // From here a new name in our store (/pss2/wcp/carname) renames the dongle's Bluetooth live
            carname::on_bluetooth(Box::new(move |n| match hci::set_name(hci_index, n, &bt_bringup::eir_bytes(n)) {
                Ok(()) => true,
                Err(e) => { log(&format!("Bluetooth rename failed: {e}")); false }
            }));
        };
        if let Err(e) = ssp_agent::run(hci_index, &NEVER, ready) { log(&format!("pairing agent exited: {e}")); }
    });
    crate::thr::spawn("sdp", || {
        if let Err(e) = sdp_server::run(RFCOMM_CHANNEL, &NEVER) { log(&format!("SDP server exited: {e}")); }
    });
    {
        // Our name store (/pss2/wcp/carname) looked at every 2 s; connections take a new one only while none runs
        let (busy, airplay) = (s.bt_busy.clone(), s.airplay.clone());
        let live = std::env::var("WCP_NAME_LIVE").map_or(true, |v| v.trim() != "0");
        carname::start(move || !busy.load(Ordering::Relaxed) && !airplay.load(Ordering::Relaxed) && translate::active_session().is_none(), live);
    }
    log(&format!("discoverable as {name}{}", if first_scan == 3 { "" } else { " only while Add phone is open (the screen add-on runs)" }));
    // Pairing is automatic, so stop being discoverable once a phone is known and time has passed. (The
    // screen's pair_left counts this window down too; a `pair` or `pair-cancel` from the screen replaces it.)
    s.hub.visible(discoverable, false);

    let (tx, rx) = channel::<File>();
    let busy = s.bt_busy.clone();
    let accepted = tx.clone();
    crate::thr::spawn("rfcomm", move || loop {
        match rfcomm::accept_one(RFCOMM_CHANNEL, &NEVER) {
            Ok(Some(f)) => {
                log(&format!("the phone {} opened iAP2 to us (RFCOMM channel {RFCOMM_CHANNEL})",
                    bt::peer_of(&f).map(|a| phones::fmt_addr(&a)).unwrap_or_else(|| "?".into())));
                let _ = accepted.send(f);
            }
            Ok(None) => return,
            Err(e) => {
                log(&format!("RFCOMM accept failed: {e}"));
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    });
    {
        let (busy, airplay, hub, dropped) = (busy.clone(), s.airplay.clone(), s.hub.clone(), s.bt_dropped.clone());
        // Try the known phones at once, most recently used first (only the chosen one after a switch), then
        // back off. A first try only after 15 s put most of the start-up time (Bluetooth up to RFCOMM open)
        // into this wait. A switch on the App-Connect screen cuts the wait short.
        crate::thr::spawn("bt-dial", move || {
            let started = std::time::Instant::now();
            let mut failures = 0usize;
            let mut waited_pairing = false;
            loop {
                // Never dial while the iPhone is still pairing, and dial every second for 20 s once a new
                // pairing is stored (seen on the radio: a dial 0.1 s after the key was refused, then 15 s of nothing).
                // (fresh: the iPhone may sit "loading" waiting for this call right after a pairing; seen: the
                // first call 0.13 s after the new key was refused, the next came 8.5 s later and found the radio dropped)
                let fresh = match ui::gate() {
                    ui::Gate::Pairing(d) => {
                        if !waited_pairing { log("pairing in progress: iAP2 waits until it is stored"); waited_pairing = true; }
                        hub.sleep(d);
                        continue;
                    }
                    ui::Gate::Settle(d) => { hub.sleep(d); continue; }
                    ui::Gate::Fresh(left) => Some(left),
                    ui::Gate::Normal => None,
                };
                waited_pairing = false;
                // "Try again now" on the screen: the back-off starts from the beginning
                if hub.take_retry() { failures = 0; }
                let phones = hub.candidates();
                // (wcp-btdrop) no calls while Bluetooth is dropped for a running wireless session
                if !busy.load(Ordering::Relaxed) && !airplay.load(Ordering::Relaxed) && !dropped.load(Ordering::SeqCst) && !phones.is_empty() {
                    let mut opened = false;
                    for phone in phones {
                        if busy.load(Ordering::Relaxed) || airplay.load(Ordering::Relaxed) { opened = true; break; }
                        let t0 = std::time::Instant::now();
                        log(&format!("calling known phone {} (try {}{})", phones::fmt_addr(&phone), failures + 1,
                            fresh.map(|l| format!("; new pairing, {l} s of fast tries left")).unwrap_or_default()));
                        ui::set_dialing(true);
                        hub.dialing(phone);
                        let r = bt::connect_phone(phone);
                        ui::set_dialing(false);
                        match r {
                            Ok(f) => {
                                log(&format!("opened iAP2 to known phone {}{}", phones::fmt_addr(&phone),
                                    if fresh.is_some() { " (after a new pairing)" } else { "" }));
                                let _ = tx.send(f);
                                opened = true;
                                break;
                            }
                            Err(e) => log(&format!("known phone {} not reachable: {e} (after {} ms)", phones::fmt_addr(&phone), t0.elapsed().as_millis())),
                        }
                    }
                    failures = if opened { 0 } else { failures + 1 };
                    if !opened { hub.dial_failed(); }
                }
                hub.sleep(if fresh.is_some() && failures > 0 { Duration::from_secs(1) } else { reconnect_delay(failures, started.elapsed()) });
            }
        });
    }
    for f in rx {
        let Ok(w) = f.try_clone() else { continue };
        if let Some(phone) = bt::peer_of(&f) {
            if !s.hub.allowed(&phone) {
                log(&format!("{} refused: another phone was chosen on the screen", phones::fmt_addr(&phone)));
                continue;
            }
            bt::save_phone(phone);
            s.hub.phone_connected(phone);
            translate::vmf::note_bt_phone(phone); // its Bluetooth address = its serial for the radio's phone list
        }
        *s.bt_phone.lock().unwrap_or_else(|e| e.into_inner()) = bt::peer_of(&f);
        if s.bt_dropped.load(Ordering::SeqCst) {
            log("(wcp-btdrop) the phone opened Bluetooth iAP2 again while Bluetooth is dropped for its wireless session: served as usual");
        }
        busy.store(true, Ordering::Relaxed);
        log("phone connected over RFCOMM");
        serve(FdTransport { r: f, w }, &s);
        log("RFCOMM session ended");
        busy.store(false, Ordering::Relaxed);
        // A link we dropped for a running wireless session (wcp-btdrop) leaves the phone shown as connected
        s.hub.bt_ended(s.airplay.load(Ordering::Relaxed) || s.bt_dropped.load(Ordering::SeqCst));
    }
}

/// Set by the TERM/INT handler (async-signal-safe: one atomic store); the watcher thread does the rest.
static STOP_SIGNAL: AtomicBool = AtomicBool::new(false);

extern "C" fn on_stop_signal(signo: libc::c_int) {
    sigdiag::LAST_STOP_SIGNO.store(signo, Ordering::SeqCst);
    STOP_SIGNAL.store(true, Ordering::SeqCst);
}

/// TERM (run.sh at the end of a test) and INT: a running wireless session ends the normal way (TEARDOWN to carplayd,
/// then the radio's end messages; translate::stop, up to 8 s), then wcpd exits 0. Modes without the translator just
/// exit. INT stays ignored if wcpd was started with it ignored (a background job of a non-interactive shell).
fn install_stop_handler() {
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_stop_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
        sa.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut sa.sa_mask);
        libc::sigaction(libc::SIGTERM, &sa, std::ptr::null_mut());
        let mut old: libc::sigaction = std::mem::zeroed();
        if libc::sigaction(libc::SIGINT, std::ptr::null(), &mut old) == 0 && old.sa_sigaction != libc::SIG_IGN {
            libc::sigaction(libc::SIGINT, &sa, std::ptr::null_mut());
        }
    }
    crate::thr::spawn("stopwatch", || {
        while !STOP_SIGNAL.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(100));
        }
        log("stop signal: ending");
        translate::stop(Duration::from_secs(8));
        log("stopped");
        std::process::exit(0);
    });
}

fn main() {
    let path = std::env::args().nth(1).unwrap_or_else(|| "/tmp/run/wcp/ap.env".into());
    // `wcpd --logserve <mark> <source>...`: the log page on the car's Wi-Fi (logserve.rs), its own process that
    // run.sh starts and stops with the access point. Before the stop handler: TERM simply ends it.
    // `wcpd --gzip`: standard input to a .gz on standard output (gz.rs; run.sh's log history)
    if path == "--gzip" {
        std::process::exit(gz::main());
    }
    // `wcpd --neigh-set <iface> <address> <mac>`: one neighbour entry by hand; `--neigh-watch <iface> [port]`:
    // the SYN learner alone (neigh.rs)
    // `wcpd --forget-files <dir> <AA:BB:CC:DD:EE:FF>`: the screen's Forget while wcpd is not running (run.sh;
    // bt::forget_files): one line, exit 0 done (or nothing to do), 1 refused or failed, 2 bad arguments
    if path == "--forget-files" {
        let a: Vec<String> = std::env::args().skip(2).collect();
        let (Some(dir), Some(addr)) = (a.first(), a.get(1).and_then(|s| phones::parse_addr(s))) else {
            println!("usage: wcpd --forget-files <dir> <AA:BB:CC:DD:EE:FF>");
            std::process::exit(2)
        };
        match bt::forget_files(dir, &addr) {
            Ok(m) => { println!("{m}"); std::process::exit(0) }
            Err(m) => { println!("{m}"); std::process::exit(1) }
        }
    }
    if path == "--neigh-set" {
        let a: Vec<String> = std::env::args().skip(2).collect();
        std::process::exit(neigh::cli(&a));
    }
    if path == "--neigh-watch" {
        let a: Vec<String> = std::env::args().skip(2).collect();
        neigh::watch_cli(&a);
    }
    if path == "--logserve" {
        let a: Vec<String> = std::env::args().skip(2).collect();
        std::process::exit(logserve::main(&a));
    }
    // `wcpd --nav-replay <helper> <file>`: recorded directions of an iPhone (nav/live.rs); never part of a normal start
    if path == "--nav-replay" {
        let a: Vec<String> = std::env::args().skip(2).collect();
        std::process::exit(nav::live::replay(&a));
    }
    // `wcpd --nav-demo [helper]`: a made-up route on the instrument cluster (nav/demo.rs); never part of a normal start
    if path == "--nav-demo" {
        let a: Vec<String> = std::env::args().skip(2).collect();
        std::process::exit(nav::demo::main(&a));
    }
    install_stop_handler();
    // `wcpd --listen-only <iface> <log>`: only the Wi-Fi listener (pairing test without Bluetooth).
    // The profile comes from the environment: WCP_AIRPLAY_FILE=<file> or WCP_AIRPLAY=<preset>.
    if path == "--listen-only" {
        let a: Vec<String> = std::env::args().collect();
        let iface = a.get(2).cloned().unwrap_or_else(|| "wlan0".into());
        let (file, text) = (std::env::var("WCP_AIRPLAY_FILE").ok(), std::env::var("WCP_AIRPLAY").ok());
        let (profile, from, notes) = airplay_profile(file.as_deref(), text.as_deref());
        let p = probe::start(&iface, "RCD330 AIR", "192.168.43.1", &profile, &from, &notes, true, a.get(3).map(String::as_str).unwrap_or("/tmp/run/wcp/probe.log"));
        println!("listening, profile {}, pk {}", profile.describe(), p.info.public_key);
        loop {
            std::thread::sleep(std::time::Duration::from_secs(3600));
        }
    }
    // `wcpd --power-watch <state file> [helper]`: the radio's power state (standby) for run.sh (power.rs); runs until
    // killed. The helper defaults to WCP_VMF_HELPER, else /opt/wcp/wcp-vmf.
    if path == "--power-watch" {
        let a: Vec<String> = std::env::args().collect();
        let file = a.get(2).cloned().unwrap_or_else(|| "/tmp/wcp/power".into());
        let helper = a.get(3).cloned().or_else(|| std::env::var("WCP_VMF_HELPER").ok()).unwrap_or_else(|| "/opt/wcp/wcp-vmf".into());
        power::watch(file.into(), helper);
    }
    // `wcpd --hci-down <hciN>`: switch the Bluetooth adapter off (run.sh, after the standby grace time). wcpd's own
    // start switches it on again.
    if path == "--hci-down" {
        let a: Vec<String> = std::env::args().collect();
        let hci = a.get(2).cloned().unwrap_or_else(|| "hci0".into());
        let idx: u16 = hci.trim_start_matches("hci").parse().unwrap_or(0);
        match hci::down(idx) {
            Ok(()) => { println!("{hci} down"); std::process::exit(0) }
            Err(e) => { println!("{hci} down failed: {e}"); std::process::exit(1) }
        }
    }
    // `wcpd --translate <iface> <log>`: the translator only (wireless iPhone <-> the radio's carplayd), no
    // Bluetooth. Same profile choice as --listen-only; radio address etc. from the environment
    // (translate::Config::from_env, docs/translator.md).
    if path == "--translate" {
        let a: Vec<String> = std::env::args().collect();
        let iface = a.get(2).cloned().unwrap_or_else(|| "wlan0".into());
        let (file, text) = (std::env::var("WCP_AIRPLAY_FILE").ok(), std::env::var("WCP_AIRPLAY").ok());
        let (profile, from, notes) = airplay_profile(file.as_deref(), text.as_deref());
        let desc = profile.describe();
        match translate::start(translate::Config::from_env(&iface), profile, &from, &notes, a.get(3).map(String::as_str).unwrap_or("/tmp/run/wcp/translate.log")) {
            Ok(i) => {
                println!("translating on port {}, profile {desc}, pk {}", i.port, i.public_key);
                if let Some(f) = std::env::var("WCP_POWER_FILE").ok().filter(|f| !f.is_empty()) {
                    power::follow(f.into(), power::keep_from(std::env::var("WCP_STANDBY_KEEP").ok().as_deref()));
                }
            }
            Err(e) => {
                println!("translator cannot start: {e}");
                std::process::exit(2);
            }
        }
        loop {
            std::thread::sleep(std::time::Duration::from_secs(3600));
        }
    }
    // `wcpd --codec-bench <dir> [seconds] [job]`: CPU cost of the audio decoders and the microphone encoder
    // (translate/codec.rs bench; only in a wcpd built with `--features codecs`).
    if path == "--codec-bench" {
        let a: Vec<String> = std::env::args().collect();
        let secs = a.get(3).and_then(|s| s.parse().ok()).filter(|s| (1..=600).contains(s)).unwrap_or(20);
        match translate::codec::bench(a.get(2).map(String::as_str).unwrap_or("."), secs, a.get(4).map(String::as_str)) {
            Ok(l) => {
                for x in l {
                    println!("{x}");
                }
                std::process::exit(0)
            }
            Err(e) => {
                println!("codec bench: {e}");
                std::process::exit(2)
            }
        }
    }
    // `wcpd --bench-rewrap [frames] [bytes]`: CPU time per video frame of the screen re-wrap (translate/media.rs).
    if path == "--bench-rewrap" {
        let a: Vec<String> = std::env::args().collect();
        let frames = a.get(2).and_then(|s| s.parse().ok()).filter(|n| (1..=100_000).contains(n)).unwrap_or(300);
        let bytes = a.get(3).and_then(|s| s.parse().ok()).filter(|n| (16..=1 << 20).contains(n)).unwrap_or(8192);
        for l in translate::media::bench_rewrap(frames, bytes) {
            println!("{l}");
        }
        std::process::exit(0)
    }
    // `wcpd --mfi-test`: read the Apple chip's certificate and sign a dummy challenge, then exit.
    if path == "--mfi-test" {
        match mfi::certificate() {
            Ok(c) => println!("chip certificate: {} bytes", c.len()),
            Err(e) => println!("chip certificate failed: {e}"),
        }
        match mfi::sign(&[0x5a; 20]) {
            Ok(x) => println!("chip signature: {} bytes", x.len()),
            Err(e) => println!("chip signature failed: {e}"),
        }
        return;
    }
    let e = read_env(&path);
    // The settings file's switches read from the process environment by later parts (ui.rs, probe.rs): run.sh
    // writes them only to ap.env (one environment value set by run.sh wins). Every such key (ENV_FROM_FILE),
    // before any thread starts; the ones copied are logged (switch names and values only)
    let copied = env_from_file(&e, |k| std::env::var_os(k).is_some());
    for (k, v) in &copied { std::env::set_var(k, v); }
    if !copied.is_empty() {
        println!("settings from {path} into the environment: {}", copied.iter().map(|(k, _)| *k).collect::<Vec<_>>().join(" "));
    }
    let get = |k: &str, d: &str| e.get(k).cloned().unwrap_or_else(|| d.to_string());
    let hci = get("WCP_HCI", "hci0");
    let hci_index: u16 = hci.trim_start_matches("hci").parse().unwrap_or(0);
    let test_socket = e.get("WCP_TEST_SOCKET").cloned();
    let iface = get("WCP_IFACE", "wlan1");
    let name = get("WCP_NAME", "RCD 330");
    // The car's name: our own, set in the Settings page (carname.rs, WCP_NAME_FILE), else WCP_NAME
    let name = carname::init(&name, e.get("WCP_NAME_FILE").filter(|v| !v.is_empty()).cloned());

    // The radio's kernel (3.14) has /sys/class/bluetooth/hciN/address; newer kernels (the dongle VM) do not,
    // so WCP_BT_ADDR, when set, is used instead.
    let mac_text = if let Some(a) = e.get("WCP_BT_ADDR") {
        a.clone()
    } else if test_socket.is_some() {
        "02:00:00:00:00:01".into()
    } else {
        fs::read_to_string(format!("/sys/class/bluetooth/{hci}/address")).unwrap_or_default()
    };
    let Some(bt_mac) = parse_mac(&mac_text) else {
        log("no Bluetooth address");
        std::process::exit(2);
    };
    let _ = fs::write("/tmp/run/wcp/btaddr", mac_text.trim().to_uppercase());

    let mut ips = link_local(&fs::read_to_string("/proc/net/if_inet6").unwrap_or_default(), &iface);
    ips.push(get("WCP_IP", "192.168.43.1"));
    let ap = Ap { ssid: get("WCP_SSID", ""), psk: get("WCP_PSK", ""), channel: get("WCP_CHANNEL", "36").parse().unwrap_or(36), ips };
    if ap.ssid.is_empty() || ap.psk.len() < 8 {
        log("access point settings are missing");
        std::process::exit(2);
    }
    // WCP_AP_READY=<file>: run.sh starts us together with the access point and writes this file (its first line:
    // the channel) once the access point is up; the Wi-Fi details wait for it (session.rs, Config::ap_ready).
    // (Seen on the radio: every failed reconnect got the Wi-Fi details 3-9 s after the iPhone left our access point,
    // every one >= 10 s later worked) + the 12 s rule: the details also wait until LEFT_WAIT has passed since the iPhone
    // last left (hostapd's last station event is AP-STA-DISCONNECTED, WCP_HOSTAPD_LOG) or since run.sh took the access
    // point down with it joined (WCP_AP_LEFT: uptime then, written by run.sh's ap_down; survives a wcpd restart). Only
    // the time still missing is held, never more than 12 s; nothing changes when 12 s have passed.
    let (left_f, hlog_f) = (e.get("WCP_AP_LEFT").cloned(), e.get("WCP_HOSTAPD_LOG").cloned());
    let left_said: Arc<Mutex<u64>> = Arc::new(Mutex::new(0));
    // The first hold of this wait: a hold never lasts more than LEFT_WAIT in all (an iPhone joining and
    // leaving again during it moves no deadline), so session.rs's AP_WAIT (20 s) fallback with the plain details never comes
    let left_first: Arc<Mutex<Option<std::time::Instant>>> = Arc::new(Mutex::new(None));
    let ap_ready: Option<Box<dyn Fn() -> Option<Ap> + Send + Sync>> = e.get("WCP_AP_READY").cloned().map(|f| {
        let (base, iface, ip) = (ap.clone(), iface.clone(), get("WCP_IP", "192.168.43.1"));
        log(&format!("Wi-Fi details wait for the access point ({f})"));
        Box::new(move || {
            let t = fs::read_to_string(&f).ok()?;
            let mut a = base.clone();
            if let Some(c) = t.lines().next().and_then(|l| l.trim().parse::<u8>().ok()) {
                a.channel = c;
            }
            a.ips = link_local(&fs::read_to_string("/proc/net/if_inet6").unwrap_or_default(), &iface);
            // wlan0's IPv6 link-local address (the iPhone's way in) appears as wlan0 comes up: give it up to 3 s
            let young = fs::metadata(&f).and_then(|m| m.modified()).ok()
                .and_then(|t| t.elapsed().ok()).map_or(false, |d| d < Duration::from_secs(3));
            if a.ips.is_empty() && young {
                return None;
            }
            a.ips.push(ip.clone());
            // The 12 s rule (above)
            let tail = hlog_f.as_deref().map(tail_of).unwrap_or_default();
            let left = left_f.as_deref().and_then(|p| fs::read_to_string(p).ok());
            let up = fs::read_to_string("/proc/uptime").ok().and_then(|t| t.split_whitespace().next()?.parse::<f64>().ok());
            let real = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
            let (w, why) = left_wait(&tail, real, left.as_deref(), up);
            let mut first = left_first.lock().unwrap();
            let mut held = first.map(|t| t.elapsed().as_secs_f64()).unwrap_or(0.0);
            if held > 3.0 * LEFT_WAIT { *first = None; held = 0.0; }   // from a wait no session asked about since: a new wait
            if w > 0.0 && held < LEFT_WAIT {
                first.get_or_insert_with(std::time::Instant::now);
                let key = (real - (LEFT_WAIT - w)).round() as u64;   // one line per leaving, not per look
                let mut said = left_said.lock().unwrap();
                if *said != key {
                    *said = key;
                    log(&format!("Wi-Fi details held {w:.1} s more: the iPhone left our access point {:.1} s ago ({why}); \
                                  a reconnect sooner than {} s failed on the car", LEFT_WAIT - w, LEFT_WAIT as u64));
                }
                return None;
            }
            if w > 0.0 {
                log(&format!("Wi-Fi details go now: held {held:.1} s already (the iPhone left again during the wait)"));
            }
            *first = None;
            Some(a)
        }) as Box<dyn Fn() -> Option<Ap> + Send + Sync>
    });
    let cfg = Arc::new(Config { name: name.clone(), bt_mac, ap, ap_ready });
    // the card's turn directions test (wcp-navtest.txt); off: none of it runs
    let navtest = routeinfo::Mode::from_word(&get("WCP_NAVTEST", ""));
    if navtest != routeinfo::Mode::Off && get("WCP_TRANSLATE", "0") == "1" {
        routeinfo::init(navtest, get("WCP_NAV_LOG", "/tmp/run/wcp/nav.log").into());
        if navtest == routeinfo::Mode::Wifi {
            translate::iapchan::configure(cfg.clone());
        }
        chipecho::spawn(get("WCP_VMF_HELPER", "/opt/wcp/wcp-vmf"));
        nav::live::spawn(get("WCP_VMF_HELPER", "/opt/wcp/wcp-vmf"));
    }
    // The Apple chip's certificate read ahead, in the background, while Bluetooth and the iPhone's iAP2 setup
    // start (measured on the radio: 0.28 s of every first iAP2 authentication went into this read; the chip's certificate never
    // changes and mfi.rs keeps it for this wcpd). Read only; a failure leaves nothing kept: the iAP2 step then reads it
    // as before. WCP_CERTAHEAD=0: off. Only where the chip is (/dev/i2c-2).
    if get("WCP_CERTAHEAD", "1") != "0" && std::path::Path::new("/dev/i2c-2").exists() {
        std::thread::spawn(|| {
            let t0 = std::time::Instant::now();
            match mfi::certificate() {
                Ok(c) => log(&format!("Apple chip certificate read ahead: {} bytes in {} ms", c.len(), t0.elapsed().as_millis())),
                Err(e) => log(&format!("Apple chip certificate not read ahead ({e}, after {} ms): read when the iPhone asks", t0.elapsed().as_millis())),
            }
        });
    }

    mkfifo(TO_IAP);
    mkfifo(FROM_IAP);
    let (tx, events) = channel();
    let ctl = match Control::connect(CONTROL_SOCK, Duration::from_secs(get("WCP_HOOK_WAIT", "120").parse().unwrap_or(120)), tx) {
        Ok(c) => c,
        Err(e) => {
            // Pairing still works; CarPlay itself cannot start.
            log(&format!("CarPlay hook not running: {e}"));
            Control::absent()
        }
    };

    let mut ctl = ctl;
    if get("WCP_PROBE", "0") == "1" {
        let (profile, from, notes) = airplay_profile(e.get("WCP_AIRPLAY_FILE").map(String::as_str), e.get("WCP_AIRPLAY").map(String::as_str));
        let p = probe::start(&iface, &name, &get("WCP_IP", "192.168.43.1"), &profile, &from, &notes,
            get("WCP_PROBE_KEY", "1") == "1", &get("WCP_PROBE_LOG", "/tmp/run/wcp/probe.log"));
        log(&format!("listen test: receiver stand-in on port {}, AirPlay profile {} (from {from})", p.info.port, profile.describe()));
        for n in &notes {
            log(&format!("AirPlay profile: {n}"));
        }
        ctl.probe = Some(p.info);
    } else if get("WCP_TRANSLATE", "0") == "1" {
        // The translator in place of the listen test (off unless ap.env asks): iAP2 0x4301 points to it.
        let (profile, from, notes) = airplay_profile(e.get("WCP_AIRPLAY_FILE").map(String::as_str), e.get("WCP_AIRPLAY").map(String::as_str));
        let mut tc = translate::Config::from_lookup(&iface, |k| e.get(k).cloned().or_else(|| std::env::var(k).ok()));
        tc.name = name.clone();
        tc.ipv4 = get("WCP_IP", "192.168.43.1");
        // /info's bluetoothIDs: the same address iAP2 identification sends (not the radio's own)
        tc.bt_mac = Some(mac_text.trim().to_uppercase());
        match translate::start(tc, profile, &from, &notes, &get("WCP_TRANSLATE_LOG", "/tmp/run/wcp/translate.log")) {
            Ok(i) => {
                log(&format!("translator on port {}", i.port));
                ctl.probe = Some(i);
                // run.sh's power watcher (power.rs): standby ends the session, none starts until the radio wakes
                if let Some(f) = e.get("WCP_POWER_FILE").filter(|f| !f.is_empty()) {
                    power::follow(f.into(), power::keep_from(e.get("WCP_STANDBY_KEEP").map(String::as_str)));
                }
            }
            Err(e) => log(&format!("translator cannot start: {e}")),
        }
    }
    let discoverable = get("WCP_DISCOVERABLE_SECS", "300").parse().unwrap_or(300);
    let hub = ui::Hub::new(&hci, &iface, discoverable);
    let shared = Arc::new(Shared {
        ctl, cfg, hub: hub.clone(),
        airplay: Arc::new(AtomicBool::new(false)),
        bt_stop: Arc::new(AtomicBool::new(false)),
        bt_busy: Arc::new(AtomicBool::new(false)),
        btdrop: get("WCP_BTDROP", "0") == "1" && get("WCP_TRANSLATE", "0") == "1",
        bt_dropped: Arc::new(AtomicBool::new(false)),
        bt_drop_gen: AtomicU64::new(0),
        bt_phone: Mutex::new(None),
        hci_index,
    });
    {
        // The iPhone's own name: from its AirPlay session's SETUP (name, deviceID = its Bluetooth address,
        // macAddress = its Wi-Fi address), and its mDNS host name on our access point (weaker: fills only)
        let h = shared.hub.clone();
        translate::on_phone_name(Box::new(move |bt, wifi, name| h.setup_name(bt, wifi, &name)));
        let h = shared.hub.clone();
        probe::on_host_name(Box::new(move |host| h.host_name(&host)));
    }
    if shared.btdrop {
        // The translator calls this after it answered the iPhone's disableBluetooth
        log("wcp-btdrop: Bluetooth is dropped once the iPhone says the wireless session runs (disableBluetooth)");
        let s = shared.clone();
        translate::on_disable_bluetooth(Box::new(move |conn, device| {
            // the directions test over Bluetooth needs the link, until it stops itself
            if routeinfo::mode() == routeinfo::Mode::Bluetooth {
                return log("(wcp-btdrop) the turn directions test keeps the Bluetooth link for this session");
            }
            let s = s.clone();
            crate::thr::spawn("btdrop", move || bt_drop(&s, conn, device));
        }));
    }
    {
        // A switch on the App-Connect screen ends the running session, over Wi-Fi and Bluetooth.
        let (ctl, bt_stop) = (shared.ctl.clone(), shared.bt_stop.clone());
        let translator = get("WCP_TRANSLATE", "0") == "1";
        // `why`: the screen action that ended it (Forget or another phone chosen), for translate.log
        let stop: Arc<dyn Fn(&str) + Send + Sync> = Arc::new(move |why: &str| {
            bt_stop.store(true, Ordering::Relaxed);
            let _ = ctl.request("stop");
            // This radio has no CarPlay hook (Control::absent: "stop" fails at once), so the running wireless
            // session was left to die when hostapd dropped the phone (no FIN from a deauthenticated phone: up to
            // the session's own timeouts). End it the way a long standby does (phone socket shut, TEARDOWN to
            // carplayd, the radio's end messages), off the ui thread so the button's answer is not held up.
            if translator && translate::active_session().is_some() {
                let why = why.to_string();
                crate::thr::spawn("standby-end", move || translate::end_for_standby(Duration::from_secs(8), &why));
            }
        });
        crate::thr::spawn("ui-hub", move || hub.serve(stop));
    }
    {
        let s = shared.clone();
        crate::thr::spawn("airplay-ev", move || follow_airplay(events, s));
    }
    if get("WCP_TRANSLATE", "0") == "1" {
        // The Phones state follows the translator's session too (else it would stay "connecting" through a
        // running wireless session, `airplay` being the hook mode's flag only); `airplay` itself is left alone
        let s = shared.clone();
        let keeps_link = navtest == routeinfo::Mode::Bluetooth;
        crate::thr::spawn("main-watch", move || {
            let mut last: Option<u64> = None;
            loop {
                // A session whose end has begun counts as ended; looked at every 100 ms
                let now = translate::active_session().filter(|id| translate::ENDING.load(Ordering::Relaxed) != *id);
                if now != last {
                    match now {
                        Some(id) => { log(&format!("Phones state: wireless session {id} running")); s.hub.session_started(); }
                        None => {
                            log("Phones state: wireless session ended");
                            s.hub.session_ended(s.bt_busy.load(Ordering::Relaxed));
                            // over the link kept for the test the iPhone starts no new session: close it, call again
                            // (in standby the wake does that)
                            if keeps_link && s.bt_busy.load(Ordering::Relaxed) && !translate::STANDBY.load(Ordering::SeqCst) {
                                log("turn directions test: closing the Bluetooth link to call the iPhone again");
                                s.bt_stop.store(true, Ordering::Relaxed);
                            }
                        }
                    }
                    last = now;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
    }

    if get("WCP_TRANSLATE", "0") == "1" && get("WCP_NETWATCH", "1") != "0" {
        // The reconnect safety net (netwatch.rs)
        let (h1, h2, h3, h4, h5) = (shared.hub.clone(), shared.hub.clone(), shared.hub.clone(), shared.hub.clone(), shared.hub.clone());
        if let Ok(n) = get("WCP_NET_FIRE", "").parse::<u64>() { netwatch::set_fire_secs(n); } // resume from the pause
        netwatch::start(get("WCP_NET_RENEWED", "0") == "1", netwatch::Hooks {
            phone: Box::new(move || h1.current()),
            station: Box::new(move || h2.first_station()),
            adding: Box::new(move || h3.adding_phone()),
            had_session: Box::new(move || h5.had_session_phone()),
            give_up: Box::new(move |why| h4.net_gave_up(why)),
        });
    } else if get("WCP_TRANSLATE", "0") == "1" {
        log("netwatch: off (WCP_NETWATCH=0, card wcp-nonetwatch): no automatic restart for an iPhone that never opens CarPlay");
    }
    if let Some(p) = test_socket {
        let _ = fs::remove_file(&p);
        let l = UnixListener::bind(&p).expect("bind test socket");
        log("test transport ready");
        // (tests) the link's phone as the Bluetooth path notes it (WCP_TEST_PEER), and busy while it is open
        *shared.bt_phone.lock().unwrap_or_else(|e| e.into_inner()) = e.get("WCP_TEST_PEER").and_then(|a| phones::parse_addr(a));
        // (tests) WCP_TEST_HUB=1: the link counts for the screen's state as a Bluetooth link of WCP_TEST_PEER does
        let test_hub = get("WCP_TEST_HUB", "0") == "1";
        let peer = *shared.bt_phone.lock().unwrap_or_else(|e| e.into_inner());
        for c in l.incoming().flatten() {
            let w = c.try_clone().expect("clone");
            shared.bt_busy.store(true, Ordering::Relaxed);
            if let (true, Some(p)) = (test_hub, peer) { shared.hub.phone_connected(p); }
            serve(FdTransport { r: File::from(OwnedFd::from(c)), w: File::from(OwnedFd::from(w)) }, &shared);
            shared.bt_busy.store(false, Ordering::Relaxed);
            if test_hub { shared.hub.bt_ended(translate::active_session().is_some()); }
            log("test transport: link ended");
        }
        return;
    }
    bluetooth(shared, hci, hci_index, name, discoverable);
}

/// The Wi-Fi details' wait after the iPhone left our access point (seconds)
const LEFT_WAIT: f64 = 12.0;
/// The last 16 KiB of a file (hostapd's log), lossy text; empty when unreadable.
fn tail_of(p: &str) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = File::open(p) else { return String::new() };
    let n = f.metadata().map(|m| m.len()).unwrap_or(0);
    let _ = f.seek(SeekFrom::Start(n.saturating_sub(16384)));
    let mut b = Vec::new();
    let _ = f.take(16384).read_to_end(&mut b);
    String::from_utf8_lossy(&b).into_owned()
}
/// Seconds the Wi-Fi details still wait (0 = none, at most LEFT_WAIT) and why: hostapd's log tail (`-t` lines
/// "<unix time>: wlan0: AP-STA-[DIS]CONNECTED <mac>"; only a last event DISCONNECTED counts, with the wall clock now)
/// and run.sh's ap_down file (uptime when it took the access point down with the iPhone joined, with the uptime now).
/// Anything unreadable, in the future or older than LEFT_WAIT: no wait.
fn left_wait(hostapd_tail: &str, real_now: f64, ap_left: Option<&str>, up_now: Option<f64>) -> (f64, &'static str) {
    let mut w: (f64, &'static str) = (0.0, "");
    let last = hostapd_tail.lines().rev().find(|l| l.contains(" AP-STA-CONNECTED ") || l.contains(" AP-STA-DISCONNECTED "));
    if let Some(l) = last.filter(|l| l.contains(" AP-STA-DISCONNECTED ")) {
        if let Some(t) = l.split(':').next().and_then(|t| t.trim().parse::<f64>().ok()) {
            let ago = real_now - t;
            if (0.0..LEFT_WAIT).contains(&ago) { w = (LEFT_WAIT - ago, "hostapd: AP-STA-DISCONNECTED"); }
        }
    }
    if let (Some(t), Some(now)) = (ap_left.and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok()), up_now) {
        let ago = now - t;
        if (0.0..LEFT_WAIT).contains(&ago) && LEFT_WAIT - ago > w.0 { w = (LEFT_WAIT - ago, "our access point went down with it joined"); }
    }
    (w.0.min(LEFT_WAIT), w.1)
}

#[cfg(test)]
mod tests {
    /// The 12 s rule: only a last DISCONNECTED or a recent ap_down counts, only the missing time, never more than 12 s
    #[test]
    fn left_wait_rule() {
        let log = "100.5: wlan0: AP-STA-CONNECTED 02:00:00:00:00:10\n110.0: wlan0: AP-STA-DISCONNECTED 02:00:00:00:00:10\n";
        assert_eq!(super::left_wait(log, 115.0, None, None).0, 7.0);
        assert_eq!(super::left_wait(log, 123.0, None, None).0, 0.0, "12 s passed: nothing");
        assert_eq!(super::left_wait(log, 105.0, None, None).0, 0.0, "a stamp in the future: nothing");
        let back = format!("{log}111.0: wlan0: AP-STA-CONNECTED 02:00:00:00:00:10\n");
        assert_eq!(super::left_wait(&back, 115.0, None, None).0, 0.0, "joined again: nothing");
        assert_eq!(super::left_wait("", 0.0, Some("50.00\n"), Some(53.0)).0, 9.0);
        assert_eq!(super::left_wait("", 0.0, Some("50.00"), Some(80.0)).0, 0.0, "a long time ago (first start, wake)");
        assert_eq!(super::left_wait("", 0.0, Some("junk"), Some(53.0)).0, 0.0);
        assert_eq!(super::left_wait(log, 111.0, Some("50"), Some(51.0)).0, 11.0, "the longer of the two");
    }
    /// The ap.env keys read only from the environment reach it (wcp-btvisible = WCP_BTQUIET=0 never did)
    #[test]
    fn env_only_switches_are_copied_from_ap_env() {
        use std::collections::HashMap;
        let f: HashMap<String, String> = [("WCP_BTQUIET", "0"), ("WCP_HITCHLOG", "0"), ("WCP_ADDONLY", "1"), ("WCP_PSK", "x"), ("WCP_NAME", "n")]
            .iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let mut c = super::env_from_file(&f, |_| false);
        c.sort();
        assert_eq!(c, vec![("WCP_ADDONLY", "1".to_string()), ("WCP_BTQUIET", "0".to_string()), ("WCP_HITCHLOG", "0".to_string())],
            "only the listed keys (never the password)");
        assert_eq!(super::env_from_file(&f, |k| k == "WCP_HITCHLOG").len(), 2, "a value already in the environment wins");
        assert!(super::env_from_file(&HashMap::new(), |_| false).is_empty(), "no file: nothing (the defaults stay)");
    }
    /// Every std::env read of a WCP_ key in the sources is either copied from ap.env or environment-only on purpose
    #[test]
    fn every_env_read_is_listed() {
        let mut found = Vec::new();
        let mut dirs = vec![std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/src"))];
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() { dirs.push(p); continue; }
                if p.extension().and_then(|x| x.to_str()) != Some("rs") { continue; }
                let t = std::fs::read_to_string(&p).unwrap();
                for pat in ["env::var(\"WCP_", "env::var_os(\"WCP_"] {
                    for (i, _) in t.match_indices(pat) {
                        let rest = &t[i + pat.len() - 4..];
                        let name: String = rest.chars().take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '_').collect();
                        found.push((name, p.display().to_string()));
                    }
                }
            }
        }
        assert!(found.iter().any(|(n, _)| n == "WCP_BTQUIET"), "the scan finds the reads: {found:?}");
        for (n, f) in &found {
            assert!(super::ENV_FROM_FILE.contains(&n.as_str()) || super::ENV_ONLY.contains(&n.as_str()), "{n} ({f}) is read from the environment only: add it to ENV_FROM_FILE or ENV_ONLY");
        }
    }
    #[test]
    fn reconnect_delays() {
        let early = Duration::from_secs(30);
        let late = Duration::from_secs(300);
        let d = |f, t| reconnect_delay(f, t).as_secs();
        assert_eq!((d(1, early), d(2, early), d(3, early), d(9, early)), (1, 2, 3, 3));
        assert_eq!((d(1, late), d(2, late), d(3, late), d(4, late), d(9, late)), (2, 4, 8, 10, 10));
        assert!(d(0, late) <= 10 && d(0, early) <= 3);
    }

    use super::*;
    #[test]
    fn parses_bluetooth_address() {
        assert_eq!(parse_mac("00:E0:4C:01:02:03\n"), Some([0, 0xE0, 0x4C, 1, 2, 3]));
        assert_eq!(parse_mac("nope"), None);
    }
    #[test]
    fn airplay_profile_from_file_env_or_default() {
        let f = std::env::temp_dir().join(format!("wcp-airplay-{}.txt", std::process::id()));
        fs::write(&f, b"appletv\r\n").unwrap();
        let (p, from, n) = airplay_profile(f.to_str(), Some("carplay-old"));
        assert_eq!((p.preset.as_str(), n.len()), ("appletv", 0));
        assert!(from.starts_with("file "));
        let _ = fs::remove_file(&f);
        let (p, _, n) = airplay_profile(f.to_str(), Some("carplay-old"));
        assert_eq!((p.preset.as_str(), n.len()), ("carplay-old", 1)); // file gone: noted, env used
        let (p, from, _) = airplay_profile(None, None);
        assert_eq!((p.preset.as_str(), from.as_str()), ("carplay", "default"));
    }
    #[test]
    fn finds_link_local_address_for_interface() {
        let t = "fe800000000000000000000000000001 03 40 20 80 wlan1\nfe800000000000000000000000000002 02 40 20 80 usb0\n";
        assert_eq!(link_local(t, "wlan1"), vec!["fe80:0000:0000:0000:0000:0000:0000:0001"]);
    }
}
