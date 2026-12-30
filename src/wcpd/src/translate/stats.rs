//! Timing and frame-rate summary of one wireless session (docs/translator.md, "Logs (car runs)").
//!
//! The data threads (media.rs, events.rs) only add to the atomics in `Stats`. One sampler thread per session
//! wakes every `WCP_STAT_SECS` (2 s) and folds the counters (atomics only: no file reads, nothing logged), for the
//! lowest and in-motion frame rates. At the end `end_session` writes one `stat end` summary, and the sampler the
//! gap totals and where wcpd's CPU went.
//!
//! Thread CPU comes from `<WCP_STAT_ROOT>/proc/...` (default `/`; unit tests use a fake tree), read at the start
//! and at the end only. Every read error is ignored; nothing here can end a session.
use super::media::Stats;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The sampler checks `alive` this often (the translator's threads stop within 500 ms).
const SLICE: Duration = Duration::from_millis(200);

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

/// `/proc/cpuinfo`: processor count, model and BogoMIPS only.
pub fn cpuinfo_brief(s: &str) -> String {
    let val = |l: &str| l.split_once(':').map(|(_, v)| v.trim().to_string()).unwrap_or_default();
    let key = |l: &str| l.split(':').next().unwrap_or("").trim().to_string();
    let count = s.lines().filter(|l| key(l) == "processor").count();
    let model = s.lines().find(|l| matches!(key(l).as_str(), "model name" | "Processor")).map(val).unwrap_or_else(|| "?".into());
    let bogo: Vec<String> = s.lines().filter(|l| key(l).eq_ignore_ascii_case("bogomips")).map(val).collect();
    format!("{count} processor(s), {model}, BogoMIPS {}", if bogo.is_empty() { "?".into() } else { bogo.join("/") })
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

/// `/proc/<pid>/task/<tid>/stat`: (name, utime+stime ticks).
pub fn thread_ticks(s: &str) -> Option<(String, u64)> {
    let name = s.get(s.find('(')? + 1..s.rfind(')')?)?.to_string();
    Some((name, proc_ticks(s)?))
}

fn rate(n: u64, secs: f64) -> f64 {
    if secs > 0.0 { n as f64 / secs } else { 0.0 }
}
fn avg_us(sum_ns: u64, n: u64) -> String {
    if n == 0 { "-".into() } else { format!("{}", sum_ns / n / 1000) }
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

/// Folds the counters between two intervals; per-thread CPU over the session from the start and end readings.
pub struct Sampler {
    root: PathBuf,
    prev: Snap,
    last: Instant,
    cpu: Option<(u64, u64, u64)>,
    /// per thread id: (name, ticks at the start)
    threads: std::collections::HashMap<u32, (String, u64)>,
    /// `thr::exited_count()` at the start
    exited0: u64,
}

impl Sampler {
    /// Each thread's ticks since the start (name, ticks); a newer thread counts from its own start. Threads
    /// that ended in between are taken from their exit record (`thr::spawn`).
    fn thread_pass(&mut self) -> Vec<(String, u64)> {
        let mut used = Vec::new();
        for (tid, name, t) in crate::thr::exited_since(self.exited0) {
            let before = self.threads.get(&tid).map(|x| x.1).unwrap_or(0);
            used.push((name, t.saturating_sub(before)));
        }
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
    pub fn thread_summary(&mut self) -> String {
        let used = self.thread_pass();
        let cpu = read(&self.root, "proc/stat").as_deref().and_then(cpu_times);
        let core = match (self.cpu, cpu) {
            (Some((_, t0, _)), Some((_, t1, n))) if t1 > t0 => (t1 - t0) as f64 / n as f64,
            _ => return "no CPU reading".into(),
        };
        let mut v: Vec<(String, u64)> = Vec::new();
        for (n, t) in used {
            match v.iter_mut().find(|(m, _)| *m == n) {
                Some(e) => e.1 += t,
                None => v.push((n, t)),
            }
        }
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let all: u64 = v.iter().map(|x| x.1).sum();
        let parts: Vec<String> = v.iter().filter(|x| x.1 > 0).map(|(n, t)| format!("{n} {:.1} %", *t as f64 * 100.0 / core)).collect();
        format!("{} (all threads {:.1} % over {:.0} s)", parts.join(", "), all as f64 * 100.0 / core, core / 100.0)
    }

    pub fn new(root: &Path, st: &Stats) -> Sampler {
        let mut s = Sampler { root: root.to_path_buf(), prev: Snap::of(st), last: Instant::now(), cpu: None, threads: Default::default(), exited0: u64::MAX };
        s.thread_pass();
        s.exited0 = crate::thr::exited_count();
        s.cpu = read(&s.root, "proc/stat").as_deref().and_then(cpu_times);
        s
    }

    /// One interval: the maxima into the session's worst, the lowest and in-motion frame rates, the timing
    /// totals.
    pub fn tick(&mut self, st: &Stats) {
        let now = Instant::now();
        let secs = now.saturating_duration_since(self.last).as_secs_f64();
        self.last = now;
        let total = Snap::of(st);
        let d = total.minus(&self.prev);
        self.prev = total;
        for (cur, worst) in [(&st.rewrap_max_ns, &st.worst_rewrap_ns), (&st.write_max_ns, &st.worst_write_ns), (&st.gap_max_ns, &st.worst_gap_ns), (&st.dec_max_ns, &st.worst_dec_ns), (&st.enc_max_ns, &st.worst_enc_ns)] {
            worst.fetch_max(cur.swap(0, Ordering::Relaxed), Ordering::Relaxed);
        }
        // lowest frame rate: only intervals that lie wholly after the first video frame and had frames (no video
        // at all, e.g. CarPlay in the background, is not "slow")
        let first = st.first_video_ns.load(Ordering::Relaxed);
        let t = st.start.elapsed().as_secs_f64();
        if first != 0 && secs > 0.0 && d.frames + d.bad > 0 && (first - 1) as f64 / 1e9 <= t - secs {
            st.motion.interval(d.bytes, secs, rate(d.frames + d.bad, secs));
            let fps10 = (rate(d.frames + d.bad, secs) * 10.0).round() as u64;
            let w = st.worst_fps10.load(Ordering::Relaxed);
            if w == 0 || fps10 + 1 < w {
                st.worst_fps10.store(fps10 + 1, Ordering::Relaxed);
            }
        }
        // into the session's totals
        let _ = st.timing.take();
    }
}

static CPUINFO_LOGGED: AtomicBool = AtomicBool::new(false);

/// The sampler thread of one session: samples every `every` until `alive` drops, then the session's summary lines.
pub fn spawn(id: u64, root: PathBuf, every: Duration, stats: Arc<Stats>, alive: Arc<AtomicBool>) {
    crate::thr::spawn("stats", move || {
        let _ = super::media::thread_nice(10); // reporting runs behind the picture, sound and touch
        let mut s = Sampler::new(&root, &stats);
        if !CPUINFO_LOGGED.swap(true, Ordering::Relaxed) {
            let ci = read(&root, "proc/cpuinfo").map(|c| cpuinfo_brief(&c)).unwrap_or_else(|| "cpuinfo unreadable".into());
            super::log(&format!("stat: {ci}"));
        }
        let mut next = Instant::now() + every;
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
            s.tick(&stats);
        }
        stats.gaps.fold();
        super::log(&format!("[{id}] {}", stats.gaps.total_line()));
        super::log(&format!("[{id}] {}", stats.gaps.sum_line()));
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
        let r = tree("thr");
        put(&r, "proc/stat", "cpu  100 0 100 800 0 0 0 0\ncpu0 50 0 50 400 0 0 0 0\ncpu1 50 0 50 400 0 0 0 0\n");
        put(&r, "proc/self/task/100/stat", &pstat("screen", "S", 10, 0));
        put(&r, "proc/self/task/101/stat", &pstat("a102-pcm", "S", 4, 0));
        let st = Stats::default();
        let mut s = Sampler::new(&r, &st);
        // 2 CPUs, 200 jiffies more: 100 per core
        put(&r, "proc/stat", "cpu  200 0 100 900 0 0 0 0\ncpu0 100 0 50 450 0 0 0 0\ncpu1 100 0 50 450 0 0 0 0\n");
        put(&r, "proc/self/task/100/stat", &pstat("screen", "S", 26, 0));
        put(&r, "proc/self/task/102/stat", &pstat("mdns", "S", 2, 0));
        put(&r, "proc/self/task/103/stat", &pstat("mdns", "S", 1, 0));
        assert_eq!(s.thread_summary(), "screen 16.0 %, mdns 3.0 % (all threads 19.0 % over 1 s)");
        assert_eq!(Sampler::new(Path::new("/nonexistent-wcpd-root"), &st).thread_summary(), "no CPU reading");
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

    /// The `opus` preset adds the codec fields before `tot=`; the summary gets its codec part only then too.
    /// The sampler against a fake /proc: CPU deltas (one core = 100 %), carplayd found, Wi-Fi read on the
    /// first interval, counters turned into deltas and maxima swapped out; unreadable files give `-`.
    /// A freeze: no frame completes, so `wait`/`block` stay 0; `now=` says which side the screen thread waits for,
    /// and `gap_ms` grows from the last video frame.
    /// "lowest" counts only intervals that carried video: a pause (CarPlay in the background) is not 0 fps.
    #[test]
    fn lowest_fps_ignores_intervals_without_video() {
        let st = Stats::default();
        st.first_video_ns.store(1, Ordering::Relaxed);
        let mut s = Sampler::new(Path::new("/nonexistent-wcpd-root"), &st);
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

}
