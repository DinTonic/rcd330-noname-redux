//! (Off by default) Keep-awake: while a session runs and the iPhone has sent no
//! video for `every` (default 20 ms), one tiny IPv6 packet to the session's iPhone every `every`, so its power save
//! never sees a quiet link (seen on the radio: the first frame after a quiet spell came 50-100 ms late; whether a packet from us
//! prevents that is the test). Echo mode: ICMPv6 echo request (every IPv6 node answers, RFC 4443 4.1; the answer is
//! made in the iPhone's kernel, no app and no AirPlay socket sees it; its round trip is logged). Silent mode: next
//! header 59, taken as unicast data and dropped without an answer (RFC 8200 4.7). Nothing while video flows; nothing
//! after 60 s of quiet; the thread ends with the session (`alive`). Off unless WCP_KEEPAWAKE (ap.env, written by run.sh
//! for the card words `keepawake`, `keepawake<ms>`, `keepawakesilent`, `keepawakevo` in wcp-ap.txt).
//! Written small (wcpd sits uncompressed on the radio's flash, close to its 6144 KiB budget): one clock (ns since the
//! session's `Stats::start`, the same as `last_video_ns`), fixed tables, few log formats.
use super::media::Stats;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub every_ms: u64,
    pub silent: bool,
    /// IPv6 traffic class: 0xA0 = AC_VI (default), 0xC0 = AC_VO (`vo`).
    pub tclass: i32,
}

/// WCP_KEEPAWAKE = `<ms>[:silent][:vo]`, ms 5..=1000; unset, empty, `0`, `off` = off (Ok(None)); anything else = Err
/// (Config::from_lookup treats it as off without a line of its own: run.sh checks the card's value, 5-1000, and logs
/// it before it writes WCP_KEEPAWAKE).
#[inline(never)] // (one copy)
pub fn parse(v: Option<&str>) -> Result<Option<Settings>, ()> {
    // (by hand on bytes, no string machinery: wcpd's flash budget) the digits, then the words in either order
    let v = v.unwrap_or("").trim().as_bytes();
    if matches!(v, b"" | b"0" | b"off") {
        return Ok(None);
    }
    let (mut ms, mut n) = (0u64, 0);
    while n < v.len() && v[n].is_ascii_digit() && n < 5 {
        ms = ms * 10 + (v[n] - b'0') as u64;
        n += 1;
    }
    let (silent, vo) = match &v[n..] {
        b"" => (false, false),
        b":silent" => (true, false),
        b":vo" => (false, true),
        b":silent:vo" | b":vo:silent" => (true, true),
        _ => return Err(()),
    };
    if !(5..=1000).contains(&ms) {
        return Err(());
    }
    Ok(Some(Settings { every_ms: ms, silent, tclass: if vo { 0xC0 } else { 0xA0 } }))
}

const MS: u64 = 1_000_000;
/// No sends after this much quiet (CarPlay in the background, a kept standby session): let the iPhone sleep. Long
/// enough to cover a scroll start after a still 0-fps screen (research: hitches gather there).
pub const QUIET_CAP_NS: u64 = 60_000 * MS;
/// An echo request with no answer after this long gets a "no answer" line (and counts as such in the totals).
pub const ANSWER_WAIT_NS: u64 = 100 * MS;
/// An answer this slow (or none) gets a line of its own, with the probe's send time.
pub const SLOW_MS: u32 = 50;
/// At most this many probe lines per 10-s window (then only counted).
const LINES_PER_WINDOW: u32 = 60;
/// Requests waited for at once (slot = seq % PENDING; at 5 ms, 20 fit in ANSWER_WAIT; an overwritten one is dropped).
const PENDING: usize = 32;

/// 0 = send now; else wait this many ns. `quiet` = ns since the last video frame (None before the first one),
/// `since_send` = ns since our last send (u64::MAX: none yet).
pub fn decide(every: u64, quiet: Option<u64>, since_send: u64) -> u64 {
    match quiet {
        None => every,
        Some(q) if q >= QUIET_CAP_NS => 100 * MS,
        Some(q) if q < every => every - q,
        Some(_) => every.saturating_sub(since_send),
    }
}

/// ICMPv6 echo request (the kernel fills in the checksum on a raw ICMPv6 socket): id, seq, 8 bytes of send time.
pub fn echo(id: u16, seq: u16, t_ns: u64) -> [u8; 16] {
    let mut p = [0u8; 16];
    p[0] = 128;
    p[4..6].copy_from_slice(&id.to_be_bytes());
    p[6..8].copy_from_slice(&seq.to_be_bytes());
    p[8..16].copy_from_slice(&t_ns.to_be_bytes());
    p
}

/// Our echo reply (type 129, our id): its seq and send time.
pub fn reply_of(b: &[u8], id: u16) -> Option<(u16, u64)> {
    (b.len() >= 16 && b[0] == 129 && b[1] == 0 && b[4..6] == id.to_be_bytes())
        .then(|| (u16::from_be_bytes([b[6], b[7]]), u64::from_be_bytes(b[8..16].try_into().unwrap())))
}

/// Sent / answered / errors / no answer in ANSWER_WAIT so far in the session (`late` of those answered later; the
/// rest lost), and the round trips in buckets <=5, 10, 20, 50, 100, >100 ms.
/// (u32: wcpd's flash budget; 4 billion probes would take 2.7 years at 20 ms)
#[derive(Default, Debug)]
pub struct Tally {
    pub sent: u32,
    pub answered: u32,
    pub errors: u32,
    pub unanswered: u32,
    pub late: u32,
    pub rtt: [u32; 6],
    pub max_ms: u32,
}
impl Tally {
    pub fn answer(&mut self, ms: u32) {
        self.answered += 1;
        self.rtt[[5, 10, 20, 50, 100].iter().position(|e| ms <= *e).unwrap_or(5)] += 1;
        self.max_ms = self.max_ms.max(ms);
    }
    pub fn line(&self, what: &str) -> String {
        let r = &self.rtt;
        format!(
            "keepawake {what}: sent {} answered {} errors {} over 100ms {} (lost {}) rtt<=5/10/20/50/100/>100ms {r:?} max {} ms",
            self.sent, self.answered, self.errors, self.unanswered, self.unanswered.saturating_sub(self.late), self.max_ms
        )
    }
    fn say(&self, what: &str) {
        super::log(&self.line(what));
    }
}

/// Echo requests waiting for their answer: per slot (seq % PENDING) the seq and its send time + 1 (0 = free).
pub struct Pending([(u16, u64); PENDING]);
impl Default for Pending {
    fn default() -> Pending {
        Pending([(0, 0); PENDING])
    }
}
impl Pending {
    pub fn sent(&mut self, seq: u16, t_ns: u64) {
        self.0[seq as usize % PENDING] = (seq, t_ns + 1);
    }
    /// An answer came: no longer waited for. False if it was not waited for (came after ANSWER_WAIT, or a duplicate).
    pub fn answered(&mut self, seq: u16) -> bool {
        let e = &mut self.0[seq as usize % PENDING];
        let w = e.0 == seq && e.1 != 0;
        if w {
            e.1 = 0;
        }
        w
    }
    pub fn waiting(&self) -> bool {
        self.0.iter().any(|e| e.1 != 0)
    }
    /// Takes out the requests sent ANSWER_WAIT or more before `now`: calls `f(seq, ns since sent)` for each.
    pub fn expired(&mut self, now: u64, mut f: impl FnMut(u16, u64)) {
        for e in self.0.iter_mut() {
            if e.1 != 0 && now + 1 >= e.1 + ANSWER_WAIT_NS {
                f(e.0, now + 1 - e.1);
                e.1 = 0;
            }
        }
    }
}

/// The module's one way to log (not inlined, no String per call site: wcpd's flash budget).
#[inline(never)]
fn say(a: std::fmt::Arguments) {
    super::log(&a.to_string());
}

pub fn link_local(ip: &Ipv6Addr) -> bool {
    ip.segments()[0] & 0xffc0 == 0xfe80
}

fn sockaddr(ip: &Ipv6Addr, scope: u32) -> libc::sockaddr_in6 {
    // SAFETY: plain C struct, all-zero is valid
    let mut a: libc::sockaddr_in6 = unsafe { std::mem::zeroed() };
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        a.sin6_len = std::mem::size_of::<libc::sockaddr_in6>() as u8;
    }
    a.sin6_family = libc::AF_INET6 as libc::sa_family_t;
    a.sin6_addr.s6_addr = ip.octets();
    a.sin6_scope_id = scope;
    a
}

/// ICMP6_FILTER (linux/icmpv6.h: option 1 at level IPPROTO_ICMPV6; a set bit blocks that type): only type 129.
#[cfg(target_os = "linux")]
pub fn echo_reply_filter() -> [u32; 8] {
    let mut f = [u32::MAX; 8];
    f[129 >> 5] &= !(1u32 << (129 & 31));
    f
}

/// The raw socket, and whether the traffic class and (echo mode, Linux) the echo-reply filter were set.
fn open(s: &Settings) -> Option<(i32, bool, bool)> {
    let proto = if s.silent { 59 } else { libc::IPPROTO_ICMPV6 };
    // SAFETY: plain socket calls on our own descriptor
    unsafe {
        let fd = libc::socket(libc::AF_INET6, libc::SOCK_RAW, proto);
        if fd < 0 {
            return None;
        }
        libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        let tc: libc::c_int = s.tclass;
        let class = libc::setsockopt(fd, libc::IPPROTO_IPV6, libc::IPV6_TCLASS, &tc as *const _ as *const libc::c_void, 4) == 0;
        #[cfg(target_os = "linux")]
        let filter = !s.silent && {
            let f = echo_reply_filter();
            libc::setsockopt(fd, libc::IPPROTO_ICMPV6, 1, f.as_ptr() as *const libc::c_void, 32) == 0
        };
        #[cfg(not(target_os = "linux"))]
        let filter = false;
        Some((fd, class, filter))
    }
}

/// How long ago the kernel received the last packet read from `fd` (SIOCGSTAMP), so a busy CPU does not add to the
/// round trip; 0 when unknown.
#[cfg(target_os = "linux")]
fn rx_age_ns(fd: i32) -> u64 {
    // SAFETY: SIOCGSTAMP (old timeval: two longs) and clock_gettime into locals
    unsafe {
        let mut tv = [0 as libc::c_long; 2];
        let mut ts: libc::timespec = std::mem::zeroed();
        if libc::ioctl(fd, 0x8906, tv.as_mut_ptr()) != 0 || libc::clock_gettime(libc::CLOCK_REALTIME, &mut ts) != 0 {
            return 0;
        }
        let now = ts.tv_sec as i64 * 1_000_000_000 + ts.tv_nsec as i64;
        let age = now - (tv[0] as i64 * 1_000_000_000 + tv[1] as i64 * 1000);
        if (0..1_000_000_000).contains(&age) { age as u64 } else { 0 }
    }
}
#[cfg(not(target_os = "linux"))]
fn rx_age_ns(_: i32) -> u64 {
    0
}

fn send(fd: i32, p: &[u8], to: &libc::sockaddr_in6) -> isize {
    // SAFETY: valid buffer and address
    unsafe { libc::sendto(fd, p.as_ptr() as *const libc::c_void, p.len(), 0, to as *const _ as *const libc::sockaddr, std::mem::size_of_val(to) as libc::socklen_t) }
}

/// The scope to send to `ip` with: the session's own (from the iPhone's connection) when it has one, otherwise
/// `iface_index()` for a link-local address (a fe80:: address without a scope goes out by the routing table, which may
/// pick another interface, e.g. usb0); 0 for a global address (none needed) or when nothing was found.
pub fn pick_scope(ip: &Ipv6Addr, session_scope: u32, iface_index: impl FnOnce() -> u32) -> u32 {
    match (link_local(ip), session_scope) {
        (false, _) => 0,
        (true, 0) => iface_index(),
        (true, s) => s,
    }
}

/// Started by `setup_session` when WCP_KEEPAWAKE is on: one thread for the session, IPv6 iPhones only.
/// `session_scope` = the scope id of the iPhone's connection (0 = none).
pub fn spawn(s: Settings, phone: IpAddr, session_scope: u32, iface: &str, stats: Arc<Stats>, alive: Arc<AtomicBool>) {
    let mut name = [0u8; 17];
    let k = iface.len().min(16);
    name[..k].copy_from_slice(&iface.as_bytes()[..k]);
    if let IpAddr::V6(ip) = phone {
        // SAFETY: a NUL-terminated name (at most 16 bytes, then zeros)
        let sc = pick_scope(&ip, session_scope, || unsafe { libc::if_nametoindex(name.as_ptr() as *const libc::c_char) });
        if sc != 0 || !link_local(&ip) {
            // (std's plain spawn, the kernel name set by the thread: one generic copy less than thr::spawn's Builder)
            std::thread::spawn(move || {
                crate::thr::set_name("keepawake");
                run(s, ip, sc, session_scope, stats, alive)
            });
            return;
        }
    }
    // an IPv4 iPhone (never seen on the car), or a fe80:: one with no scope found (every send would fail)
    say(format_args!("keepawake: not started for {phone} ({iface})"));
}

fn run(s: Settings, ip: Ipv6Addr, scope: u32, session_scope: u32, stats: Arc<Stats>, alive: Arc<AtomicBool>) {
    let oops = |what: &str| say(format_args!("keepawake: {what}: errno {}", std::io::Error::last_os_error().raw_os_error().unwrap_or(0)));
    let Some((fd, class, filter)) = open(&s) else { return oops("off, no raw IPv6 socket") };
    let to = sockaddr(&ip, scope);
    let every = s.every_ms * MS;
    let id = std::process::id() as u16 ^ 0x4b41;
    let now = || now_ns(&stats);
    // (one line: mode, interval, address with its scope and where the scope came from, the socket options)
    say(format_args!(
        "keepawake: {} every {} ms, class 0x{:X}{}, to {ip}%{scope}{}{}",
        if s.silent { "silent" } else { "echo" },
        s.every_ms,
        s.tclass,
        if class { "" } else { " NOT set" },
        if session_scope != 0 { " (session)" } else if scope != 0 { " (iface)" } else { "" },
        if s.silent || filter { "" } else { ", NO echo-reply filter" }
    ));
    // (the 10-s lines carry the session's running totals: the difference of two lines = those 10 s)
    let (mut all, mut logged, mut seq, mut lines) = (Tally::default(), 0u32, 0u16, 0u32);
    let mut pending = Pending::default();
    let (mut last_send, mut next_log) = (None::<u64>, now() + 10_000 * MS);
    let mut buf = [0u8; 128];
    while alive.load(Ordering::Relaxed) {
        let t = now();
        let lv = stats.last_video_ns.load(Ordering::Relaxed);
        let mut wait = decide(every, (lv != 0).then(|| t.saturating_sub(lv)), last_send.map_or(u64::MAX, |l| t - l));
        if wait == 0 {
            let r = if s.silent { send(fd, &[0u8; 8], &to) } else { send(fd, &echo(id, seq, t), &to) };
            if r < 0 {
                if all.errors == 0 {
                    oops("first send error");
                }
                all.errors += 1;
            } else {
                // (only a packet that went out counts for the hitch lines)
                stats.ka_last_ns.store(t + 1, Ordering::Relaxed);
                if !s.silent {
                    pending.sent(seq, t);
                }
            }
            // (the schedule, not the actual send time: a wake-up that came late (timer slack, a busy CPU) does not
            // stretch the interval; after a pause (video, or a send more than one interval late) it starts again from t)
            let nominal = last_send.map_or(t, |l| if t - l < 2 * every { l + every } else { t });
            (all.sent, seq, last_send, wait) = (all.sent + 1, seq.wrapping_add(1), Some(nominal), every);
        }
        if pending.waiting() {
            // requests wait for answers: wake at least every 25 ms to see which ran out
            wait = wait.min(ANSWER_WAIT_NS / 4);
        }
        let mut pfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        // SAFETY: one pollfd; then non-blocking reads into a local buffer
        if unsafe { libc::poll(&mut pfd, 1, (wait.div_ceil(MS)).clamp(1, 1000) as libc::c_int) } > 0 {
            loop {
                let mut src = sockaddr(&Ipv6Addr::UNSPECIFIED, 0);
                let mut fl = std::mem::size_of_val(&src) as libc::socklen_t;
                let n = unsafe { libc::recvfrom(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len(), libc::MSG_DONTWAIT, &mut src as *mut _ as *mut libc::sockaddr, &mut fl) };
                if n <= 0 {
                    break;
                }
                let Some((rseq, ts)) = reply_of(&buf[..n as usize], id).filter(|_| !s.silent && src.sin6_addr.s6_addr == ip.octets()) else { continue };
                let age = rx_age_ns(fd);
                let at = now().saturating_sub(age);
                let ms = (at.saturating_sub(ts) / MS) as u32;
                let waited = pending.answered(rseq);
                if !waited {
                    all.late += 1;
                }
                all.answer(ms);
                stats.ka_ans_ns.store(at + 1, Ordering::Relaxed);
                stats.ka_ans_rtt.store(ms as u64, Ordering::Relaxed);
                if ms >= SLOW_MS && lines < LINES_PER_WINDOW {
                    lines += 1;
                    say(format_args!("keepawake: probe {rseq} at {} ms: answer after {ms} ms (read {} ms later)", ts / MS, age / MS));
                }
            }
        }
        let t = now();
        pending.expired(t, |pseq, ago| {
            all.unanswered += 1;
            if lines < LINES_PER_WINDOW {
                lines += 1;
                say(format_args!("keepawake: probe {pseq} at {} ms: no answer in {} ms", (t - ago) / MS, ago / MS));
            }
        });
        if now() >= next_log {
            if all.sent != logged {
                all.say("so far");
            }
            (logged, lines, next_log) = (all.sent, 0, next_log + 10_000 * MS);
        }
    }
    all.say("session");
    // SAFETY: our descriptor, closed once
    unsafe { libc::close(fd) };
}

/// ns since the session's start (`Stats::start`: the clock of `last_video_ns` and `ka_last_ns`).
#[inline(never)]
fn now_ns(st: &Stats) -> u64 {
    super::media::ns(st.start.elapsed())
}

/// (for the `hitch` lines) once keep-awake has sent in this session: `; at T ms; keepawake N ms before` (its last send
/// before this frame, T on the probe lines' clock) and, once one came, `; answer M ms before (rtt R ms)`; else nothing
/// (off: the lines unchanged). `frame_ns` = the hitch frame's arrival, ns after `stats.start`.
#[inline(never)]
pub fn hitch_field(stats: &Stats, frame_ns: u64, line: &mut String) {
    use std::fmt::Write;
    if let k @ 1.. = stats.ka_last_ns.load(Ordering::Relaxed) {
        let _ = write!(line, "; at {} ms; keepawake {} ms before", frame_ns / MS, frame_ns.saturating_sub(k - 1) / MS);
        if let a @ 1.. = stats.ka_ans_ns.load(Ordering::Relaxed) {
            let _ = write!(line, "; answer {} ms before (rtt {} ms)", frame_ns.saturating_sub(a - 1) / MS, stats.ka_ans_rtt.load(Ordering::Relaxed));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_values() {
        assert_eq!(parse(None), Ok(None));
        assert_eq!(parse(Some(" off ")), Ok(None));
        assert_eq!(parse(Some("0")), Ok(None));
        assert_eq!(parse(Some("")), Ok(None));
        assert_eq!(parse(Some("20")), Ok(Some(Settings { every_ms: 20, silent: false, tclass: 0xA0 })));
        assert_eq!(parse(Some("15:silent:vo")), Ok(Some(Settings { every_ms: 15, silent: true, tclass: 0xC0 })));
        assert_eq!(parse(Some("20:vo")), Ok(Some(Settings { every_ms: 20, silent: false, tclass: 0xC0 })));
        assert_eq!(parse(Some("5")).unwrap().unwrap().every_ms, 5);
        assert_eq!(parse(Some("1000")).unwrap().unwrap().every_ms, 1000);
        assert!(parse(Some("4")).is_err() && parse(Some("1001")).is_err() && parse(Some("x")).is_err() && parse(Some(":silent")).is_err());
        assert!(parse(Some("20:loud")).is_err(), "an unknown word turns it off, not on with defaults");
        assert!(parse(Some("100000")).is_err() && parse(Some("20:silent:silent")).is_err() && parse(Some("20:")).is_err());
        assert_eq!(parse(Some(" 20:vo:silent ")), Ok(Some(Settings { every_ms: 20, silent: true, tclass: 0xC0 })));
    }

    #[test]
    fn sends_only_in_quiet_spells() {
        let e = 20 * MS;
        assert_eq!(decide(e, None, u64::MAX), e, "before the first frame: nothing");
        assert_eq!(decide(e, Some(5 * MS), u64::MAX), 15 * MS, "video 5 ms ago: wait until 20 ms quiet");
        assert_eq!(decide(e, Some(20 * MS), u64::MAX), 0);
        assert_eq!(decide(e, Some(30 * MS), 8 * MS), 12 * MS, "at most one per interval");
        assert_eq!(decide(e, Some(45 * MS), 20 * MS), 0);
        assert_eq!(decide(e, Some(QUIET_CAP_NS - MS), 20 * MS), 0, "still inside the 60 s");
        assert_eq!(decide(e, Some(QUIET_CAP_NS), u64::MAX), 100 * MS, "60 s quiet: the iPhone may sleep");
    }

    /// A simulated 74 s at 1 ms steps: video at 60 fps for 2 s, a 300 ms still spell, video again until 4 s, then 70 s
    /// of quiet. Sends only in the still spell (about one per 20 ms after its first 20 ms) and in the first 60 s of the
    /// long quiet; none while video flows.
    #[test]
    fn simulated_session_sends_only_when_quiet() {
        let e = 20 * MS;
        let video = |t: u64| t < 2000 || (2300..4000).contains(&t);
        let (mut last_video, mut last_send, mut sends) = (None::<u64>, None::<u64>, Vec::new());
        for t in 0..74_000u64 {
            if video(t) && t % 16 == 0 {
                last_video = Some(t);
            }
            let quiet = last_video.map(|v| (t - v) * MS);
            if decide(e, quiet, last_send.map_or(u64::MAX, |s| (t - s) * MS)) == 0 {
                sends.push(t);
                last_send = Some(t);
            }
        }
        assert!(sends.iter().all(|&t| !(0..1990).contains(&t)), "none while video flows: {:?}", &sends[..5.min(sends.len())]);
        let still = sends.iter().filter(|&&t| (2000..2300).contains(&t)).count();
        assert!((13..=15).contains(&still), "about one per 20 ms in the 300 ms still spell: {still}");
        assert_eq!(sends.iter().filter(|&&t| (2300..3990).contains(&t)).count(), 0, "none while video flows again");
        let tail = sends.iter().filter(|&&t| t >= 4000).count();
        assert!((2990..=3000).contains(&tail), "60 s of quiet at 20 ms: {tail}");
        assert!(sends.iter().all(|&t| t < 3984 + 60_000), "none after 60 s of quiet");
    }

    #[test]
    fn echo_round_trip() {
        let mut p = echo(0x1234, 7, 123_456_789);
        assert_eq!(&p[..8], &[128, 0, 0, 0, 0x12, 0x34, 0, 7]);
        assert_eq!(reply_of(&p, 0x1234), None, "our own request is not an answer");
        p[0] = 129;
        assert_eq!(reply_of(&p, 0x1234), Some((7, 123_456_789)));
        assert_eq!(reply_of(&p, 0x1235), None, "someone else's ping");
        assert_eq!(reply_of(&p[..15], 0x1234), None);
    }

    #[test]
    fn tally_buckets() {
        let mut t = Tally::default();
        for ms in [0, 5, 6, 20, 51, 100, 250] {
            t.answer(ms);
        }
        t.sent = 8;
        t.unanswered = 2;
        t.late = 1;
        assert_eq!(t.rtt, [2, 1, 1, 0, 2, 1]);
        assert_eq!(t.line("x"), "keepawake x: sent 8 answered 7 errors 0 over 100ms 2 (lost 1) rtt<=5/10/20/50/100/>100ms [2, 1, 1, 0, 2, 1] max 250 ms");
        assert!(link_local(&"fe80::abcd:ef01:2345:6711".parse().unwrap()) && !link_local(&"2001:db8::1".parse().unwrap()));
    }

    #[test]
    fn unanswered_probes_run_out() {
        let mut p = Pending::default();
        let mut got = Vec::new();
        p.sent(1, 0);
        p.sent(2, 20 * MS);
        p.sent(3, 40 * MS);
        assert!(p.answered(2));
        assert!(!p.answered(99), "not waited for: nothing happens");
        p.expired(99 * MS, |s, a| got.push((s, a)));
        assert!(got.is_empty());
        p.expired(141 * MS, |s, a| got.push((s, a)));
        assert_eq!(got, vec![(1, 141 * MS), (3, 101 * MS)], "the answered one is not reported");
        got.clear();
        p.expired(500 * MS, |s, a| got.push((s, a)));
        assert!(got.is_empty() && !p.waiting(), "each reported once");
        assert!(!p.answered(1), "an answer after its expiry is late, not waited for");
        // a slot reused by a later seq: the older one is dropped, the answer to the old seq does not clear the new one
        p.sent(5, 600 * MS);
        p.sent(5 + PENDING as u16, 610 * MS);
        assert!(!p.answered(5));
        p.expired(800 * MS, |s, a| got.push((s, a)));
        assert_eq!(got, vec![(5 + PENDING as u16, 190 * MS)]);
    }

    #[test]
    fn scope_choice() {
        let ll: Ipv6Addr = "fe80::1".parse().unwrap();
        let g: Ipv6Addr = "2001:db8::1".parse().unwrap();
        assert_eq!(pick_scope(&ll, 7, || panic!("not asked")), 7, "the session's scope first");
        assert_eq!(pick_scope(&ll, 0, || 3), 3, "else the interface's index");
        assert_eq!(pick_scope(&ll, 0, || 0), 0);
        assert_eq!(pick_scope(&g, 0, || panic!("not asked")), 0, "a global address needs none");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn filter_lets_only_echo_replies_in() {
        let f = echo_reply_filter();
        let blocked = |t: u32| f[(t >> 5) as usize] & (1 << (t & 31)) != 0;
        assert!(!blocked(129));
        assert!(blocked(128) && blocked(135) && blocked(136) && blocked(134) && blocked(1));
    }

    #[test]
    fn hitch_field_only_when_on() {
        let st = Stats::default();
        let f = |frame| {
            let mut l = String::from("hitch");
            hitch_field(&st, frame, &mut l);
            l
        };
        assert_eq!(f(5_000 * MS), "hitch", "off (or nothing sent yet): the hitch line as before");
        st.ka_last_ns.store(4_970 * MS + 1, Ordering::Relaxed);
        assert_eq!(f(5_000 * MS), "hitch; at 5000 ms; keepawake 30 ms before");
        st.ka_last_ns.store(5_001 * MS + 1, Ordering::Relaxed);
        assert_eq!(f(5_000 * MS), "hitch; at 5000 ms; keepawake 0 ms before", "a send just after the frame");
        st.ka_ans_ns.store(4_940 * MS + 1, Ordering::Relaxed);
        st.ka_ans_rtt.store(7, Ordering::Relaxed);
        assert_eq!(f(5_000 * MS), "hitch; at 5000 ms; keepawake 0 ms before; answer 60 ms before (rtt 7 ms)");
    }

    /// (needs root and IPv6 on the build machine; run in the Docker build container, e.g.
    /// `docker run --network none --cap-add NET_ADMIN --sysctl net.ipv6.conf.all.disable_ipv6=0 ...`, then
    /// `busybox ifconfig lo add fe80::1/64` and `cargo test --release -- --ignored real_socket --nocapture`)
    /// The real raw sockets: an echo request to ::1 through `open`'s socket and filter is answered by the kernel and
    /// parsed back as ours; the same to a link-local address with the scope from the interface's index; a silent (next
    /// header 59) packet is sent without an error.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore]
    fn real_socket() {
        let (fd, class, filter) = open(&Settings { every_ms: 20, silent: false, tclass: 0xA0 }).expect("raw ICMPv6 socket (root?)");
        println!("echo socket: class set {class}, echo-reply filter {filter}");
        assert!(class && filter);
        let id = 0x7777u16;
        let ask = |ip: Ipv6Addr, scope: u32, seq: u16| -> Option<(u16, u64)> {
            let r = send(fd, &echo(id, seq, 99), &sockaddr(&ip, scope));
            assert_eq!(r, 16, "send to {ip}%{scope}: {}", std::io::Error::last_os_error());
            for _ in 0..20 {
                let mut pfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
                if unsafe { libc::poll(&mut pfd, 1, 100) } <= 0 {
                    continue;
                }
                let mut src = sockaddr(&Ipv6Addr::UNSPECIFIED, 0);
                let mut fl = std::mem::size_of_val(&src) as libc::socklen_t;
                let mut b = [0u8; 128];
                let n = unsafe { libc::recvfrom(fd, b.as_mut_ptr() as *mut libc::c_void, b.len(), libc::MSG_DONTWAIT, &mut src as *mut _ as *mut libc::sockaddr, &mut fl) };
                if n > 0 {
                    assert_ne!(b[0], 128, "the filter keeps our own request (type 128) out");
                    if src.sin6_addr.s6_addr == ip.octets() {
                        if let Some(x) = reply_of(&b[..n as usize], id) {
                            return Some(x);
                        }
                    }
                }
            }
            None
        };
        let got = ask(Ipv6Addr::LOCALHOST, 0, 42);
        println!("::1: answer {got:?}");
        assert_eq!(got, Some((42, 99)));
        let ll = std::fs::read_to_string("/proc/net/if_inet6").unwrap_or_default().lines().find_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            (f.len() >= 6 && f[3] == "20").then(|| (f[0].to_string(), f[5].to_string()))
        });
        match ll {
            None => println!("link-local: none on this machine (IPv6 off?): not tried"),
            Some((hex, ifn)) => {
                let b: Vec<u8> = (0..16).map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap()).collect();
                let ip = Ipv6Addr::from(<[u8; 16]>::try_from(b).unwrap());
                let c = std::ffi::CString::new(ifn.clone()).unwrap();
                let scope = pick_scope(&ip, 0, || unsafe { libc::if_nametoindex(c.as_ptr()) });
                assert!(scope != 0, "{ifn} has an index");
                let got = ask(ip, scope, 43);
                println!("link-local: {ip}%{scope} ({ifn}, scope from the interface's index): answer {got:?}");
                assert_eq!(got, Some((43, 99)));
                let r0 = send(fd, &echo(id, 44, 99), &sockaddr(&ip, 0));
                println!("link-local without a scope: sendto returned {r0} ({})", if r0 < 0 { std::io::Error::last_os_error().to_string() } else { "accepted by this kernel".into() });
            }
        }
        unsafe { libc::close(fd) };
        let (fd, class, _) = open(&Settings { every_ms: 20, silent: true, tclass: 0xC0 }).expect("raw next-header-59 socket");
        let r = send(fd, &[0u8; 8], &sockaddr(&Ipv6Addr::LOCALHOST, 0));
        println!("silent socket: class set {class}, send returned {r}");
        assert_eq!(r, 8, "silent send: {}", std::io::Error::last_os_error());
        unsafe { libc::close(fd) };
    }

    /// (needs root, like real_socket) The whole keep-awake thread against ::1 (the kernel answers): video "flows"
    /// (last_video_ns renewed every 8 ms) for 300 ms, then 11 s of quiet, then the session ends. Nothing is sent while
    /// video flows; sends start after 20 ms of quiet; the kernel's answers come back; a `so far` line after 10 s and a
    /// `session` line at the end (printed: --nocapture).
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore]
    fn real_loop() {
        use std::time::Duration;
        let stats = Arc::new(Stats::default());
        let alive = Arc::new(AtomicBool::new(true));
        let s = Settings { every_ms: 20, silent: false, tclass: 0xA0 };
        spawn(s, IpAddr::V6(Ipv6Addr::LOCALHOST), 0, "lo", stats.clone(), alive.clone());
        let t0 = std::time::Instant::now();
        while t0.elapsed() < Duration::from_millis(300) {
            stats.last_video_ns.store(now_ns(&stats).max(1), Ordering::Relaxed);
            // (8 ms: this VM's sleeps overshoot by up to ~6 ms; 16 ms + 6 would be a real 20-ms quiet spell)
            std::thread::sleep(Duration::from_millis(8));
            assert_eq!(stats.ka_last_ns.load(Ordering::Relaxed), 0, "nothing while video flows");
        }
        let stop = now_ns(&stats);
        std::thread::sleep(Duration::from_millis(11_000));
        let k = stats.ka_last_ns.load(Ordering::Relaxed);
        println!("last send {} ms after the video stopped", (k - 1 - stop) / MS);
        assert!(k > stop + 20 * MS, "sends after the video stopped");
        let mut l = String::from("hitch");
        hitch_field(&stats, now_ns(&stats), &mut l);
        println!("{l}");
        alive.store(false, Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(1_200));
    }
}
