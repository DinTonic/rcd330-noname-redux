//! Data-plane relays of one session: timing (UDP), screen (TCP, re-keyed), audio (UDP, decrypted /
//! encrypted). Every thread stops when the session's `alive` flag drops (checked at least every 500 ms).
use super::keys::{open_audio, seal_audio, PhoneScreen, RadioScreen};
use super::log;
use super::plist::Value;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const POLL: Duration = Duration::from_millis(500);

/// The audio threads' nice value (wcp-audio.txt `audio_nice`, set once at start; 0 = off).
static AUDIO_NICE: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
static AUDIO_NICE_NOTED: AtomicBool = AtomicBool::new(false);

pub fn set_audio_nice(n: i32) {
    AUDIO_NICE.store(n.clamp(-10, 0), Ordering::Relaxed);
}

/// Audio before video: the calling audio thread gets the `audio_nice` value (default -5; the screen thread and
/// the radio's own programs stay at 0). Under the kernel's normal scheduler that only gives audio a larger share when
/// the single core is busy (a 60 fps burst); unlike a real-time class it can never starve anything. Linux: a thread is
/// its own "process" for setpriority. Needs root (wcpd runs as root on the radio); a refusal is logged once and the
/// thread runs on as before.
pub fn audio_priority(what: &str) {
    let n = AUDIO_NICE.load(Ordering::Relaxed);
    if n == 0 && !video_bufs().rt {
        return;
    }
    // real-time like the screen thread (audio_nice is the fallback); one step above it, so our own screen
    // work can never hold the sound up
    let got = thread_fast_prio(n, AUDIO_RT_PRIO);
    if !AUDIO_NICE_NOTED.swap(true, Ordering::Relaxed) {
        log(&format!("audio threads: {got} (first: {what})"));
    }
}

/// The calling thread's nice value: touch reports before video (-5, like audio), our own reporting and
/// logging behind everything (10). Same mechanism and limits as audio_priority; the result is logged by the caller.
pub fn thread_nice(n: i32) -> Result<(), std::io::Error> {
    let r = unsafe {
        let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS as _, tid, n)
    };
    if r == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

/// The real-time priority for our time-critical threads: SCHED_FIFO 50, one step class below the radio's own
/// screen threads (carplayd's run at FIFO 60) and above every normal program. Measured on the radio: re-wrapping a frame takes
/// ~0.3 ms of CPU but 2-3 ms of wall time when the thread waits behind others, and the picture hitches. Only when the kernel
/// limits real-time threads (sched_rt_runtime_us > 0: they can never take the whole core), and not with `rt=off` in
/// wcp-video.txt; otherwise the nice value `nice`. Returns what was set, for the log.
pub const RT_PRIO: i32 = 50;
/// The audio threads: FIFO 51, one above our screen thread (still below carplayd's 60).
pub const AUDIO_RT_PRIO: i32 = 51;
pub fn thread_fast(nice: i32) -> String {
    thread_fast_prio(nice, RT_PRIO)
}
pub fn thread_fast_prio(nice: i32, prio: i32) -> String {
    let limit = std::fs::read_to_string("/proc/sys/kernel/sched_rt_runtime_us").ok().and_then(|v| v.trim().parse::<i64>().ok());
    if video_bufs().rt {
        match limit {
            Some(l) if l > 0 => match set_fifo(prio) {
                Ok(()) => return format!("real-time (FIFO {prio}; the kernel's real-time limit {l} us per second)"),
                Err(e) => {
                    let n = thread_nice(nice).map(|_| format!("nice {nice}")).unwrap_or_else(|e2| format!("normal ({e2})"));
                    return format!("{n} (real-time refused: {e})");
                }
            },
            _ => {
                let n = thread_nice(nice).map(|_| format!("nice {nice}")).unwrap_or_else(|e2| format!("normal ({e2})"));
                return format!("{n} (no real-time: the kernel has no real-time limit ({limit:?}), so none is used)");
            }
        }
    }
    thread_nice(nice).map(|_| format!("nice {nice} (rt=off)")).unwrap_or_else(|e| format!("normal (nice {nice} refused: {e}; rt=off)"))
}
#[cfg(target_os = "linux")]
fn set_fifo(prio: i32) -> Result<(), std::io::Error> {
    // (zeroed: musl's sched_param has more fields than glibc's)
    let mut p: libc::sched_param = unsafe { std::mem::zeroed() };
    p.sched_priority = prio;
    // The system call itself: musl's sched_setscheduler() is a stub that always fails (ENOSYS). On Linux, pid 0 =
    // the calling thread only; the kernel reads just sched_priority, the first field.
    let r = unsafe { libc::syscall(libc::SYS_sched_setscheduler, 0 as libc::pid_t, libc::SCHED_FIFO, &p as *const libc::sched_param) };
    if r == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}
#[cfg(not(target_os = "linux"))]
fn set_fifo(_prio: i32) -> Result<(), std::io::Error> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "not Linux"))
}

/// (a short sound hitch going App-Connect -> back to CarPlay, never with the cable) Seen on a real radio: both returns
/// were followed within 0.3 s by the media PCM sender waking ~70 ms late, while the screen stream's first frame took
/// ~70 ms to write: a stall as the radio starts its screen again. Our PCM goes to the radio just in time (its media
/// output latency is ~29 ms), so any such stall is heard; the cable's sound does not go through us. Each time the radio
/// asks for the screen again (VMF 129:1) or a screen stream is set up, this is counted; the media sender then sends
/// its PCM further ahead for a few seconds (transcode.rs, `restart_lead_ms` in wcp-audio.txt) and logs how it went.
/// A burst of signals (129:1, then the SETUP ~50 ms later) counts once (3 s).
pub static SCREEN_RESTARTS: AtomicU64 = AtomicU64::new(0);
/// (where wcpd's CPU goes) reads on the iPhone's screen socket that got bytes, and TCP_QUICKACK calls
pub static SCREEN_READS: AtomicU64 = AtomicU64::new(0);
pub static QUICKACKS: AtomicU64 = AtomicU64::new(0);
static SCREEN_RESTART_LAST: Mutex<Option<(Instant, String)>> = Mutex::new(None);
pub fn screen_restart(why: &str) {
    let mut g = SCREEN_RESTART_LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((t, _)) = g.as_ref() {
        if t.elapsed() < Duration::from_secs(3) {
            return;
        }
    }
    *g = Some((Instant::now(), why.to_string()));
    SCREEN_RESTARTS.fetch_add(1, Ordering::Relaxed);
}
pub fn screen_restart_why() -> String {
    SCREEN_RESTART_LAST.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|x| x.1.clone()).unwrap_or_default()
}

pub fn is_timeout(e: &std::io::Error) -> bool {
    matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut)
}

/// A socket on the iPhone's side: dual-stack `[::]`, or IPv4 if the kernel has no IPv6 (the emulator).
pub fn udp_phone() -> std::io::Result<UdpSocket> {
    UdpSocket::bind("[::]:0").or_else(|_| UdpSocket::bind("0.0.0.0:0"))
}
pub fn tcp_phone() -> std::io::Result<TcpListener> {
    TcpListener::bind("[::]:0").or_else(|_| TcpListener::bind("0.0.0.0:0"))
}

/// Socket buffer sizes on the screen path. Measured on the radio: while its decoder is busy, our write to it
/// can wait up to 100 ms (24 % of the time while scrolling) and the iPhone's frames wait in the kernel's big
/// self-tuned buffers meanwhile, so the picture lags the finger. Smaller buffers keep at most ~100-200 ms
/// queued; the iPhone's sender then adapts. 0 = the kernel's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoBufs {
    /// SO_RCVBUF on the iPhone's screen connection (set on the listener, so the window is small from the start)
    pub phone_kb: u32,
    /// SO_SNDBUF on our connection to the radio's screen port
    pub radio_kb: u32,
    /// screen, touch and audio threads real-time (`rt=off` in wcp-video.txt: nice values instead)
    pub rt: bool,
    /// TCP quick ACK on the iPhone's screen connection (`QuickAck`)
    pub quickack: QuickAck,
    /// the hitch diagnostics (hitchlog.rs: TCP_INFO per hitch, the screen connection's packet capture, audio
    /// lateness lines); off with WCP_HITCHLOG=0 (card wcp-nohitchlog) or `hitchlog=off` in wcp-video.txt
    pub hitchlog: bool,
    /// `latencyMs` the radio gets in the screen stream SETUP; 0 = the iPhone's own (75 on Wi-Fi; a cable's lead
    /// is about 29 ms). `latency=N` in wcp-video.txt.
    pub latency_ms: u32,
}
pub const VIDEO_BUFS_DEFAULT: VideoBufs = VideoBufs { phone_kb: 128, radio_kb: 64, rt: true, quickack: QuickAck::On, hitchlog: true, latency_ms: 30 };

/// The screen stream (type 110) as the radio gets it: `latencyMs` set to `video_bufs().latency_ms` unless that is 0.
pub fn screen_stream_to_radio(st: &Value, id: impl std::fmt::Display) -> Value {
    let want = video_bufs().latency_ms;
    let mut r = st.clone();
    let had = st.get("latencyMs").and_then(Value::int);
    if want > 0 {
        r.set("latencyMs", Value::Int(want as i64));
    }
    log(&format!("[{id}] screen latency: the iPhone asks {} ms, the radio gets {} ms{}",
        had.map_or("none".into(), |v| v.to_string()), if want > 0 { want as i64 } else { had.unwrap_or(0) },
        if want > 0 { "" } else { " (latency=0: the iPhone's own)" }));
    r
}

/// Our receipt (ACK) to the iPhone right after every read on its screen connection. Seen on a real radio: 483 of 502
/// frames "held up before us" were 50-59 ms late, nearly all small (0-4 KB): the fingerprint of the iPhone's Nagle
/// rule (a small last piece waits until everything before it is acknowledged) meeting our kernel's delayed ACK
/// (40 ms at least on the radio's 3.0 kernel when a single full-size piece came in).
/// On by default; off with WCP_QUICKACK=0 (card wcp-noquickack) or `quickack=off` in wcp-video.txt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickAck {
    On,
    /// off, and why (for the log)
    Off(&'static str),
}

/// WCP_QUICKACK's value: `0` or `off` = off, `1` or `on` = on (over wcp-video.txt), anything else (or unset) = no say.
pub fn quickack_env(v: Option<&str>) -> Option<QuickAck> {
    match v.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("0") | Some("off") => Some(QuickAck::Off("WCP_QUICKACK=0, card wcp-noquickack")),
        Some("1") | Some("on") => Some(QuickAck::On),
        _ => None,
    }
}

/// WCP_HITCHLOG's value: `0` or `off` = off, `1` or `on` = on, anything else (or unset) = no say.
pub fn hitchlog_env(v: Option<&str>) -> Option<bool> {
    match v.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("0") | Some("off") => Some(false),
        Some("1") | Some("on") => Some(true),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
fn set_quickack(fd: std::os::fd::RawFd) -> Result<(), std::io::Error> {
    let v: libc::c_int = 1;
    // SAFETY: one int, its size passed
    let r = unsafe { libc::setsockopt(fd, libc::IPPROTO_TCP, libc::TCP_QUICKACK, &v as *const libc::c_int as *const libc::c_void, std::mem::size_of::<libc::c_int>() as libc::socklen_t) };
    if r == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}
#[cfg(not(target_os = "linux"))]
fn set_quickack(_fd: std::os::fd::RawFd) -> Result<(), std::io::Error> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "not Linux"))
}

/// The quick ACK of one screen connection. The kernel clears TCP_QUICKACK again by itself, so it is set after every
/// read (`rearm`, one system call; ~2-3 reads per frame). Setting it also sends an ACK the kernel was holding back,
/// once everything that came in has been read: the iPhone then sends the rest of the frame at once.
pub struct QuickAcker {
    fd: std::os::fd::RawFd,
    on: bool,
    pub rearms: u64,
    pub fails: u64,
    first_fail: Option<String>,
}

impl QuickAcker {
    /// Set it once on `fd` (as the stream starts): the acker, and the line for the log.
    pub fn start(fd: std::os::fd::RawFd, setting: QuickAck) -> (QuickAcker, String) {
        let mut q = QuickAcker { fd, on: false, rearms: 0, fails: 0, first_fail: None };
        let line = match setting {
            QuickAck::Off(why) => format!("screen: quick ACK off ({why}): the kernel's delayed ACK"),
            QuickAck::On => match set_quickack(fd) {
                Ok(()) => {
                    q.on = true;
                    "screen: quick ACK on (TCP_QUICKACK after every read)".to_string()
                }
                Err(e) => format!("screen: quick ACK off: TCP_QUICKACK refused ({e}); the kernel's delayed ACK"),
            },
        };
        (q, line)
    }

    /// After a read that got bytes. A failure is counted (its first one returned once, for the log); it keeps trying.
    #[inline]
    pub fn rearm(&mut self) -> Option<String> {
        if !self.on {
            return None;
        }
        self.rearms += 1;
        QUICKACKS.fetch_add(1, Ordering::Relaxed);
        match set_quickack(self.fd) {
            Ok(()) => None,
            Err(e) => {
                self.fails += 1;
                if self.first_fail.is_none() {
                    let t = format!("screen: quick ACK: TCP_QUICKACK failed ({e}) after {} reads; failures counted, total at the stream end", self.rearms - 1);
                    self.first_fail = Some(e.to_string());
                    return Some(t);
                }
                None
            }
        }
    }

    /// The stream-end line (None when it was off).
    pub fn summary(&self, frames: u64) -> Option<String> {
        self.on.then(|| {
            let per = if frames > 0 { format!("{:.1}", self.rearms as f64 / frames as f64) } else { "-".into() };
            format!("screen: quick ACK: {} re-arms ({per} per frame), {} failed{}", self.rearms, self.fails,
                self.first_fail.as_ref().map(|e| format!(" (first: {e})")).unwrap_or_default())
        })
    }
}
static VIDEO_BUFS: Mutex<VideoBufs> = Mutex::new(VIDEO_BUFS_DEFAULT);
pub fn set_video_bufs(v: VideoBufs) { *VIDEO_BUFS.lock().unwrap() = v; }
pub fn video_bufs() -> VideoBufs { *VIDEO_BUFS.lock().unwrap() }

/// `wcp-video.txt` on the card (or the text of WCP_VIDEO): `off` (the kernel's own), `phone_kb=N`,
/// `radio_kb=N` (N = 0 for the kernel's own, else 16..=2048), `rt=off`, `quickack=off`, `latency=N` (ms; 0 = the
/// iPhone's own). Unknown or bad lines
/// are noted and ignored.
pub fn parse_video_bufs(text: &str, notes: &mut Vec<String>) -> VideoBufs {
    let mut v = VIDEO_BUFS_DEFAULT;
    for l in text.lines().map(|l| l.trim()).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        if l == "off" { v.phone_kb = 0; v.radio_kb = 0; continue; }
        let Some((k, val)) = l.split_once('=') else { notes.push(format!("ignored: {l:?}")); continue };
        if k.trim() == "rt" {
            match val.trim() { "off" => v.rt = false, "on" => v.rt = true, _ => notes.push(format!("ignored (rt=on or rt=off): {l:?}")) }
            continue;
        }
        if k.trim() == "hitchlog" {
            match val.trim() { "off" => v.hitchlog = false, "on" => v.hitchlog = true, _ => notes.push(format!("ignored (hitchlog=on or hitchlog=off): {l:?}")) }
            continue;
        }
        if k.trim() == "latency" {
            match val.trim().parse::<u32>() { Ok(n) if n == 0 || (10..=500).contains(&n) => v.latency_ms = n, _ => notes.push(format!("ignored (latency=0 or 10..500): {l:?}")) }
            continue;
        }
        if k.trim() == "quickack" {
            match val.trim() { "off" => v.quickack = QuickAck::Off("quickack=off in wcp-video.txt"), "on" => v.quickack = QuickAck::On, _ => notes.push(format!("ignored (quickack=on or quickack=off): {l:?}")) }
            continue;
        }
        let n = match val.trim().parse::<u32>() { Ok(n) if n == 0 || (16..=2048).contains(&n) => n, _ => { notes.push(format!("ignored (0 or 16..2048): {l:?}")); continue } };
        match k.trim() { "phone_kb" => v.phone_kb = n, "radio_kb" => v.radio_kb = n, _ => notes.push(format!("ignored: {l:?}")) }
    }
    v
}

/// The setting from WCP_VIDEO_FILE, else `<WCP_CARD_DIR>/wcp-video.txt`, else the text of WCP_VIDEO, else the default.
/// WCP_QUICKACK (ap.env or the environment) has the last word on the quick ACK.
pub fn load_video_bufs(get: &dyn Fn(&str) -> Option<String>, notes: &mut Vec<String>) -> (VideoBufs, String) {
    let file = get("WCP_VIDEO_FILE").or_else(|| get("WCP_CARD_DIR").map(|d| format!("{}/wcp-video.txt", d.trim_end_matches('/'))))
        .filter(|f| std::path::Path::new(f).is_file());
    let (mut v, from) = if let Some(f) = file {
        let mut t = String::new();
        let _ = std::fs::File::open(&f).and_then(|h| h.take(4096).read_to_string(&mut t));
        (parse_video_bufs(&t, notes), f)
    } else {
        match get("WCP_VIDEO") { Some(t) => (parse_video_bufs(&t.replace(',', "\n"), notes), "WCP_VIDEO".into()), None => (VIDEO_BUFS_DEFAULT, "default".into()) }
    };
    if let Some(q) = quickack_env(get("WCP_QUICKACK").as_deref()) {
        v.quickack = q;
    }
    if let Some(h) = hitchlog_env(get("WCP_HITCHLOG").as_deref()) {
        v.hitchlog = h;
    }
    (v, from)
}

fn set_buf(fd: std::os::fd::RawFd, opt: libc::c_int, kb: u32) -> Option<u32> {
    if kb > 0 {
        let v: libc::c_int = (kb * 1024) as libc::c_int;
        unsafe { libc::setsockopt(fd, libc::SOL_SOCKET, opt, &v as *const _ as *const libc::c_void, std::mem::size_of::<libc::c_int>() as libc::socklen_t) };
    }
    let mut got: libc::c_int = 0;
    let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
    let r = unsafe { libc::getsockopt(fd, libc::SOL_SOCKET, opt, &mut got as *mut _ as *mut libc::c_void, &mut len) };
    (r == 0).then_some(got as u32 / 1024)
}

/// The screen's listener for the iPhone, with the receive buffer set before any connection (it is inherited).
pub fn tcp_phone_screen() -> std::io::Result<TcpListener> {
    let l = tcp_phone()?;
    use std::os::fd::AsRawFd;
    let _ = set_buf(l.as_raw_fd(), libc::SO_RCVBUF, video_bufs().phone_kb);
    Ok(l)
}
/// A socket on the radio's side, in the family of our connection to carplayd (it answers to that peer).
pub fn udp_radio(radio: IpAddr) -> std::io::Result<UdpSocket> {
    if radio.is_ipv4() { UdpSocket::bind("0.0.0.0:0") } else { UdpSocket::bind("[::]:0") }
}

/// An address to send to from an iPhone-side socket: IPv4 peers become v4-mapped when the socket is IPv6.
pub fn phone_dest(sock: &UdpSocket, peer: SocketAddr) -> SocketAddr {
    match (sock.local_addr(), peer) {
        (Ok(SocketAddr::V6(_)), SocketAddr::V4(v4)) => SocketAddr::new(IpAddr::V6(v4.ip().to_ipv6_mapped()), v4.port()),
        _ => peer,
    }
}

pub fn ntp_now() -> u64 {
    let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    ((d.as_secs() + 2_208_988_800) << 32) | (((d.subsec_nanos() as u64) << 32) / 1_000_000_000)
}

/// The classic AirPlay timing reply (pt 0xd3) to a request (pt 0xd2): originate = their transmit time.
/// Layout as the emulator's radio accepted it (apclient) and as the reference receiver answers iPhones.
pub fn ntp_reply(q: &[u8], recv: u64, send: u64) -> Option<[u8; 32]> {
    if q.len() < 32 || q[1] & 0x7f != 0x52 {
        return None;
    }
    let mut r = [0u8; 32];
    r[0] = 0x80;
    r[1] = 0xd3;
    r[2] = 0;
    r[3] = 7;
    r[4..8].copy_from_slice(&q[4..8]);
    r[8..16].copy_from_slice(&q[24..32]);
    r[16..24].copy_from_slice(&recv.to_be_bytes());
    r[24..32].copy_from_slice(&send.to_be_bytes());
    Some(r)
}

/// Timing for one session, through two sockets:
/// - `phone_side` is the `timingPort` we give the iPhone. Requests (0xd2) the iPhone sends there are
///   answered from the local clock (the wired reference receiver answers requests; the radio and the
///   translator share one clock). Replies (0xd3) arriving there go back to the radio.
/// - `radio_side` is the `timingPort` we give the radio. The radio is the NTP client (seen in the
///   emulator); its requests are relayed from `phone_side` to the iPhone's `timingPort` (`phone`), as the
///   captured wireless head unit sends its own requests to the iPhone (docs 29 §10, 35 §9c), so the radio
///   syncs to the iPhone's clock as it does over a cable.
/// If the iPhone gave no timingPort, or has not answered 3 relayed requests, the radio is answered from the
/// local clock instead (inferred fallback; logged).
/// Marks a socket's packets towards the iPhone as urgent (DSCP CS6, TOS/traffic class 0xC0). Our driver maps
/// the top 3 bits to the Wi-Fi queue (6 = voice; kernel/patches/12-… makes it read IPv6 too). Both IPv6 and IPv4
/// options are tried (the sockets are dual-stack). Returns a short text for the log.
pub fn mark_urgent<S: std::os::unix::io::AsRawFd>(s: &S) -> String {
    let fd = s.as_raw_fd();
    let v: libc::c_int = 0xC0;
    let set = |level, name| unsafe {
        libc::setsockopt(fd, level, name, &v as *const libc::c_int as *const libc::c_void, std::mem::size_of::<libc::c_int>() as libc::socklen_t) == 0
    };
    let (v6, v4) = (set(libc::IPPROTO_IPV6, libc::IPV6_TCLASS), set(libc::IPPROTO_IP, libc::IP_TOS));
    format!("urgent (0xC0): IPv6 {}, IPv4 {}", if v6 { "on" } else { "no" }, if v4 { "on" } else { "no" })
}

pub fn spawn_timing(phone_side: UdpSocket, radio_side: UdpSocket, phone: Option<SocketAddr>, alive: Arc<AtomicBool>) -> std::io::Result<()> {
    // (radio's address, relayed, answered by the iPhone, answering locally)
    let state = Arc::new(Mutex::new((None::<SocketAddr>, 0u64, 0u64, phone.is_none())));
    if phone.is_none() {
        log("timing: the iPhone gave no timingPort; the radio's requests are answered from the local clock");
    }
    log(&format!("timing: packets to the iPhone marked {}", mark_urgent(&phone_side)));
    {
        let (ps, rs, state, alive) = (phone_side.try_clone()?, radio_side.try_clone()?, state.clone(), alive.clone());
        crate::thr::spawn("timing-up", move || {
            let _ = ps.set_read_timeout(Some(POLL));
            let mut b = [0u8; 128];
            let mut answered = 0u64;
            while alive.load(Ordering::Relaxed) {
                match ps.recv_from(&mut b) {
                    Ok((n, from)) if n >= 2 && b[1] & 0x7f == 0x52 => {
                        let t = ntp_now();
                        if let Some(r) = ntp_reply(&b[..n], t, ntp_now()) {
                            let _ = ps.send_to(&r, from);
                            answered += 1;
                            if answered <= 2 || answered % 60 == 0 {
                                log(&format!("timing: answered the iPhone's request #{answered} from {from}"));
                            }
                        }
                    }
                    Ok((n, _)) if n >= 2 && b[1] & 0x7f == 0x53 => {
                        let mut g = state.lock().unwrap_or_else(|e| e.into_inner());
                        if g.3 {
                            continue;
                        }
                        g.2 += 1;
                        if g.2 == 1 {
                            log("timing: the iPhone answers timing requests; relaying its replies to the radio");
                        }
                        if let Some(r) = g.0 {
                            let _ = rs.send_to(&b[..n], r);
                        }
                    }
                    Ok(_) => {}
                    Err(e) if is_timeout(&e) => {}
                    Err(_) => break,
                }
            }
        });
    }
    crate::thr::spawn("timing-dn", move || {
        let _ = radio_side.set_read_timeout(Some(POLL));
        let mut b = [0u8; 128];
        let mut seen = 0u64;
        while alive.load(Ordering::Relaxed) {
            match radio_side.recv_from(&mut b) {
                Ok((n, from)) => {
                    seen += 1;
                    if seen <= 2 {
                        log(&format!("timing: radio request #{seen} from {from}, {n} bytes"));
                    }
                    let local = {
                        let mut g = state.lock().unwrap_or_else(|e| e.into_inner());
                        g.0 = Some(from);
                        if !g.3 && g.1 >= 3 && g.2 == 0 {
                            g.3 = true;
                            log("timing: no answer from the iPhone's timingPort; answering the radio from the local clock");
                        }
                        if !g.3 {
                            g.1 += 1;
                        }
                        g.3
                    };
                    if local {
                        let t = ntp_now();
                        if let Some(r) = ntp_reply(&b[..n], t, ntp_now()) {
                            let _ = radio_side.send_to(&r, from);
                        }
                    } else if let Some(p) = phone {
                        let _ = phone_side.send_to(&b[..n], phone_dest(&phone_side, p));
                    }
                }
                Err(e) if is_timeout(&e) => {}
                Err(_) => break,
            }
        }
    });
    Ok(())
}

/// The iPhone's keep-alive port (`keepAlivePort`, offered when it asks for `keepAliveLowPower`): with no stream
/// running the iPhone stops `POST /feedback` and only sends small UDP beacons here. They are counted with their
/// time (Stats `keepalive*`): while they arrive the control thread keeps the radio's session alive with
/// `/feedback` of its own (mod.rs `tick`). The first few are logged with their size and spacing.
pub fn spawn_drain(sock: UdpSocket, stats: Arc<Stats>, alive: Arc<AtomicBool>) {
    const LOGGED: u64 = 3;
    crate::thr::spawn("drain", move || {
        let _ = sock.set_read_timeout(Some(POLL));
        let mut b = [0u8; 512];
        let mut prev: Option<Instant> = None;
        while alive.load(Ordering::Relaxed) {
            match sock.recv_from(&mut b) {
                Ok((n, _)) => {
                    let k = stats.keepalive.fetch_add(1, Ordering::Relaxed) + 1;
                    stats.keepalive_seen();
                    if k <= LOGGED {
                        let gap = prev.map(|p| format!(", {} ms after the previous one", p.elapsed().as_millis())).unwrap_or_default();
                        log(&format!("keep-alive {k} from the iPhone: {n} bytes{gap}{}", if k == LOGGED { " (further ones only counted: ka= in the stat lines)" } else { "" }));
                    }
                    prev = Some(Instant::now());
                }
                Err(e) if is_timeout(&e) => {}
                Err(_) => break,
            }
        }
    });
}

/// Counters of one session. The data threads only add to them (atomics, no lock, no allocation); the
/// session's reporter thread (stats.rs) reads them every few seconds and writes the `stat` lines.
/// Totals only ever grow (the reporter subtracts its previous reading); the `*_max_ns` fields hold the
/// worst value since the reporter's last reading (it swaps them to 0), `worst_*_ns` the worst of the session.
pub struct Stats {
    pub start: Instant,
    /// Video (opcode 0) frames re-wrapped, i.e. received and opened.
    pub screen_frames: AtomicU64,
    pub screen_other: AtomicU64,
    /// Video frames that did not open (dropped).
    pub screen_bad: AtomicU64,
    /// Video frames written to the radio.
    pub screen_out: AtomicU64,
    /// Bytes received on the screen connection (headers included, every opcode).
    pub screen_bytes: AtomicU64,
    /// Time waiting for the iPhone's next frame (header and body), every opcode.
    pub wait_ns: AtomicU64,
    /// Time in `rewrap_frame` / blocked writing to the radio, video frames.
    pub rewrap_ns: AtomicU64,
    pub write_ns: AtomicU64,
    pub rewrap_max_ns: AtomicU64,
    pub write_max_ns: AtomicU64,
    /// Largest time between two video frames arriving.
    pub gap_max_ns: AtomicU64,
    pub worst_rewrap_ns: AtomicU64,
    pub worst_write_ns: AtomicU64,
    pub worst_gap_ns: AtomicU64,
    /// When the first video frame arrived (ns after `start` + 1; 0 = none yet).
    pub first_video_ns: AtomicU64,
    /// When the latest video frame arrived (ns after `start`).
    pub last_video_ns: AtomicU64,
    /// What the screen thread is doing now (`PHASE_*`) and since when (ns after `start`): during a freeze no
    /// frame completes, so only this says whether it waits for the iPhone or is stuck writing to the radio.
    pub phase: AtomicU64,
    pub phase_since_ns: AtomicU64,
    /// Lowest video frame rate of one reporting interval that had frames, in 1/10 fps, + 1 (0 = none yet).
    pub worst_fps10: AtomicU64,
    pub audio_down: AtomicU64,
    pub audio_bad: AtomicU64,
    pub audio_up: AtomicU64,
    pub audio_seal_bad: AtomicU64,
    /// Touch/button reports the radio sent to the iPhone (event channel `hidSendReport`).
    pub hid: AtomicU64,
    /// of those, sent by wcpd itself (touch shortcut, touchfast.rs)
    pub hid_fast: AtomicU64,
    /// The iPhone's `POST /feedback` keep-alives.
    pub feedback: AtomicU64,
    /// UDP beacons on our keep-alive port, and when the latest came (ns after `start` + 1; 0 = none yet).
    pub keepalive: AtomicU64,
    pub keepalive_ns: AtomicU64,
    /// `POST /feedback` of our own to the radio (the iPhone idle, its keep-alives arriving).
    pub feed: AtomicU64,
    /// The `opus` audio preset (transcode.rs): set once a decoder or encoder runs; only then do the `stat` lines
    /// carry the codec fields. Packets decoded / failed, time per packet (sum, max this interval, worst of the
    /// session), the same for the microphone encoder; frames filled by concealment or silence (lost packets),
    /// media underruns (the queue ran dry while playing), media units dropped because the queue was full, RTCP
    /// packets on the 102 control port, PCM packets sent to the radio.
    pub codec_active: AtomicBool,
    pub dec_pkts: AtomicU64,
    pub dec_bad: AtomicU64,
    pub dec_ns: AtomicU64,
    pub dec_max_ns: AtomicU64,
    pub worst_dec_ns: AtomicU64,
    pub enc_pkts: AtomicU64,
    pub enc_bad: AtomicU64,
    pub enc_ns: AtomicU64,
    pub enc_max_ns: AtomicU64,
    pub worst_enc_ns: AtomicU64,
    pub plc: AtomicU64,
    pub underruns: AtomicU64,
    pub media_overflow: AtomicU64,
    pub rtcp: AtomicU64,
    pub pcm_out: AtomicU64,
    /// The media PCM to the radio (transcode.rs): how far behind its schedule the sender was when it woke (max
    /// this interval), the longest time between two PCM packets (max this interval), wakes over 20 ms behind (count).
    pub pcm_late_max_ns: AtomicU64,
    pub pcm_gap_max_ns: AtomicU64,
    pub pcm_late_n: AtomicU64,
    /// Frame timing (where pauses in the picture come from), see `FrameTiming`.
    pub timing: FrameTiming,
    /// The iPhone side sockets of the screen stream and the event channel while they run (-1 = none), for the
    /// reporter's TCP_INFO reading (stats.rs); set to -1 before the socket is closed.
    pub screen_fd: std::sync::atomic::AtomicI32,
    pub event_fd: std::sync::atomic::AtomicI32,
    /// How the latest screen stream's video goes to the radio (skipenc.rs): 0 = no stream yet, 1 = re-wrapped
    /// (AES-128-CTR), 2 = plain (the device plug-in confirmed its hook). `rewrap_ns` then holds the open only.
    pub skipenc: std::sync::atomic::AtomicU8,
    /// Visible hitches (in motion) against still-screen ones, and the frame rate while in motion (`Motion`).
    pub motion: Motion,
    /// the last video frames' timing, for the heavy-scrolling lines (stats.rs `heavy_line`)
    pub ring: FrameRing,
    /// keep-awake (keepawake.rs, off by default): its latest send in this session (ns after `start` + 1; 0 =
    /// none). Only after one do the `hitch` lines carry its field.
    pub ka_last_ns: AtomicU64,
    /// keep-awake's latest answer: its arrival (ns after `start` + 1; 0 = none) and round trip in ms.
    pub ka_ans_ns: AtomicU64,
    pub ka_ans_rtt: AtomicU64,
    /// frame gap histograms (gaps.rs)
    pub gaps: super::gaps::GapCounters,
}

/// (why does the iPhone send fewer frames on heavy content: ~49 fps against 60 on light content, seen on a real radio)
/// The last RING video frames, written by the screen thread (a few relaxed stores per frame, no lock), read by the
/// reporter only for an interval with fps_in under 50 at over 5 Mbit/s: per frame its arrival gap, the iPhone's own
/// gap (from its frame time; u32::MAX = none), its size, and how long we took with the frame before it.
pub const RING: usize = 256;
pub struct FrameRing {
    pub n: AtomicU64,
    pub arr_us: [std::sync::atomic::AtomicU32; RING],
    pub own_us: [std::sync::atomic::AtomicU32; RING],
    pub bytes: [std::sync::atomic::AtomicU32; RING],
    pub busy_us: [std::sync::atomic::AtomicU32; RING],
}

impl Default for FrameRing {
    fn default() -> FrameRing {
        let a = || std::array::from_fn(|_| std::sync::atomic::AtomicU32::new(0));
        FrameRing { n: AtomicU64::new(0), arr_us: a(), own_us: a(), bytes: a(), busy_us: a() }
    }
}

impl FrameRing {
    /// One video frame (gaps and busy time in ns, `own` None: no usable frame time).
    pub fn push(&self, arr_ns: u64, own_ns: Option<u64>, bytes: u64, busy_ns: u64) {
        let i = (self.n.load(Ordering::Relaxed) % RING as u64) as usize;
        let us = |v: u64| (v / 1000).min(u32::MAX as u64 - 1) as u32;
        self.arr_us[i].store(us(arr_ns), Ordering::Relaxed);
        self.own_us[i].store(own_ns.map_or(u32::MAX, us), Ordering::Relaxed);
        self.bytes[i].store(bytes.min(u32::MAX as u64) as u32, Ordering::Relaxed);
        self.busy_us[i].store(us(busy_ns), Ordering::Relaxed);
        self.n.fetch_add(1, Ordering::Release);
    }
    /// The frames pushed since `from` (at most RING), oldest first: (arrival us, own us or None, bytes, busy us).
    pub fn since(&self, from: u64) -> (u64, Vec<(u32, Option<u32>, u32, u32)>) {
        let n = self.n.load(Ordering::Acquire);
        let start = from.max(n.saturating_sub(RING as u64));
        let v = (start..n).map(|k| {
            let i = (k % RING as u64) as usize;
            let o = self.own_us[i].load(Ordering::Relaxed);
            (self.arr_us[i].load(Ordering::Relaxed), (o != u32::MAX).then_some(o), self.bytes[i].load(Ordering::Relaxed), self.busy_us[i].load(Ordering::Relaxed))
        }).collect();
        (n, v)
    }
}

/// ("how smooth was it while moving") A real radio log: 171 hitches, most on a still screen (~1 KB frames,
/// nothing to see). A hitch counts as VISIBLE when the picture was moving: the screen stream carried at least
/// MOTION_BPS over the last second (300 kB/s, from radio logs), or a touch was sent in the last second
/// (scrolling); else it is a still-screen hitch (only counted). Per `stat` line (only when there was one):
/// ` hitch_vis=<n>/<worst gap>ms hitch_still=<n>`; at the end: both totals, the worst visible gap, and the median fps
/// of the 2 s intervals in motion.
pub const MOTION_BPS: u64 = 300_000;
#[derive(Default)]
pub struct Motion {
    pub iv_vis: AtomicU64,
    pub iv_still: AtomicU64,
    pub iv_vis_gap_ns: AtomicU64,
    pub vis: AtomicU64,
    pub still: AtomicU64,
    pub vis_worst_ns: AtomicU64,
    /// fps (x10) of the reporter intervals in motion
    pub fps10: Mutex<Vec<u16>>,
}

impl Motion {
    pub fn hitch(&self, visible: bool, gap_ns: u64) {
        if visible {
            self.iv_vis.fetch_add(1, Ordering::Relaxed);
            self.vis.fetch_add(1, Ordering::Relaxed);
            self.iv_vis_gap_ns.fetch_max(gap_ns, Ordering::Relaxed);
            self.vis_worst_ns.fetch_max(gap_ns, Ordering::Relaxed);
        } else {
            self.iv_still.fetch_add(1, Ordering::Relaxed);
            self.still.fetch_add(1, Ordering::Relaxed);
        }
    }
    /// The interval's fields for the `stat` line ("" when it had no hitch).
    pub fn take_line(&self) -> String {
        let (v, s, g) = (self.iv_vis.swap(0, Ordering::Relaxed), self.iv_still.swap(0, Ordering::Relaxed), self.iv_vis_gap_ns.swap(0, Ordering::Relaxed));
        if v + s == 0 { return String::new(); }
        format!(" hitch_vis={v}/{}ms hitch_still={s}", g / 1_000_000)
    }
    /// An interval of `bytes` over `secs` with `fps`: kept when it was in motion.
    pub fn interval(&self, bytes: u64, secs: f64, fps: f64) {
        if secs > 0.5 && bytes as f64 / secs >= MOTION_BPS as f64 {
            let mut v = self.fps10.lock().unwrap_or_else(|e| e.into_inner());
            if v.len() < 20000 { v.push((fps * 10.0).round().min(9999.0) as u16); }
        }
    }
    /// For the session's end line.
    pub fn summary(&self) -> String {
        let mut v = self.fps10.lock().unwrap_or_else(|e| e.into_inner()).clone();
        v.sort_unstable();
        let med = v.get(v.len() / 2).map(|x| format!("{:.1} fps", *x as f64 / 10.0)).unwrap_or_else(|| "-".into());
        let low = v.first().map(|x| format!("{:.1}", *x as f64 / 10.0)).unwrap_or_else(|| "-".into());
        format!("; in motion (over {} kB/s): {} interval(s), fps median {med} (lowest {low}); hitches visible {} (worst {} ms), still screen {}",
            MOTION_BPS / 1000, v.len(), self.vis.load(Ordering::Relaxed), self.vis_worst_ns.load(Ordering::Relaxed) / 1_000_000, self.still.load(Ordering::Relaxed))
    }
}

/// The screen stream's bytes over the last second, for `Motion`.
#[derive(Default)]
pub struct Recent { q: std::collections::VecDeque<(u64, u64)>, sum: u64 }
impl Recent {
    pub fn add(&mut self, t_ns: u64, bytes: u64) -> u64 {
        self.q.push_back((t_ns, bytes));
        self.sum += bytes;
        while let Some(&(t, b)) = self.q.front() {
            if t + 1_000_000_000 >= t_ns { break; }
            self.q.pop_front();
            self.sum -= b;
        }
        self.sum
    }
}

/// Frame timing: tells whether the pauses in the picture come from the iPhone (it
/// sends a frame only when the picture changes) or from the way (Wi-Fi, dongle). Per reporter interval (the reporter
/// swaps the counters to 0 and adds them to the `tot_*` totals): video frames whose arrival came more than 33, 50,
/// 100 ms after the previous one (`ag`); the same for the iPhone's own frame times (`tg`, header bytes 8..16 read as
/// an NTP 32.32 time, little-endian: the first headers are logged in hex to check that); frames held up on the way
/// (`late`: arrival gap over 50 ms while the iPhone's own gap was under 34 ms) and the worst of them; the touch round
/// trip (`hidSendReport` to the iPhone's 200 answer): count, sum, worst, over 50 ms, and in buckets (`RTT_LIMITS_NS`:
/// a dozing iPhone's delays bunch near the beacon time, lost packets give a long tail).
/// Header bytes 8..16 checked against UxPlay (lib/raop_rtp_mirror.c: `byteutils_get_long(packet, 8)`, host order, NTP
/// 32.32, "the remote wall clock time"). Self-check in the summary: the iPhone's own time summed over the frames that
/// had one against their arrival gaps summed (about 1.0 when the field is the frame time), and frames without a time.
#[derive(Default)]
pub struct FrameTiming {
    pub rb: [AtomicU64; 5],
    pub tot_rb: [AtomicU64; 5],
    /// ns after `Stats::start` + 1 when the last touch report went to the iPhone (0 = none yet), and its round trip
    pub last_touch_ns: AtomicU64,
    pub last_rtt_ns: AtomicU64,
    /// the first touch report since the screen thread's last video frame (same clock, 0 = none), for gaps.rs
    pub first_touch_ns: AtomicU64,
    pub own_sum_ns: AtomicU64,
    pub arr_sum_ns: AtomicU64,
    pub no_time: AtomicU64,
    pub ag: [AtomicU64; 3],
    pub tg: [AtomicU64; 3],
    pub late: AtomicU64,
    pub late_max_ns: AtomicU64,
    pub rtt_n: AtomicU64,
    pub rtt_ns: AtomicU64,
    pub rtt_max_ns: AtomicU64,
    pub rtt_slow: AtomicU64,
    pub tot_ag: [AtomicU64; 3],
    pub tot_tg: [AtomicU64; 3],
    pub tot_late: AtomicU64,
    pub worst_late_ns: AtomicU64,
    pub tot_rtt_n: AtomicU64,
    pub tot_rtt_ns: AtomicU64,
    pub worst_rtt_ns: AtomicU64,
    pub tot_rtt_slow: AtomicU64,
}

/// Gap limits of `FrameTiming::ag`/`tg` in ns.
pub const GAP_LIMITS_NS: [u64; 3] = [33_000_000, 50_000_000, 100_000_000];
/// Touch round trip buckets: under 20, 20-50, 50-100, 100-200, over 200 ms.
pub const RTT_LIMITS_NS: [u64; 4] = [20_000_000, 50_000_000, 100_000_000, 200_000_000];

/// The iPhone's frame time (header bytes 8..16, NTP 32.32 little-endian) in ns; differences only are used.
pub fn header_time_ns(hdr: &[u8]) -> Option<u64> {
    let b: [u8; 8] = hdr.get(8..16)?.try_into().ok()?;
    let v = u64::from_le_bytes(b);
    Some((v >> 32).wrapping_mul(1_000_000_000).wrapping_add(((v & 0xffff_ffff) * 1_000_000_000) >> 32))
}

impl FrameTiming {
    /// One video frame: `arrival` its arrival gap, `own` the iPhone's own gap (None: no usable time).
    pub fn frame(&self, arrival: u64, own: Option<u64>) {
        for (i, l) in GAP_LIMITS_NS.iter().enumerate() {
            if arrival > *l { self.ag[i].fetch_add(1, Ordering::Relaxed); }
            if own.is_some_and(|o| o > *l) { self.tg[i].fetch_add(1, Ordering::Relaxed); }
        }
        match own {
            Some(o) => {
                self.own_sum_ns.fetch_add(o, Ordering::Relaxed);
                self.arr_sum_ns.fetch_add(arrival, Ordering::Relaxed);
            }
            None => { self.no_time.fetch_add(1, Ordering::Relaxed); }
        }
        if let Some(o) = own {
            if arrival > 50_000_000 && o < 34_000_000 {
                self.late.fetch_add(1, Ordering::Relaxed);
                self.late_max_ns.fetch_max(arrival - o, Ordering::Relaxed);
            }
        }
    }
    /// One touch report's round trip.
    pub fn rtt(&self, ns: u64) {
        self.rtt_n.fetch_add(1, Ordering::Relaxed);
        self.rtt_ns.fetch_add(ns, Ordering::Relaxed);
        self.rtt_max_ns.fetch_max(ns, Ordering::Relaxed);
        if ns > 50_000_000 { self.rtt_slow.fetch_add(1, Ordering::Relaxed); }
        self.rb[RTT_LIMITS_NS.iter().filter(|l| ns >= **l).count()].fetch_add(1, Ordering::Relaxed);
        self.last_rtt_ns.store(ns, Ordering::Relaxed);
    }
    /// The interval's fields for the `stat` line (counters swapped to 0, added to the totals); empty when there was
    /// neither a frame gap nor a touch.
    pub fn take(&self) -> String {
        let sw = |a: &AtomicU64, t: &AtomicU64| { let v = a.swap(0, Ordering::Relaxed); t.fetch_add(v, Ordering::Relaxed); v };
        let ag: Vec<u64> = (0..3).map(|i| sw(&self.ag[i], &self.tot_ag[i])).collect();
        let tg: Vec<u64> = (0..3).map(|i| sw(&self.tg[i], &self.tot_tg[i])).collect();
        let late = sw(&self.late, &self.tot_late);
        let late_max = self.late_max_ns.swap(0, Ordering::Relaxed);
        self.worst_late_ns.fetch_max(late_max, Ordering::Relaxed);
        let n = sw(&self.rtt_n, &self.tot_rtt_n);
        let sum = sw(&self.rtt_ns, &self.tot_rtt_ns);
        let mx = self.rtt_max_ns.swap(0, Ordering::Relaxed);
        self.worst_rtt_ns.fetch_max(mx, Ordering::Relaxed);
        let slow = sw(&self.rtt_slow, &self.tot_rtt_slow);
        let rb: Vec<u64> = (0..5).map(|i| sw(&self.rb[i], &self.tot_rb[i])).collect();
        let mut s = String::new();
        if ag.iter().chain(tg.iter()).any(|v| *v > 0) || late > 0 {
            s.push_str(&format!(" ag={}/{}/{} tg={}/{}/{} late={}/{}", ag[0], ag[1], ag[2], tg[0], tg[1], tg[2], late, late_max / 1_000_000));
        }
        if n > 0 {
            s.push_str(&format!(" rtt={}/{}/{}/{} rttb={}/{}/{}/{}/{}", n, sum / n / 1_000_000, mx / 1_000_000, slow, rb[0], rb[1], rb[2], rb[3], rb[4]));
        }
        s
    }
    /// The session's totals for `stat end`.
    pub fn summary(&self) -> String {
        let g = |a: &AtomicU64| a.load(Ordering::Relaxed);
        let n = g(&self.tot_rtt_n);
        let (own, arr) = (g(&self.own_sum_ns), g(&self.arr_sum_ns));
        format!(
            "frame gaps over 33/50/100 ms: arrival {}/{}/{}, iPhone's own {}/{}/{}; late on the way {} (worst {} ms); touch round trip {} reports, avg {} ms, worst {} ms, over 50 ms {}, by 0-20/20-50/50-100/100-200/200+ ms {}/{}/{}/{}/{}; iPhone's frame clock check: {} ms own over {} ms of arrivals ({}), frames without a time {}",
            g(&self.tot_ag[0]), g(&self.tot_ag[1]), g(&self.tot_ag[2]), g(&self.tot_tg[0]), g(&self.tot_tg[1]), g(&self.tot_tg[2]),
            g(&self.tot_late), g(&self.worst_late_ns) / 1_000_000,
            n, if n == 0 { 0 } else { g(&self.tot_rtt_ns) / n / 1_000_000 }, g(&self.worst_rtt_ns) / 1_000_000, g(&self.tot_rtt_slow),
            g(&self.tot_rb[0]), g(&self.tot_rb[1]), g(&self.tot_rb[2]), g(&self.tot_rb[3]), g(&self.tot_rb[4]),
            own / 1_000_000, arr / 1_000_000,
            if arr == 0 { "-".to_string() } else { format!("ratio {:.2}: about 1.00 = the field is the frame time", own as f64 / arr as f64) },
            g(&self.no_time)
        )
    }
}

/// One line per hitch: a video frame the iPhone made on time (its own gap under 34 ms) that reached us more
/// than 50 ms after the one before (seen on a real radio: about 4 % of frames, 50-143 ms, visible as scroll stutter; Apple's
/// screen streaming makes the next frame only once the previous one has drained, so these also cost fps). Where the
/// time went, from three clock readings per frame: `busy` = we were still re-wrapping/writing the previous frame
/// (our side: CPU, or `carplayd` slow to take it), `wait` = we were ready but the frame's first bytes had not come
/// (held up before it reached us: Wi-Fi, power save, the iPhone's sending), `body` = its bytes trickled in slowly
/// (a slow or retrying link); `queued` = bytes already waiting in the kernel behind it (a burst: frames held up and
/// released together); `since` = time since the previous hitch (a steady ~1 s rhythm would point at the iPhone's
/// periodic off-channel trips). At most `HITCH_LINES` lines a session, then only counted; `summary` for the end.
#[derive(Default)]
pub struct Hitches {
    pub logged: u32,
    pub n: u64,
    pub ours: u64,
    pub waited: u64,
    pub slow: u64,
    pub burst: u64,
    /// of them in motion (visible), see `Motion`
    pub visible: u64,
    last_ns: u64,
    since: Vec<u64>,
    /// every hitch's arrival time (ns), for the beacon phase lock in the summary
    times: Vec<u64>,
}
pub const HITCH_LINES: u32 = 80;
impl Hitches {
    /// A video frame: `t_ns` its arrival (any clock), `gap`/`own` as in `FrameTiming::frame`, `busy`/`wait`/`body` in ns
    /// (see above), `size` its body bytes, `queued` bytes waiting behind it. A line when it is a hitch worth logging.
    pub fn frame(&mut self, t_ns: u64, gap: u64, own: Option<u64>, busy: u64, wait: u64, body: u64, size: usize, queued: u64, visible: bool) -> Option<String> {
        let o = own?;
        if gap <= 50_000_000 || o >= 34_000_000 {
            return None;
        }
        self.n += 1;
        if visible { self.visible += 1; }
        let ms = |v: u64| v / 1_000_000;
        // the biggest share of the gap names the cause (ties: ours first, then waiting)
        let cause = if busy >= wait && busy >= body {
            self.ours += 1;
            "ours (still busy with the previous frame)"
        } else if wait >= body {
            self.waited += 1;
            "held up before it reached us (Wi-Fi / power save / the iPhone's sending)"
        } else {
            self.slow += 1;
            "its bytes came in slowly (slow or retrying link)"
        };
        if queued >= 4096 {
            self.burst += 1;
        }
        if self.times.len() < 8192 {
            self.times.push(t_ns);
        }
        let since = if self.last_ns == 0 { None } else { Some(t_ns.saturating_sub(self.last_ns)) };
        self.last_ns = t_ns;
        if let Some(v) = since {
            if self.since.len() < 4096 {
                self.since.push(v);
            }
        }
        if self.logged >= HITCH_LINES {
            return None;
        }
        self.logged += 1;
        Some(format!(
            "screen: hitch {} ms{} (iPhone's own gap {} ms): busy with the previous frame {} ms, waited for this one {} ms, its {} KB came in over {} ms, {} bytes queued behind it, {}; cause: {}",
            ms(gap), if visible { ", visible (in motion)" } else { ", still screen" }, ms(o), ms(busy), ms(wait), size / 1024, ms(body), queued,
            since.map(|v| format!("{} ms after the previous hitch", ms(v))).unwrap_or_else(|| "the first hitch".to_string()),
            cause
        ))
    }
    /// The session's hitch totals, and how regular they were (share of intervals within 0.9-1.1 s and their median).
    pub fn summary(&self) -> String {
        let mut v = self.since.clone();
        v.sort_unstable();
        let med = v.get(v.len() / 2).map(|x| format!("{} ms", x / 1_000_000)).unwrap_or_else(|| "-".to_string());
        let near1s = v.iter().filter(|x| (900_000_000..=1_100_000_000).contains(*x)).count();
        format!(
            "screen: hitches (made on time, arrived over 50 ms late): {} ({} logged; visible in motion {}, still screen {}): ours {}, held up before us {}, slow bytes {}; with a burst behind {}; time between hitches median {}, {} of {} within 0.9-1.1 s",
            self.n, self.logged, self.visible, self.n - self.visible, self.ours, self.waited, self.slow, self.burst, med, near1s, v.len()
        ) + &super::hitchlog::phase_text(&self.times).map(|p| format!("; {p}")).unwrap_or_default()
    }
}

/// One log line per pause in the picture (a video frame arriving more than 100 ms after the one before), at
/// most `PAUSE_LINES` a session (then only counted): the pause on arrival, the iPhone's own gap between the two frames
/// (about the same = it made no frame; much smaller = the frame was made but held up on the way), the two frame
/// times as sent (header bytes 8..16), the last touch report relative to the pause's start with its round trip, and
/// how many frames came within 20 ms after (a burst = frames held up and delivered together). The line is finished
/// at the first frame more than 20 ms later (or at the end). Only pauses worth a line get one: a touch sent in the
/// second before the pause or during it, the iPhone's own gap under 80 % of the arrival gap (held up), or no frame
/// time; the rest (a still picture: nothing to draw) are only counted (`still`), so they cannot use up the lines.
pub const PAUSE_NS: u64 = 100_000_000;
pub const PAUSE_LINES: u32 = 300;
#[derive(Default)]
pub struct Pauses {
    open: Option<(u64, String, u32)>,
    pub logged: u32,
    pub more: u64,
    pub still: u64,
}
impl Pauses {
    /// A video frame at `t_ns` (any clock in ns), `gap` after the one before; `own` the iPhone's own gap; `prev8`/`now8`
    /// the two frames' header bytes 8..16; `touch_ns` when the last touch report was sent (same clock, 0 = none) and
    /// its round trip (0 = no answer yet). Returns the lines finished now.
    pub fn frame(&mut self, t_ns: u64, gap: u64, own: Option<u64>, prev8: &[u8], now8: &[u8], touch_ns: u64, rtt_ns: u64) -> Vec<String> {
        let mut out = Vec::new();
        if let Some((t0, _, n)) = self.open.as_mut() {
            if t_ns.saturating_sub(*t0) <= 20_000_000 && gap <= PAUSE_NS {
                *n += 1;
                return out;
            }
            out.extend(self.finish());
        }
        if gap > PAUSE_NS {
            let start = t_ns.saturating_sub(gap);
            let touched = touch_ns != 0 && touch_ns + 1_000_000_000 >= start;
            let held = own.is_none_or(|o| o * 5 < gap * 4);
            if !touched && !held {
                self.still += 1;
                return out;
            }
            if self.logged >= PAUSE_LINES {
                self.more += 1;
                return out;
            }
            self.logged += 1;
            let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
            let touch = if touch_ns == 0 {
                "no touch yet".to_string()
            } else if touch_ns <= start {
                format!("last touch sent {} ms before it began", (start - touch_ns) / 1_000_000)
            } else {
                format!("a touch sent {} ms into it", (touch_ns - start) / 1_000_000)
            };
            let rtt = if rtt_ns == 0 { "-".to_string() } else { format!("{} ms", rtt_ns / 1_000_000) };
            let ownt = own.map(|o| format!("{} ms", o / 1_000_000)).unwrap_or_else(|| "-".into());
            let line = format!("screen: pause {} ms on arrival, iPhone's own gap {ownt} (frame times {} -> {}); {touch}, last round trip {rtt}",
                               gap / 1_000_000, hex(prev8), hex(now8));
            self.open = Some((t_ns, line, 0));
        }
        out
    }
    pub fn finish(&mut self) -> Option<String> {
        self.open.take().map(|(_, l, n)| format!("{l}; then {n} frame(s) within 20 ms"))
    }
}

impl Default for Stats {
    fn default() -> Stats {
        let z = || AtomicU64::new(0);
        Stats {
            start: Instant::now(),
            screen_frames: z(),
            screen_other: z(),
            screen_bad: z(),
            screen_out: z(),
            screen_bytes: z(),
            wait_ns: z(),
            rewrap_ns: z(),
            write_ns: z(),
            rewrap_max_ns: z(),
            write_max_ns: z(),
            gap_max_ns: z(),
            worst_rewrap_ns: z(),
            worst_write_ns: z(),
            worst_gap_ns: z(),
            first_video_ns: z(),
            last_video_ns: z(),
            phase: z(),
            phase_since_ns: z(),
            worst_fps10: z(),
            audio_down: z(),
            audio_bad: z(),
            audio_up: z(),
            audio_seal_bad: z(),
            hid: z(),
            hid_fast: z(),
            feedback: z(),
            keepalive: z(),
            keepalive_ns: z(),
            feed: z(),
            codec_active: AtomicBool::new(false),
            dec_pkts: z(),
            dec_bad: z(),
            dec_ns: z(),
            dec_max_ns: z(),
            worst_dec_ns: z(),
            enc_pkts: z(),
            enc_bad: z(),
            enc_ns: z(),
            enc_max_ns: z(),
            worst_enc_ns: z(),
            plc: z(),
            underruns: z(),
            media_overflow: z(),
            rtcp: z(),
            pcm_out: z(),
            pcm_late_max_ns: z(),
            pcm_gap_max_ns: z(),
            pcm_late_n: z(),
            timing: FrameTiming::default(),
            screen_fd: std::sync::atomic::AtomicI32::new(-1),
            event_fd: std::sync::atomic::AtomicI32::new(-1),
            skipenc: std::sync::atomic::AtomicU8::new(0),
            motion: Motion::default(),
            ring: FrameRing::default(),
            ka_last_ns: z(),
            ka_ans_ns: z(),
            ka_ans_rtt: z(),
            gaps: Default::default(),
        }
    }
}

pub fn ns(d: Duration) -> u64 {
    d.as_nanos().min(u64::MAX as u128) as u64
}

/// `Stats::phase`: no screen stream / waiting for the iPhone's next frame / writing a frame to the radio.
pub const PHASE_NONE: u64 = 0;
pub const PHASE_PHONE: u64 = 1;
pub const PHASE_RADIO: u64 = 2;

impl Stats {
    pub fn set_phase(&self, phase: u64, at: Instant) {
        self.phase_since_ns.store(ns(at.saturating_duration_since(self.start)), Ordering::Relaxed);
        self.phase.store(phase, Ordering::Relaxed);
    }

    /// A keep-alive from the iPhone arrived now.
    pub fn keepalive_seen(&self) {
        self.keepalive_ns.store(ns(self.start.elapsed()) + 1, Ordering::Relaxed);
    }

    /// How long ago the iPhone's latest keep-alive arrived (None: none yet).
    pub fn keepalive_age(&self) -> Option<Duration> {
        match self.keepalive_ns.load(Ordering::Relaxed) {
            0 => None,
            v => Some(self.start.elapsed().saturating_sub(Duration::from_nanos(v - 1))),
        }
    }
}

/// `b` filled from `s`; the quick ACK re-armed after every read that got bytes.
fn read_full(s: &mut TcpStream, b: &mut [u8], alive: &AtomicBool, qa: &mut QuickAcker) -> bool {
    let mut off = 0;
    while off < b.len() {
        match s.read(&mut b[off..]) {
            Ok(0) => return false,
            Ok(n) => {
                off += n;
                SCREEN_READS.fetch_add(1, Ordering::Relaxed);
                if let Some(l) = qa.rearm() {
                    log(&l);
                }
            }
            Err(e) if is_timeout(&e) => {
                if !alive.load(Ordering::Relaxed) {
                    return false;
                }
            }
            Err(_) => return false,
        }
    }
    true
}

/// One screen frame from the iPhone re-wrapped for the radio. `hdr` is the 128-byte header as received
/// (bodySize LE at 0, opcode at 4). Opcode 0 bodies are opened with ChaCha20-Poly1305 (if 16 bytes or
/// more: the tag) and re-encrypted with the radio's continuous AES-CTR; every other opcode passes as is.
/// Returns None when an opcode-0 frame does not authenticate (it is then dropped, and the radio's
/// keystream does not move). The allocating form (tests, and the benchmark's "before"); the relay uses
/// `rewrap_in_place`.
pub fn rewrap_frame(phone: &mut PhoneScreen, radio: &mut RadioScreen, hdr: &[u8; 128], body: &[u8]) -> Option<Vec<u8>> {
    let mut out = hdr.to_vec();
    if hdr[4] != 0 {
        out.extend_from_slice(body);
        return Some(out);
    }
    let mut plain = if body.len() >= 16 { phone.open(hdr, body)? } else { body.to_vec() };
    out[..4].copy_from_slice(&(plain.len() as u32).to_le_bytes());
    radio.apply(&mut plain);
    out.extend_from_slice(&plain);
    Some(out)
}

/// `rewrap_frame` in one buffer: `buf` holds `[header 128][body]` as received and becomes the frame for the radio
/// (decrypted and re-encrypted where it is, the tag cut off, the size in the header set). No allocation, no copy:
/// the relay reuses one buffer for every frame. false = does not authenticate (dropped; keystream unchanged).
pub fn rewrap_in_place(phone: &mut PhoneScreen, radio: &mut RadioScreen, buf: &mut Vec<u8>) -> bool {
    if !open_in_place(phone, buf) {
        return false;
    }
    if buf[4] == 0 {
        radio.apply(&mut buf[128..]);
    }
    true
}

/// (skipenc) `rewrap_in_place` without the radio's AES: the opcode-0 body opened and its size set, left plain
/// (the device plug-in in carplayd has confirmed it skips the decrypt for this stream, skipenc.rs). The same bytes as
/// `rewrap_in_place` before its AES step. false = does not authenticate (dropped).
pub fn open_in_place(phone: &mut PhoneScreen, buf: &mut Vec<u8>) -> bool {
    if buf.len() < 128 {
        return false;
    }
    if buf[4] != 0 {
        return true;
    }
    if buf.len() >= 128 + 16 {
        let (h, body) = buf.split_at_mut(128);
        let Some(n) = phone.open_in_place(h, body) else { return false };
        buf.truncate(128 + n);
    }
    let n = (buf.len() - 128) as u32;
    buf[..4].copy_from_slice(&n.to_le_bytes());
    true
}

/// `wcpd --bench-rewrap [frames] [bytes]`: CPU time per video frame of the screen re-wrap (ChaCha20-Poly1305 open +
/// AES-128-CTR, in place as the relay does it), for the portable code and, where it runs, the ARMv7 assembly
/// (fastcrypto.rs); the two must give the same bytes. Relative numbers only on an emulator. Also logged once at the
/// translator's start on the radio (a short run: `startup_bench`).
pub fn bench_rewrap(frames: usize, bytes: usize) -> Vec<String> {
    use super::keys::Backend;
    let key = [7u8; 32];
    let mut sealer = PhoneScreen::with(&key, Backend::Portable);
    let mut hdr = [0u8; 128];
    hdr[..4].copy_from_slice(&((bytes + 16) as u32).to_le_bytes());
    let plain: Vec<u8> = (0..bytes).map(|i| (i * 31 + 7) as u8).collect();
    let sealed: Vec<Vec<u8>> = (0..frames).map(|_| sealer.seal_for_bench(&hdr, &plain)).collect();
    let per = |t: Duration| t.as_secs_f64() * 1e6 / frames as f64;
    // CPU time of this thread (not the wall clock: the radio's other programs share the one core)
    let now = cpu_time;
    let mhz = std::fs::read_to_string("/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_cur_freq").ok().and_then(|v| v.trim().parse::<f64>().ok()).map(|k| k / 1000.0);
    let mut out = Vec::new();
    let mut results: Vec<(Backend, f64, Vec<u8>)> = Vec::new();
    let mut backends = vec![Backend::Portable];
    if super::fastcrypto::neon() {
        backends.push(Backend::Auto);
    }
    for b in backends {
        let name = if b == Backend::Portable { "portable" } else { "neon" };
        // one frame untimed (first use of the code and the buffers)
        let mut w = sealed[0].clone();
        let _ = PhoneScreen::with(&key, b).open_in_place(&hdr, &mut w);
        RadioScreen::with(1, b).apply(&mut w);
        // the ciphers alone
        let mut c = PhoneScreen::with(&key, b);
        let mut buf = sealed[0].clone();
        let t = now();
        let mut ok = 0;
        for s in &sealed {
            buf.clear();
            buf.extend_from_slice(s);
            ok += c.open_in_place(&hdr, &mut buf).is_some() as usize;
        }
        let chacha = per(now() - t);
        let mut rs = RadioScreen::with(1, b);
        let t = now();
        for _ in 0..frames {
            rs.apply(&mut buf[..bytes]);
        }
        let aes = per(now() - t);
        // the relay's way: header and body in one reused buffer, re-wrapped in place
        let (mut ps, mut rs) = (PhoneScreen::with(&key, b), RadioScreen::with(1, b));
        let mut buf: Vec<u8> = Vec::with_capacity(128 + bytes + 16);
        let mut first = Vec::new();
        let t = now();
        for s in &sealed {
            buf.clear();
            buf.extend_from_slice(&hdr);
            buf.extend_from_slice(s);
            ok += rewrap_in_place(&mut ps, &mut rs, &mut buf) as usize;
            if first.is_empty() {
                first = buf.clone();
            }
        }
        let all = per(now() - t);
        let nsb = all * 1000.0 / bytes as f64;
        let cpb = mhz.map_or(String::new(), |m| format!(", {:.0} cycles/byte at {m:.0} MHz", nsb * m / 1000.0));
        out.push(format!(
            "bench-rewrap {name}: {frames} frames of {bytes} bytes ({ok} of {} ok): chacha20-poly1305 open {chacha:.0} us, aes-128-ctr {aes:.0} us; rewrap in place {all:.0} us per frame ({:.1} MB/s, {nsb:.1} ns/byte{cpb})",
            2 * frames,
            bytes as f64 / all
        ));
        results.push((b, all, first));
    }
    if let [(_, slow, a), (_, fast, b)] = &results[..] {
        out.push(format!("bench-rewrap: neon {:.1}x faster than portable; same bytes: {}", slow / fast, if a == b { "yes" } else { "NO (bug)" }));
    }
    out
}

/// Where the screen thread's CPU goes in the first START_FRAMES video frames of a stream (measured on the radio:
/// 2-3.6x its normal CPU for ~2 s at every start): thread CPU time (CLOCK_THREAD_CPUTIME_ID) split into reading from
/// the iPhone (the reads and the quick-ACK re-arms), our log lines, the rest of the per-frame bookkeeping, opening /
/// re-wrapping, and writing to the radio; with the reads and re-arms in the window. One line, then off (no cost after).
pub const START_FRAMES: u64 = 200;
pub struct StartCpu {
    mark: Duration,
    cpu0: Duration,
    wall0: Instant,
    reads0: u64,
    rearms0: u64,
    pub frames: u64,
    read: Duration,
    logs: Duration,
    other: Duration,
    open: Duration,
    write: Duration,
}
impl StartCpu {
    pub fn new(rearms: u64) -> StartCpu {
        let c = cpu_time();
        StartCpu { mark: c, cpu0: c, wall0: Instant::now(), reads0: SCREEN_READS.load(Ordering::Relaxed), rearms0: rearms, frames: 0,
            read: Duration::ZERO, logs: Duration::ZERO, other: Duration::ZERO, open: Duration::ZERO, write: Duration::ZERO }
    }
    /// the end of a phase: its CPU since the last mark into `slot` (0 read, 2 other, 3 open, 4 write)
    pub fn phase(&mut self, slot: u8) {
        let c = cpu_time();
        let d = c.saturating_sub(self.mark);
        self.mark = c;
        match slot {
            0 => self.read += d,
            3 => self.open += d,
            4 => self.write += d,
            _ => self.other += d,
        }
    }
    /// one log line, its CPU counted apart (and kept out of the phase it falls in)
    pub fn log(&mut self, l: &str) {
        let a = cpu_time();
        log(l);
        let b = cpu_time();
        let d = b.saturating_sub(a);
        self.logs += d;
        self.mark += d;
    }
    pub fn line(&self, rearms: u64, ended: bool) -> String {
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        format!(
            "screen: start CPU (thread CPU time, first {} video frames{}): read {:.1} ms ({} reads, {} quick-ACK re-arms), logs {:.1} ms, other {:.1} ms, open/re-wrap {:.1} ms, write {:.1} ms; total {:.1} ms over {:.0} ms",
            self.frames, if ended { ", the stream ended" } else { "" }, ms(self.read),
            SCREEN_READS.load(Ordering::Relaxed).saturating_sub(self.reads0), rearms.saturating_sub(self.rearms0),
            ms(self.logs), ms(self.other), ms(self.open), ms(self.write), ms(cpu_time().saturating_sub(self.cpu0)), ms(self.wall0.elapsed())
        )
    }
}

/// This thread's CPU time (CLOCK_THREAD_CPUTIME_ID).
fn cpu_time() -> Duration {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
}

/// A short bench at the translator's start (30 frames of 8 KiB each way, about 0.1-0.2 s of CPU at nice 10, timed in
/// thread CPU time), so that the radio's log shows the real per-frame cost of both codes on the radio's own processor.
pub fn startup_bench() {
    crate::thr::spawn("bench", || {
        unsafe { libc::setpriority(libc::PRIO_PROCESS as _, libc::syscall(libc::SYS_gettid) as libc::id_t, 10) };
        log(&format!("screen crypto: {}", super::fastcrypto::describe()));
        for l in bench_rewrap(30, 8192) {
            log(&l);
        }
    });
}

/// a screen-loop log line: timed apart while the start window runs
fn slog(sc: &mut Option<StartCpu>, l: &str) {
    match sc.as_mut() {
        Some(c) => c.log(l),
        None => log(l),
    }
}

/// Screen (type 110): accept the iPhone on `listener`, connect to the radio's screen port, re-wrap.
pub fn spawn_screen(listener: TcpListener, radio: SocketAddr, scid: u64, output_key: [u8; 32], skipenc: Option<String>, stats: Arc<Stats>, alive: Arc<AtomicBool>) {
    crate::thr::spawn("screen", move || {
        let _ = listener.set_nonblocking(true);
        let start = Instant::now();
        let (mut phone, peer) = loop {
            match listener.accept() {
                Ok(x) => break x,
                Err(e) if is_timeout(&e) => {
                    if !alive.load(Ordering::Relaxed) || start.elapsed() > Duration::from_secs(120) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(e) => return log(&format!("screen: accept failed: {e}")),
            }
        };
        let _ = phone.set_nonblocking(false);
        let _ = phone.set_read_timeout(Some(POLL));
        let mut car = match TcpStream::connect_timeout(&radio, Duration::from_secs(3)) {
            Ok(c) => c,
            Err(e) => return log(&format!("screen: iPhone {peer} connected, but the radio's screen port {radio} refused: {e}")),
        };
        let _ = car.set_nodelay(true);
        // the packet log ends now (probe.rs sniff: the kernel filter at its next packet)
        crate::probe::SCREEN_STARTED.store(true, Ordering::Relaxed);
        log(&format!("screen: thread {}", thread_fast(0)));
        let bufs = {
            use std::os::fd::AsRawFd;
            let v = video_bufs();
            let ph = set_buf(phone.as_raw_fd(), libc::SO_RCVBUF, 0); // set on the listener; read back here
            let ra = set_buf(car.as_raw_fd(), libc::SO_SNDBUF, v.radio_kb);
            let f = |x: Option<u32>| x.map(|k| format!("{k} KiB")).unwrap_or("?".into());
            format!("buffers: iPhone side {} ({}), radio side {} ({}) (the kernel reports twice what was asked)",
                f(ph), if v.phone_kb == 0 { "kernel's own".into() } else { format!("asked {} KiB", v.phone_kb) },
                f(ra), if v.radio_kb == 0 { "kernel's own".into() } else { format!("asked {} KiB", v.radio_kb) })
        };
        log(&format!("screen: iPhone {peer} <-> radio {radio}, streamConnectionID {scid}; {bufs}"));
        let mut qa = {
            use std::os::fd::AsRawFd;
            let (q, line) = QuickAcker::start(phone.as_raw_fd(), video_bufs().quickack);
            log(&line);
            q
        };
        // why the hitches happen (hitchlog.rs): the packets of this connection, TCP_INFO per hitch
        let hitchlog = video_bufs().hitchlog;
        let capture = if hitchlog {
            let local = phone.local_addr().ok();
            let ifx = local.map(|a| super::hitchlog::ifindex_of(a.ip())).unwrap_or(0);
            match local.map(|a| super::hitchlog::Capture::start(a.port(), ifx, alive.clone())) {
                Some(Ok(c)) => {
                    log(&format!("screen: hitch log on (wcp-nohitchlog turns it off): TCP_INFO per hitch, packet headers of port {} captured on {} (kernel ring, emptied every 50 ms)",
                        local.map(|a| a.port()).unwrap_or(0), if ifx == 0 { "every interface".to_string() } else { format!("interface {ifx}") }));
                    Some(c)
                }
                Some(Err(e)) => {
                    log(&format!("screen: hitch log: no packet capture ({e}); TCP_INFO per hitch only"));
                    None
                }
                None => None,
            }
        } else {
            log("screen: hitch log off (WCP_HITCHLOG=0 / wcp-nohitchlog)");
            None
        };
        let mut hitch_no = 0u64;
        // Anything the radio sends back on the screen connection is only counted (not seen so far).
        if let Ok(mut back) = car.try_clone() {
            let alive = alive.clone();
            crate::thr::spawn("screen-back", move || {
                let _ = back.set_read_timeout(Some(POLL));
                let mut b = [0u8; 4096];
                let mut total = 0usize;
                while alive.load(Ordering::Relaxed) {
                    match back.read(&mut b) {
                        Ok(0) => break,
                        Ok(n) => {
                            if total == 0 {
                                log(&format!("screen: radio sent {n} bytes back on the screen connection (dropped)"));
                            }
                            total += n;
                        }
                        Err(e) if is_timeout(&e) => {}
                        Err(_) => break,
                    }
                }
            });
        }
        let mut ps = PhoneScreen::new(&output_key);
        let mut rs = RadioScreen::new(scid);
        // plain video to the radio only when the device plug-in confirmed its hook for this stream (skipenc.rs);
        // else re-wrapped (AES-128-CTR)
        let (plain, why) = super::skipenc::decide(scid, skipenc.as_deref());
        stats.skipenc.store(if plain { 2 } else { 1 }, Ordering::Relaxed);
        if plain {
            log(&format!("screen: video to the radio PLAIN (second encryption skipped, skipenc=1): {why}"));
        } else {
            log(&format!("screen: video to the radio RE-WRAPPED (AES-128-CTR, skipenc=0): {why}"));
            log(&format!("screen: re-wrap with {}", super::fastcrypto::describe()));
        }
        let mut hdr = [0u8; 128];
        // one buffer for every frame: [header][body] read in, re-wrapped in place, written out (no allocation per frame)
        let mut buf: Vec<u8> = Vec::with_capacity(128 + (256 << 10));
        let mut bad_run = 0;
        // Timing (stats.rs reports it): three clock readings per frame, atomics only, nothing logged here.
        let mut t_ready = Instant::now();
        let mut last_video: Option<Instant> = None;
        let mut last_own: Option<u64> = None;
        let mut hdr_logged = 0;
        let mut pauses = Pauses::default();
        let mut hitches = Hitches::default();
        let mut recent = Recent::default();
        // when the previous video frame was read in (t_in): with t_ready, how long we were busy after it
        let mut t_prev_in: Option<Instant> = None;
        // when we were done with the previous VIDEO frame (written, or dropped): `busy` ends there, so a non-video
        // message handled in between (emulator: a 167-byte one 1-2 ms before the frame) does not count as ours
        let mut t_vdone: Option<Instant> = None;
        let mut last8 = [0u8; 8];
        // gap histograms (gaps.rs): per-stream state; the last write to the radio and its frame time
        let mut gtrack = super::gaps::Track::default();
        let mut t_last_write: Option<Instant> = None;
        let mut last_written_t: Option<u64> = None;
        let mut t_prev_tn = 0u64;
        {
            use std::os::fd::AsRawFd;
            stats.screen_fd.store(phone.as_raw_fd(), Ordering::Relaxed);
        }
        stats.set_phase(PHASE_PHONE, t_ready);
        // the start window's CPU split (None after its line: no cost then)
        let mut sc = Some(StartCpu::new(qa.rearms));
        while read_full(&mut phone, &mut hdr, &alive, &mut qa) {
            let size = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as usize;
            if size > 8 << 20 {
                log(&format!("screen: frame of {size} bytes: stream out of step, closing"));
                break;
            }
            buf.clear();
            buf.extend_from_slice(&hdr);
            buf.resize(128 + size, 0);
            let t_hdr = Instant::now();
            if !read_full(&mut phone, &mut buf[128..], &alive, &mut qa) {
                break;
            }
            let t_in = Instant::now();
            if let Some(c) = sc.as_mut() {
                c.phase(0);
            }
            let video = hdr[4] == 0;
            stats.screen_bytes.fetch_add(128 + size as u64, Ordering::Relaxed);
            stats.wait_ns.fetch_add(ns(t_in.saturating_duration_since(t_ready)), Ordering::Relaxed);
            if video {
                // the first headers in hex: which bytes hold the iPhone's frame time (`FrameTiming`)
                let own_t = header_time_ns(&hdr);
                // the first touch since the last frame, counted when the screen was still before it (a frame over
                // 1 s later is no answer to it)
                let ft = stats.timing.first_touch_ns.swap(0, Ordering::Relaxed);
                let tn_now = ns(t_in.saturating_duration_since(stats.start));
                if ft != 0 && last_video.is_some() && ft - 1 >= t_prev_tn + super::gaps::TOUCH_IDLE_NS && ft - 1 <= tn_now
                    && tn_now - (ft - 1) <= 1_000_000_000 {
                    stats.gaps.touch(tn_now - (ft - 1));
                }
                t_prev_tn = tn_now;
                if hdr_logged < 3 {
                    hdr_logged += 1;
                    slog(&mut sc, &format!("screen: video frame header {hdr_logged} (bytes 0..32): {}", hdr[..32].iter().map(|b| format!("{b:02x}")).collect::<String>()));
                }
                match last_video {
                    Some(p) => {
                        let gap = ns(t_in.saturating_duration_since(p));
                        stats.gap_max_ns.fetch_max(gap, Ordering::Relaxed);
                        // the iPhone's own gap, only when it looks like one (forwards, under 10 s; a field that does not
                        // change is no frame time)
                        let own = match (own_t, last_own) { (Some(a), Some(b)) if a > b && a - b < 10_000_000_000 => Some(a - b), _ => None };
                        stats.timing.frame(gap, own);
                        // for the heavy-scrolling lines: this frame's gaps, size, and our time on the one before
                        let busy_prev = match (t_prev_in, t_vdone) { (Some(p), Some(d)) => ns(d.saturating_duration_since(p)), _ => 0 };
                        stats.ring.push(gap, own, 128 + size as u64, busy_prev);
                        let tn = ns(t_in.saturating_duration_since(stats.start));
                        // the picture in motion: the last second's bytes, or a touch in it
                        let bytes_1s = recent.add(tn, 128 + size as u64);
                        let touch = stats.timing.last_touch_ns.load(Ordering::Relaxed);
                        let visible = bytes_1s >= MOTION_BPS || (touch != 0 && touch - 1 + 1_000_000_000 >= tn);
                        stats.gaps.arrival(&mut gtrack, gap, own, size, busy_prev, visible);
                        // (last_touch_ns is +1 ns so that 0 means none: the same clock)
                        for l in pauses.frame(tn, gap, own, &last8, &hdr[8..16], stats.timing.last_touch_ns.load(Ordering::Relaxed), stats.timing.last_rtt_ns.load(Ordering::Relaxed)) {
                            slog(&mut sc, &l);
                        }
                        // a hitch: where the time went (only for frames made on time but late; the queue
                        // ioctl only then)
                        if gap > 50_000_000 && own.is_some_and(|o| o < 34_000_000) {
                            let busy = match (t_prev_in, t_vdone) { (Some(p), Some(d)) => ns(d.saturating_duration_since(p)), _ => 0 };
                            // from the previous video frame's end: a non-video message in between is network time too
                            let wait = ns(t_hdr.saturating_duration_since(t_vdone.unwrap_or(t_ready)));
                            let body = ns(t_in.saturating_duration_since(t_hdr));
                            let queued = {
                                use std::os::fd::AsRawFd;
                                let mut q: libc::c_int = 0;
                                // SAFETY: FIONREAD writes one int into q
                                if unsafe { libc::ioctl(phone.as_raw_fd(), libc::FIONREAD as _, &mut q) } == 0 { q.max(0) as u64 } else { 0 }
                            };
                            hitch_no += 1;
                            stats.motion.hitch(visible, gap);
                            if let Some(c) = &capture {
                                c.hitch(super::hitchlog::now_real_ns(), gap, hitch_no);
                            }
                            if let Some(mut l) = hitches.frame(tn, gap, own, busy, wait, body, size, queued, visible) {
                                // the TCP state at this moment (only on logged hitches: one system call)
                                let tcp = if hitchlog {
                                    use std::os::fd::AsRawFd;
                                    super::hitchlog::tcp_snapshot(phone.as_raw_fd()).map(|t| format!(" (#{hitch_no}; {t})")).unwrap_or_default()
                                } else {
                                    String::new()
                                };
                                // when keep-awake runs: how long before this frame it last sent
                                super::keepawake::hitch_field(&stats, ns(t_in.saturating_duration_since(stats.start)), &mut l);
                                slog(&mut sc, &format!("{l}{tcp}"));
                            }
                        }
                    }
                    None => {
                        let _ = stats.first_video_ns.compare_exchange(0, ns(t_in.saturating_duration_since(stats.start)) + 1, Ordering::Relaxed, Ordering::Relaxed);
                    }
                }
                last_video = Some(t_in);
                t_prev_in = Some(t_in);
                last_own = own_t;
                last8.copy_from_slice(&hdr[8..16]);
                stats.last_video_ns.store(ns(t_in.saturating_duration_since(stats.start)), Ordering::Relaxed);
            }
            if let Some(c) = sc.as_mut() {
                c.phase(2);
            }
            let wrapped = if plain { open_in_place(&mut ps, &mut buf) } else { rewrap_in_place(&mut ps, &mut rs, &mut buf) };
            let t_wrapped = Instant::now();
            if let Some(c) = sc.as_mut() {
                c.phase(3);
            }
            match wrapped.then_some(&buf) {
                Some(out) => {
                    bad_run = 0;
                    let n = if video { stats.screen_frames.fetch_add(1, Ordering::Relaxed) + 1 } else { stats.screen_other.fetch_add(1, Ordering::Relaxed) + 1 };
                    if video && n == 1 {
                        // later frames: the reporter's `stat` lines (rate, sizes, times)
                        slog(&mut sc, &format!("screen: video frame #{n} {} ({} -> {} body bytes)", if plain { "opened, sent plain" } else { "re-wrapped" }, size, out.len() - 128));
                    } else if !video && n <= 3 {
                        slog(&mut sc, &format!("screen: opcode {} ({size} bytes) passed through", hdr[4]));
                    }
                    stats.set_phase(PHASE_RADIO, t_wrapped);
                    let ok = car.write_all(&out).is_ok();
                    let t_done = Instant::now();
                    stats.set_phase(PHASE_PHONE, t_done);
                    if video {
                        let (rw, wr) = (ns(t_wrapped.saturating_duration_since(t_in)), ns(t_done.saturating_duration_since(t_wrapped)));
                        stats.rewrap_ns.fetch_add(rw, Ordering::Relaxed);
                        stats.rewrap_max_ns.fetch_max(rw, Ordering::Relaxed);
                        stats.write_ns.fetch_add(wr, Ordering::Relaxed);
                        stats.write_max_ns.fetch_max(wr, Ordering::Relaxed);
                        if n == 1 {
                            // a slow first write = the radio's screen starting (seen on a real radio: ~70 ms at each return)
                            slog(&mut sc, &format!("screen: first video frame written to the radio in {:.1} ms ({} bytes)", wr as f64 / 1e6, out.len()));
                        }
                        if ok {
                            stats.screen_out.fetch_add(1, Ordering::Relaxed);
                            // the radio side: our hand-off, write spacing, and the frame time step it carries
                            let wgap = t_last_write.map(|p| ns(t_done.saturating_duration_since(p)));
                            let pt = header_time_ns(&out[..]);
                            let step = match (pt, last_written_t) { (Some(a), Some(b)) if a > b && a - b < 10_000_000_000 => Some(a - b), _ => None };
                            stats.gaps.written(ns(t_done.saturating_duration_since(t_in)), wgap, step, out.get(8..16) == hdr.get(8..16));
                            t_last_write = Some(t_done);
                            last_written_t = pt;
                        }
                    }
                    if let Some(c) = sc.as_mut() {
                        c.phase(4);
                        if video {
                            c.frames += 1;
                            if c.frames >= START_FRAMES {
                                log(&c.line(qa.rearms, false));
                                sc = None;
                            }
                        }
                    }
                    if !ok {
                        log("screen: the radio closed its screen connection");
                        break;
                    }
                    t_ready = t_done;
                    if video {
                        t_vdone = Some(t_done);
                    }
                }
                None => {
                    t_ready = t_wrapped;
                    if video {
                        t_vdone = Some(t_wrapped);
                    }
                    if let Some(c) = sc.as_mut() {
                        c.phase(2); // (a frame that did not decrypt: its handling is "other", not the next read)
                    }
                    bad_run += 1;
                    let n = stats.screen_bad.fetch_add(1, Ordering::Relaxed) + 1;
                    if n <= 3 {
                        log(&format!("screen: video frame does NOT decrypt (wrong key?), dropped ({size} bytes)"));
                    }
                    if bad_run >= 5 {
                        log("screen: 5 frames in a row do not decrypt, closing");
                        break;
                    }
                }
            }
        }
        if let Some(c) = sc.take().filter(|c| c.frames > 0) {
            log(&c.line(qa.rearms, true));
        }
        stats.screen_fd.store(-1, Ordering::Relaxed);
        stats.set_phase(PHASE_NONE, Instant::now());
        if let Some(l) = pauses.finish() {
            log(&l);
        }
        if pauses.logged > 0 || pauses.still > 0 {
            log(&format!("screen: pauses over 100 ms: {} logged one by one, {} more only counted, {} with a still picture (no touch, the iPhone's own gap as long: nothing to draw)", pauses.logged, pauses.more, pauses.still));
        }
        log(&hitches.summary());
        if let Some(c) = &capture {
            c.finish();
        }
        if let Some(l) = qa.summary(stats.screen_frames.load(Ordering::Relaxed) + stats.screen_other.load(Ordering::Relaxed)) {
            log(&l);
        }
        log(&format!("screen: ended after {} video frames, {} other, {} bad", stats.screen_frames.load(Ordering::Relaxed), stats.screen_other.load(Ordering::Relaxed), stats.screen_bad.load(Ordering::Relaxed)));
        let _ = car.shutdown(std::net::Shutdown::Both);
    });
}

/// One audio stream (100/101): iPhone RTP (encrypted, output key) -> plain RTP to the radio's dataPort;
/// radio RTP on `radio_side` (the microphone, type 100) -> encrypted (input key) to the iPhone's dataPort.
pub struct AudioRelay {
    pub phone_side: UdpSocket,
    pub radio_side: UdpSocket,
    pub ty: i64,
}

impl AudioRelay {
    pub fn new(radio_ip: IpAddr, ty: i64) -> std::io::Result<AudioRelay> {
        Ok(AudioRelay { phone_side: udp_phone()?, radio_side: udp_radio(radio_ip)?, ty })
    }
    pub fn phone_port(&self) -> u16 {
        self.phone_side.local_addr().map(|a| a.port()).unwrap_or(0)
    }
    pub fn radio_port(&self) -> u16 {
        self.radio_side.local_addr().map(|a| a.port()).unwrap_or(0)
    }

    pub fn start(self, radio_data: SocketAddr, phone_uplink: Option<SocketAddr>, keys: ([u8; 32], [u8; 32]), stats: Arc<Stats>, alive: Arc<AtomicBool>) -> std::io::Result<()> {
        let (output, input) = keys;
        let ty = self.ty;
        {
            let (ps, rs, stats, alive) = (self.phone_side.try_clone()?, self.radio_side.try_clone()?, stats.clone(), alive.clone());
            crate::thr::spawn(format!("a{ty}-dn"), move || {
                audio_priority(&format!("audio {ty} down"));
                let _ = ps.set_read_timeout(Some(POLL));
                let mut b = [0u8; 4096];
                while alive.load(Ordering::Relaxed) {
                    match ps.recv_from(&mut b) {
                        Ok((n, from)) => match open_audio(&output, &b[..n]) {
                            Some(plain) => {
                                let k = stats.audio_down.fetch_add(1, Ordering::Relaxed) + 1;
                                if k == 1 {
                                    log(&format!("audio {ty}: first packet from {from} decrypted, {} bytes plain -> radio {radio_data}", plain.len()));
                                }
                                let _ = rs.send_to(&plain, radio_data);
                            }
                            None => {
                                if stats.audio_bad.fetch_add(1, Ordering::Relaxed) == 0 {
                                    log(&format!("audio {ty}: packet from {from} does NOT decrypt ({n} bytes), dropped"));
                                }
                            }
                        },
                        Err(e) if is_timeout(&e) => {}
                        Err(_) => break,
                    }
                }
            });
        }
        crate::thr::spawn(format!("a{ty}-up"), move || {
            audio_priority(&format!("audio {ty} up"));
            let (ps, rs) = (self.phone_side, self.radio_side);
            let _ = rs.set_read_timeout(Some(POLL));
            let mut b = [0u8; 4096];
            let mut counter = 0u64;
            while alive.load(Ordering::Relaxed) {
                match rs.recv_from(&mut b) {
                    Ok((n, _)) => {
                        let Some(dst) = phone_uplink else { continue };
                        match seal_audio(&input, &b[..n], counter) {
                            Some(p) => {
                                counter += 1;
                                if stats.audio_up.fetch_add(1, Ordering::Relaxed) == 0 {
                                    log(&format!("audio {ty}: first microphone packet from the radio -> iPhone {dst}"));
                                }
                                let _ = ps.send_to(&p, phone_dest(&ps, dst));
                            }
                            None => {
                                if stats.audio_seal_bad.fetch_add(1, Ordering::Relaxed) == 0 {
                                    log(&format!("audio {ty}: microphone packet from the radio cannot be encrypted ({n} bytes), dropped"));
                                }
                            }
                        }
                    }
                    Err(e) if is_timeout(&e) => {}
                    Err(_) => break,
                }
            }
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn hitches_name_the_cause() {
        use super::*;
        let mut h = Hitches::default();
        // not a hitch: on time, or the iPhone itself was late
        assert!(h.frame(0, 20_000_000, Some(16_000_000), 0, 0, 0, 1000, 0, false).is_none());
        assert!(h.frame(0, 80_000_000, Some(70_000_000), 0, 0, 0, 1000, 0, false).is_none());
        let l = h.frame(1_000_000_000, 90_000_000, Some(16_000_000), 70_000_000, 10_000_000, 5_000_000, 40_000, 0, true).unwrap();
        assert!(l.contains("cause: ours"), "{l}");
        assert!(l.contains("the first hitch"));
        let l = h.frame(2_000_000_000, 120_000_000, Some(17_000_000), 3_000_000, 100_000_000, 2_000_000, 20_000, 9000, false).unwrap();
        assert!(l.contains("held up before it reached us") && l.contains("1000 ms after the previous hitch"), "{l}");
        let l = h.frame(2_500_000_000, 60_000_000, Some(17_000_000), 1_000_000, 5_000_000, 50_000_000, 90_000, 0, true).unwrap();
        assert!(l.contains("came in slowly"), "{l}");
        let s = h.summary();
        assert!(s.contains(": 3 (3 logged; visible in motion 2, still screen 1): ours 1, held up before us 1, slow bytes 1; with a burst behind 1") && s.contains("1 of 2 within 0.9-1.1 s"), "{s}");
    }

    /// Visible (motion) hitches apart from still-screen ones; the fps while in motion.
    #[test]
    fn motion_split() {
        use super::*;
        let m = Motion::default();
        assert_eq!(m.take_line(), "", "no hitch: nothing on the stat line");
        m.hitch(true, 120_000_000);
        m.hitch(true, 80_000_000);
        m.hitch(false, 300_000_000);
        assert_eq!(m.take_line(), " hitch_vis=2/120ms hitch_still=1");
        assert_eq!(m.take_line(), "", "per interval");
        m.interval(2 * 1_000_000, 2.0, 55.04); // 1 MB/s: in motion
        m.interval(2 * 2_000, 2.0, 30.0); // 2 kB/s: still
        m.interval(2 * 400_000, 2.0, 41.0);
        let s = m.summary();
        assert!(s.contains("in motion (over 300 kB/s): 2 interval(s), fps median 55.0 fps (lowest 41.0); hitches visible 2 (worst 120 ms), still screen 1"), "{s}");
        let mut r = Recent::default();
        assert_eq!(r.add(0, 100), 100);
        assert_eq!(r.add(500_000_000, 100), 200);
        assert_eq!(r.add(1_200_000_000, 100), 200, "the first one is over a second old");
    }

    #[test]
    fn header_time_and_frame_timing() {
        use super::*;
        // NTP 32.32 little-endian at bytes 8..16: 2 s + half a second
        let mut h = [0u8; 128];
        h[8..16].copy_from_slice(&((2u64 << 32) | (1u64 << 31)).to_le_bytes());
        assert_eq!(header_time_ns(&h), Some(2_500_000_000));
        assert_eq!(header_time_ns(&h[..10]), None);
        let t = FrameTiming::default();
        assert_eq!(t.take(), "", "nothing happened: no fields");
        t.frame(16_000_000, Some(16_700_000)); // on time
        t.frame(60_000_000, Some(16_700_000)); // held up on the way
        t.frame(120_000_000, Some(120_000_000)); // the iPhone made no frame
        t.frame(40_000_000, None); // no usable time
        t.rtt(12_000_000);
        t.rtt(70_000_000);
        assert_eq!(t.take(), " ag=3/2/1 tg=1/1/1 late=1/43 rtt=2/41/70/1 rttb=1/0/1/0/0");
        assert_eq!(t.take(), "", "swapped to 0");
        assert!(t.summary().starts_with("frame gaps over 33/50/100 ms: arrival 3/2/1, iPhone's own 1/1/1; late on the way 1 (worst 43 ms); touch round trip 2 reports, avg 41 ms, worst 70 ms, over 50 ms 1, by 0-20/20-50/50-100/100-200/200+ ms 1/0/1/0/0; iPhone's frame clock check: 153 ms own over 196 ms of arrivals (ratio 0.78"), "{}", t.summary());
        assert!(t.summary().ends_with("frames without a time 1"), "{}", t.summary());
    }

    #[test]
    fn pause_lines() {
        use super::*;
        let mut p = Pauses::default();
        let (a, b) = ([0u8; 8], [1u8; 8]);
        assert!(p.frame(1_000_000_000, 16_000_000, Some(16_000_000), &a, &b, 0, 0).is_empty(), "no pause");
        // a 300 ms pause: the iPhone's own gap 17 ms (held up), a touch 40 ms before it began, 2 frames right after
        assert!(p.frame(2_000_000_000, 300_000_000, Some(17_000_000), &a, &b, 1_660_000_000, 120_000_000).is_empty());
        assert!(p.frame(2_005_000_000, 5_000_000, Some(17_000_000), &a, &b, 0, 0).is_empty());
        assert!(p.frame(2_010_000_000, 5_000_000, Some(17_000_000), &a, &b, 0, 0).is_empty());
        let l = p.frame(2_100_000_000, 90_000_000, Some(90_000_000), &a, &b, 0, 0);
        assert_eq!(l, vec!["screen: pause 300 ms on arrival, iPhone's own gap 17 ms (frame times 0000000000000000 -> 0101010101010101); last touch sent 40 ms before it began, last round trip 120 ms; then 2 frame(s) within 20 ms".to_string()]);
        // a pause right after another closes the first; a touch during the pause; no time
        assert!(p.frame(3_000_000_000, 500_000_000, None, &a, &b, 2_600_000_000, 0).is_empty());
        let l = p.frame(3_200_000_000, 200_000_000, Some(100_000_000), &a, &b, 0, 0); // held up: logged
        assert!(l[0].contains("pause 500 ms on arrival, iPhone's own gap - ") && l[0].contains("a touch sent 100 ms into it, last round trip -; then 0 frame(s)"), "{l:?}");
        assert!(p.finish().unwrap().starts_with("screen: pause 200 ms"));
        assert_eq!(p.finish(), None);
        assert_eq!(p.logged, 3);
        // a still picture: no touch for over a second, the iPhone's own gap as long as the pause: counted only
        assert!(p.frame(5_000_000_000, 400_000_000, Some(390_000_000), &a, &b, 3_000_000_000, 0).is_empty());
        assert_eq!(p.finish(), None);
        assert_eq!(p.still, 1);
        for i in 0..400u64 {
            p.frame(10_000_000_000 + i * 1_000_000_000, 150_000_000, None, &a, &b, 0, 0);
        }
        assert_eq!((p.logged, p.more), (PAUSE_LINES, 103));
    }

    #[test]
    fn urgent_mark_sets_the_ipv6_traffic_class() {
        use std::os::unix::io::AsRawFd;
        let u = udp_phone().unwrap();
        let txt = mark_urgent(&u);
        assert!(txt.contains("IPv6 on"), "{txt}");
        let mut v: libc::c_int = 0;
        let mut l = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
        let r = unsafe { libc::getsockopt(u.as_raw_fd(), libc::IPPROTO_IPV6, libc::IPV6_TCLASS, &mut v as *mut libc::c_int as *mut libc::c_void, &mut l) };
        assert_eq!((r, v), (0, 0xC0));
    }

    #[test]
    fn video_buffer_setting() {
        let mut n = Vec::new();
        assert_eq!(parse_video_bufs("", &mut n), VIDEO_BUFS_DEFAULT);
        assert_eq!(parse_video_bufs("off\n", &mut n), VideoBufs { phone_kb: 0, radio_kb: 0, ..VIDEO_BUFS_DEFAULT });
        assert_eq!(parse_video_bufs("rt=off\n", &mut n), VideoBufs { rt: false, ..VIDEO_BUFS_DEFAULT });
        assert_eq!(parse_video_bufs("off\nrt=off\n", &mut n), VideoBufs { phone_kb: 0, radio_kb: 0, rt: false, ..VIDEO_BUFS_DEFAULT });
        assert_eq!(parse_video_bufs("phone_kb=64\r\nradio_kb=0\n", &mut n), VideoBufs { phone_kb: 64, radio_kb: 0, ..VIDEO_BUFS_DEFAULT });
        assert!(n.is_empty(), "{n:?}");
        assert_eq!(parse_video_bufs("phone_kb=8\nradio_kb=x\nspeed=9\nhello\n", &mut n), VIDEO_BUFS_DEFAULT);
        assert_eq!(n.len(), 4, "{n:?}");
        let get = |k: &str| (k == "WCP_VIDEO").then(|| "phone_kb=256,radio_kb=32".to_string());
        let (v, from) = load_video_bufs(&get, &mut n);
        assert_eq!((v, from.as_str()), (VideoBufs { phone_kb: 256, radio_kb: 32, ..VIDEO_BUFS_DEFAULT }, "WCP_VIDEO"));
    }

    use super::*;
    use crate::translate::keys::radio_screen_key;
    use aes::cipher::{KeyIvInit, StreamCipher};

    /// WCP_QUICKACK and `quickack=` in wcp-video.txt: on unless switched off; the environment has the last word.
    #[test]
    fn quickack_setting() {
        assert_eq!(VIDEO_BUFS_DEFAULT.quickack, QuickAck::On);
        let off = Some(QuickAck::Off("WCP_QUICKACK=0, card wcp-noquickack"));
        assert_eq!(quickack_env(None), None);
        assert_eq!(quickack_env(Some("0")), off);
        assert_eq!(quickack_env(Some(" off\n")), off);
        assert_eq!(quickack_env(Some("OFF")), off);
        assert_eq!(quickack_env(Some("1")), Some(QuickAck::On));
        assert_eq!(quickack_env(Some("on")), Some(QuickAck::On));
        assert_eq!(quickack_env(Some("")), None);
        assert_eq!(quickack_env(Some("2")), None);
        let mut n = Vec::new();
        assert_eq!(parse_video_bufs("quickack=off\n", &mut n), VideoBufs { quickack: QuickAck::Off("quickack=off in wcp-video.txt"), ..VIDEO_BUFS_DEFAULT });
        assert_eq!(parse_video_bufs("quickack=off\nquickack=on\n", &mut n), VIDEO_BUFS_DEFAULT);
        assert!(n.is_empty(), "{n:?}");
        assert_eq!(parse_video_bufs("quickack=0\n", &mut n), VIDEO_BUFS_DEFAULT);
        assert_eq!(n.len(), 1, "{n:?}");
        let mut n = Vec::new();
        let load = |vals: &'static [(&'static str, &'static str)], n: &mut Vec<String>| {
            let get = |k: &str| vals.iter().find(|(a, _)| *a == k).map(|(_, v)| v.to_string());
            load_video_bufs(&get, n)
        };
        assert_eq!(load(&[], &mut n), (VIDEO_BUFS_DEFAULT, "default".to_string()));
        assert_eq!(load(&[("WCP_QUICKACK", "0")], &mut n).0.quickack, off.unwrap());
        assert_eq!(load(&[("WCP_QUICKACK", "1")], &mut n).0.quickack, QuickAck::On);
        assert_eq!(load(&[("WCP_QUICKACK", "x")], &mut n).0.quickack, QuickAck::On);
        // the other screen settings stay as they were
        let (v, from) = load(&[("WCP_VIDEO", "phone_kb=64,quickack=off"), ("WCP_QUICKACK", "1")], &mut n);
        assert_eq!((v, from.as_str()), (VideoBufs { phone_kb: 64, ..VIDEO_BUFS_DEFAULT }, "WCP_VIDEO"));
        let (v, _) = load(&[("WCP_VIDEO", "phone_kb=64,quickack=off")], &mut n);
        assert_eq!(v, VideoBufs { phone_kb: 64, quickack: QuickAck::Off("quickack=off in wcp-video.txt"), ..VIDEO_BUFS_DEFAULT });
        assert!(n.is_empty(), "{n:?}");
    }

    /// WCP_HITCHLOG and `hitchlog=` in wcp-video.txt: on unless switched off; the environment has the last word.
    #[test]
    fn hitchlog_setting() {
        assert!(VIDEO_BUFS_DEFAULT.hitchlog);
        assert_eq!((hitchlog_env(None), hitchlog_env(Some("0")), hitchlog_env(Some(" OFF")), hitchlog_env(Some("1")), hitchlog_env(Some("x"))),
            (None, Some(false), Some(false), Some(true), None));
        let mut n = Vec::new();
        assert!(!parse_video_bufs("hitchlog=off\n", &mut n).hitchlog);
        assert!(n.is_empty());
        let get = |k: &str| match k { "WCP_HITCHLOG" => Some("0".to_string()), "WCP_VIDEO" => Some("hitchlog=on".to_string()), _ => None };
        assert!(!load_video_bufs(&get, &mut n).0.hitchlog);
        let get = |k: &str| (k == "WCP_HITCHLOG").then(|| "1".to_string());
        assert!(load_video_bufs(&get, &mut n).0.hitchlog);
    }

    /// The hitch summary carries the beacon phase lock once there are enough hitches.
    #[test]
    fn hitch_summary_with_phase_lock() {
        let mut h = Hitches::default();
        assert!(!h.summary().contains("phase lock"));
        for i in 0..10u64 {
            h.frame(i * 2 * 51_200_000 + 5_000_000, 55_000_000, Some(17_000_000), 0, 50_000_000, 1_000_000, 1000, 0, false);
        }
        let s = h.summary();
        assert!(s.contains("; hitch arrival phase lock (60 s windows, 10 hitches): 25.6 ms beacon R=1.00, 51.2 ms R=1.00, 102.4 ms R=1.00"), "{s}");
    }

    fn tcp_pair() -> (TcpStream, TcpStream) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let w = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let (r, _) = l.accept().unwrap();
        (w, r)
    }

    fn quickack_now(fd: std::os::fd::RawFd) -> libc::c_int {
        let mut v: libc::c_int = -1;
        let mut l = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
        let r = unsafe { libc::getsockopt(fd, libc::IPPROTO_TCP, libc::TCP_QUICKACK, &mut v as *mut libc::c_int as *mut libc::c_void, &mut l) };
        assert_eq!(r, 0);
        v
    }

    /// The quick ACK is set at the start and again after every read of a frame that comes in pieces; off = no
    /// system calls at all.
    #[test]
    fn quickack_rearms_after_every_read() {
        use std::os::fd::AsRawFd;
        let (mut w, mut r) = tcp_pair();
        let (mut q, line) = QuickAcker::start(r.as_raw_fd(), QuickAck::On);
        assert_eq!(line, "screen: quick ACK on (TCP_QUICKACK after every read)");
        assert!(q.on);
        assert_eq!(quickack_now(r.as_raw_fd()), 1);
        let t = std::thread::spawn(move || {
            w.write_all(&[1u8; 100]).unwrap();
            std::thread::sleep(Duration::from_millis(60));
            w.write_all(&[2u8; 100]).unwrap();
            w
        });
        let alive = AtomicBool::new(true);
        let mut b = [0u8; 200];
        assert!(read_full(&mut r, &mut b, &alive, &mut q));
        assert!(b[..100].iter().all(|x| *x == 1) && b[100..].iter().all(|x| *x == 2));
        assert_eq!((q.rearms, q.fails), (2, 0), "one re-arm per read");
        assert_eq!(quickack_now(r.as_raw_fd()), 1);
        assert_eq!(q.summary(1).unwrap(), "screen: quick ACK: 2 re-arms (2.0 per frame), 0 failed");
        drop(t.join().unwrap());

        let (mut q, line) = QuickAcker::start(r.as_raw_fd(), QuickAck::Off("WCP_QUICKACK=0, card wcp-noquickack"));
        assert_eq!(line, "screen: quick ACK off (WCP_QUICKACK=0, card wcp-noquickack): the kernel's delayed ACK");
        assert_eq!((q.on, q.rearm(), q.rearms), (false, None, 0));
        assert_eq!(q.summary(10), None);
    }

    /// A refusal at the start turns it off (logged with the reason); later failures are counted, the first one
    /// logged once.
    #[test]
    fn quickack_refused_and_failures_counted() {
        use std::os::fd::AsRawFd;
        let u = UdpSocket::bind("127.0.0.1:0").unwrap(); // not TCP: the option is refused
        let (q, line) = QuickAcker::start(u.as_raw_fd(), QuickAck::On);
        assert!(!q.on);
        assert!(line.starts_with("screen: quick ACK off: TCP_QUICKACK refused ("), "{line}");
        let mut q = QuickAcker { fd: -1, on: true, rearms: 0, fails: 0, first_fail: None };
        let first = q.rearm().unwrap();
        assert!(first.starts_with("screen: quick ACK: TCP_QUICKACK failed (") && first.ends_with("after 0 reads; failures counted, total at the stream end"), "{first}");
        assert_eq!(q.rearm(), None);
        assert_eq!((q.rearms, q.fails), (2, 2));
        let s = q.summary(4).unwrap();
        assert!(s.starts_with("screen: quick ACK: 2 re-arms (0.5 per frame), 2 failed (first: "), "{s}");
    }

    /// (measurement; `cargo test --release -- --ignored quickack_measure --nocapture`) The cost of one re-arm, and
    /// its effect on an iPhone-like sender: TCP_NODELAY off is not enough to copy the iPhone (Linux's own Nagle only
    /// holds a small piece behind an unacknowledged small one), so the sender here does the classic rule itself: the
    /// last small piece of a frame only once everything sent before is acknowledged (SIOCOUTQ = 0). Frames of 1 full
    /// segment + a small tail, every 16 ms. Without the quick ACK the tail waits for the receiver's delayed ACK.
    /// The cost and the effect are those of the build machine's kernel, not the radio's (3.0.35).
    #[test]
    #[ignore]
    fn quickack_measure() {
        use std::os::fd::AsRawFd;
        let (_w, r) = tcp_pair();
        let n = 100_000;
        let t = Instant::now();
        for _ in 0..n {
            set_quickack(r.as_raw_fd()).unwrap();
        }
        println!("quick ACK re-arm: {} ns per call ({n} calls)", t.elapsed().as_nanos() / n as u128);

        const MSS: libc::c_int = 1000;
        const FRAMES: usize = 120;
        let run = |quick: bool| -> Vec<u64> {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            // the receiver offers a 1000-byte segment size (inherited by the accepted socket)
            unsafe { libc::setsockopt(l.as_raw_fd(), libc::IPPROTO_TCP, libc::TCP_MAXSEG, &MSS as *const libc::c_int as *const libc::c_void, 4) };
            let addr = l.local_addr().unwrap();
            let sender = std::thread::spawn(move || {
                let mut w = TcpStream::connect(addr).unwrap();
                w.set_nodelay(true).unwrap();
                let outq = |w: &TcpStream| {
                    let mut q: libc::c_int = 0;
                    unsafe { libc::ioctl(w.as_raw_fd(), libc::TIOCOUTQ as _, &mut q) };
                    q
                };
                let frame = [7u8; 1000 + 300];
                let start = Instant::now();
                for i in 0..FRAMES {
                    let due = start + Duration::from_millis(16 * i as u64);
                    if let Some(d) = due.checked_duration_since(Instant::now()) {
                        std::thread::sleep(d);
                    }
                    // the full first piece without PSH (MSG_MORE): newer kernels than the radio's 3.0 ACK a full piece
                    // with PSH at once when it is read; 3.0 never does, nor does any kernel for a piece without PSH
                    let n = unsafe { libc::send(w.as_raw_fd(), frame.as_ptr() as *const libc::c_void, 1000, libc::MSG_MORE) };
                    assert_eq!(n, 1000);
                    // classic Nagle: the small tail only once all is acknowledged
                    while outq(&w) > 0 {
                        std::thread::sleep(Duration::from_micros(200));
                    }
                    w.write_all(&frame[1000..]).unwrap();
                }
                std::thread::sleep(Duration::from_millis(200));
            });
            let (mut r, _) = l.accept().unwrap();
            let _ = r.set_read_timeout(Some(POLL));
            let (mut q, _) = QuickAcker::start(r.as_raw_fd(), if quick { QuickAck::On } else { QuickAck::Off("test") });
            let alive = AtomicBool::new(true);
            let mut b = [0u8; 1300];
            let mut gaps = Vec::new();
            let mut last: Option<Instant> = None;
            for _ in 0..FRAMES {
                assert!(read_full(&mut r, &mut b, &alive, &mut q));
                let now = Instant::now();
                if let Some(p) = last {
                    gaps.push(ns(now - p) / 1_000_000);
                }
                last = Some(now);
            }
            sender.join().unwrap();
            gaps.sort();
            gaps
        };
        for quick in [false, true] {
            let g = run(quick);
            let over = g.iter().filter(|v| **v > 30).count();
            println!("quick ACK {}: frame gaps ms median {}, 90th {}, max {}; over 30 ms: {} of {}",
                if quick { "on " } else { "off" }, g[g.len() / 2], g[g.len() * 9 / 10], g[g.len() - 1], over, g.len());
        }
    }

    /// The relay's in-place re-wrap gives the same bytes as the allocating one: video frames of many sizes (also
    /// shorter than a tag), other opcodes, and a frame that does not authenticate (dropped, keystream unchanged).
    #[test]
    fn rewrap_in_place_matches() {
        let key = [9u8; 32];
        let mut iphone = PhoneScreen::new(&key);
        let (mut a_ps, mut a_rs) = (PhoneScreen::new(&key), RadioScreen::new(77));
        let (mut b_ps, mut b_rs) = (PhoneScreen::new(&key), RadioScreen::new(77));
        let mut buf = Vec::new();
        for (i, len) in [0usize, 5, 15, 16, 17, 1000, 8192, 40000, 3].iter().enumerate() {
            let mut hdr = [0u8; 128];
            hdr[4] = if i == 8 { 5 } else { 0 };
            hdr[8] = i as u8;
            let plain: Vec<u8> = (0..*len).map(|x| (x * 7 + i) as u8).collect();
            // (a video body shorter than a tag passes as it is in both forms)
            let sealed = hdr[4] == 0 && *len >= 16;
            hdr[..4].copy_from_slice(&((len + if sealed { 16 } else { 0 }) as u32).to_le_bytes());
            let body = if sealed { iphone.seal(&hdr, &plain) } else { plain.clone() };
            let want = rewrap_frame(&mut a_ps, &mut a_rs, &hdr, &body).unwrap();
            buf.clear();
            buf.extend_from_slice(&hdr);
            buf.extend_from_slice(&body);
            assert!(rewrap_in_place(&mut b_ps, &mut b_rs, &mut buf));
            assert_eq!(buf, want, "frame {i} ({len} bytes)");
        }
        let mut hdr = [0u8; 128];
        hdr[..4].copy_from_slice(&(19u32 + 16).to_le_bytes());
        let mut bad = iphone.seal(&hdr, b"0123456789abcdefXYZ");
        bad[3] ^= 1;
        buf.clear();
        buf.extend_from_slice(&hdr);
        buf.extend_from_slice(&bad);
        assert!(!rewrap_in_place(&mut b_ps, &mut b_rs, &mut buf));
        assert!(rewrap_frame(&mut a_ps, &mut a_rs, &hdr, &bad).is_none());
        let l = bench_rewrap(3, 64);
        assert!(l.iter().take(2).all(|x| x.contains("(6 of 6 ok)")), "{l:?}");
        if super::super::fastcrypto::neon() {
            assert!(l[2].contains("same bytes: yes"), "{l:?}");
        }
    }

    #[test]
    fn ntp_reply_layout() {
        let mut q = [0u8; 32];
        q[0] = 0x80;
        q[1] = 0xd2;
        q[3] = 7;
        q[24..32].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        let r = ntp_reply(&q, 10, 11).unwrap();
        assert_eq!(&r[..4], &[0x80, 0xd3, 0, 7]);
        assert_eq!(&r[8..16], &[1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(u64::from_be_bytes(r[16..24].try_into().unwrap()), 10);
        assert!(ntp_reply(&q[..20], 0, 0).is_none());
        q[1] = 0xd3;
        assert!(ntp_reply(&q, 0, 0).is_none(), "replies are not answered");
    }

    /// iPhone frames -> radio frames: headers resized, opcode 1 untouched, and the radio's view (one
    /// AES-CTR keystream over all opcode-0 bodies, decrypted independently here) gives the plaintext.
    #[test]
    fn screen_rewrap_end_to_end() {
        let key = [5u8; 32];
        let scid = 20015998341291u64;
        let mut iphone = PhoneScreen::new(&key);
        let (mut ps, mut rs) = (PhoneScreen::new(&key), RadioScreen::new(scid));
        let (k, iv) = radio_screen_key(scid, &[0; 16]);
        let mut radio_view = crate::translate::keys::Aes128Ctr::new(&k.into(), &iv.into());
        let frames: Vec<(u8, Vec<u8>)> = vec![(1, b"avcC-config".to_vec()), (0, vec![0x65; 2122]), (2, vec![]), (0, vec![0x41; 211]), (0, vec![0x41; 182])];
        for (op, plain) in frames {
            let mut hdr = [0u8; 128];
            hdr[4] = op;
            let body = if op == 0 {
                hdr[..4].copy_from_slice(&((plain.len() + 16) as u32).to_le_bytes());
                iphone.seal(&hdr, &plain)
            } else {
                hdr[..4].copy_from_slice(&(plain.len() as u32).to_le_bytes());
                plain.clone()
            };
            let out = rewrap_frame(&mut ps, &mut rs, &hdr, &body).unwrap();
            let size = u32::from_le_bytes(out[..4].try_into().unwrap()) as usize;
            assert_eq!(size, plain.len());
            assert_eq!(out[4], op);
            let mut got = out[128..].to_vec();
            if op == 0 {
                radio_view.apply_keystream(&mut got);
            }
            assert_eq!(got, plain);
        }
    }

    #[test]
    fn screen_rewrap_drops_bad_frame_without_moving_the_keystream() {
        let key = [5u8; 32];
        let mut iphone = PhoneScreen::new(&key);
        let (mut ps, mut rs) = (PhoneScreen::new(&key), RadioScreen::new(1));
        let mut hdr = [0u8; 128];
        hdr[..4].copy_from_slice(&(10u32 + 16).to_le_bytes());
        let good = iphone.seal(&hdr, b"0123456789");
        let mut bad = good.clone();
        bad[0] ^= 1;
        assert!(rewrap_frame(&mut ps, &mut rs, &hdr, &bad).is_none());
        let out = rewrap_frame(&mut ps, &mut rs, &hdr, &good).unwrap();
        let mut fresh = RadioScreen::new(1);
        let mut x = out[128..].to_vec();
        fresh.apply(&mut x);
        assert_eq!(x, b"0123456789");
    }

    /// (skipenc) The plain path: every frame comes out as the iPhone made it (size set, tag cut off, opcode kept),
    /// exactly `rewrap_in_place` without its AES step; a frame that does not open is dropped the same way.
    #[test]
    fn open_in_place_is_rewrap_without_aes() {
        let key = [3u8; 32];
        let scid = 20015998341291u64;
        let mut iphone = PhoneScreen::new(&key);
        let mut ps = PhoneScreen::new(&key);
        let (mut a_ps, mut a_rs) = (PhoneScreen::new(&key), RadioScreen::new(scid));
        let (k, iv) = radio_screen_key(scid, &[0; 16]);
        let mut radio_view = crate::translate::keys::Aes128Ctr::new(&k.into(), &iv.into());
        let mut buf = Vec::new();
        for (i, (op, len)) in [(1u8, 11usize), (0, 2122), (0, 5), (2, 0), (0, 16), (0, 40000)].iter().enumerate() {
            let mut hdr = [0u8; 128];
            hdr[4] = *op;
            hdr[8] = i as u8;
            let plain: Vec<u8> = (0..*len).map(|x| (x * 13 + i) as u8).collect();
            let sealed = *op == 0 && *len >= 16;
            hdr[..4].copy_from_slice(&((len + if sealed { 16 } else { 0 }) as u32).to_le_bytes());
            let body = if sealed { iphone.seal(&hdr, &plain) } else { plain.clone() };
            buf.clear();
            buf.extend_from_slice(&hdr);
            buf.extend_from_slice(&body);
            let mut wrapped = buf.clone();
            assert!(open_in_place(&mut ps, &mut buf));
            assert_eq!(u32::from_le_bytes(buf[..4].try_into().unwrap()) as usize, *len, "frame {i}: size");
            assert_eq!(&buf[4..128], &hdr[4..], "frame {i}: header");
            assert_eq!(&buf[128..], &plain[..], "frame {i}: body not plain");
            // the re-wrap of the same frame is this plus the radio's AES (keystream over the opcode-0 bodies only)
            assert!(rewrap_in_place(&mut a_ps, &mut a_rs, &mut wrapped));
            let mut got = wrapped[128..].to_vec();
            if *op == 0 {
                radio_view.apply_keystream(&mut got);
            }
            assert_eq!(got, plain, "frame {i}: re-wrap differs from plain + AES");
            assert_eq!(wrapped[..128], buf[..128]);
        }
        let mut hdr = [0u8; 128];
        hdr[..4].copy_from_slice(&(19u32 + 16).to_le_bytes());
        let mut bad = iphone.seal(&hdr, b"0123456789abcdefXYZ");
        bad[3] ^= 1;
        buf.clear();
        buf.extend_from_slice(&hdr);
        buf.extend_from_slice(&bad);
        assert!(!open_in_place(&mut ps, &mut buf));
    }
}
