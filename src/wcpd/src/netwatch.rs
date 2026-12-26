//! The reconnect safety net: an iPhone that took our Wi-Fi details but never opens CarPlay.
//!
//! Seen on the radio (Wireless › Restart at 293 s and 376 s): iAP2 passed, the Wi-Fi details (0x5703, 0x4301) went out, the
//! iPhone joined the access point and got its address, but it never sent a single packet to port 7000. Without a
//! second try the screen says "Connecting to <phone>…" until the phone is forgotten. Off then On (Bluetooth
//! off too, Wi-Fi gone 6-9 s) reconnects in that case.
//!
//! So: the Wi-Fi details went out, FIRE_AFTER has passed, no connection came to the translator's port, no SYN of the
//! iPhone to it lately (neigh.rs; an 18 s slow connect was seen and must not be cut), the iPhone is on our access
//! point (hostapd's station list; one that never joined is left alone: not this case), no phone being added (its own
//! "Use CarPlay?" question may be open) -> wcpd
//! asks run.sh (its own request file, REQUEST) for ONE automatic Off then On: wcpd and Bluetooth off, the access point
//! down 8 s, then the usual start; the new wcpd calls the iPhone again. run.sh tells the new wcpd that this was done
//! (WCP_NET_RENEWED=1 in ap.env). If that wcpd sees the same again, it does not restart once more: the screen says
//! "<phone> did not answer" with Try again (ui-state state=notfound) instead of "Connecting" for ever.
//! Never while a wireless session runs, while a cable iPhone is there (translate::blocked), in standby, while wcpd
//! stops; with wireless off from the screen wcpd does not run at all (and run.sh refuses then too).
//! A new attempt (the restart allowed again): a session started, Try again, another phone chosen, Forget, a new
//! pairing, the wake from standby. Off with WCP_NETWATCH=0 (card wcp-nonetwatch).
//! Only for a phone that has had a CarPlay session with this radio (its Wi-Fi address is in our
//! list, learnt only from a session): every flash wipes the phones, so the first minutes in the car are a first
//! pairing, and a new phone whose user is slow on its own questions must never get the Off then On (the "adding"
//! window alone ends after 90 s). The case above (Restart in a drive, the phone had sessions before) stays covered.
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// From the Wi-Fi details to the restart, with the iPhone on our Wi-Fi and no connection.
pub const FIRE_AFTER: Duration = Duration::from_secs(20);
/// (Seen on the radio: after Disconnect then Wireless on the iPhone joined our Wi-Fi but opened no CarPlay 3 of 3
/// times; only this restart helped, ~40 s in all) the wait of THIS start: run.sh sets it shorter (WCP_NET_FIRE, seconds)
/// for the first attempt after a resume from the pause; back to FIRE_AFTER once a connection came.
static FIRE_MS: AtomicU64 = AtomicU64::new(20_000);
fn fire_after() -> Duration { Duration::from_millis(FIRE_MS.load(Ordering::SeqCst)) }
/// main.rs: WCP_NET_FIRE (2-20 s; other values ignored)
pub fn set_fire_secs(secs: u64) {
    if (2..=20).contains(&secs) {
        FIRE_MS.store(secs * 1000, Ordering::SeqCst);
        log(&format!("this start follows a resume from the pause: the automatic Off then On after {secs} s (once), not {} s", FIRE_AFTER.as_secs()));
    }
}
/// A SYN of the iPhone to our port this recently: it is trying, wait (seen: 18 s from its first SYN to the connection).
pub const SYN_QUIET: Duration = Duration::from_secs(20);
/// How long wcpd waits for run.sh to stop it after asking.
const RUNSH_WAIT: Duration = Duration::from_secs(30);
/// The request file run.sh reads (written whole: .new, then renamed).
pub const REQUEST: &str = "/tmp/run/wcp/wcpd-request";

fn log(m: &str) {
    println!("[netwatch] {m}");
}

/// The first Wi-Fi details of this attempt (and the accepted-connection count then); None: none sent since the reset.
static DETAILS: Mutex<Option<(Instant, u64)>> = Mutex::new(None);
/// The restart was done for this attempt (from run.sh at the start, or asked by this wcpd).
static RENEWED: AtomicBool = AtomicBool::new(false);
/// This attempt has ended in "did not answer" (nothing more until a new attempt).
static GAVE_UP: AtomicBool = AtomicBool::new(false);

/// session.rs: the Wi-Fi details and the CarPlay start (0x4301) went out on the Bluetooth iAP2 link.
pub fn details_sent() {
    let mut d = DETAILS.lock().unwrap_or_else(|e| e.into_inner());
    if d.is_none() {
        *d = Some((Instant::now(), crate::translate::ACCEPTED.load(Ordering::SeqCst)));
    }
}

/// A new attempt: the restart is allowed again (Try again, another phone, Forget, a new pairing, the wake).
pub fn new_attempt(why: &str) {
    let had = RENEWED.swap(false, Ordering::SeqCst) | GAVE_UP.swap(false, Ordering::SeqCst);
    *DETAILS.lock().unwrap_or_else(|e| e.into_inner()) = None;
    if had {
        log(&format!("new attempt ({why}): the automatic restart is allowed again"));
    }
}

/// What the watch sees (pure input for `decide`).
#[derive(Clone, Debug, Default)]
pub struct Seen {
    /// since the first Wi-Fi details of this attempt (None: not sent)
    pub details_age: Option<Duration>,
    /// a connection came to our port since the details, or a session runs
    pub connected: bool,
    /// a SYN of the iPhone to our port within SYN_QUIET
    pub syn_recent: bool,
    /// the iPhone on our access point: Some(true/false) as hostapd said (or true when hostapd did not answer), None:
    /// not asked yet
    pub on_wifi: Option<bool>,
    /// why not now (wcpd stopping, standby, a cable, the dongle gone)
    pub blocked: Option<String>,
    /// a phone not in the list is being added (it may still show its own "Use CarPlay?" question)
    pub adding: bool,
    /// The phone has had a CarPlay session with this radio (first pairing: false -> never)
    pub had_session: bool,
    pub renewed: bool,
    pub gave_up: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Act {
    Wait,
    /// ask hostapd whether the iPhone is on the access point, then decide again
    AskStation,
    /// the one automatic Off then On
    Renew,
    /// the restart was done already: "did not answer"
    GiveUp,
}

pub fn decide(s: &Seen) -> Act {
    let Some(age) = s.details_age else { return Act::Wait };
    // a phone being added may still show its own "Use CarPlay?" question: never cut that short
    if s.connected || s.blocked.is_some() || s.gave_up || s.adding || !s.had_session || age < fire_after() || s.syn_recent {
        return Act::Wait;
    }
    match s.on_wifi {
        None => Act::AskStation,
        Some(false) => Act::Wait,
        Some(_) if s.renewed => Act::GiveUp,
        Some(_) => Act::Renew,
    }
}

/// Start the watch (translator mode). `renewed`: run.sh restarted Wi-Fi and Bluetooth for this attempt already
/// (WCP_NET_RENEWED=1). `phone`: the phone the screen is about; `station`: hostapd's first station (Err: no answer);
/// `adding`: a new phone is being added; `give_up`: the screen's "did not answer".
pub struct Hooks {
    pub phone: Box<dyn Fn() -> Option<[u8; 6]> + Send>,
    pub station: Box<dyn Fn() -> Result<Option<[u8; 6]>, ()> + Send>,
    pub adding: Box<dyn Fn() -> bool + Send>,
    /// The phone the screen is about has had a CarPlay session here (Wi-Fi address on record)
    pub had_session: Box<dyn Fn() -> bool + Send>,
    pub give_up: Box<dyn Fn(&str) + Send>,
}

pub fn start(renewed: bool, h: Hooks) {
    RENEWED.store(renewed, Ordering::SeqCst);
    log(&format!("on: an iPhone that took the Wi-Fi details but opens no CarPlay connection within {} s gets one automatic Off then On{}",
        FIRE_AFTER.as_secs(), if renewed { "; this start IS that restart (run.sh, WCP_NET_RENEWED=1): next time \"did not answer\"" } else { "" }));
    crate::thr::spawn("netwatch", move || run(&h));
}

fn fmt(a: &[u8; 6]) -> String {
    crate::phones::fmt_addr(a)
}

fn run(h: &Hooks) {
    let mut station: Option<(bool, Instant, String)> = None;
    let mut waited_syn = false;
    let mut was_blocked = false;
    let mut said_new = false;
    loop {
        // (slower while blocked; nothing to do after a give-up until a new attempt)
        std::thread::sleep(Duration::from_secs(if was_blocked { 5 } else { 1 }));
        let det = *DETAILS.lock().unwrap_or_else(|e| e.into_inner());
        let Some((at, count)) = det else { station = None; waited_syn = false; said_new = false; continue };
        let session = crate::translate::active_session().is_some();
        let connected = session || crate::translate::ACCEPTED.load(Ordering::SeqCst) > count;
        if connected {
            log(&format!("the iPhone connected to CarPlay {} ms after the Wi-Fi details{}", at.elapsed().as_millis(),
                if RENEWED.load(Ordering::SeqCst) { " (after the automatic restart)" } else { "" }));
            // the next attempt (after this session) may restart again
            FIRE_MS.store(FIRE_AFTER.as_millis() as u64, Ordering::SeqCst); // the resume's short wait is over
            RENEWED.store(false, Ordering::SeqCst);
            GAVE_UP.store(false, Ordering::SeqCst);
            *DETAILS.lock().unwrap_or_else(|e| e.into_inner()) = None;
            continue;
        }
        if GAVE_UP.load(Ordering::SeqCst) {
            continue; // (a late connection above is still seen; else nothing until a new attempt)
        }
        let blocked = if crate::translate::STOPPING.load(Ordering::SeqCst) {
            Some("wcpd is stopping".to_string())
        } else if crate::translate::STANDBY.load(Ordering::SeqCst) {
            Some("the radio is in standby".into())
        } else {
            crate::translate::blocked()
        };
        if let Some(b) = &blocked {
            // (a standby, a cable, the dongle gone): the clock starts again once that is over, so the iPhone gets its
            // full FIRE_AFTER then (no restart racing the wake's own new call or a cable's end)
            *DETAILS.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), crate::translate::ACCEPTED.load(Ordering::SeqCst)));
            if !was_blocked {
                log(&format!("not now ({b}): the {} s start again when that is over", FIRE_AFTER.as_secs()));
            }
            was_blocked = true;
            station = None;
            continue;
        }
        if was_blocked {
            // the block just lifted: the FIRE_AFTER start now (the blocked ticks are 5 s apart, so the last push
            // above may be up to 5 s old)
            was_blocked = false;
            log(&format!("the block is over: {} s from now", FIRE_AFTER.as_secs()));
            *DETAILS.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), count));
            continue;
        }
        // a station answer is good for 10 s
        if station.as_ref().is_some_and(|(_, t, _)| t.elapsed() > Duration::from_secs(10)) {
            station = None;
        }
        let syn_recent = crate::neigh::syn_since(Instant::now().checked_sub(SYN_QUIET).unwrap_or(at).max(at));
        let mut seen = Seen {
            details_age: Some(at.elapsed()),
            connected,
            syn_recent,
            on_wifi: station.as_ref().map(|s| s.0),
            blocked,
            adding: (h.adding)(),
            had_session: (h.had_session)(),
            renewed: RENEWED.load(Ordering::SeqCst),
            gave_up: GAVE_UP.load(Ordering::SeqCst),
        };
        if syn_recent && at.elapsed() >= fire_after() && !waited_syn {
            waited_syn = true;
            log(&format!("{} s after the Wi-Fi details, no connection yet, but the iPhone is sending SYNs to our port: waiting (no restart under a connection that is coming)", at.elapsed().as_secs()));
        }
        if !seen.had_session && !said_new && at.elapsed() >= FIRE_AFTER && !seen.connected {
            said_new = true;
            log(&format!("{} s after the Wi-Fi details, no connection yet, but this phone never had a CarPlay session with this radio (a first pairing; its user may still be answering the iPhone's questions): no automatic restart for it", at.elapsed().as_secs()));
        }
        let mut act = decide(&seen);
        if act == Act::AskStation {
            let (on, how) = match (h.station)() {
                Ok(Some(m)) => (true, format!("on our access point as {}", fmt(&m))),
                Ok(None) => (false, "not on our access point".to_string()),
                Err(()) => (true, "unknown (hostapd did not answer; counted as on it)".to_string()),
            };
            station = Some((on, Instant::now(), how));
            seen.on_wifi = Some(on);
            act = decide(&seen);
        }
        let how = station.as_ref().map(|s| s.2.clone()).unwrap_or_default();
        let phone = (h.phone)();
        let who = phone.map(|p| fmt(&p)).unwrap_or_else(|| "the iPhone".into());
        match act {
            Act::Wait | Act::AskStation => {}
            Act::Renew => {
                log(&format!("SAFETY NET at up={}: {who}: Wi-Fi details sent {} s ago, iPhone {how}, no connection to port {} at all: asking run.sh for one automatic Off then On (Bluetooth off, Wi-Fi off about 8 s, then on; the iPhone is called again)",
                    crate::sigdiag::uptime(), at.elapsed().as_secs(), port_word()));
                RENEWED.store(true, Ordering::SeqCst);
                let line = format!("wireless-renew {who}: the iPhone took the Wi-Fi details {} s ago ({how}) but opened no CarPlay connection", at.elapsed().as_secs());
                let tmp = format!("{REQUEST}.new");
                if std::fs::write(&tmp, format!("{line}\n")).and_then(|_| std::fs::rename(&tmp, REQUEST)).is_err() {
                    log("cannot write the request for run.sh: giving up at once");
                } else {
                    let t = Instant::now();
                    while t.elapsed() < RUNSH_WAIT && !crate::translate::STOPPING.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(200));
                    }
                    if crate::translate::STOPPING.load(Ordering::SeqCst) {
                        // run.sh is stopping us for the restart: the new wcpd carries on
                        return;
                    }
                    let _ = std::fs::remove_file(REQUEST);
                    log(&format!("run.sh did not restart Wi-Fi and Bluetooth within {} s (not now, or no screen add-on to read it): no restart", RUNSH_WAIT.as_secs()));
                }
                give_up(h, &who, "the automatic restart could not be done");
            }
            Act::GiveUp => {
                log(&format!("SAFETY NET at up={}: {who}: Wi-Fi details sent {} s ago, iPhone {how}, still no connection to port {} after the automatic restart: not restarted again",
                    crate::sigdiag::uptime(), at.elapsed().as_secs(), port_word()));
                give_up(h, &who, "still no CarPlay connection after the automatic restart");
            }
        }
    }
}

fn give_up(h: &Hooks, who: &str, why: &str) {
    GAVE_UP.store(true, Ordering::SeqCst);
    log(&format!("{who}: the screen says it did not answer (Try again starts a new attempt; a session that still comes is taken as usual)"));
    (h.give_up)(why);
}

fn port_word() -> String {
    crate::translate::PORT_NOW.load(Ordering::SeqCst).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn s(age: u64) -> Seen { Seen { details_age: Some(Duration::from_secs(age)), had_session: true, ..Default::default() } }

    #[test]
    fn safety_net_decisions() {
        // nothing sent yet, or too early: wait
        assert_eq!(decide(&Seen::default()), Act::Wait);
        assert_eq!(decide(&s(19)), Act::Wait);
        // 20 s: ask hostapd first; on the access point -> the restart; after it once -> "did not answer"
        assert_eq!(decide(&s(20)), Act::AskStation);
        assert_eq!(decide(&Seen { on_wifi: Some(true), ..s(20) }), Act::Renew);
        assert_eq!(decide(&Seen { on_wifi: Some(true), renewed: true, ..s(20) }), Act::GiveUp);
        // not on the access point (it never joined: not this case), or a phone being added: never
        assert_eq!(decide(&Seen { on_wifi: Some(false), ..s(300) }), Act::Wait);
        assert_eq!(decide(&Seen { on_wifi: Some(false), adding: true, ..s(300) }), Act::Wait);
        assert_eq!(decide(&Seen { on_wifi: Some(true), adding: true, ..s(300) }), Act::Wait);
        // A phone that never had a CarPlay session here (first pairing): never, however long
        for age in [20, 90, 111, 300, 3600] {
            assert_eq!(decide(&Seen { on_wifi: Some(true), had_session: false, ..s(age) }), Act::Wait);
            assert_eq!(decide(&Seen { on_wifi: None, had_session: false, ..s(age) }), Act::Wait);
        }
        // never: a connection or session, a cable / standby / stopping, after giving up, while its SYNs come
        for x in [
            Seen { connected: true, on_wifi: Some(true), ..s(40) },
            Seen { blocked: Some("a cable iPhone".into()), on_wifi: Some(true), ..s(40) },
            Seen { blocked: Some("the radio is in standby".into()), on_wifi: Some(true), ..s(40) },
            Seen { gave_up: true, on_wifi: Some(true), renewed: true, ..s(40) },
            Seen { syn_recent: true, on_wifi: Some(true), ..s(40) },
        ] {
            assert_eq!(decide(&x), Act::Wait, "{x:?}");
        }
    }

    #[test]
    fn details_first_of_the_attempt() {
        // (session.rs's tests may send details at the same time: only what holds anyway is checked)
        new_attempt("test");
        details_sent();
        let a = DETAILS.lock().unwrap().unwrap().0;
        std::thread::sleep(Duration::from_millis(5));
        details_sent(); // a second send (the iPhone asked again) keeps the first time
        assert_eq!(DETAILS.lock().unwrap().unwrap().0, a);
        RENEWED.store(true, Ordering::SeqCst);
        new_attempt("test");
        assert!(!RENEWED.load(Ordering::SeqCst));
    }
}
