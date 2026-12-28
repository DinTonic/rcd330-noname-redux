//! The car's own name, set in OUR Settings page, separate from the
//! radio's own Bluetooth name (VW's store is never read or written).
//!
//! The store: /pss2/wcp/carname (run.sh passes it as WCP_NAME_FILE; written only by run.sh from the Settings page's
//! request), the name in UTF-8, cleaned here the same way whatever the file holds (one line, at most 40 bytes).
//! Missing, empty or not UTF-8 = the default name (WCP_NAME, "RCD 330 Air XXXX").
//!
//! Two names:
//! - `wanted`: the name now; the dongle's Bluetooth name follows it live (main.rs, hci::set_name).
//! - `session`: what iAP2 identification, AirPlay's /info and the mDNS announces say. It takes `wanted` only while no
//!   iAP2 link and no AirPlay session runs, so a rename never touches a running connection: the CarPlay name changes
//!   at the next connection. The Wi-Fi name is not set here: run.sh makes it from the same store (ssidof) when it
//!   next starts hostapd and wcpd together.
//!
//! `sent`: a "name out" line when a path sends a name other than its last one (not per packet).
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// Bytes of a name we keep.
pub const MAX_BYTES: usize = 40;
/// Bytes of the store read at most (a name is far shorter; a damaged big file costs nothing).
const READ_MAX: usize = 4096;
/// How often the store is read (one small read).
pub const POLL: Duration = Duration::from_secs(2);
/// Where wcpd tells run.sh (and through it the screen) the name now.
pub const NOW_FILE: &str = "/tmp/run/wcp/carname";

fn log(m: &str) {
    println!("[name] {m}");
}

/// Why the store gave no name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoName {
    /// no store file: no name set
    Missing,
    /// empty after cleaning
    Empty,
    /// not UTF-8
    Invalid,
    /// there but not readable now (an I/O error)
    Unreadable,
}

/// Characters never put into a name: control characters and invisible ones that reorder or hide text.
fn unwanted(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{200B}'..='\u{200F}' | '\u{2028}' | '\u{2029}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
}

/// A typed name cleaned for every path we send it on: unwanted characters out, white space runs as one space, no
/// space at either end, at most MAX_BYTES bytes on a whole character. Every printable character is kept (dots,
/// apostrophes, quotes, "&", "<" ...): the paths are made safe for them (mDNS label, HTML escaping, one line).
pub fn sanitise(s: &str) -> String {
    let mut out = String::new();
    let mut space = false;
    for c in s.chars() {
        // tabs, line breaks and other white space count as a space (a name is always one line)
        if c.is_whitespace() {
            space = !out.is_empty();
            continue;
        }
        // Characters above U+FFFF (emoji ...) out: the radio's screen texts are 16-bit
        if unwanted(c) || (c as u32) > 0xFFFF {
            continue;
        }
        let add = if space { 1 } else { 0 } + c.len_utf8();
        if out.len() + add > MAX_BYTES {
            break;
        }
        if space {
            out.push(' ');
        }
        space = false;
        out.push(c);
    }
    out
}

/// The cleaned name in the store's bytes, or why there is none.
pub fn parse_store(b: &[u8]) -> Result<String, NoName> {
    let b = &b[..b.len().min(READ_MAX)];
    let t = match std::str::from_utf8(b) {
        Ok(t) => t,
        // a read cut at READ_MAX may end inside a character: only that is forgiven
        Err(e) if e.error_len().is_none() && b.len() == READ_MAX => std::str::from_utf8(&b[..e.valid_up_to()]).unwrap_or(""),
        Err(_) => return Err(NoName::Invalid),
    };
    let n = sanitise(t);
    if n.is_empty() { Err(NoName::Empty) } else { Ok(n) }
}

/// The name in the store file.
pub fn read_store(path: &str) -> Result<String, NoName> {
    use std::io::Read;
    let f = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(NoName::Missing),
        Err(_) => return Err(NoName::Unreadable),
    };
    let mut b = Vec::new();
    if f.take(READ_MAX as u64).read_to_end(&mut b).is_err() {
        return Err(NoName::Unreadable);
    }
    parse_store(&b)
}

/// The name to use after a read: a name, the default for "none set", or (`None`) keep what is used now (an I/O error
/// while running never flaps the name back to the default).
pub fn effective(read: Result<String, NoName>, default: &str, starting: bool) -> Option<String> {
    match read {
        Ok(n) => Some(n),
        Err(NoName::Unreadable) if !starting => None,
        Err(_) => Some(default.to_string()),
    }
}

struct State {
    default: String,
    file: Option<String>,
    wanted: String,
    session: String,
    /// where `wanted` / `session` came from (for the "name out" lines)
    wanted_src: &'static str,
    session_src: &'static str,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
type BtHook = Box<dyn Fn(&str) -> bool + Send + Sync>;
static BT_HOOK: OnceLock<BtHook> = OnceLock::new();

fn why(r: &Result<String, NoName>) -> &'static str {
    match r {
        Ok(_) => "stored car name",
        Err(NoName::Missing) => "default: no name set",
        Err(NoName::Empty) => "default: the stored name is empty",
        Err(NoName::Invalid) => "default: the stored name is not UTF-8",
        Err(NoName::Unreadable) => "default: the name store cannot be read",
    }
}

fn tell_run_sh(name: &str) {
    let tmp = format!("{NOW_FILE}.new");
    if std::fs::write(&tmp, format!("{name}\n")).is_ok() {
        let _ = std::fs::rename(&tmp, NOW_FILE);
    }
}

/// Start: `default` = WCP_NAME, `file` = the store (none: the default always).
/// Returns the name to use from now on.
pub fn init(default: &str, file: Option<String>) -> String {
    let (name, note) = match file.as_deref() {
        None => (default.to_string(), DEFAULT_ONLY),
        Some(f) => {
            let r = read_store(f);
            (effective(r.clone(), default, true).unwrap_or_else(|| default.to_string()), why(&r))
        }
    };
    log(&format!("car name '{name}' ({note})"));
    tell_run_sh(&name);
    *STATE.lock().unwrap_or_else(|e| e.into_inner()) =
        Some(State { default: default.to_string(), file, wanted: name.clone(), session: name.clone(), wanted_src: note, session_src: note });
    name
}

const DEFAULT_ONLY: &str = "default: our own name not used (wcp-oldname or wcp-carname-off)";

/// Where a name goes out (one "name out" line per change on each).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Out {
    Bluetooth,
    Iap2,
    Info,
    Mdns,
    Ssid,
}

impl Out {
    fn label(self) -> &'static str {
        match self {
            Out::Bluetooth => "Bluetooth name",
            Out::Iap2 => "iAP2 identification name",
            Out::Info => "AirPlay /info name",
            Out::Mdns => "Bonjour (mDNS) name",
            Out::Ssid => "Wi-Fi SSID to the iPhone (iAP2)",
        }
    }
}

static SENT: Mutex<[Option<String>; 5]> = Mutex::new([None, None, None, None, None]);

/// True (and kept) when `name` is not the last one sent on that path.
pub fn changed(last: &mut Option<String>, name: &str) -> bool {
    if last.as_deref() == Some(name) {
        return false;
    }
    *last = Some(name.to_string());
    true
}

/// A name went out on `to`: logged once per change, with where it came from. Silent before init.
pub fn sent(to: Out, name: &str) {
    let src = {
        let g = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(s) = g.as_ref() else { return };
        let src: &'static str = match to {
            Out::Ssid => "WCP_SSID from run.sh",
            _ if name == s.session => s.session_src,
            _ if name == s.wanted => s.wanted_src,
            _ => "WCP_NAME from run.sh",
        };
        src
    };
    {
        let mut g = SENT.lock().unwrap_or_else(|e| e.into_inner());
        if !changed(&mut g[to as usize], name) {
            return;
        }
    }
    log(&format!("name out: {} '{name}' ({src})", to.label()));
}

/// The name now (the dongle's Bluetooth name); `d` before init.
pub fn wanted_or(d: &str) -> String {
    STATE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map_or_else(|| d.to_string(), |s| s.wanted.clone())
}

/// The name of connections (iAP2 identification, /info, mDNS); `d` before init.
pub fn session_or(d: &str) -> String {
    STATE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map_or_else(|| d.to_string(), |s| s.session.clone())
}

/// Connections take the name now. Call only while no connection runs (no iAP2 link, no AirPlay session).
pub fn latch(why: &str) {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = g.as_mut() {
        if s.session != s.wanted {
            log(&format!("CarPlay name now '{}' (was '{}'; {why})", s.wanted, s.session));
            s.session = s.wanted.clone();
            s.session_src = s.wanted_src;
        }
    }
}

/// The Bluetooth rename (main.rs: hci::set_name); true = done. Set once Bluetooth has its first name.
pub fn on_bluetooth(f: BtHook) {
    let _ = BT_HOOK.set(f);
}

/// One look at the block: a changed name becomes `wanted` (returned).
fn look() -> Option<String> {
    // The store is read from flash before the lock: iAP2 / info / mDNS never wait for the flash read
    let file = STATE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|s| s.file.clone())?;
    let r = read_store(&file);
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let s = g.as_mut()?;
    let n = effective(r.clone(), &s.default, false)?;
    if n == s.wanted {
        return None;
    }
    log(&format!("the car name changed: car name '{n}' (was '{}'; {}); Bluetooth now, CarPlay at the next connection", s.wanted, why(&r)));
    s.wanted = n.clone();
    s.wanted_src = why(&r);
    Some(n)
}

/// The poll thread. `idle()`: no iAP2 link and no AirPlay session. `live`: the Bluetooth rename also while
/// connected (default; card wcp-namelive-off: it waits until idle).
pub fn start(idle: impl Fn() -> bool + Send + 'static, live: bool) {
    if STATE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(true, |s| s.file.is_none()) {
        return;
    }
    if !live {
        log("wcp-namelive-off: a Bluetooth rename waits until no iPhone is connected");
    }
    crate::thr::spawn("carname", move || {
        let mut bt_due: Option<String> = None;
        let mut bt_tries = 0u32;
        let mut quiet_polls = 0u32;
        loop {
            std::thread::sleep(POLL);
            if let Some(n) = look() {
                tell_run_sh(&n);
                bt_due = Some(n);
                bt_tries = 0;
            }
            let quiet = idle();
            quiet_polls = if quiet { quiet_polls.saturating_add(1) } else { 0 };
            if let Some(n) = bt_due.clone() {
                // (no hook yet: Bluetooth is still starting and its start takes the name then; kept until the hook is
                // there, so a change in that window is not lost)
                if let (true, Some(f)) = (live || quiet, BT_HOOK.get()) {
                    bt_tries += 1;
                    let ok = f(&n);
                    log(&format!("Bluetooth name set to '{n}' {}: {}", if quiet { "(no iPhone connected)" } else { "with an iPhone connected (live)" },
                        if ok { "sent to the adapter" } else if bt_tries < BT_TRIES { "FAILED (again in 2 s)" } else { "FAILED (no more tries until the next change)" }));
                    if ok { sent(Out::Bluetooth, &n); }
                    if ok || bt_tries >= BT_TRIES { bt_due = None; }
                }
            }
            // connections take a new name only after LATCH_QUIET_POLLS looks with none (a wireless start may close
            // iAP2 a few seconds before its AirPlay session opens: never rename in that gap); a new iAP2 link also
            // takes it at its identification (session.rs)
            if quiet_polls >= LATCH_QUIET_POLLS {
                latch("no iPhone connected for 20 s");
            }
        }
    });
}

/// Bluetooth rename tries per change.
const BT_TRIES: u32 = 5;
/// Looks (2 s each) with no iAP2 link and no AirPlay session before connections take a new name.
const LATCH_QUIET_POLLS: u32 = 10;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_name() {
        assert_eq!(parse_store(b"Passat cc.test,abcde\n"), Ok("Passat cc.test,abcde".into()));
        assert_eq!(parse_store("Test's Passat".as_bytes()), Ok("Test's Passat".into()));
        assert_eq!(parse_store("£\"\\'/1 €&_` ".as_bytes()), Ok("£\"\\'/1 €&_`".into()), "trailing space trimmed");
        assert_eq!(parse_store(b"VW Radio"), Ok("VW Radio".into()), "no special names any more");
    }

    #[test]
    fn empty_and_invalid() {
        assert_eq!(parse_store(b""), Err(NoName::Empty));
        assert_eq!(parse_store(b"  \n\t "), Err(NoName::Empty));
        assert_eq!(parse_store(b"Car\xff"), Err(NoName::Invalid));
        assert_eq!(parse_store(b"\xe2\x82"), Err(NoName::Invalid), "a cut character in a short file");
    }

    #[test]
    fn long_store_cut_on_whole_characters() {
        assert_eq!(parse_store("€".repeat(20).as_bytes()), Ok("€".repeat(13)));
        assert_eq!(parse_store("x".repeat(9000).as_bytes()), Ok("x".repeat(MAX_BYTES)), "only READ_MAX bytes read");
        let mut b = "a".repeat(READ_MAX - 1).into_bytes();
        b.extend_from_slice("€".as_bytes());
        assert_eq!(parse_store(&b), Ok("a".repeat(MAX_BYTES)), "the read ends inside a character");
    }

    #[test]
    fn sanitise_rules() {
        assert_eq!(sanitise("  My\tCar \n  One "), "My Car One");
        assert_eq!(sanitise("a\u{0}b\u{7f}c\u{9f}d"), "abcd");
        assert_eq!(sanitise("c\u{85}d"), "c d", "NEL is white space");
        assert_eq!(sanitise("x\u{202E}y\u{200B}z\u{FEFF}"), "xyz");
        assert_eq!(sanitise("line1\nline2\rKEY=v"), "line1 line2 KEY=v", "never two lines");
        assert_eq!(sanitise(&"a".repeat(50)).len(), MAX_BYTES);
        assert_eq!(sanitise(&"€".repeat(20)), "€".repeat(13), "whole characters only");
        assert_eq!(sanitise(&format!("{} b", "a".repeat(39))), "a".repeat(39), "no space at the end after a cut");
        assert_eq!(sanitise("Car \u{1F697} \u{e4}"), "Car \u{e4}", "above U+FFFF out (16-bit screen texts)");
    }

    #[test]
    fn effective_rules() {
        assert_eq!(effective(Ok("X".into()), "D", false), Some("X".into()));
        assert_eq!(effective(Err(NoName::Missing), "D", false), Some("D".into()), "name removed: default");
        assert_eq!(effective(Err(NoName::Empty), "D", false), Some("D".into()));
        assert_eq!(effective(Err(NoName::Invalid), "D", false), Some("D".into()));
        assert_eq!(effective(Err(NoName::Unreadable), "D", true), Some("D".into()), "start: default");
        assert_eq!(effective(Err(NoName::Unreadable), "D", false), None, "running: keep");
    }

    #[test]
    fn sent_once_per_change() {
        let mut last = None;
        assert!(changed(&mut last, "A"));
        assert!(!changed(&mut last, "A"), "same name: no line");
        assert!(changed(&mut last, "B"));
        assert!(changed(&mut last, "A"), "back to an earlier name: a line again");
    }

    #[test]
    fn store_file() {
        let d = std::env::temp_dir().join(format!("wcp-carname-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("carname");
        let p = f.display().to_string();
        assert_eq!(read_store(&p), Err(NoName::Missing));
        std::fs::write(&f, "Golf\n").unwrap();
        assert_eq!(read_store(&p), Ok("Golf".into()));
        assert_eq!(read_store(&d.display().to_string()), Err(NoName::Unreadable), "a folder is not a name");
        let _ = std::fs::remove_dir_all(&d);
    }
}
