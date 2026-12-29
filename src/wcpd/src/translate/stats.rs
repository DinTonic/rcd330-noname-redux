//! Timing and frame-rate log of one wireless session (docs/translator.md, "Logs (car runs)").
//!
//! The data threads (media.rs, events.rs) only add to the atomics in `Stats`. One reporter thread per session
//! wakes every `WCP_STAT_SECS` (2 s), turns the counters into one `stat` line and writes it to the translator
//! log only (not to stdout, so it is not doubled into wcpd.log: /tmp on the radio is a 5 MB RAM disk). It keeps
//! its own clock, so a frozen stream shows as `fps_in=0` lines. At the end `end_session` writes one `stat end`
//! summary with the totals and the worst values.
//!
//! CPU, load and Wi-Fi come from `<WCP_STAT_ROOT>/proc/...` (default `/`; unit tests use a fake tree). It is its
//! own setting, not `WCP_GUARD_ROOT`: the end-to-end tests and the emulator point the guard at a scratch tree
//! that has no `proc/stat`. Every read error is ignored (the field shows `-`); nothing here can end a session.
use super::media::{Stats, PHASE_PHONE, PHASE_RADIO};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Read the Wi-Fi driver's station table every this many lines (it is walked without a lock in the driver).
const WIFI_EVERY: u64 = 5;
/// One `gaps:` line per this many seconds (gaps.rs).
const GAPS_SECS: u64 = 10;
/// The reporter checks `alive` this often (the translator's threads stop within 500 ms).
const SLICE: Duration = Duration::from_millis(200);
/// The screen thread's current wait is shown (`now=`) once it has lasted this long (normal frames take ms).
const STALL_NS: u64 = 500_000_000;

fn read(root: &Path, rel: &str) -> Option<String> {
    fs::read_to_string(root.join(rel)).ok()
}

/// `/proc/stat`: (busy, total) jiffies of all CPUs together, and the number of CPUs.
pub fn cpu_times(s: &str) -> Option<(u64, u64, u64)> {
    let line = s.lines().find(|l| l.starts_with("cpu "))?;
    // user nice system idle iowait irq softirq steal (guest and guest_nice are already counted in user/nice)
    let v: Vec<u64> = line.split_whitespace().skip(1).take(8).filter_map(|x| x.parse().ok()).collect();
    if v.len() < 4 {
        return None;
    }
    let total: u64 = v.iter().sum();
    let idle = v[3] + v.get(4).copied().unwrap_or(0);
    let n = s.lines().filter(|l| l.starts_with("cpu") && l.as_bytes().get(3).is_some_and(u8::is_ascii_digit)).count() as u64;
    Some((total.saturating_sub(idle), total, n.max(1)))
}

/// `/proc/<pid>/stat`: utime + stime (jiffies), all threads of the process. None for a zombie.
pub fn proc_ticks(s: &str) -> Option<u64> {
    let rest = s.get(s.rfind(')')? + 1..)?;
    let f: Vec<&str> = rest.split_whitespace().collect();
    // after the name: state(3) ppid pgrp session tty_nr tpgid flags minflt cminflt majflt cmajflt utime(14) stime(15)
    if f.first() == Some(&"Z") {
        return None;
    }
    Some(f.get(11)?.parse::<u64>().ok()? + f.get(12)?.parse::<u64>().ok()?)
}

/// `/proc/loadavg`: the 1-minute value.
pub fn loadavg(s: &str) -> Option<String> {
    let v = s.split_whitespace().next()?;
    v.parse::<f32>().ok().map(|_| v.to_string())
}

/// `/proc/cpuinfo`: processor count, model and BogoMIPS only.
pub fn cpuinfo_brief(s: &str) -> String {
    let val = |l: &str| l.split_once(':').map(|(_, v)| v.trim().to_string()).unwrap_or_default();
    let key = |l: &str| l.split(':').next().unwrap_or("").trim().to_string();
    let count = s.lines().filter(|l| key(l) == "processor").count();
    let model = s.lines().find(|l| matches!(key(l).as_str(), "model name" | "Processor")).map(val).unwrap_or_else(|| "?".into());
    let bogo: Vec<String> = s.lines().filter(|l| key(l).eq_ignore_ascii_case("bogomips")).map(val).collect();
    format!("{count} processor(s), {model}, BogoMIPS {}", if bogo.is_empty() { "?".into() } else { bogo.join("/") })
}

/// The RTL8821CU driver's `/proc/net/rtl8821cu/<if>/sta_tp_info`: per associated station
/// `tx_rate : <rate>(S|L)  rx_rate : <rate>, rx_rate_bmc : <rate>, rssi : <n> %` -> `60%/VHT1SS_MCS7/VHT1SS_MCS8`
/// (signal in percent, our send rate, the phone's send rate); several stations joined by `;` (at most 3).
pub fn wifi_realtek(s: &str) -> Option<String> {
    let after = |l: &str, k: &str| l.split_once(k).map(|(_, r)| r.trim_start().to_string());
    let mut out = Vec::new();
    for l in s.lines().filter(|l| l.contains("rssi :") && l.contains("tx_rate :")) {
        let rssi = after(l, "rssi :").and_then(|r| r.split_whitespace().next().map(String::from)).unwrap_or_else(|| "?".into());
        let tx = after(l, "tx_rate :").map(|r| r.split(['(', ' ', ',']).next().unwrap_or("").to_string()).unwrap_or_default();
        let rx = after(l, " rx_rate :").map(|r| r.split([',', ' ']).next().unwrap_or("").to_string()).unwrap_or_default();
        out.push(format!("{rssi}%/{tx}/{rx}"));
        if out.len() == 3 {
            break;
        }
    }
    if out.is_empty() { None } else { Some(out.join(";")) }
}

/// `/proc/net/snmp` / `/proc/net/netstat`: the `<prefix>:` header line and the value line after it, as pairs.
pub fn proc_table(s: &str, prefix: &str) -> Vec<(String, u64)> {
    let p = format!("{prefix}:");
    let lines: Vec<&str> = s.lines().filter(|l| l.split_whitespace().next() == Some(p.as_str())).collect();
    if lines.len() < 2 {
        return Vec::new();
    }
    lines[0].split_whitespace().skip(1).zip(lines[1].split_whitespace().skip(1))
        .filter_map(|(k, v)| v.parse::<u64>().ok().map(|v| (k.to_string(), v))).collect()
}

/// The driver's `rx_stat`: the `duplicate_cnt` of every station, added.
pub fn rx_duplicates(s: &str) -> Option<u64> {
    let v: Vec<u64> = s.lines().filter_map(|l| l.trim().strip_prefix("duplicate_cnt :")).filter_map(|r| r.trim().parse().ok()).collect();
    if v.is_empty() { None } else { Some(v.iter().sum()) }
}

/// The driver's `all_sta_info`, the first station that has a `sleepq_len`: (frames waiting for it, dozing now
/// (state bit WIFI_SLEEP_STATE 0x4), its WMM QoS info).
pub fn sta_power(s: &str) -> Option<(u32, bool, u32)> {
    // one "=====" separated block per station
    for block in s.split("==============================") {
        let field = |k: &str| block.lines().find_map(|l| l.trim().strip_prefix(k).map(|r| r.split([',', ' ']).next().unwrap_or("").to_string()));
        let Some(q) = field("sleepq_len=").and_then(|v| v.parse().ok()) else { continue };
        let hex = |v: Option<String>| v.and_then(|v| u32::from_str_radix(v.trim_start_matches("0x"), 16).ok()).unwrap_or(0);
        return Some((q, hex(field("state=")) & 0x4 != 0, hex(field("qos_info="))));
    }
    None
}

/// TCP_INFO of a socket: (smoothed round trip in us, its variation in us, segments retransmitted in all,
/// receive round trip in us); None for -1 or an error (the socket may just have closed).
pub fn tcp_info(fd: i32) -> Option<(u32, u32, u32, u32)> {
    if fd < 0 {
        return None;
    }
    let mut t: libc::tcp_info = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::tcp_info>() as libc::socklen_t;
    let r = unsafe { libc::getsockopt(fd, libc::IPPROTO_TCP, libc::TCP_INFO, &mut t as *mut _ as *mut libc::c_void, &mut len) };
    if r != 0 {
        return None;
    }
    Some((t.tcpi_rtt, t.tcpi_rttvar, t.tcpi_total_retrans, t.tcpi_rcv_rtt))
}

/// `/proc/net/wireless` (wireless extensions; absent on the radio's kernel): `<if>: <status> <link>. <level>. ...`
/// -> `q<link>/<level>`.
pub fn wifi_wext(s: &str, iface: &str) -> Option<String> {
    for l in s.lines() {
        let Some((name, rest)) = l.split_once(':') else { continue };
        if name.trim() != iface {
            continue;
        }
        let f: Vec<&str> = rest.split_whitespace().collect();
        let num = |i: usize| f.get(i).map(|v| v.trim_end_matches('.').to_string());
        return Some(format!("q{}/{}", num(1)?, num(2)?));
    }
    None
}

/// A running (not zombie) process whose `comm` is exactly `name`.
pub fn find_pid(root: &Path, name: &str) -> Option<u32> {
    for e in fs::read_dir(root.join("proc")).ok()?.flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        let comm = read(root, &format!("proc/{pid}/comm")).unwrap_or_default();
        if comm.trim_end() == name && read(root, &format!("proc/{pid}/stat")).as_deref().and_then(proc_ticks).is_some() {
            return Some(pid);
        }
    }
    None
}

/// The counters at one moment (totals only; maxima are swapped out separately).
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Snap {
    pub frames: u64,
    pub bad: u64,
    pub out: u64,
    pub bytes: u64,
    pub wait_ns: u64,
    pub rewrap_ns: u64,
    pub write_ns: u64,
    pub aud_in: u64,
    pub aud_out: u64,
    pub aud_bad: u64,
    pub hid: u64,
    /// touch reports sent by wcpd itself (touch shortcut)
    pub hid_fast: u64,
    pub fb: u64,
    /// the iPhone's UDP keep-alives, our own `/feedback` to the radio
    pub ka: u64,
    pub feed: u64,
    /// audio codec (the `opus` preset): packets decoded / failed / ns spent, the same for the encoder, concealed
    /// frames, media underruns, RTCP packets
    pub dec: u64,
    pub dec_bad: u64,
    pub dec_ns: u64,
    pub enc: u64,
    pub enc_bad: u64,
    pub enc_ns: u64,
    pub plc: u64,
    pub under: u64,
    pub rtcp: u64,
}

impl Snap {
    pub fn of(st: &Stats) -> Snap {
        let g = |a: &std::sync::atomic::AtomicU64| a.load(Ordering::Relaxed);
        Snap {
            frames: g(&st.screen_frames),
            bad: g(&st.screen_bad),
            out: g(&st.screen_out),
            bytes: g(&st.screen_bytes),
            wait_ns: g(&st.wait_ns),
            rewrap_ns: g(&st.rewrap_ns),
            write_ns: g(&st.write_ns),
            aud_in: g(&st.audio_down),
            aud_out: g(&st.audio_up),
            aud_bad: g(&st.audio_bad) + g(&st.audio_seal_bad),
            hid: g(&st.hid),
            hid_fast: g(&st.hid_fast),
            fb: g(&st.feedback),
            ka: g(&st.keepalive),
            feed: g(&st.feed),
            dec: g(&st.dec_pkts),
            dec_bad: g(&st.dec_bad),
            dec_ns: g(&st.dec_ns),
            enc: g(&st.enc_pkts),
            enc_bad: g(&st.enc_bad),
            enc_ns: g(&st.enc_ns),
            plc: g(&st.plc),
            under: g(&st.underruns),
            rtcp: g(&st.rtcp),
        }
    }
    fn minus(&self, o: &Snap) -> Snap {
        let d = |a: u64, b: u64| a.saturating_sub(b);
        Snap {
            frames: d(self.frames, o.frames),
            bad: d(self.bad, o.bad),
            out: d(self.out, o.out),
            bytes: d(self.bytes, o.bytes),
            wait_ns: d(self.wait_ns, o.wait_ns),
            rewrap_ns: d(self.rewrap_ns, o.rewrap_ns),
            write_ns: d(self.write_ns, o.write_ns),
            aud_in: d(self.aud_in, o.aud_in),
            aud_out: d(self.aud_out, o.aud_out),
            aud_bad: d(self.aud_bad, o.aud_bad),
            hid: d(self.hid, o.hid),
            hid_fast: d(self.hid_fast, o.hid_fast),
            fb: d(self.fb, o.fb),
            ka: d(self.ka, o.ka),
            feed: d(self.feed, o.feed),
            dec: d(self.dec, o.dec),
            dec_bad: d(self.dec_bad, o.dec_bad),
            dec_ns: d(self.dec_ns, o.dec_ns),
            enc: d(self.enc, o.enc),
            enc_bad: d(self.enc_bad, o.enc_bad),
            enc_ns: d(self.enc_ns, o.enc_ns),
            plc: d(self.plc, o.plc),
            under: d(self.under, o.under),
            rtcp: d(self.rtcp, o.rtcp),
        }
    }
}

/// One reporting interval, ready to print. Optional fields print as `-`.
#[derive(Default, Debug)]
pub struct Tick {
    /// seconds since the session started
    pub t: f64,
    /// length of this interval in seconds
    pub secs: f64,
    pub d: Snap,
    pub total: Snap,
    pub rewrap_max_ns: u64,
    pub write_max_ns: u64,
    pub gap_max_ns: u64,
    /// The screen thread has been waiting this long, right now: ("phone" | "radio", ns); only past `STALL_NS`.
    pub stall: Option<(&'static str, u64)>,
    pub cpu: Option<f64>,
    pub wcpd: Option<f64>,
    pub carplayd: Option<f64>,
    pub load: Option<String>,
    /// None = not read this time (the field is left out)
    pub wifi: Option<String>,
    /// an audio decoder or encoder runs (the `opus` preset): the codec fields are added
    pub codec: bool,
    pub dec_max_ns: u64,
    pub enc_max_ns: u64,
    /// frame timing and touch round trip of this interval (media.rs `FrameTiming::take`), ready to append
    pub timing: String,
    /// loss and delay counters of this interval (`Sampler::net`), ready to append
    pub net: String,
    /// the screen stream's video goes plain to the radio (true) or re-wrapped (false); None = no stream yet
    pub skipenc: Option<bool>,
    /// ` hitch_vis=<n>/<ms>ms hitch_still=<n>` of this interval, or ""
    pub hitch: String,
    /// (where wcpd's CPU goes) ` thr=<name>:<% of the core>,...` and ` ops/s=rd:..,qack:..,cap:..,logB:..`, or ""
    pub thr: String,
}

/// wcpd's threads at most this many in the `thr=` field (busiest first, those at 0.5 % or more).
const THR_TOP: usize = 8;

/// `/proc/<pid>/task/<tid>/stat`: (name, utime+stime ticks).
pub fn thread_ticks(s: &str) -> Option<(String, u64)> {
    let name = s.get(s.find('(')? + 1..s.rfind(')')?)?.to_string();
    Some((name, proc_ticks(s)?))
}

/// ` thr=screen:8.0,a102-pcm:3.1` from (name, ticks used) and the ticks of one core in the interval; same names
/// summed (several `a102-dn` over a session), busiest first.
pub fn format_threads(used: &[(String, u64)], core_ticks: f64) -> String {
    let mut by: Vec<(String, u64)> = Vec::new();
    for (n, t) in used {
        match by.iter_mut().find(|(m, _)| m == n) {
            Some(e) => e.1 += t,
            None => by.push((n.clone(), *t)),
        }
    }
    by.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let parts: Vec<String> = by
        .iter()
        .map(|(n, t)| (n, *t as f64 * 100.0 / core_ticks.max(1.0)))
        .filter(|(_, p)| *p >= 0.5)
        .take(THR_TOP)
        .map(|(n, p)| format!("{}:{p:.1}", n.replace([',', ':', ' '], "_")))
        .collect();
    if parts.is_empty() { " thr=-".into() } else { format!(" thr={}", parts.join(",")) }
}

fn rate(n: u64, secs: f64) -> f64 {
    if secs > 0.0 { n as f64 / secs } else { 0.0 }
}
fn avg_us(sum_ns: u64, n: u64) -> String {
    if n == 0 { "-".into() } else { format!("{}", sum_ns / n / 1000) }
}
fn pct(v: Option<f64>) -> String {
    v.map(|x| format!("{:.0}%", x)).unwrap_or_else(|| "-".into())
}
fn share(ns: u64, secs: f64) -> String {
    if secs > 0.0 { format!("{:.0}%", (ns as f64 / 1e9 / secs * 100.0).min(100.0)) } else { "-".into() }
}

/// The `stat` line (without the log's own prefix). Field meanings: docs/translator.md, "Logs".
pub fn format_tick(k: &Tick) -> String {
    let d = &k.d;
    let mut s = format!(
        "stat t={:.0} fps_in={:.1} fps_out={:.1} drop={} mbit={:.2} rewrap_us={}/{} write_us={}/{} gap_ms={} wait={} block={}{} aud_in={:.0} aud_out={:.0} aud_bad={} hid={} fb={} cpu={} wcpd={} carplayd={} load={}",
        k.t,
        rate(d.frames + d.bad, k.secs),
        rate(d.out, k.secs),
        d.bad,
        rate(d.bytes * 8, k.secs) / 1e6,
        avg_us(d.rewrap_ns, d.frames),
        if d.frames == 0 { "-".into() } else { (k.rewrap_max_ns / 1000).to_string() },
        avg_us(d.write_ns, d.frames),
        if d.frames == 0 { "-".into() } else { (k.write_max_ns / 1000).to_string() },
        if k.gap_max_ns == 0 { "-".into() } else { (k.gap_max_ns / 1_000_000).to_string() },
        share(d.wait_ns, k.secs),
        share(d.write_ns, k.secs),
        k.stall.map(|(w, n)| format!(" now={w}:{:.1}s", n as f64 / 1e9)).unwrap_or_default(),
        rate(d.aud_in, k.secs),
        rate(d.aud_out, k.secs),
        d.aud_bad,
        d.hid,
        d.fb,
        pct(k.cpu),
        pct(k.wcpd),
        pct(k.carplayd),
        k.load.as_deref().unwrap_or("-"),
    );
    if let Some(w) = &k.wifi {
        s.push_str(&format!(" wifi={w}"));
    }
    if k.codec {
        s.push_str(&codec_fields(d, k.dec_max_ns, k.enc_max_ns));
    }
    if k.total.ka + k.total.feed > 0 {
        s.push_str(&format!(" ka={} feed={}", d.ka, d.feed));
    }
    s.push_str(&k.timing);
    s.push_str(&k.net);
    if let Some(p) = k.skipenc {
        // 1 = plain to the radio (rewrap_us is then the open only), 0 = re-wrapped
        s.push_str(if p { " skipenc=1" } else { " skipenc=0" });
    }
    if k.total.hid_fast > 0 {
        // of hid=, the touch reports wcpd sent itself (touch shortcut); the rest went through carplayd
        s.push_str(&format!(" tf={}", d.hid_fast));
    }
    s.push_str(&format!(" tot={}/{}/{}", k.total.frames + k.total.bad, k.total.out, k.total.bad));
    // visible / still-screen hitches of this interval, only when there was one
    s.push_str(&k.hitch);
    s.push_str(&k.thr);
    s
}

/// ` dec=12/0 dec_us=310/900 enc=50/0 enc_us=200/400 plc=0 under=0 rtcp=1`: packets decoded/failed, µs per packet
/// avg/max, the same for the microphone encoder, concealed (lost) packets or AAC units, media underruns, RTCP packets.
pub fn codec_fields(d: &Snap, dec_max_ns: u64, enc_max_ns: u64) -> String {
    let mx = |n: u64, m: u64| if n == 0 { "-".to_string() } else { (m / 1000).to_string() };
    format!(
        " dec={}/{} dec_us={}/{} enc={}/{} enc_us={}/{} plc={} under={} rtcp={}",
        d.dec,
        d.dec_bad,
        avg_us(d.dec_ns, d.dec),
        mx(d.dec, dec_max_ns),
        d.enc,
        d.enc_bad,
        avg_us(d.enc_ns, d.enc),
        mx(d.enc, enc_max_ns),
        d.plc,
        d.under,
        d.rtcp
    )
}

/// The `stat end` summary of a session (written by `end_session`, once).
pub fn format_summary(st: &Stats) -> String {
    let t = Snap::of(st);
    let secs = st.start.elapsed().as_secs_f64();
    // video time: first to last video frame (pauses at the end, e.g. CarPlay in the background, left out)
    let first = st.first_video_ns.load(Ordering::Relaxed);
    let last = st.last_video_ns.load(Ordering::Relaxed);
    let video_secs = if first == 0 { 0.0 } else { (last as f64 - (first - 1) as f64).max(0.0) / 1e9 };
    let worst = |w: &std::sync::atomic::AtomicU64, cur: &std::sync::atomic::AtomicU64| w.load(Ordering::Relaxed).max(cur.load(Ordering::Relaxed));
    let wf = st.worst_fps10.load(Ordering::Relaxed);
    let codec = if st.codec_active.load(Ordering::Relaxed) {
        format!(
            "; audio decoder {} packets, {} failed, avg {} us max {} us; encoder {} packets, {} failed, avg {} us max {} us; concealed {}; underruns {}; RTCP {}",
            t.dec,
            t.dec_bad,
            avg_us(t.dec_ns, t.dec),
            worst(&st.worst_dec_ns, &st.dec_max_ns) / 1000,
            t.enc,
            t.enc_bad,
            avg_us(t.enc_ns, t.enc),
            worst(&st.worst_enc_ns, &st.enc_max_ns) / 1000,
            t.plc,
            t.under,
            t.rtcp
        )
    } else {
        String::new()
    };
    format!(
        "stat end: {:.0} s, video {:.0} s; frames in {} out {} dropped {}; avg {:.1} fps, {:.2} Mbit/s; lowest {}; rewrap avg {} us max {} us; write avg {} us max {} us; longest gap {} ms; audio in {} out {} bad {}; hid {}; feedback {}{}{}",
        secs,
        video_secs,
        t.frames + t.bad,
        t.out,
        t.bad,
        rate(t.frames + t.bad, video_secs),
        rate(t.bytes * 8, video_secs) / 1e6,
        if wf == 0 { "-".to_string() } else { format!("{:.1} fps", (wf - 1) as f64 / 10.0) },
        avg_us(t.rewrap_ns, t.frames),
        worst(&st.worst_rewrap_ns, &st.rewrap_max_ns) / 1000,
        avg_us(t.write_ns, t.frames),
        worst(&st.worst_write_ns, &st.write_max_ns) / 1000,
        worst(&st.worst_gap_ns, &st.gap_max_ns) / 1_000_000,
        t.aud_in,
        t.aud_out,
        t.aud_bad,
        if t.hid_fast > 0 { format!("{} ({} sent by wcpd itself, touch shortcut)", t.hid, t.hid_fast) } else { t.hid.to_string() },
        t.fb,
        if t.ka + t.feed > 0 { format!("; iPhone keep-alives {}, our own feedback to the radio {}", t.ka, t.feed) } else { String::new() },
        codec,
    ) + match st.skipenc.load(Ordering::Relaxed) {
        // how the video went to the radio (the latest screen stream)
        1 => "; video re-wrapped (skipenc=0)",
        2 => "; video plain to the radio (skipenc=1)",
        _ => "",
    } + &st.motion.summary()
}

/// Reads `/proc` between two ticks; keeps the previous readings for the deltas.
pub struct Sampler {
    root: PathBuf,
    iface: String,
    prev: Snap,
    last: Instant,
    cpu: Option<(u64, u64, u64)>,
    me: Option<u64>,
    carplayd: Option<(u32, u64)>,
    ticks: u64,
    tcp_prev: Vec<(String, u64)>,
    qos_said: bool,
    /// per thread id: (name, ticks at the last interval); the session's ticks per name; one core's ticks in all
    threads: std::collections::HashMap<u32, (String, u64)>,
    thr_total: Vec<(String, u64)>,
    core_total: f64,
    /// screen reads, quick ACK calls, capture packets, log bytes at the last interval
    ops: [u64; 4],
}

/// the counters behind `ops/s=`.
fn ops_now() -> [u64; 4] {
    [
        super::media::SCREEN_READS.load(Ordering::Relaxed),
        super::media::QUICKACKS.load(Ordering::Relaxed),
        super::hitchlog::CAPTURE_PKTS.load(Ordering::Relaxed),
        crate::probe::LOG_BYTES.load(Ordering::Relaxed),
    ]
}

impl Sampler {
    /// One pass over `/proc/self/task`: each thread's ticks since the last pass (name, ticks); a new thread
    /// counts from its start.
    fn thread_pass(&mut self) -> Vec<(String, u64)> {
        let mut used = Vec::new();
        let mut now: std::collections::HashMap<u32, (String, u64)> = std::collections::HashMap::with_capacity(self.threads.len() + 4);
        if let Ok(rd) = fs::read_dir(self.root.join("proc/self/task")) {
            for e in rd.flatten() {
                let Some(tid) = e.file_name().to_str().and_then(|t| t.parse::<u32>().ok()) else { continue };
                let Some((name, t)) = fs::read_to_string(e.path().join("stat")).ok().as_deref().and_then(thread_ticks) else { continue };
                let before = self.threads.get(&tid).map(|x| x.1).unwrap_or(0);
                used.push((name.clone(), t.saturating_sub(before)));
                now.insert(tid, (name, t));
            }
        }
        self.threads = now;
        used
    }

    /// The session's per-thread breakdown: `screen 8.1 %, a102-pcm 3.0 %, ...` (avg % of one core).
    pub fn thread_summary(&self) -> String {
        if self.core_total <= 0.0 {
            return "no complete interval".into();
        }
        let mut v = self.thr_total.clone();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let all: u64 = v.iter().map(|x| x.1).sum();
        let parts: Vec<String> = v.iter().filter(|x| x.1 > 0).map(|(n, t)| format!("{n} {:.1} %", *t as f64 * 100.0 / self.core_total)).collect();
        format!("{} (all threads {:.1} % over {:.0} s)", parts.join(", "), all as f64 * 100.0 / self.core_total, self.core_total / 100.0)
    }

    pub fn new(root: &Path, iface: &str, st: &Stats) -> Sampler {
        let mut s = Sampler { root: root.to_path_buf(), iface: iface.into(), prev: Snap::of(st), last: Instant::now(), cpu: None, me: None, carplayd: None, ticks: 0, tcp_prev: Vec::new(), qos_said: false, threads: Default::default(), thr_total: Vec::new(), core_total: 0.0, ops: ops_now() };
        s.tcp_prev = s.tcp_counters();
        s.thread_pass();
        s.cpu = read(&s.root, "proc/stat").as_deref().and_then(cpu_times);
        s.me = read(&s.root, "proc/self/stat").as_deref().and_then(proc_ticks);
        s.carplayd = s.find_carplayd();
        s
    }

    fn find_carplayd(&self) -> Option<(u32, u64)> {
        let pid = find_pid(&self.root, "carplayd")?;
        Some((pid, read(&self.root, &format!("proc/{pid}/stat")).as_deref().and_then(proc_ticks)?))
    }

    pub fn carplayd_pid(&self) -> Option<u32> {
        self.carplayd.map(|c| c.0)
    }

    /// Which Wi-Fi source exists (logged once at the start).
    pub fn wifi_source(&self) -> String {
        let rt = format!("proc/net/rtl8821cu/{}/sta_tp_info", self.iface);
        if self.root.join(&rt).exists() {
            format!("/{rt}")
        } else if read(&self.root, "proc/net/wireless").is_some_and(|s| wifi_wext(&s, &self.iface).is_some()) {
            "/proc/net/wireless".into()
        } else {
            "none".into()
        }
    }

    fn wifi(&self) -> String {
        read(&self.root, &format!("proc/net/rtl8821cu/{}/sta_tp_info", self.iface))
            .and_then(|s| wifi_realtek(&s))
            .or_else(|| read(&self.root, "proc/net/wireless").and_then(|s| wifi_wext(&s, &self.iface)))
            .unwrap_or_else(|| "-".into())
    }

    fn tcp_counters(&self) -> Vec<(String, u64)> {
        let mut v = read(&self.root, "proc/net/snmp").map(|s| proc_table(&s, "Tcp")).unwrap_or_default();
        v.extend(read(&self.root, "proc/net/netstat").map(|s| proc_table(&s, "TcpExt")).unwrap_or_default());
        v
    }

    /// Where the pauses come from, passively (nothing is asked of the driver's firmware): this interval's TCP
    /// counters of the whole system (`tcp=` retransmitted segments, out-of-order queued (a packet from the iPhone
    /// lost and resent), retransmission timeouts, fast retransmits, delayed ACKs lost; `-` = not in this kernel);
    /// TCP_INFO of the event connection (`evt=` smoothed round trip / its variation in ms, our segments retransmitted
    /// in all: the kernel's own measure of how long the iPhone takes to answer) and of the screen connection (`scr=`
    /// the receive round trip in ms, retransmitted in all); from the driver: frames the iPhone sent twice (`dup=`, our
    /// acknowledgement lost; its rx_stat clears on reading, only we read it) and whether the iPhone dozes right now with
    /// how many frames wait for it (`ps=1/3`); its WMM power save flags once (`qos=`, low 4 bits = U-APSD per queue).
    pub fn net(&mut self, st: &Stats) -> String {
        let mut s = String::new();
        let now = self.tcp_counters();
        if !now.is_empty() {
            let d = |k: &str| match (now.iter().find(|(n, _)| n == k), self.tcp_prev.iter().find(|(n, _)| n == k)) {
                (Some((_, a)), Some((_, b))) => a.saturating_sub(*b).to_string(),
                (Some((_, a)), None) => a.to_string(),
                _ => "-".into(),
            };
            s.push_str(&format!(" tcp={}/{}/{}/{}/{}", d("RetransSegs"), d("TCPOFOQueue"), d("TCPTimeouts"), d("TCPFastRetrans"), d("DelayedACKLost")));
            // delayed ACKs sent (the kernel's ACK timer fired) and those that found the socket busy: with the
            // quick ACK on the screen connection these should fall to about 0 while video runs
            s.push_str(&format!(" dack={}/{}", d("DelayedACKs"), d("DelayedACKLocked")));
            self.tcp_prev = now;
        }
        if let Some(t) = tcp_info(st.event_fd.load(Ordering::Relaxed)) {
            s.push_str(&format!(" evt={:.1}/{:.1}/{}", t.0 as f64 / 1000.0, t.1 as f64 / 1000.0, t.2));
        }
        if let Some(t) = tcp_info(st.screen_fd.load(Ordering::Relaxed)) {
            s.push_str(&format!(" scr={:.1}/{}", t.3 as f64 / 1000.0, t.2));
        }
        if st.screen_fd.load(Ordering::Relaxed) >= 0 {
            let pd = format!("proc/net/rtl8821cu/{}", self.iface);
            if let Some(n) = read(&self.root, &format!("{pd}/rx_stat")).as_deref().and_then(rx_duplicates) {
                s.push_str(&format!(" dup={n}"));
            }
            if let Some((q, asleep, qos)) = read(&self.root, &format!("{pd}/all_sta_info")).as_deref().and_then(sta_power) {
                s.push_str(&format!(" ps={}/{q}", asleep as u8));
                if !self.qos_said {
                    self.qos_said = true;
                    s.push_str(&format!(" qos=0x{qos:02x}"));
                }
            }
        }
        s
    }

    /// One interval: deltas of the counters and of `/proc`, the maxima swapped out.
    pub fn tick(&mut self, st: &Stats) -> Tick {
        let now = Instant::now();
        let secs = now.saturating_duration_since(self.last).as_secs_f64();
        self.last = now;
        self.ticks += 1;
        let total = Snap::of(st);
        let d = total.minus(&self.prev);
        self.prev = total;
        let (rewrap_max_ns, write_max_ns, gap_max_ns) =
            (st.rewrap_max_ns.swap(0, Ordering::Relaxed), st.write_max_ns.swap(0, Ordering::Relaxed), st.gap_max_ns.swap(0, Ordering::Relaxed));
        st.worst_rewrap_ns.fetch_max(rewrap_max_ns, Ordering::Relaxed);
        st.worst_write_ns.fetch_max(write_max_ns, Ordering::Relaxed);
        st.worst_gap_ns.fetch_max(gap_max_ns, Ordering::Relaxed);
        let (dec_max_ns, enc_max_ns) = (st.dec_max_ns.swap(0, Ordering::Relaxed), st.enc_max_ns.swap(0, Ordering::Relaxed));
        st.worst_dec_ns.fetch_max(dec_max_ns, Ordering::Relaxed);
        st.worst_enc_ns.fetch_max(enc_max_ns, Ordering::Relaxed);
        // lowest frame rate: only intervals that lie wholly after the first video frame and had frames (no video
        // at all, e.g. CarPlay in the background, is not "slow"; a freeze shows as fps_in=0 lines and in gap_ms)
        let first = st.first_video_ns.load(Ordering::Relaxed);
        let t = st.start.elapsed().as_secs_f64();
        if first != 0 && secs > 0.0 && d.frames + d.bad > 0 && (first - 1) as f64 / 1e9 <= t - secs {
            // the frame rate while the picture moves
            st.motion.interval(d.bytes, secs, rate(d.frames + d.bad, secs));
            let fps10 = (rate(d.frames + d.bad, secs) * 10.0).round() as u64;
            let w = st.worst_fps10.load(Ordering::Relaxed);
            if w == 0 || fps10 + 1 < w {
                st.worst_fps10.store(fps10 + 1, Ordering::Relaxed);
            }
        }
        // CPU: all cores together for cpu=; one core = 100 % for the processes
        let cpu = read(&self.root, "proc/stat").as_deref().and_then(cpu_times);
        // a frozen stream: no frame completes, so say what the screen thread waits for now, and how long since the
        // last video frame (the summary's "longest gap" stays with frames that did arrive)
        let now_ns = super::media::ns(st.start.elapsed());
        let since = now_ns.saturating_sub(st.phase_since_ns.load(Ordering::Relaxed));
        let stall = match st.phase.load(Ordering::Relaxed) {
            PHASE_PHONE if since >= STALL_NS => Some(("phone", since)),
            PHASE_RADIO if since >= STALL_NS => Some(("radio", since)),
            _ => None,
        };
        let gap_max_ns = if first != 0 { gap_max_ns.max(now_ns.saturating_sub(st.last_video_ns.load(Ordering::Relaxed))) } else { gap_max_ns };
        let codec = st.codec_active.load(Ordering::Relaxed);
        let timing = st.timing.take();
        let skipenc = match st.skipenc.load(Ordering::Relaxed) { 1 => Some(false), 2 => Some(true), _ => None };
        let hitch = st.motion.take_line();
        let mut k = Tick { t, secs, d, total, rewrap_max_ns, write_max_ns, gap_max_ns, stall, codec, dec_max_ns, enc_max_ns, timing, skipenc, hitch, ..Default::default() };
        let mut core_ticks = None;
        if let (Some((b0, t0, _)), Some((b1, t1, n))) = (self.cpu, cpu) {
            let dt = t1.saturating_sub(t0);
            if dt > 0 {
                k.cpu = Some(b1.saturating_sub(b0) as f64 * 100.0 / dt as f64);
                core_ticks = Some(dt as f64 / n as f64);
            }
        }
        if cpu.is_some() {
            self.cpu = cpu;
        }
        let me = read(&self.root, "proc/self/stat").as_deref().and_then(proc_ticks);
        if let (Some(a), Some(b), Some(c)) = (self.me, me, core_ticks) {
            k.wcpd = Some(b.saturating_sub(a) as f64 * 100.0 / c);
        }
        if me.is_some() {
            self.me = me;
        }
        // which of our threads used it, and how often the busy paths ran
        let used = self.thread_pass();
        if let Some(c) = core_ticks {
            k.thr = format_threads(&used, c);
            self.core_total += c;
            for (n, t) in used {
                match self.thr_total.iter_mut().find(|(m, _)| *m == n) {
                    Some(e) => e.1 += t,
                    None => self.thr_total.push((n, t)),
                }
            }
        }
        let ops = ops_now();
        if secs > 0.0 {
            let r = |i: usize| (ops[i].saturating_sub(self.ops[i]) as f64 / secs).round() as u64;
            k.thr.push_str(&format!(" ops/s=rd:{},qack:{},cap:{},logB:{}", r(0), r(1), r(2), r(3)));
        }
        self.ops = ops;
        let cp = self.carplayd.and_then(|(pid, t0)| read(&self.root, &format!("proc/{pid}/stat")).as_deref().and_then(proc_ticks).map(|t1| (pid, t0, t1)));
        match cp {
            Some((pid, t0, t1)) => {
                if let Some(c) = core_ticks {
                    k.carplayd = Some(t1.saturating_sub(t0) as f64 * 100.0 / c);
                }
                self.carplayd = Some((pid, t1));
            }
            // gone or not found yet: look again (every 5th interval, a /proc scan is not free)
            None if self.carplayd.is_some() || self.ticks % WIFI_EVERY == 1 => self.carplayd = self.find_carplayd(),
            None => {}
        }
        k.load = read(&self.root, "proc/loadavg").as_deref().and_then(loadavg);
        // every interval while a session runs (every 5th is too few to line up with the pauses)
        if self.ticks % WIFI_EVERY == 1 || st.screen_fd.load(Ordering::Relaxed) >= 0 {
            k.wifi = Some(self.wifi());
        }
        k.net = self.net(st);
        // the media PCM sender's schedule (transcode.rs): ms behind at its worst wake / longest gap between two
        // PCM packets / wakes over 20 ms behind, this interval; only while media audio is decoded
        let (late, gap, n) = (st.pcm_late_max_ns.swap(0, Ordering::Relaxed), st.pcm_gap_max_ns.swap(0, Ordering::Relaxed), st.pcm_late_n.swap(0, Ordering::Relaxed));
        if codec && (late > 0 || gap > 0) {
            k.net.push_str(&format!(" pcm_late={}/{}/{n}", late / 1_000_000, gap / 1_000_000));
        }
        k
    }
}

static CPUINFO_LOGGED: AtomicBool = AtomicBool::new(false);

/// heavy scrolling: an interval with fps_in under HEAVY_FPS at over HEAVY_MBIT; at most HEAVY_MAX lines a
/// session (then only counted). At most HEAVY_BURST_MAX burst lines a session, each with the HEAVY_WORST worst
/// frames of its burst.
pub const HEAVY_FPS: f64 = 50.0;
pub const HEAVY_MBIT: f64 = 5.0;
pub const HEAVY_MAX: u32 = 150;
pub const HEAVY_WORST: usize = 8;
pub const HEAVY_BURST_MAX: u32 = 40;

fn ms1(us: u32) -> String {
    format!("{:.0}", us as f64 / 1000.0)
}

/// arrival-gap buckets of a heavy line, upper ends in us (the last bucket: 70 ms and over); 1 frame time at
/// 60 fps is 16.7 ms, 2 are 33, 4 are 67
const ARR_BUCKETS: [u32; 4] = [12_000, 25_000, 40_000, 70_000];

/// (why the iPhone sends fewer frames on heavy content) One compact line for a heavy interval, else None.
/// The frames since the last call (`ring`): the iPhone's own spacing (from its frame times: its sender's pace) against
/// our arrival spacing (what the Wi-Fi and we add), frames that came later than the iPhone made them, the frame sizes,
/// our time per frame; the iPhone's /feedback in the interval; the screen socket's TCP state (our ACK timer `ato`,
/// receive round trip, window); CPU and Wi-Fi rate from the same interval. The stat line just before it has the TCP
/// counters (retransmits, delayed ACKs) and the iPhone's resent frames (`dup=`).
/// (a full frame list is up to ~2 KB a line, built on the stats thread while the core is saturated) Key=value,
/// no list of every frame: `n` frames; ms min/p50/p90/max of the iPhone's own spacing (`own`, `over20` of
/// them over 20 ms) and of the arrival spacing (`arr`); the arrival gaps counted in buckets (`arr<12/25/40/70/more`: one,
/// two, ~3, ~4 and more frame times at 60 fps); `late` = count/+worst ms; `KB` and `ours` = avg/max; the TCP part
/// without its spaces and units. The burst's worst frames come once at its end (`Burst`).
pub fn heavy_line(k: &Tick, frames: &[(u32, Option<u32>, u32, u32)], tcp: Option<String>) -> Option<String> {
    if k.secs <= 0.0 { return None; }
    let fps = (k.d.frames + k.d.bad) as f64 / k.secs;
    let mbit = k.d.bytes as f64 * 8.0 / k.secs / 1e6;
    if !(fps < HEAVY_FPS && mbit > HEAVY_MBIT) || frames.is_empty() { return None; }
    let n = frames.len();
    let mut o: Vec<u32> = frames.iter().filter_map(|f| f.1).collect();
    o.sort_unstable();
    let mut a: Vec<u32> = frames.iter().map(|f| f.0).collect();
    a.sort_unstable();
    let pct = |v: &[u32], p: usize| v.get((v.len() * p / 100).min(v.len().saturating_sub(1))).copied().unwrap_or(0);
    let q = |v: &[u32]| if v.is_empty() { "-".to_string() } else {
        format!("{}/{}/{}/{}", ms1(v[0]), ms1(pct(v, 50)), ms1(pct(v, 90)), ms1(v[v.len() - 1]))
    };
    let avg = |v: &mut dyn Iterator<Item = u32>| { let (s, c) = v.fold((0u64, 0u64), |(s, c), x| (s + x as u64, c + 1)); if c == 0 { 0 } else { (s / c) as u32 } };
    let slow_own = o.iter().filter(|x| **x > 20_000).count();
    let mut hist = [0u32; ARR_BUCKETS.len() + 1];
    for x in &a { hist[ARR_BUCKETS.iter().position(|b| x < b).unwrap_or(ARR_BUCKETS.len())] += 1; }
    // came later than made: the arrival gap over the iPhone's own by more than 10 ms
    let (mut late_n, mut late_max) = (0usize, 0u32);
    for d in frames.iter().filter_map(|f| f.1.map(|ow| f.0.saturating_sub(ow))).filter(|d| *d > 10_000) { late_n += 1; late_max = late_max.max(d); }
    let size_avg = avg(&mut frames.iter().map(|f| f.2));
    let size_max = frames.iter().map(|f| f.2).max().unwrap_or(0);
    let busy_avg = avg(&mut frames.iter().map(|f| f.3));
    let busy_max = frames.iter().map(|f| f.3).max().unwrap_or(0);
    // "tcp: ato 40 ms, rcv_mss 1448, ..." -> "tcp=ato40,rcv_mss1448,..."
    let tcp = tcp.map(|t| t.trim_start_matches("tcp: ").replace(" ms", "").replace(", ", ",").replace(' ', "")).unwrap_or_else(|| "-".into());
    Some(format!(
        "heavy: fps_in={fps:.1} mbit={mbit:.1} cpu={} wifi={} n={n} own={} over20={slow_own} arr={} arr<12/25/40/70/more={} late={late_n}/+{} KB={}/{} ours={}/{} fb={} tcp={tcp}",
        k.cpu.map(|c| format!("{c:.0}%")).unwrap_or_else(|| "-".into()),
        k.wifi.as_deref().unwrap_or("-"),
        q(&o), q(&a), hist.iter().map(|h| h.to_string()).collect::<Vec<_>>().join("/"),
        ms1(late_max), size_avg / 1024, size_max / 1024, ms1(busy_avg), ms1(busy_max),
        k.d.fb,
    ))
}

/// One run of heavy intervals back to back: when it began, how many, and its HEAVY_WORST worst frames by arrival
/// gap (arrival us, own us, bytes, our us, the interval within the burst from 1), worst first.
#[derive(Default)]
pub struct Burst {
    pub t0: f64,
    pub windows: u32,
    pub frames: u32,
    pub worst: Vec<(u32, Option<u32>, u32, u32, u32)>,
}

impl Burst {
    /// One more heavy interval's frames.
    pub fn add(&mut self, t: f64, frames: &[(u32, Option<u32>, u32, u32)]) {
        if self.windows == 0 { self.t0 = t; }
        self.windows += 1;
        self.frames += frames.len() as u32;
        for f in frames {
            if self.worst.len() == HEAVY_WORST && self.worst.last().map_or(false, |w| w.0 >= f.0) { continue; }
            let at = self.worst.iter().position(|w| w.0 < f.0).unwrap_or(self.worst.len());
            self.worst.insert(at, (f.0, f.1, f.2, f.3, self.windows));
            self.worst.truncate(HEAVY_WORST);
        }
    }

    /// The burst's line (None: no heavy interval in it); it starts over.
    pub fn take_line(&mut self) -> Option<String> {
        if self.windows == 0 { return None; }
        let b = std::mem::take(self);
        let list: Vec<String> = b.worst.iter().map(|w| format!("{}/{} {}KB {}@{}", ms1(w.0), w.1.map(ms1).unwrap_or_else(|| "-".into()), w.2 / 1024, ms1(w.3), w.4)).collect();
        Some(format!("heavy burst: t={:.0} {} interval(s), {} frames; worst {} by arrival (arrival/own ms, size, ours ms @interval): {}",
            b.t0, b.windows, b.frames, list.len(), list.join(", ")))
    }
}

/// The reporter thread of one session: a `stat` line every `every` until `alive` drops.
pub fn spawn(id: u64, root: PathBuf, iface: String, every: Duration, stats: Arc<Stats>, alive: Arc<AtomicBool>) {
    crate::thr::spawn("stats", move || {
        let _ = super::media::thread_nice(10); // reporting runs behind the picture, sound and touch
        let mut s = Sampler::new(&root, &iface, &stats);
        if !CPUINFO_LOGGED.swap(true, Ordering::Relaxed) {
            let ci = read(&root, "proc/cpuinfo").map(|c| cpuinfo_brief(&c)).unwrap_or_else(|| "cpuinfo unreadable".into());
            super::log(&format!("stat: {ci}"));
        }
        super::log(&format!(
            "[{id}] stat: a line every {} s; carplayd pid {}; Wi-Fi ({iface}) from {} every {} s",
            every.as_secs(),
            s.carplayd_pid().map(|p| p.to_string()).unwrap_or_else(|| "not found yet".into()),
            s.wifi_source(),
            every.as_secs() * WIFI_EVERY
        ));
        let mut next = Instant::now() + every;
        // heavy-scrolling lines: where the frame ring was read up to, lines written, heavy intervals
        let (mut ring_at, mut heavy_logged, mut heavy_n) = (stats.ring.n.load(Ordering::Relaxed), 0u32, 0u32);
        // the heavy intervals running now (their worst frames), burst lines written
        let (mut burst, mut bursts_logged) = (Burst::default(), 0u32);
        let burst_out = |b: &mut Burst, logged: &mut u32| {
            if let Some(l) = b.take_line() {
                if *logged < HEAVY_BURST_MAX {
                    *logged += 1;
                    super::log_file(&format!("[{id}] {l}"));
                }
            }
        };
        // off with the per-hitch log (card wcp-nohitchlog: WCP_HITCHLOG=0)
        let heavy_on = std::env::var("WCP_HITCHLOG").as_deref() != Ok("0");
        // a `gaps:` line every GAPS_SECS (gaps.rs)
        let gaps_every = (GAPS_SECS * 1000 / (every.as_millis() as u64).max(1)).max(1);
        let mut ticks = 0u64;
        while alive.load(Ordering::Relaxed) {
            let now = Instant::now();
            if now < next {
                std::thread::sleep(SLICE.min(next - now));
                continue;
            }
            next += every;
            if next < now {
                next = now + every;
            }
            let k = s.tick(&stats);
            super::log_file(&format!("[{id}] {}", format_tick(&k)));
            ticks += 1;
            if ticks % gaps_every == 0 {
                if let Some(l) = stats.gaps.take_line(k.t) {
                    super::log_file(&format!("[{id}] {l}"));
                }
            }
            let (n, frames) = stats.ring.since(ring_at);
            ring_at = n;
            let fps = if k.secs > 0.0 { (k.d.frames + k.d.bad) as f64 / k.secs } else { 99.0 };
            let mbit = if k.secs > 0.0 { k.d.bytes as f64 * 8.0 / k.secs / 1e6 } else { 0.0 };
            if heavy_on && fps < HEAVY_FPS && mbit > HEAVY_MBIT && !frames.is_empty() {
                heavy_n += 1;
                burst.add(k.t, &frames);
                if heavy_logged < HEAVY_MAX {
                    let tcp = super::hitchlog::tcp_snapshot(stats.screen_fd.load(Ordering::Relaxed));
                    if let Some(l) = heavy_line(&k, &frames, tcp) {
                        heavy_logged += 1;
                        super::log_file(&format!("[{id}] {l}"));
                        if heavy_logged == HEAVY_MAX {
                            super::log_file(&format!("[{id}] heavy: {HEAVY_MAX} lines written: further heavy intervals only counted"));
                        }
                    }
                }
            } else {
                // the burst ended: its worst frames, once
                burst_out(&mut burst, &mut bursts_logged);
            }
        }
        burst_out(&mut burst, &mut bursts_logged);
        // the gap histograms: the last window, the session's totals and attribution
        if let Some(l) = stats.gaps.take_line(stats.start.elapsed().as_secs_f64()) {
            super::log_file(&format!("[{id}] {l}"));
        }
        super::log(&format!("[{id}] {}", stats.gaps.total_line()));
        super::log(&format!("[{id}] {}", stats.gaps.sum_line()));
        if heavy_n > 0 {
            super::log(&format!("[{id}] stat: heavy scrolling (fps_in under {HEAVY_FPS:.0} at over {HEAVY_MBIT:.0} Mbit/s) in {heavy_n} interval(s), {heavy_logged} logged, {bursts_logged} burst line(s)"));
        }
        // where wcpd's CPU went over the whole session
        super::log(&format!("[{id}] stat: wcpd's threads over the session (avg % of the core): {}", s.thread_summary()));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("wcpd-stats-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("proc/self")).unwrap();
        d
    }
    fn put(root: &Path, rel: &str, s: &str) {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, s).unwrap();
    }
    fn pstat(name: &str, state: &str, ut: u64, st: u64) -> String {
        format!("812 ({name}) {state} 1 812 812 0 -1 4202752 100 0 0 0 {ut} {st} 0 0 20 0 9 0 1234 0 0\n")
    }

    /// per-thread CPU: names from the task stat files, summed per name, busiest first, small ones left out.
    #[test]
    fn thread_cpu() {
        assert_eq!(thread_ticks(&pstat("a102-pcm", "S", 30, 12)), Some(("a102-pcm".into(), 42)));
        assert_eq!(thread_ticks("9 (we (odd)) S 1 9 9 0 -1 0 0 0 0 0 5 6 0 0\n"), Some(("we (odd)".into(), 11)));
        let used = vec![("screen".to_string(), 16u64), ("a102-dn".into(), 2), ("a102-dn".into(), 3), ("ui-tick".into(), 0), ("x:y".into(), 1)];
        assert_eq!(format_threads(&used, 200.0), " thr=screen:8.0,a102-dn:2.5,x_y:0.5");
        assert_eq!(format_threads(&[], 200.0), " thr=-");
        let r = tree("thr");
        put(&r, "proc/self/task/100/stat", &pstat("screen", "S", 10, 0));
        put(&r, "proc/self/task/101/stat", &pstat("a102-pcm", "S", 4, 0));
        let st = Stats::default();
        let mut s = Sampler::new(&r, "wlan0", &st);
        put(&r, "proc/self/task/100/stat", &pstat("screen", "S", 26, 0));
        put(&r, "proc/self/task/102/stat", &pstat("mdns", "S", 2, 0));
        assert_eq!(format_threads(&s.thread_pass(), 100.0), " thr=screen:16.0,mdns:2.0");
        let _ = fs::remove_dir_all(&r);
    }

    #[test]
    fn parses_proc_stat() {
        let s = "cpu  100 5 50 800 20 3 2 0 0 0\ncpu0 50 2 25 400 10 1 1 0 0 0\ncpu1 50 3 25 400 10 2 1 0 0 0\nintr 1 2\nctxt 5\n";
        assert_eq!(cpu_times(s), Some((160, 980, 2)));
        // the radio's 3.0 kernel: fewer fields, one CPU
        assert_eq!(cpu_times("cpu  10 0 10 80 0 0 0\ncpu0 10 0 10 80 0 0 0\n"), Some((20, 100, 1)));
        assert_eq!(cpu_times("cpu  1 2\n"), None);
        assert_eq!(cpu_times(""), None);
    }

    #[test]
    fn parses_process_stat() {
        assert_eq!(proc_ticks(&pstat("carplayd", "S", 300, 45)), Some(345));
        // a name with spaces and brackets
        assert_eq!(proc_ticks(&pstat("a) b (c", "R", 1, 2)), Some(3));
        assert_eq!(proc_ticks(&pstat("carplayd", "Z", 300, 45)), None);
        assert_eq!(proc_ticks("812 (x) S 1 2"), None);
        assert_eq!(proc_ticks("garbage"), None);
    }

    #[test]
    fn parses_loadavg_cpuinfo_and_wifi() {
        assert_eq!(loadavg("1.32 0.90 0.50 2/120 999\n").as_deref(), Some("1.32"));
        assert_eq!(loadavg(""), None);
        let arm = "Processor\t: ARMv7 Processor rev 10 (v7l)\nprocessor\t: 0\nBogoMIPS\t: 790.52\n\nprocessor\t: 1\nBogoMIPS\t: 790.52\n\nFeatures\t: swp half thumb\nHardware\t: Freescale i.MX 6\n";
        assert_eq!(cpuinfo_brief(arm), "2 processor(s), ARMv7 Processor rev 10 (v7l), BogoMIPS 790.52/790.52");
        assert_eq!(cpuinfo_brief(""), "0 processor(s), ?, BogoMIPS ?");
        let rt = "\n====== mac_id : 1 [aa:bb:cc:dd:ee:ff] ======\ntx_rate : VHT1SS_MCS7(S)  rx_rate : VHT1SS_MCS8, rx_rate_bmc : OFDM_6M, rssi : 60 %\nRTW: [TP] Tx : 5(Mbps) Rx : 20(Mbps) Total : 25(Mbps)\n";
        assert_eq!(wifi_realtek(rt).as_deref(), Some("60%/VHT1SS_MCS7/VHT1SS_MCS8"));
        assert_eq!(wifi_realtek("nothing here\n"), None);
        let we = "Inter-| sta-|   Quality        |   Discarded packets               | Missed | WE\n face | tus | link level noise |  nwid  crypt   frag  retry   misc | beacon | 22\n wlan0: 0000   70.  -40.  -256        0      0      0      0      0        0\n";
        assert_eq!(wifi_wext(we, "wlan0").as_deref(), Some("q70/-40"));
        assert_eq!(wifi_wext(we, "wlan1"), None);
    }

    #[test]
    fn finds_carplayd_and_skips_zombies() {
        let r = tree("pid");
        put(&r, "proc/700/comm", "carplayd\n");
        put(&r, "proc/700/stat", &pstat("carplayd", "Z", 0, 0));
        put(&r, "proc/701/comm", "carplay_App\n");
        put(&r, "proc/701/stat", &pstat("carplay_App", "S", 1, 1));
        assert_eq!(find_pid(&r, "carplayd"), None);
        put(&r, "proc/702/comm", "carplayd\n");
        put(&r, "proc/702/stat", &pstat("carplayd", "S", 1, 1));
        assert_eq!(find_pid(&r, "carplayd"), Some(702));
        assert_eq!(find_pid(Path::new("/nonexistent-wcpd-root"), "carplayd"), None);
        let _ = fs::remove_dir_all(&r);
    }

    #[test]
    fn heavy_line_only_when_heavy() {
        let mut k = Tick { secs: 2.0, cpu: Some(91.0), wifi: Some("60%/VHT1SS_MCS9/VHT1SS_MCS9".into()), ..Default::default() };
        let fr: Vec<(u32, Option<u32>, u32, u32)> = vec![(16_700, Some(16_700), 20_000, 3_000), (50_000, Some(16_600), 30_000, 4_000), (33_000, Some(33_000), 40_000, 5_000), (17_000, None, 10_000, 1_000)];
        // light: 60 fps at 3 Mbit/s: nothing
        k.d.frames = 120; k.d.bytes = 750_000;
        assert_eq!(heavy_line(&k, &fr, None), None);
        // fast but heavy: 60 fps at 9 Mbit/s: nothing
        k.d.bytes = 2_250_000;
        assert_eq!(heavy_line(&k, &fr, None), None);
        // slow and heavy: 45 fps at 9 Mbit/s
        k.d.frames = 90;
        let l = heavy_line(&k, &fr, Some("tcp: ato 40 ms, rcv_rtt 12.3 ms, data in 3 ms ago".into())).unwrap();
        // no per-frame list: min/p50/p90/max, arrival buckets
        assert_eq!(l, "heavy: fps_in=45.0 mbit=9.0 cpu=91% wifi=60%/VHT1SS_MCS9/VHT1SS_MCS9 n=4 own=17/17/33/33 over20=1 arr=17/33/50/50 arr<12/25/40/70/more=0/2/1/1/0 late=1/+33 KB=24/39 ours=3/5 fb=0 tcp=ato40,rcv_rtt12.3,datain3ago");
        // no frames: nothing
        assert_eq!(heavy_line(&k, &[], None), None);
        // the ring: oldest first, at most RING, from where the last read stopped
        let r = super::super::media::FrameRing::default();
        for i in 0..300u64 { r.push(i * 1000, if i % 2 == 0 { Some(i * 1000) } else { None }, i, 0); }
        let (n, v) = r.since(0);
        assert_eq!(n, 300);
        assert_eq!(v.len(), super::super::media::RING);
        assert_eq!(v[0].0, 44);
        let (_, v) = r.since(298);
        assert_eq!(v, vec![(298, Some(298), 298, 0), (299, None, 299, 0)]);
    }

    /// the earlier long heavy line (every frame listed), word for word, for the size comparison below
    fn heavy_line_long(k: &Tick, frames: &[(u32, Option<u32>, u32, u32)], tcp: Option<String>) -> Option<String> {
        if k.secs <= 0.0 { return None; }
        let fps = (k.d.frames + k.d.bad) as f64 / k.secs;
        let mbit = k.d.bytes as f64 * 8.0 / k.secs / 1e6;
        if !(fps < HEAVY_FPS && mbit > HEAVY_MBIT) || frames.is_empty() { return None; }
        let n = frames.len();
        let own: Vec<u32> = frames.iter().filter_map(|f| f.1).collect();
        let mut o = own.clone();
        o.sort_unstable();
        let pct = |v: &[u32], p: usize| v.get((v.len() * p / 100).min(v.len().saturating_sub(1))).copied().unwrap_or(0);
        let avg = |v: &mut dyn Iterator<Item = u32>| { let (s, c) = v.fold((0u64, 0u64), |(s, c), x| (s + x as u64, c + 1)); if c == 0 { 0 } else { (s / c) as u32 } };
        let arr_avg = avg(&mut frames.iter().map(|f| f.0));
        let arr_max = frames.iter().map(|f| f.0).max().unwrap_or(0);
        let slow_own = own.iter().filter(|x| **x > 20_000).count();
        // came later than made: the arrival gap over the iPhone's own by more than 10 ms
        let late: Vec<u32> = frames.iter().filter_map(|f| f.1.map(|ow| f.0.saturating_sub(ow))).filter(|d| *d > 10_000).collect();
        let size_avg = avg(&mut frames.iter().map(|f| f.2));
        let size_max = frames.iter().map(|f| f.2).max().unwrap_or(0);
        let busy_avg = avg(&mut frames.iter().map(|f| f.3));
        let busy_max = frames.iter().map(|f| f.3).max().unwrap_or(0);
        let list: Vec<String> = frames.iter().map(|f| format!("{}/{}", f.1.map(ms1).unwrap_or_else(|| "-".into()), ms1(f.0))).collect();
        Some(format!(
            "heavy: fps_in={fps:.1} mbit={mbit:.1} cpu={} wifi={}; {n} frames: iPhone's own spacing avg/p50/p90/max {}/{}/{}/{} ms, {} over 20 ms (its sender slow); arrival avg/max {}/{} ms; later than made {} (worst +{} ms); size avg/max {}/{} KB; our time per frame avg/max {}/{} ms; iPhone feedback {}; {}; frames own/arrival ms: {}",
            k.cpu.map(|c| format!("{c:.0}%")).unwrap_or_else(|| "-".into()),
            k.wifi.as_deref().unwrap_or("-"),
            ms1(avg(&mut own.iter().copied())), ms1(pct(&o, 50)), ms1(pct(&o, 90)), ms1(o.last().copied().unwrap_or(0)), slow_own,
            ms1(arr_avg), ms1(arr_max), late.len(), ms1(late.iter().copied().max().unwrap_or(0)),
            size_avg / 1024, size_max / 1024, ms1(busy_avg), ms1(busy_max),
            k.d.fb,
            tcp.unwrap_or_else(|| "tcp: -".into()),
            list.join(" ")
        ))
    }

    /// a minute of heavy scrolling (30 intervals of 2 s at ~45 fps, 9 Mbit/s): the frames vary like a real radio's
    fn heavy_minute() -> Vec<(Tick, Vec<(u32, Option<u32>, u32, u32)>)> {
        let mut seed = 7u32;
        let mut rnd = |m: u32| { seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345); (seed >> 8) % m };
        (0..30).map(|w| {
            let mut k = Tick { t: 120.0 + 2.0 * w as f64, secs: 2.0, cpu: Some(97.0), wifi: Some("58%/VHT1SS_MCS7/VHT1SS_MCS8".into()), ..Default::default() };
            k.d.frames = 88 + rnd(8) as u64; k.d.bytes = 2_300_000; k.d.fb = 3;
            let fr = (0..k.d.frames).map(|_| {
                let own = 16_000 + rnd(9_000);
                let arr = if rnd(10) == 0 { own + 20_000 + rnd(90_000) } else { own.saturating_sub(4_000) + rnd(8_000) };
                (arr, if rnd(20) == 0 { None } else { Some(own) }, 15_000 + rnd(140_000), 2_000 + rnd(9_000))
            }).collect();
            (k, fr)
        }).collect()
    }

    #[test]
    fn heavy_lines_smaller() {
        let tcp = || Some("tcp: ato 40 ms, rcv_mss 1448, rcv_space 87380, rcv_rtt 12.3 ms, rtt 0.0 ms, data in 3 ms ago, retrans 0".to_string());
        let pre = "[3] ".len() + "[translate] ".len() + 1; // the session id, the log's own prefix (approx.), the newline
        let min = heavy_minute();
        let before: usize = min.iter().map(|(k, f)| heavy_line_long(k, f, tcp()).unwrap().len() + pre).sum();
        let mut b = Burst::default();
        let mut after: usize = min.iter().map(|(k, f)| { b.add(k.t, f); heavy_line(k, f, tcp()).unwrap().len() + pre }).sum();
        let bl = b.take_line().unwrap();
        after += bl.len() + pre;
        println!("heavy-scroll minute (30 intervals, ~90 frames each): long {before} bytes, short {after} bytes (burst line {} bytes)", bl.len());
        assert!(after * 3 < before, "long {before} short {after}");
        assert!(heavy_line(&min[0].0, &min[0].1, None).unwrap().ends_with(" tcp=-"));
        // the worst case before: 256 frames in one line (the ring) against the same line now
        let (k, f) = &min[0];
        let f256: Vec<_> = f.iter().cycle().take(256).copied().collect();
        println!("one 256-frame interval: long {} bytes, short {} bytes", heavy_line_long(k, &f256, tcp()).unwrap().len(), heavy_line(k, &f256, tcp()).unwrap().len());
        assert!(heavy_line(k, &f256, tcp()).unwrap().len() < 300);
        // the burst line: worst first, at most HEAVY_WORST, with their interval
        assert!(bl.starts_with("heavy burst: t=120 30 interval(s), "), "{bl}");
        assert_eq!(bl.rsplit(": ").next().unwrap().matches('@').count(), HEAVY_WORST, "{bl}");
        assert!(b.take_line().is_none());
    }

    #[test]
    fn burst_keeps_the_worst() {
        let mut b = Burst::default();
        b.add(10.0, &[(17_000, Some(17_000), 2048, 1000), (90_000, None, 4096, 2000), (33_000, Some(16_000), 1024, 3000)]);
        b.add(12.0, &[(120_000, Some(17_000), 8192, 9000)]);
        for _ in 0..HEAVY_WORST { b.add(14.0, &[(5_000, Some(5_000), 0, 0)]); }
        let l = b.take_line().unwrap();
        assert!(l.starts_with("heavy burst: t=10 10 interval(s), 12 frames; worst 8 by arrival (arrival/own ms, size, ours ms @interval): 120/17 8KB 9@2, 90/- 4KB 2@1, 33/16 1KB 3@1, 17/17 2KB 1@1, 5/5 0KB 0@3, "), "{l}");
        assert_eq!(b.windows, 0);
    }

    #[test]
    fn formats_a_line_with_nothing_known() {
        let k = Tick::default();
        let s = format_tick(&k);
        assert!(s.starts_with("stat t=0 fps_in=0.0 fps_out=0.0 drop=0 mbit=0.00 rewrap_us=-/- write_us=-/- gap_ms=- wait=- block=- "), "{s}");
        assert!(s.ends_with("cpu=- wcpd=- carplayd=- load=- tot=0/0/0"), "{s}");
        assert!(!s.contains("wifi="));
    }

    #[test]
    fn formats_a_line() {
        let d = Snap { frames: 118, bad: 2, out: 118, bytes: 2_000_000, wait_ns: 1_400_000_000, rewrap_ns: 118 * 812_000, write_ns: 118 * 95_000, aud_in: 250, aud_out: 100, aud_bad: 1, hid: 4, fb: 1, ..Default::default() };
        let total = Snap { frames: 7178, bad: 2, out: 7178, ..Default::default() };
        let k = Tick {
            t: 124.0,
            secs: 2.0,
            d,
            total,
            rewrap_max_ns: 2_950_000,
            write_max_ns: 14_100_000,
            gap_max_ns: 48_700_000,
            stall: None,
            cpu: Some(63.4),
            wcpd: Some(18.0),
            carplayd: Some(35.2),
            load: Some("1.32".into()),
            wifi: Some("60%/VHT1SS_MCS7/VHT1SS_MCS8".into()),
            ..Default::default()
        };
        assert_eq!(
            format_tick(&k),
            "stat t=124 fps_in=60.0 fps_out=59.0 drop=2 mbit=8.00 rewrap_us=812/2950 write_us=95/14100 gap_ms=48 wait=70% block=1% aud_in=125 aud_out=50 aud_bad=1 hid=4 fb=1 cpu=63% wcpd=18% carplayd=35% load=1.32 wifi=60%/VHT1SS_MCS7/VHT1SS_MCS8 tot=7180/7178/2"
        );
        // once the screen stream decided: skipenc=1 (plain) or 0 (re-wrapped) before tot=
        let k = Tick { skipenc: Some(true), ..k };
        assert!(format_tick(&k).ends_with(" wifi=60%/VHT1SS_MCS7/VHT1SS_MCS8 skipenc=1 tot=7180/7178/2"));
        let k = Tick { skipenc: Some(false), ..k };
        assert!(format_tick(&k).ends_with(" skipenc=0 tot=7180/7178/2"));
    }

    /// The `opus` preset adds the codec fields before `tot=`; the summary gets its codec part only then too.
    #[test]
    fn codec_fields_only_with_a_codec() {
        let d = Snap { dec: 94, dec_bad: 1, dec_ns: 94 * 310_000, enc: 100, enc_ns: 100 * 205_000, plc: 2, under: 1, rtcp: 3, ..Default::default() };
        let mut k = Tick { t: 4.0, secs: 2.0, d, codec: true, dec_max_ns: 900_000, enc_max_ns: 400_000, ..Default::default() };
        let line = format_tick(&k);
        assert!(line.ends_with(" load=- dec=94/1 dec_us=310/900 enc=100/0 enc_us=205/400 plc=2 under=1 rtcp=3 tot=0/0/0"), "{line}");
        k.codec = false;
        assert!(!format_tick(&k).contains("dec="));
        let st = Stats::default();
        assert!(!format_summary(&st).contains("decoder"));
        st.codec_active.store(true, Ordering::Relaxed);
        st.dec_pkts.store(10, Ordering::Relaxed);
        st.dec_ns.store(10 * 500_000, Ordering::Relaxed);
        st.worst_dec_ns.store(2_000_000, Ordering::Relaxed);
        assert!(format_summary(&st).contains("; audio decoder 10 packets, 0 failed, avg 500 us max 2000 us; encoder 0 packets, 0 failed, avg - us max 0 us; concealed 0; underruns 0; RTCP 0; in motion (over 300 kB/s): 0 interval(s)"), "{}", format_summary(&st));
    }

    /// The sampler against a fake /proc: CPU deltas (one core = 100 %), carplayd found, Wi-Fi read on the
    /// first interval, counters turned into deltas and maxima swapped out; unreadable files give `-`.
    #[test]
    fn sampler_with_fake_proc() {
        let r = tree("sampler");
        put(&r, "proc/stat", "cpu  100 0 100 800 0 0 0 0\ncpu0 50 0 50 400 0 0 0 0\ncpu1 50 0 50 400 0 0 0 0\n");
        put(&r, "proc/self/stat", &pstat("wcpd", "S", 10, 10));
        put(&r, "proc/812/comm", "carplayd\n");
        put(&r, "proc/812/stat", &pstat("carplayd", "S", 100, 0));
        put(&r, "proc/loadavg", "0.50 0.40 0.30 1/80 900\n");
        put(&r, "proc/net/rtl8821cu/wlan0/sta_tp_info", "tx_rate : MCS7(S)  rx_rate : MCS5, rx_rate_bmc : OFDM_6M, rssi : 44 %\n");
        let st = Stats::default();
        st.screen_frames.store(5, Ordering::Relaxed);
        let mut s = Sampler::new(&r, "wlan0", &st);
        assert_eq!(s.carplayd_pid(), Some(812));
        assert_eq!(s.wifi_source(), "/proc/net/rtl8821cu/wlan0/sta_tp_info");
        // 2 CPUs, 1000 jiffies more in total (500 per core): 400 busy; wcpd +50, carplayd +250
        put(&r, "proc/stat", "cpu  300 0 300 1400 0 0 0 0\ncpu0 150 0 150 700 0 0 0 0\ncpu1 150 0 150 700 0 0 0 0\n");
        put(&r, "proc/self/stat", &pstat("wcpd", "S", 40, 30));
        put(&r, "proc/812/stat", &pstat("carplayd", "S", 300, 50));
        st.screen_frames.store(65, Ordering::Relaxed);
        st.screen_out.store(60, Ordering::Relaxed);
        st.rewrap_max_ns.store(3_000_000, Ordering::Relaxed);
        let k = s.tick(&st);
        assert_eq!(k.d.frames, 60);
        assert_eq!(k.total.frames, 65);
        assert_eq!(k.rewrap_max_ns, 3_000_000);
        assert_eq!(st.rewrap_max_ns.load(Ordering::Relaxed), 0, "interval maximum swapped out");
        assert_eq!(st.worst_rewrap_ns.load(Ordering::Relaxed), 3_000_000);
        assert_eq!(k.cpu.map(|v| v.round()), Some(40.0));
        assert_eq!(k.wcpd.map(|v| v.round()), Some(10.0));
        assert_eq!(k.carplayd.map(|v| v.round()), Some(50.0));
        assert_eq!(k.load.as_deref(), Some("0.50"));
        assert_eq!(k.wifi.as_deref(), Some("44%/MCS7/MCS5"));
        let line = format_tick(&k);
        assert!(line.contains(" cpu=40% wcpd=10% carplayd=50% load=0.50 wifi=44%/MCS7/MCS5 tot=65/60/0"), "{line}");
        // second interval: no new jiffies (no division by zero), carplayd gone, files missing, no Wi-Fi read
        fs::remove_dir_all(r.join("proc/812")).unwrap();
        fs::remove_file(r.join("proc/loadavg")).unwrap();
        let k = s.tick(&st);
        assert_eq!((k.cpu, k.wcpd, k.carplayd, k.load.as_deref(), k.wifi.as_deref()), (None, None, None, None, None));
        assert_eq!(k.d, Snap::default());
        assert!(format_tick(&k).contains("fps_in=0.0"));
        // a root without anything at all
        let mut e = Sampler::new(Path::new("/nonexistent-wcpd-root"), "wlan0", &st);
        assert_eq!(e.wifi_source(), "none");
        let k = e.tick(&st);
        assert_eq!(k.wifi.as_deref(), Some("-"));
        let _ = fs::remove_dir_all(&r);
    }

    /// A freeze: no frame completes, so `wait`/`block` stay 0; `now=` says which side the screen thread waits for,
    /// and `gap_ms` grows from the last video frame.
    #[test]
    fn freeze_shows_what_the_screen_thread_waits_for() {
        use super::super::media::PHASE_NONE;
        let Some(start) = Instant::now().checked_sub(Duration::from_secs(10)) else { return };
        let st = Stats { start, ..Default::default() };
        let mut s = Sampler::new(Path::new("/nonexistent-wcpd-root"), "wlan0", &st);
        st.first_video_ns.store(1_000_000_000 + 1, Ordering::Relaxed);
        st.last_video_ns.store(3_900_000_000, Ordering::Relaxed);
        st.phase_since_ns.store(4_000_000_000, Ordering::Relaxed);
        st.phase.store(PHASE_RADIO, Ordering::Relaxed);
        let k = s.tick(&st);
        let (w, n) = k.stall.unwrap();
        assert_eq!(w, "radio");
        assert!((5_900_000_000..7_000_000_000).contains(&n), "{n}");
        assert!(k.gap_max_ns >= 6_000_000_000, "gap counts from the last frame ({})", k.gap_max_ns);
        let line = format_tick(&k);
        assert!(line.contains(" block=0% now=radio:6.") && line.contains(" fps_in=0.0 "), "{line}");
        assert_eq!(st.worst_gap_ns.load(Ordering::Relaxed), 0, "an ongoing pause is not the session's longest gap");
        st.phase.store(PHASE_PHONE, Ordering::Relaxed);
        assert_eq!(s.tick(&st).stall.map(|x| x.0), Some("phone"));
        // a fresh wait (under 0.5 s) and no stream at all: no now= field
        st.phase_since_ns.store(super::super::media::ns(st.start.elapsed()), Ordering::Relaxed);
        assert!(!format_tick(&s.tick(&st)).contains("now="));
        st.phase.store(PHASE_NONE, Ordering::Relaxed);
        st.phase_since_ns.store(0, Ordering::Relaxed);
        assert_eq!(s.tick(&st).stall, None);
    }

    /// "lowest" counts only intervals that carried video: a pause (CarPlay in the background) is not 0 fps.
    #[test]
    fn lowest_fps_ignores_intervals_without_video() {
        let st = Stats::default();
        st.first_video_ns.store(1, Ordering::Relaxed);
        let mut s = Sampler::new(Path::new("/nonexistent-wcpd-root"), "wlan0", &st);
        std::thread::sleep(Duration::from_millis(100));
        st.screen_frames.store(3, Ordering::Relaxed);
        s.tick(&st);
        let w = st.worst_fps10.load(Ordering::Relaxed);
        assert!(w > 1, "an interval with frames sets the lowest rate ({w})");
        std::thread::sleep(Duration::from_millis(20));
        s.tick(&st);
        assert_eq!(st.worst_fps10.load(Ordering::Relaxed), w, "an empty interval leaves it alone");
    }

    #[test]
    fn summary_with_and_without_video() {
        let st = Stats::default();
        let s = format_summary(&st);
        assert!(s.contains("video 0 s; frames in 0 out 0 dropped 0; avg 0.0 fps, 0.00 Mbit/s; lowest -; rewrap avg - us"), "{s}");
        st.screen_frames.store(200, Ordering::Relaxed);
        st.screen_out.store(200, Ordering::Relaxed);
        st.first_video_ns.store(1, Ordering::Relaxed);
        st.last_video_ns.store(4_000_000_000, Ordering::Relaxed);
        st.worst_fps10.store(48 + 1, Ordering::Relaxed);
        st.gap_max_ns.store(250_000_000, Ordering::Relaxed);
        st.worst_gap_ns.store(100_000_000, Ordering::Relaxed);
        let s = format_summary(&st);
        assert!(s.contains("frames in 200 out 200 dropped 0; avg 50.0 fps"), "{s}");
        assert!(s.contains("lowest 4.8 fps"), "{s}");
        assert!(s.contains("longest gap 250 ms"), "{s}");
    }

    #[test]
    fn net_parsers() {
        let snmp = "Ip: Forwarding DefaultTTL\nIp: 2 64\nTcp: RtoAlgorithm RtoMin RetransSegs InErrs\nTcp: 1 200 37 0\nUdp: InDatagrams\nUdp: 5\n";
        assert_eq!(proc_table(snmp, "Tcp"), vec![("RtoAlgorithm".into(), 1), ("RtoMin".into(), 200), ("RetransSegs".into(), 37), ("InErrs".into(), 0)]);
        assert!(proc_table(snmp, "TcpExt").is_empty());
        let net = "TcpExt: SyncookiesSent TCPOFOQueue TCPTimeouts\nTcpExt: 0 12 3\nIpExt: InNoRoutes\nIpExt: 0\n";
        assert_eq!(proc_table(net, "TcpExt")[1], ("TCPOFOQueue".into(), 12));
        // the driver's formats (rtw_debug.c proc_get_rx_stat / proc_get_all_sta_info)
        let rx = "MAC :\t\t11:22:33:44:55:66\ndata_rx_cnt :\t812\nduplicate_cnt :\t4\nrx_per_rate_cnt :\n00000000  \n";
        assert_eq!(rx_duplicates(rx), Some(4));
        assert_eq!(rx_duplicates(""), None);
        let sta = "==============================\nsta's macaddr:ff:ff:ff:ff:ff:ff\nstate=0x10, aid=0, macid=1, raid=0\n==============================\n==============================\nsta's macaddr:11:22:33:44:55:66\nrtsen=0, cts2slef=0\nstate=0x1005, aid=1, macid=2, raid=1\nqos_en=1, ht_en=1, init_rate=0\nsleepq_len=3\nsta_xmitpriv.vo_q_qcnt=0\ncapability=0x11\nqos_info=0xf\n==============================\n";
        assert_eq!(sta_power(sta), Some((3, true, 0x0f)));
        assert_eq!(sta_power("nothing"), None);
        assert_eq!(tcp_info(-1), None);
    }

}
