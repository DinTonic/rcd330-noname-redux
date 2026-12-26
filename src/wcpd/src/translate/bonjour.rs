//! carplayd's own Bonjour record kept off the Wi-Fi (src/plugin/wcpdev.c "bonjour" block, src/plugin/bjrule.h).
//!
//! The radio's carplayd registers its `_airplay._tcp.` record on every interface (its device plug-in gets no interface
//! name), so during a wireless session our Wi-Fi carried a second AirPlay receiver next to ours: carplayd's, at its own
//! port. The device plug-in inside carplayd registers that record LocalOnly instead while a wireless session runs, but
//! only when this translator's flag file asks for it with the line `bjlocal=1` (vmf.rs `flag`), i.e. unless
//! `WCP_BJLOCAL=0` (run.sh writes it for the card switch `wcp-bjstock`). An older wcpd writes no line: stock.
//!
//! `observe` is the car log's check: an `_airplay` record that our own host sends on the Wi-Fi and that is not ours is
//! decoded (instance, SRV port, target, TXT keys, source), at most once a minute, so each wireless start gets its own
//! line. With the fix on, no such line should appear in a wireless session; if one does, the plug-in log's `bonjour:`
//! lines and its last ActivateNetwork decision say why (a stock decision, a fallback, a refusal, or wcp-bjstock). Only
//! responses count (the iPhone's queries carry its cached records as known answers), and only from our own address
//! (the caller decides).
//!
//! Standard library only, no crate paths: `rustc --edition 2021 --test` runs these tests on any machine.

use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

static ON: AtomicBool = AtomicBool::new(false);
static RADIO_PORT: AtomicU16 = AtomicU16::new(5000);
/// When `observe` last logged: seconds since this process's first look plus 1 (0 = never).
static LAST: AtomicU64 = AtomicU64::new(0);
/// `observe` logs at most once per this many seconds (carplayd's announcement burst after a registration lasts ~7 s).
pub const EVERY_SECS: u64 = 60;

/// `WCP_BJLOCAL` as run.sh writes it: only `0` (spaces allowed) turns the fix off; missing or empty (the emulator kit
/// passes an empty value for "default") or anything else: on.
pub fn parse_env(v: Option<&str>) -> bool {
    v.map_or(true, |v| v.trim() != "0")
}

/// At the translator's start, before anything writes the plug-in's flag: on or off (WCP_BJLOCAL), and carplayd's
/// AirPlay port (WCP_RADIO), to name it in `observe`'s line.
pub fn configure(on: bool, radio_port: u16) {
    ON.store(on, Ordering::Relaxed);
    RADIO_PORT.store(radio_port, Ordering::Relaxed);
}

/// The plug-in's flag carries `bjlocal=1` only then (an older plug-in ignores the line).
pub fn enabled() -> bool {
    ON.load(Ordering::Relaxed)
}

/// The line for the plug-in's flag file: `bjlocal=1\n` when on, else nothing (pure, for the tests).
pub fn flag_line_for(on: bool) -> &'static str {
    if on { "bjlocal=1\n" } else { "" }
}

/// The line for the plug-in's flag file, as configured (vmf.rs `flag`).
pub fn flag_line() -> &'static str {
    flag_line_for(enabled())
}

/// The start line's words for the state.
pub fn describe(on: bool) -> &'static str {
    if on {
        "LocalOnly in wireless sessions, meant to keep it off the Wi-Fi (bjlocal=1 in the plug-in's flag; card wcp-bjstock turns it off)"
    } else {
        "on every interface as stock, also on the Wi-Fi (WCP_BJLOCAL=0: card wcp-bjstock; wcp-bjstock-off ends it)"
    }
}

/// One `_airplay._tcp.local` service found in a packet.
#[derive(Debug, Default, PartialEq)]
pub struct Record {
    pub instance: String,
    pub port: Option<u16>,
    pub target: Option<String>,
    pub txt: Vec<(String, String)>,
    /// Record types seen for it: "PTR", "SRV", "TXT".
    pub kinds: Vec<&'static str>,
    /// Every record of it had TTL 0 (a goodbye).
    pub goodbye: bool,
}

const SERVICE: [&str; 3] = ["_airplay", "_tcp", "local"];

/// A DNS name as labels (compression pointers followed, at most 64 steps); the index after the name.
fn labels(p: &[u8], mut i: usize) -> Option<(Vec<String>, usize)> {
    let mut out = Vec::new();
    let mut next = None;
    for _ in 0..64 {
        let n = *p.get(i)? as usize;
        if n == 0 {
            return Some((out, next.unwrap_or(i + 1)));
        }
        if n & 0xc0 == 0xc0 {
            let off = ((n & 0x3f) << 8) | *p.get(i + 1)? as usize;
            next.get_or_insert(i + 2);
            i = off;
            continue;
        }
        if n & 0xc0 != 0 {
            return None;
        }
        out.push(String::from_utf8_lossy(p.get(i + 1..i + 1 + n)?).into_owned());
        i += 1 + n;
    }
    None
}

fn is_service(l: &[String]) -> bool {
    l.len() == 3 && l.iter().zip(SERVICE).all(|(a, b)| a.eq_ignore_ascii_case(b))
}

/// "<instance>._airplay._tcp.local" -> the instance (one label, as AirPlay names are).
fn instance_of(l: &[String]) -> Option<String> {
    (l.len() == 4 && is_service(&l[1..])).then(|| l[0].clone())
}

/// Every `_airplay._tcp.local` service in an mDNS response (answer, authority and additional records), in order of
/// first appearance. Queries (QR bit clear) give nothing: their answer section holds the asker's known answers.
pub fn services(p: &[u8]) -> Vec<Record> {
    let mut out: Vec<Record> = Vec::new();
    if p.len() < 12 || p[2] & 0x80 == 0 {
        return out;
    }
    let count = |o: usize| u16::from_be_bytes([p[o], p[o + 1]]) as usize;
    let (qd, rr) = (count(4), count(6) + count(8) + count(10));
    let mut i = 12;
    for _ in 0..qd.min(32) {
        let Some((_, j)) = labels(p, i) else { return out };
        i = j + 4;
    }
    for _ in 0..rr.min(64) {
        let Some((name, j)) = labels(p, i) else { break };
        let Some(h) = p.get(j..j + 10) else { break };
        let ty = u16::from_be_bytes([h[0], h[1]]);
        let ttl = u32::from_be_bytes([h[4], h[5], h[6], h[7]]);
        let len = u16::from_be_bytes([h[8], h[9]]) as usize;
        let d0 = j + 10;
        let Some(data) = p.get(d0..d0 + len) else { break };
        i = d0 + len;
        let inst = match ty {
            12 if is_service(&name) => labels(p, d0).and_then(|(l, _)| instance_of(&l)),
            33 | 16 => instance_of(&name),
            _ => None,
        };
        let Some(inst) = inst else { continue };
        let k = match out.iter().position(|r| r.instance.eq_ignore_ascii_case(&inst)) {
            Some(k) => k,
            None => {
                out.push(Record { instance: inst, goodbye: true, ..Default::default() });
                out.len() - 1
            }
        };
        let r = &mut out[k];
        r.goodbye &= ttl == 0;
        match ty {
            12 => r.kinds.push("PTR"),
            33 => {
                r.kinds.push("SRV");
                if data.len() >= 7 {
                    r.port = Some(u16::from_be_bytes([data[4], data[5]]));
                    r.target = labels(p, d0 + 6).map(|(l, _)| l.join("."));
                }
            }
            _ => {
                r.kinds.push("TXT");
                let mut t = 0;
                while t < data.len() {
                    let n = data[t] as usize;
                    let Some(s) = data.get(t + 1..t + 1 + n) else { break };
                    let s = String::from_utf8_lossy(s).into_owned();
                    let (key, val) = s.split_once('=').unwrap_or((s.as_str(), ""));
                    if !key.is_empty() {
                        r.txt.push((key.to_string(), val.to_string()));
                    }
                    t += 1 + n;
                }
            }
        }
    }
    out
}

/// The first service in a response that is not ours: another instance name, and not our SRV port.
pub fn foreign(p: &[u8], ours: &str, our_port: u16) -> Option<Record> {
    services(p).into_iter().find(|r| !r.instance.eq_ignore_ascii_case(ours) && r.port != Some(our_port))
}

/// The log line for a record found by `foreign`.
pub fn line(r: &Record, iface: &str, from: &str, radio_port: u16, on: bool) -> String {
    const SHOW: [&str; 6] = ["deviceid", "model", "srcvers", "features", "flags", "protovers"];
    let port = match r.port {
        Some(p) if p == radio_port => format!("port {p} (carplayd's AirPlay port)"),
        Some(p) => format!("port {p}"),
        None => "no SRV in this packet".into(),
    };
    let mut txt: Vec<String> = r
        .txt
        .iter()
        .map(|(k, v)| if SHOW.iter().any(|s| k.eq_ignore_ascii_case(s)) { format!("{k}={}", v.chars().take(40).collect::<String>()) } else { k.clone() })
        .collect();
    txt.truncate(24);
    let state = if on {
        "the fix is on (bjlocal=1): see the plug-in log's last ActivateNetwork decision and its bonjour: lines"
    } else {
        "expected: wcp-bjstock (WCP_BJLOCAL=0)"
    };
    format!(
        "mDNS: the radio's own _airplay record on {iface}: \"{}\" {port}, target {}, TXT [{}], records {}{}, from {from}; {state} (at most one line a minute)",
        r.instance.chars().take(64).collect::<String>(),
        r.target.as_deref().unwrap_or("-"),
        txt.join(" "),
        r.kinds.join("/"),
        if r.goodbye { " (goodbye, TTL 0)" } else { "" },
    )
}

fn now_secs() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs() + 1
}

/// The line to log when our own host sends an `_airplay` record on `iface` that is not ours, at most once per
/// `EVERY_SECS`. `from_us` is asked only when the packet holds such a record (it may read the interface's addresses);
/// `from` is formatted only when a line is made (no work per packet).
pub fn observe(p: &[u8], from_us: impl FnOnce() -> bool, ours: &str, our_port: u16, from: impl std::fmt::Display, iface: &str) -> Option<String> {
    observe_at(now_secs(), p, from_us, ours, our_port, from, iface)
}

/// `observe` at a given time (seconds, >= 1), for the tests.
fn observe_at(now: u64, p: &[u8], from_us: impl FnOnce() -> bool, ours: &str, our_port: u16, from: impl std::fmt::Display, iface: &str) -> Option<String> {
    let last = LAST.load(Ordering::Relaxed);
    if last != 0 && now < last + EVERY_SECS {
        return None;
    }
    let r = foreign(p, ours, our_port)?;
    if !from_us() || LAST.compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return None;
    }
    Some(line(&r, iface, &from.to_string(), RADIO_PORT.load(Ordering::Relaxed), enabled()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(o: &mut Vec<u8>, n: &str) {
        for l in n.split('.').filter(|l| !l.is_empty()) {
            o.push(l.len() as u8);
            o.extend_from_slice(l.as_bytes());
        }
        o.push(0);
    }
    fn rr(o: &mut Vec<u8>, n: &str, ty: u16, ttl: u32, data: &[u8]) {
        name(o, n);
        o.extend_from_slice(&ty.to_be_bytes());
        o.extend_from_slice(&0x8001u16.to_be_bytes());
        o.extend_from_slice(&ttl.to_be_bytes());
        o.extend_from_slice(&(data.len() as u16).to_be_bytes());
        o.extend_from_slice(data);
    }
    /// An announcement as an mDNS responder sends it: PTR + SRV + TXT (+ an A record), response bit set.
    fn announce(inst: &str, port: u16, ttl: u32, response: bool) -> Vec<u8> {
        let mut p = vec![0, 0, if response { 0x84 } else { 0 }, 0, 0, 0, 0, 4, 0, 0, 0, 0];
        let full = format!("{inst}._airplay._tcp.local");
        let mut d = Vec::new();
        name(&mut d, &full);
        rr(&mut p, "_airplay._tcp.local", 12, ttl, &d);
        let mut s = vec![0, 0, 0, 0];
        s.extend_from_slice(&port.to_be_bytes());
        name(&mut s, "(none).local");
        rr(&mut p, &full, 33, ttl, &s);
        let mut t = Vec::new();
        for kv in ["deviceid=AA:BB:CC:DD:EE:FF", "features=0x1234,0x5", "model=AppleTV3,2", "srcvers=210.81", "pk=secret"] {
            t.push(kv.len() as u8);
            t.extend_from_slice(kv.as_bytes());
        }
        rr(&mut p, &full, 16, ttl, &t);
        rr(&mut p, "(none).local", 1, ttl, &[192, 168, 43, 1]);
        p
    }

    #[test]
    fn carplayds_announcement_decoded() {
        let p = announce("CarPlay", 5000, 4500, true);
        let r = foreign(&p, "RCD 330 Air BEEF", 7000).expect("found");
        assert_eq!(r.instance, "CarPlay");
        assert_eq!(r.port, Some(5000));
        assert_eq!(r.target.as_deref(), Some("(none).local"));
        assert_eq!(r.kinds, ["PTR", "SRV", "TXT"]);
        assert!(!r.goodbye);
        assert_eq!(r.txt[0], ("deviceid".into(), "AA:BB:CC:DD:EE:FF".into()));
        let l = line(&r, "wlan0", "[fe80::1%3]:5353", 5000, true);
        assert!(l.starts_with("mDNS: the radio's own _airplay record on wlan0: \"CarPlay\" port 5000 (carplayd's AirPlay port), target (none).local, TXT [deviceid=AA:BB:CC:DD:EE:FF features=0x1234,0x5 model=AppleTV3,2 srcvers=210.81 pk], records PTR/SRV/TXT, from [fe80::1%3]:5353; the fix is on (bjlocal=1): see the plug-in log's last ActivateNetwork decision"), "{l}");
        assert!(!l.contains("secret"), "only the listed keys carry values");
        assert!(line(&r, "lo", "127.0.0.1:5353", 5000, false).contains("expected: wcp-bjstock"));
    }

    #[test]
    fn ours_and_queries_are_not_foreign() {
        // our own announcement (looped back to our socket): same name, or our port
        assert_eq!(foreign(&announce("RCD 330 Air BEEF", 7000, 120, true), "RCD 330 Air BEEF", 7000), None);
        assert_eq!(foreign(&announce("rcd 330 air beef", 7000, 120, true), "RCD 330 Air BEEF", 7000), None, "case");
        assert_eq!(foreign(&announce("RCD330 AIR", 7000, 120, true), "RCD 330 Air BEEF", 7000), None, "an old name of ours, our port");
        // an iPhone's query that lists carplayd's cached record as a known answer: not a response
        assert_eq!(foreign(&announce("CarPlay", 5000, 4500, false), "RCD 330 Air BEEF", 7000), None);
        assert!(services(&[0; 11]).is_empty() && services(&[]).is_empty());
    }

    #[test]
    fn goodbye_and_lone_ptr() {
        let mut p = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0];
        let mut d = Vec::new();
        name(&mut d, "CarPlay._airplay._tcp.local");
        rr(&mut p, "_airplay._tcp.local", 12, 0, &d);
        let r = foreign(&p, "RCD 330 Air BEEF", 7000).unwrap();
        assert_eq!((r.instance.as_str(), r.port, r.goodbye), ("CarPlay", None, true));
        assert!(line(&r, "wlan0", "x", 5000, true).contains("no SRV in this packet, target -, TXT [], records PTR (goodbye, TTL 0)"));
    }

    #[test]
    fn compressed_names_and_garbage() {
        // PTR data and SRV/TXT owner names as compression pointers to the first name, as mDNSResponder writes them
        let mut p = vec![0, 0, 0x84, 0, 0, 0, 0, 2, 0, 0, 0, 0];
        name(&mut p, "_airplay._tcp.local"); // at 12
        p.extend_from_slice(&[0, 12, 0, 1, 0, 0, 0x11, 0x94]);
        let ptr_data_at = p.len() + 2;
        p.extend_from_slice(&[0, 10]);
        p.extend_from_slice(&[7]);
        p.extend_from_slice(b"CarPlay");
        p.extend_from_slice(&[0xc0, 12]); // -> _airplay._tcp.local
        p.extend_from_slice(&[0xc0, ptr_data_at as u8, 0, 33, 0x80, 1, 0, 0, 0, 120, 0, 8, 0, 0, 0, 0, 0x13, 0x88, 0xc0, 12]);
        let r = foreign(&p, "RCD 330 Air BEEF", 7000).unwrap();
        assert_eq!((r.instance.as_str(), r.port), ("CarPlay", Some(5000)));
        assert_eq!(r.kinds, ["PTR", "SRV"]);
        // truncated or looping packets: nothing, no panic
        for cut in 0..p.len() {
            let _ = services(&p[..cut]);
        }
        let mut lp = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0xc0, 12];
        lp.extend_from_slice(&[0; 10]);
        assert!(services(&lp).is_empty());
    }

    #[test]
    fn observe_at_most_once_a_minute_and_only_from_us() {
        // the only test that touches the process-wide "last logged" time (observe_at with made-up times)
        let carplay = announce("CarPlay", 5000, 4500, true);
        let ours = announce("RCD 330 Air BEEF", 7000, 120, true);
        let mut asked = false;
        assert_eq!(observe_at(100, &ours, || { asked = true; true }, "RCD 330 Air BEEF", 7000, "a", "wlan0"), None);
        assert!(!asked, "our own record: the source is not even looked at");
        assert_eq!(observe_at(100, &carplay, || false, "RCD 330 Air BEEF", 7000, "[fe80::9]:5353", "wlan0"), None, "not from us");
        let from: std::net::SocketAddr = "127.0.0.1:5353".parse().unwrap();
        let l = observe_at(100, &carplay, || true, "RCD 330 Air BEEF", 7000, &from, "lo").expect("first sight");
        assert!(l.contains("\"CarPlay\" port 5000") && l.contains("from 127.0.0.1:5353") && l.contains("(at most one line a minute)"), "{l}");
        // the rest of carplayd's announcement burst (+1/+3/+7 s): no more lines; the source is not even looked at
        for t in [101, 103, 107, 100 + EVERY_SECS - 1] {
            assert_eq!(observe_at(t, &carplay, || panic!("asked within the minute"), "RCD 330 Air BEEF", 7000, "x", "lo"), None, "t={t}");
        }
        // the next wireless start a minute or more later: its own line
        assert!(observe_at(100 + EVERY_SECS, &carplay, || true, "RCD 330 Air BEEF", 7000, "y", "lo").is_some());
        assert_eq!(observe_at(100 + EVERY_SECS + 3, &carplay, || true, "RCD 330 Air BEEF", 7000, "z", "lo"), None);
    }

    #[test]
    fn flag_line_and_env() {
        // the switch as run.sh writes it (ap.env) and as the emulator kit passes it (empty = default)
        assert!(parse_env(None) && parse_env(Some("")) && parse_env(Some("1")) && parse_env(Some(" 1\n")));
        assert!(!parse_env(Some("0")) && !parse_env(Some(" 0 ")) && !parse_env(Some("0\n")));
        assert!(parse_env(Some("00")) && parse_env(Some("off")), "only 0 turns it off (as WCP_SKIPENC)");
        // the plug-in's flag line: exactly one whole line when on, nothing when off (bjrule.h bj_flag_on reads it)
        assert_eq!(flag_line_for(true), "bjlocal=1\n");
        assert_eq!(flag_line_for(false), "");
        assert_eq!(flag_line_for(parse_env(Some("0"))), "");
        assert_eq!(flag_line_for(parse_env(None)), "bjlocal=1\n");
        // the start line's words
        assert!(describe(true).contains("bjlocal=1") && describe(true).contains("wcp-bjstock") && describe(true).starts_with("LocalOnly in wireless sessions"));
        assert!(describe(false).contains("WCP_BJLOCAL=0"));
    }
}
