//! The `opus` preset's audio paths (audio.rs; docs/translator.md). Only used when that preset is on;
//! the `pcm` and `pcm-typed` presets keep media.rs's plain relay.
//!
//! - **102 media** (iPhone: AAC-LC 48 kHz stereo, RTP PT 96, 1024 samples per packet, buffered ~1 s ahead, plus an
//!   RTCP `controlPort`): received, put in timestamp order, decoded by FFmpeg's float `aac` (`aac_fixed` with `aac_decoder=fixed`) and **paced in real time**
//!   into the radio's stream **100** set up as PCM 48 kHz stereo `media` (the way a wired iPhone sends media). The
//!   radio's 100 is lent to voice while the iPhone has its own 100 up (audio_session.rs re-SETUPs it); meanwhile
//!   media is dropped at the playback rate without being decoded.
//! - **100 / 101 voice and alerts** (iPhone: Opus mono): decoded by libopus as they arrive and sent on at once as PCM
//!   (mono kept at 16 kHz; 48 kHz duplicated to stereo, the radio has no 48 kHz mono); a short gap in the sequence is
//!   filled by Opus's own concealment.
//! - **100 microphone**: the radio's PCM (big-endian) collected into frames of the iPhone's `spf` (20 ms if it gives
//!   none or an illegal one), encoded to Opus, sealed with the stream's input key, sent to the iPhone.
//! - Packets to the radio carry at most 1460 bytes of samples: the radio reads 1472-byte datagrams (research §9.4).
//! - Nothing here can end the session: a packet that does not decrypt or decode is counted and dropped (or replaced
//!   by silence of the same length, so the timing holds). Counts and times go to `Stats` (the `stat` lines).
use super::audio::{Format, Order};
use super::codec::{AacDecoder, OpusDecoder, OpusEncoder};
use super::keys::{open_audio, seal_audio, RTP_HEADER};
use super::log;
use super::media::{is_timeout, ns, phone_dest, Stats};
use std::collections::VecDeque;
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Largest RTP payload the radio reads whole (its receive buffer is 1472 bytes, minus the 12-byte header).
pub const MAX_PAYLOAD: usize = 1460;
const POLL: Duration = Duration::from_millis(500);
/// Media held at most this long (the iPhone sends about 1 s ahead).
const MEDIA_MAX_MS: u64 = 3000;
/// The media prebuffer's growth after an underrun.
pub const PREBUFFER_STEP_MS: u32 = 100;

/// The media prebuffer this wcpd has grown to: a new stream starts with it, not again with the configured
/// value (seen on the radio: every stream began at 200 ms and went through the same 2-3 underruns to 500 ms).
pub static LEARNED_PREBUFFER_MS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// A new stream's prebuffer: the configured one, or what earlier streams grew to, whichever is larger (at most `max`,
/// never below the configured one).
pub fn starting_prebuffer(configured: u32, learned: u32, max: u32) -> u32 {
    learned.min(max.max(configured)).max(configured)
}

/// The media prebuffer after one more underrun: 100 ms more, at most `max` (never below `now`).
pub fn grown_prebuffer(now: u32, max: u32) -> u32 {
    (now + PREBUFFER_STEP_MS).min(max).max(now)
}

/// Both the session and this stream still run.
#[derive(Clone)]
pub struct Alive {
    pub session: Arc<AtomicBool>,
    pub stream: Arc<AtomicBool>,
}
impl Alive {
    pub fn on(&self) -> bool {
        self.session.load(Ordering::Relaxed) && self.stream.load(Ordering::Relaxed)
    }
}

/// i16 samples -> the bytes of the wire.
/// The room made once and filled in place, the byte order chosen once: no length check per sample (the
/// media sender's ~96,000 samples a second).
pub fn put_samples(out: &mut Vec<u8>, pcm: &[i16], order: Order) {
    let at = out.len();
    out.resize(at + pcm.len() * 2, 0);
    let dst = out[at..].chunks_exact_mut(2).zip(pcm);
    if order == Order::Big {
        dst.for_each(|(d, s)| d.copy_from_slice(&s.to_be_bytes()));
    } else {
        dst.for_each(|(d, s)| d.copy_from_slice(&s.to_le_bytes()));
    }
}

pub fn get_samples(b: &[u8], order: Order) -> Vec<i16> {
    b.chunks_exact(2).map(|c| if order == Order::Big { i16::from_be_bytes([c[0], c[1]]) } else { i16::from_le_bytes([c[0], c[1]]) }).collect()
}

/// Mono -> stereo by duplicating each sample.
pub fn to_stereo(mono: &[i16]) -> Vec<i16> {
    mono.iter().flat_map(|s| [*s, *s]).collect()
}

/// Our own RTP stream of PCM towards the radio: continuous sequence and timestamp (in sample frames).
pub struct PcmSender {
    pub pt: u8,
    pub seq: u16,
    pub ts: u32,
    pub ssrc: u32,
    pub order: Order,
    pub channels: usize,
    /// sample frames per packet: 352 at 44.1/48 kHz (the classic AirPlay packet), 20 ms below; always within MAX_PAYLOAD
    pub frames: usize,
}

impl PcmSender {
    pub fn new(pt: u8, channels: usize, rate: u32, order: Order, ssrc: u32) -> PcmSender {
        let want = if rate >= 44100 { 352 } else { (rate / 50) as usize };
        let frames = want.min(MAX_PAYLOAD / (2 * channels.max(1))).max(1);
        PcmSender { pt, seq: (ssrc >> 8) as u16, ts: ssrc.rotate_left(7), ssrc, order, channels: channels.max(1), frames }
    }

    /// One packet of at most `frames` sample frames (interleaved `pcm`).
    pub fn packet(&mut self, pcm: &[i16]) -> Vec<u8> {
        let mut p = Vec::with_capacity(RTP_HEADER + pcm.len() * 2);
        self.packet_into(pcm, &mut p);
        p
    }

    /// The same packet written into `p` (emptied first; its allocation is kept from packet to packet).
    pub fn packet_into(&mut self, pcm: &[i16], p: &mut Vec<u8>) {
        let n = pcm.len() / self.channels;
        p.clear();
        p.extend_from_slice(&[0x80, self.pt & 0x7f]);
        p.extend_from_slice(&self.seq.to_be_bytes());
        p.extend_from_slice(&self.ts.to_be_bytes());
        p.extend_from_slice(&self.ssrc.to_be_bytes());
        put_samples(p, pcm, self.order);
        self.seq = self.seq.wrapping_add(1);
        self.ts = self.ts.wrapping_add(n as u32);
    }

    /// All of `pcm`, split into packets that fit.
    pub fn packets(&mut self, pcm: &[i16]) -> Vec<Vec<u8>> {
        let step = self.frames * self.channels;
        pcm.chunks(step).map(|c| self.packet(c)).collect()
    }
}

fn ssrc_for(scid: u64) -> u32 {
    (scid ^ (scid >> 32)) as u32 | 1
}

/// Time one codec call into the decoder or encoder counters.
fn timed<T>(st: &Stats, enc: bool, f: impl FnOnce() -> Result<T, i32>) -> Result<T, i32> {
    let t = Instant::now();
    let r = f();
    let d = ns(t.elapsed());
    let (n, bad, sum, max) = if enc { (&st.enc_pkts, &st.enc_bad, &st.enc_ns, &st.enc_max_ns) } else { (&st.dec_pkts, &st.dec_bad, &st.dec_ns, &st.dec_max_ns) };
    match &r {
        Ok(_) => {
            n.fetch_add(1, Ordering::Relaxed);
            sum.fetch_add(d, Ordering::Relaxed);
            max.fetch_max(d, Ordering::Relaxed);
        }
        Err(_) => {
            bad.fetch_add(1, Ordering::Relaxed);
        }
    }
    r
}

// ---------- 102 media: AAC-LC -> paced PCM ----------

/// Access units in timestamp order. Timestamps are extended past their 32-bit wrap.
pub struct Jitter {
    q: VecDeque<(i64, Vec<u8>)>,
    last: Option<(u32, i64)>,
}

impl Default for Jitter {
    fn default() -> Jitter {
        Jitter { q: VecDeque::new(), last: None }
    }
}

impl Jitter {
    pub fn extend(&mut self, ts: u32) -> i64 {
        let e = match self.last {
            None => ts as i64,
            Some((lt, le)) => le + ts.wrapping_sub(lt) as i32 as i64,
        };
        if self.last.map_or(true, |(_, le)| e > le) {
            self.last = Some((ts, e));
        }
        e
    }
    /// Insert in order (packets almost always come in order: searched from the back); a duplicate is dropped.
    /// Returns how many of the oldest were dropped to stay under `max_units`.
    pub fn push(&mut self, ts: u32, au: Vec<u8>, max_units: usize) -> usize {
        let e = self.extend(ts);
        let mut i = self.q.len();
        while i > 0 && self.q[i - 1].0 > e {
            i -= 1;
        }
        if i > 0 && self.q[i - 1].0 == e {
            return 0;
        }
        self.q.insert(i, (e, au));
        let mut dropped = 0;
        while self.q.len() > max_units {
            self.q.pop_front();
            dropped += 1;
        }
        dropped
    }
    pub fn len(&self) -> usize {
        self.q.len()
    }
    pub fn clear(&mut self) {
        self.q.clear();
    }
    /// The next unit to play at `want` (extended ts): Some(Some(au)) it is there; Some(None) it is missing but later
    /// ones are queued (play silence for it); None nothing queued. Units older than `want` are dropped (late).
    pub fn take(&mut self, want: i64) -> Option<Option<Vec<u8>>> {
        while let Some((e, _)) = self.q.front() {
            if *e < want {
                self.q.pop_front();
            } else {
                break;
            }
        }
        let (e, _) = self.q.front()?;
        if *e == want {
            return Some(self.q.pop_front().map(|x| x.1));
        }
        Some(None)
    }
    pub fn front_ts(&self) -> Option<i64> {
        self.q.front().map(|x| x.0)
    }
}

/// Where the a102-pcm loop plays from next: `next` (the slot after the last one played; None =
/// start from what is queued) against the queue's front unit `front`. Returns the timestamp to take and why it moved:
/// None = nothing queued at a fresh start. A unit that is merely missing or late stays on the `spf` grid, so it still
/// gives one silent slot (Moved::No). A front off the grid ahead by less than 1 s, or behind by less than one unit,
/// realigns the grid to it (a further-back stale unit of the old grid after a realign is dropped as late, not
/// played out of order; a real larger backward step lands within one unit after 1-2 dropped units): once
/// queued units sit d samples off it (0 < d < spf, seen on the radio after one odd timestamp step), every slot would play
/// silence and then drop that unit as late, for good (22 s of silence on the radio). A hole of more than 1 s ahead (the
/// iPhone skipped ahead): continue from the front.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moved {
    No,
    /// realigned to the front, which was this many samples off the grid (front - want)
    OffGrid(i64),
    /// the iPhone skipped ahead by more than 1 s
    Hole,
}

pub fn pick_want(next: Option<i64>, front: Option<i64>, spf: i64, rate: i64) -> Option<(i64, Moved)> {
    let want = match next {
        Some(n) => n,
        None => return front.map(|f| (f, Moved::No)),
    };
    let Some(f) = front else { return Some((want, Moved::No)) };
    let d = f - want;
    if d > rate {
        return Some((f, Moved::Hole));
    }
    if spf > 0 && d.rem_euclid(spf) != 0 && d > -spf && d < rate {
        return Some((f, Moved::OffGrid(d)));
    }
    Some((want, Moved::No))
}

/// Where the media PCM goes now: the radio's stream-100 data port, or None while voice has the radio's 100.
pub type Sink = Arc<Mutex<Option<SocketAddr>>>;

pub struct MediaSpec {
    pub fmt: Format,
    /// RTP timestamp step per access unit (the SETUP's `spf`, 1024 for AAC-LC)
    pub spf: u32,
    pub order: Order,
    pub prebuffer_ms: u32,
    /// after an underrun the prebuffer grows by PREBUFFER_STEP_MS up to this
    pub prebuffer_max_ms: u32,
    /// PCM sent this much further ahead when the radio starts its screen again (0 = never)
    pub restart_lead_ms: u32,
    /// the PCM sender sleeps until its next packet is due (and 20 ms while nothing at all is queued); false =
    /// a fixed 4 ms (5 ms while waiting). wcp-audio.txt `pcm_wake=fixed`.
    pub pcm_paced: bool,
    /// media decoded by FFmpeg's fixed-point `aac_fixed` instead of the float `aac` (the default).
    /// wcp-audio.txt `aac_decoder=fixed`.
    pub aac_fixed: bool,
    pub scid: u64,
    /// the iPhone's FLUSH: drop everything queued and buffer again
    pub flush: Arc<AtomicBool>,
}

/// 102: `data` (iPhone RTP) and `control` (RTCP) on the iPhone side; `radio_out` sends the PCM to `sink`.
pub fn spawn_media(data: UdpSocket, control: UdpSocket, radio_out: UdpSocket, sink: Sink, key: [u8; 32], spec: MediaSpec, stats: Arc<Stats>, alive: Alive) {
    let jitter = Arc::new(Mutex::new(Jitter::default()));
    let rate = spec.fmt.rate;
    let ch = spec.fmt.channels;
    let max_units = ((MEDIA_MAX_MS * rate as u64 / 1000) / spec.spf.max(1) as u64).max(8) as usize;
    stats.codec_active.store(true, Ordering::Relaxed);
    // receive: decrypt, queue
    {
        let (jitter, stats, alive) = (jitter.clone(), stats.clone(), alive.clone());
        crate::thr::spawn("a102-recv", move || {
            super::media::audio_priority("audio 102 receive");
            let _ = data.set_read_timeout(Some(POLL));
            let mut b = [0u8; 4096];
            while alive.on() {
                match data.recv_from(&mut b) {
                    Ok((n, from)) => match open_audio(&key, &b[..n]) {
                        Some(plain) if plain.len() > RTP_HEADER => {
                            let k = stats.audio_down.fetch_add(1, Ordering::Relaxed) + 1;
                            if k == 1 {
                                log(&format!("audio 102: first media packet from {from}: {} bytes AAC, RTP PT {}", plain.len() - RTP_HEADER, plain[1] & 0x7f));
                            }
                            let ts = u32::from_be_bytes([plain[4], plain[5], plain[6], plain[7]]);
                            let dropped = jitter.lock().unwrap_or_else(|e| e.into_inner()).push(ts, plain[RTP_HEADER..].to_vec(), max_units);
                            if dropped > 0 {
                                stats.media_overflow.fetch_add(dropped as u64, Ordering::Relaxed);
                            }
                        }
                        _ => {
                            if stats.audio_bad.fetch_add(1, Ordering::Relaxed) == 0 {
                                log(&format!("audio 102: packet from {from} does NOT decrypt ({n} bytes), dropped"));
                            }
                        }
                    },
                    Err(e) if is_timeout(&e) => {}
                    Err(_) => break,
                }
            }
        });
    }
    // RTCP: the reference receiver binds the controlPort and drains it; so do we, counting and naming the first few
    {
        let (stats, alive) = (stats.clone(), alive.clone());
        crate::thr::spawn("a102-rtcp", move || {
            let _ = control.set_read_timeout(Some(POLL));
            let mut b = [0u8; 2048];
            while alive.on() {
                match control.recv_from(&mut b) {
                    Ok((n, from)) => {
                        let k = stats.rtcp.fetch_add(1, Ordering::Relaxed) + 1;
                        if k <= 3 {
                            log(&format!("audio 102: RTCP packet #{k} from {from}: {n} bytes, type 0x{:02x} (counted, not answered)", if n > 1 { b[1] } else { 0 }));
                        }
                    }
                    Err(e) if is_timeout(&e) => {}
                    Err(_) => break,
                }
            }
        });
    }
    // play: decode just in time, real-time pacing from our own clock
    crate::thr::spawn("a102-pcm", move || {
        super::media::audio_priority("audio 102 play");
        let Some(mut dec) = AacDecoder::new_with(rate, ch, spec.aac_fixed) else {
            return log(&format!("audio 102: the AAC decoder does not open for {rate} Hz, {ch} channel(s); media dropped"));
        };
        let dn = dec.name();
        log(&format!("audio 102: decoder FFmpeg {dn} ({}), {rate} Hz, {ch} channel(s)", if !spec.aac_fixed { "default" } else if dn == "aac_fixed" { "aac_decoder=fixed" } else { "aac_decoder=fixed asked; not in this build" }));
        let mut out = PcmSender::new(100, ch, rate, spec.order, ssrc_for(spec.scid));
        let fpp = out.frames;
        // on the radio every underrun came within ~15 s of a 102 SETUP (most at low CPU): the iPhone's packets came in
        // gaps longer than the 200 ms held back. So the prebuffer grows a little after each underrun.
        let learned = LEARNED_PREBUFFER_MS.load(Ordering::Relaxed);
        let mut pre_ms = starting_prebuffer(spec.prebuffer_ms, learned, spec.prebuffer_max_ms);
        if pre_ms != spec.prebuffer_ms { log(&format!("audio 102: prebuffer {pre_ms} ms (grown in an earlier stream; configured {} ms)", spec.prebuffer_ms)); }
        let units = |ms: u32| (ms as u64 * rate as u64 / 1000 / spec.spf.max(1) as u64).max(1) as usize;
        let mut prebuffer = units(pre_ms);
        let mut fifo: Vec<i16> = Vec::new();
        let mut next: Option<i64> = None;
        // realigns to an off-grid front, silent slots in a row, safety-net resyncs (and where to)
        let (mut realigned, mut silent_run, mut resyncs, mut resync_to) = (0u64, 0u32, 0u64, None::<i64>);
        let mut playing: Option<(Instant, u64)> = None; // (start, frames sent since)
        let mut wait_since = Instant::now();
        let mut first_sent = false;
        let silence = vec![0i16; spec.spf as usize * ch];
        // the sender's own schedule: when the last PCM packet went, wakes over 20 ms behind (lines are capped)
        let mut last_pcm: Option<Instant> = None;
        let mut late_lines = 0u64;
        let lines_on = super::media::video_bufs().hitchlog;
        let packet_ns = fpp as u64 * 1_000_000_000 / rate.max(1) as u64;
        // the radio starting its screen again (media.rs screen_restart): PCM sent `extra_ns` ahead of our own
        // schedule, held 5 s, then back by 20 ms per second (2 % slower); the 2 s after it watched (wake gaps, how far
        // behind, lock waits) and logged once
        let mut restarts = super::media::SCREEN_RESTARTS.load(Ordering::Relaxed);
        let mut lead = Lead::default();
        let mut last_wake = Instant::now();
        let mut preempt0: Option<u64> = None;
        // the packet built in one buffer kept for the stream (not two new ones per packet)
        let mut pkt: Vec<u8> = Vec::with_capacity(RTP_HEADER + fpp * ch * 2);
        let paced = spec.pcm_paced;
        log(&format!("audio 102: PCM sender wakes {}", if paced { "when the next packet is due (pcm_wake=paced)" } else { "every 4 ms (pcm_wake=fixed)" }));
        while alive.on() {
            // one clock reading per wake for the schedule (each one is a system call or two on the radio: no
            // vDSO on its 3.0 kernel), one more after the sends
            let now = Instant::now();
            let gap_ns = now.saturating_duration_since(last_wake).as_nanos() as u64;
            last_wake = now;
            let r = super::media::SCREEN_RESTARTS.load(Ordering::Relaxed);
            if r != restarts {
                restarts = r;
                let t = Instant::now();
                let queued = jitter.lock().unwrap_or_else(|e| e.into_inner()).len() as u64;
                let lw = ns(t.elapsed());
                let queued_ms = queued * spec.spf as u64 * 1000 / rate.max(1) as u64;
                log(&format!("audio 102: {}", lead.restart(&super::media::screen_restart_why(), spec.restart_lead_ms, queued_ms, playing.is_some())));
                lead.lock_wait(lw);
                preempt0 = crate::thr::preempted();
            }
            if let Some(l) = lead.tick(gap_ns) {
                // preempted = the kernel ran something more urgent while this thread could have run (not our locks)
                let p = match (preempt0.take(), crate::thr::preempted()) {
                    (Some(a), Some(b)) => format!("; this thread preempted {} times", b.saturating_sub(a)),
                    _ => String::new(),
                };
                log(&format!("audio 102: {l}{p}"));
            }
            if spec.flush.swap(false, Ordering::Relaxed) {
                let n = {
                    let mut j = jitter.lock().unwrap_or_else(|e| e.into_inner());
                    let n = j.len();
                    j.clear();
                    n
                };
                if n > 0 || !fifo.is_empty() {
                    log(&format!("audio 102: FLUSH: {n} queued units and {} decoded frames dropped", fifo.len() / ch));
                }
                fifo.clear();
                next = None;
                (silent_run, resync_to) = (0, None);
                playing = None;
                last_pcm = None;
                wait_since = Instant::now();
            }
            let Some((start, sent)) = playing else {
                let queued = jitter.lock().unwrap_or_else(|e| e.into_inner()).len();
                if queued >= prebuffer || (queued > 0 && now.saturating_duration_since(wait_since) > Duration::from_millis(pre_ms as u64 * 3)) {
                    playing = Some((Instant::now(), 0));
                } else {
                    if queued == 0 {
                        wait_since = now;
                    }
                    // (paced) nothing at all queued (paused, or between songs): 20 ms, ~50 wakes/s instead of
                    // ~200; as soon as media comes, 5 ms again
                    std::thread::sleep(Duration::from_millis(if paced && queued == 0 { 20 } else { 5 }));
                }
                continue;
            };
            let el = now.saturating_duration_since(start).as_nanos() as u64;
            let due_base = (el * rate as u64 / 1_000_000_000).saturating_sub(sent);
            // what is sent: the schedule plus the lead (sent ahead counts in `sent`, so a wake late by less
            // than the lead is not behind for the radio)
            let due = ((el + lead.extra_ns) * rate as u64 / 1_000_000_000).saturating_sub(sent);
            // behind = audio due but not yet sent, beyond the one packet a normal wake finds due
            let behind = (due_base * 1_000_000_000 / rate.max(1) as u64).saturating_sub(packet_ns);
            lead.behind(behind);
            stats.pcm_late_max_ns.fetch_max(behind, Ordering::Relaxed);
            if behind > 20_000_000 {
                stats.pcm_late_n.fetch_add(1, Ordering::Relaxed);
                late_lines += 1;
                if lines_on && (late_lines <= 30 || late_lines % 50 == 0) {
                    log(&format!("audio 102: PCM to the radio {} ms behind its schedule (this thread woke late: CPU busy?); {} such wakes in this stream", behind / 1_000_000, late_lines));
                }
            }
            let mut sent_now = 0u64;
            let mut underrun = false;
            // a packet went to the radio in this round: the gap since the previous round's is measured once,
            // after the round (one clock reading, also the sleep's), not after each send
            let mut sent_any = false;
            while due.saturating_sub(sent_now) >= fpp as u64 {
                while fifo.len() < fpp * ch {
                    let item = {
                        // lock waits timed only while the 2 s watch after a screen restart runs (its line)
                        let t = lead.watching().then(Instant::now);
                        let mut j = jitter.lock().unwrap_or_else(|e| e.into_inner());
                        if let Some(t) = t {
                            lead.lock_wait(ns(t.elapsed()));
                        }
                        // a long hole: continue from what is queued; a front off the unit
                        // grid: realign to it (pick_want)
                        let Some((want, moved)) = pick_want(next, j.front_ts(), spec.spf as i64, rate as i64) else { break };
                        match moved {
                            Moved::No => {}
                            Moved::Hole => next = Some(want),
                            Moved::OffGrid(d) => {
                                next = Some(want);
                                realigned += 1;
                                if realigned == 1 {
                                    log(&format!("audio 102: timestamps off the unit grid by {d} samples; realigned (once per stream; count at the stream end)"));
                                }
                            }
                        }
                        let got = j.take(want);
                        // safety net: 10 silent slots in a row while units are queued: resync to the front
                        if matches!(got, Some(None)) {
                            silent_run += 1;
                            if silent_run >= 10 {
                                if let Some(f) = j.front_ts() {
                                    resyncs += 1;
                                    if resyncs <= 5 {
                                        log(&format!("audio 102: 10 silent slots in a row with units queued (front {} samples from the slot): resync {resyncs} to the front", f - want));
                                    }
                                    resync_to = Some(f);
                                }
                                silent_run = 0;
                            }
                        } else {
                            silent_run = 0;
                        }
                        got.map(|x| (want, x))
                    };
                    match item {
                        None => break,
                        Some((want, Some(au))) => {
                            let at = fifo.len();
                            // while voice has the radio's 100 the media goes nowhere: skip the decoder (it is a
                            // fifth of a call's codec work) and keep only the timing
                            let muted = sink.lock().unwrap_or_else(|e| e.into_inner()).is_none();
                            if muted {
                                fifo.extend_from_slice(&silence);
                            } else {
                                match timed(&stats, false, || dec.decode(&au, &mut fifo)) {
                                    Ok(n) if n > 0 => {}
                                    _ => {
                                        fifo.truncate(at);
                                        fifo.extend_from_slice(&silence);
                                    }
                                }
                            }
                            next = Some(want + spec.spf as i64);
                        }
                        Some((want, None)) => {
                            stats.plc.fetch_add(1, Ordering::Relaxed);
                            fifo.extend_from_slice(&silence);
                            next = Some(resync_to.take().unwrap_or(want + spec.spf as i64));
                        }
                    }
                }
                if fifo.len() < fpp * ch {
                    underrun = true;
                    break;
                }
                out.packet_into(&fifo[..fpp * ch], &mut pkt);
                fifo.drain(..fpp * ch);
                let t = lead.watching().then(Instant::now);
                let dest = *sink.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(t) = t {
                    lead.lock_wait(ns(t.elapsed()));
                }
                if dest.is_none() {
                    last_pcm = None; // muted while voice has the radio: no gap to measure
                    sent_any = false;
                }
                if let Some(d) = dest {
                    if radio_out.send_to(&pkt, d).is_ok() {
                        sent_any = true;
                        stats.pcm_out.fetch_add(1, Ordering::Relaxed);
                        if !first_sent {
                            first_sent = true;
                            log(&format!("audio 102: first PCM packet to the radio's stream 100 at {d}: {fpp} frames, {} bytes, {}-endian", pkt.len() - RTP_HEADER, if spec.order == Order::Big { "big" } else { "little" }));
                        }
                    }
                }
                sent_now += fpp as u64;
            }
            // after sends: a fresh reading; a round that sent nothing did no work, its wake time serves
            let done = if sent_any { Some(Instant::now()) } else if paced { Some(now) } else { None };
            if let (true, Some(d)) = (sent_any, done) {
                if let Some(p) = last_pcm {
                    stats.pcm_gap_max_ns.fetch_max(d.saturating_duration_since(p).as_nanos() as u64, Ordering::Relaxed);
                }
                last_pcm = Some(d);
            }
            if underrun {
                last_pcm = None; // the gap while buffering again is no lateness
                // the iPhone paused or the Wi-Fi stalled: what is left goes out, then buffer again
                let k = stats.underruns.fetch_add(1, Ordering::Relaxed) + 1;
                let grown = grown_prebuffer(pre_ms, spec.prebuffer_max_ms);
                if grown != pre_ms || k <= 3 {
                    log(&format!("audio 102: underrun {k} (no media queued when due); prebuffer {pre_ms} -> {grown} ms"));
                }
                pre_ms = grown;
                LEARNED_PREBUFFER_MS.fetch_max(pre_ms, Ordering::Relaxed);
                prebuffer = units(pre_ms);
                fifo.clear();
                next = None;
                (silent_run, resync_to) = (0, None);
                playing = None;
                lead.extra_ns = 0; // (a new start: no lead owed)
                wait_since = Instant::now();
                continue;
            }
            playing = Some((start, sent + sent_now));
            std::thread::sleep(match done {
                // until the next packet is due on the same schedule (lead included): one wake per packet
                // (~136/s at 48 kHz) instead of ~210, and each packet goes when due instead of 0-4 ms after
                Some(d) if paced => pcm_sleep(ns(d.saturating_duration_since(start)), ns(d.saturating_duration_since(now)), lead.extra_ns, lead.decaying(), sent + sent_now, fpp as u64, rate),
                _ => Duration::from_millis(4),
            });
        }
        if realigned > 0 || resyncs > 0 {
            log(&format!("audio 102: stream end: realigned to the unit grid {realigned} time(s), safety-net resyncs {resyncs}"));
        }
    });
}

/// How long the media sender sleeps after a round: until the next `fpp` frames are due at `elapsed_ns` (since
/// the stream's start) plus the lead `extra_ns`, with `sent` frames out; at least 0.5 ms (never a busy loop), at most
/// one packet's time (50/49 of it while the lead is lowered; a clock jump or a wrong sum cannot starve the radio).
/// While the lead is being lowered (`decaying`: Lead::tick takes 1/50 of every gap between wakes) the schedule moves
/// 2 % slower than the clock: the part of this round already gone (`round_ns`, since the wake) is taken off the lead,
/// the wait is 50/49 of the gap (+1 us against rounding), so the wake finds the packet due instead of waking twice.
pub fn pcm_sleep(elapsed_ns: u64, round_ns: u64, extra_ns: u64, decaying: bool, sent: u64, fpp: u64, rate: u32) -> Duration {
    let rate = rate.max(1) as u64;
    let packet_ns = (fpp * 1_000_000_000 / rate).max(500_000);
    let decaying = decaying && extra_ns > 0;
    let extra = if decaying { extra_ns.saturating_sub(round_ns / 50) } else { extra_ns };
    // the first instant at which (t + extra) * rate / 1e9 - sent >= fpp
    let due_at = ((sent + fpp) * 1_000_000_000).div_ceil(rate).saturating_sub(extra);
    let mut d = due_at.saturating_sub(elapsed_ns).min(packet_ns);
    if decaying {
        d = (d * 50).div_ceil(49) + 1_000;
    }
    Duration::from_nanos(d.max(500_000))
}

/// The media sender's extra lead around a screen restart, and the watch of the 2 s after it.
#[derive(Default)]
pub struct Lead {
    pub extra_ns: u64,
    hold: u64,
    watch: Option<(u64, u64, u64, u64, u64)>, // (ns left, worst wake gap, worst behind, worst lock wait, lead then)
}
pub const LEAD_HOLD_NS: u64 = 5_000_000_000;
pub const LEAD_WATCH_NS: u64 = 2_000_000_000;
/// Media kept queued from the iPhone after the burst, so the lead itself cannot run the sender dry.
pub const LEAD_KEEP_MS: u64 = 100;
impl Lead {
    /// A screen restart: the new lead (at most what is queued, less LEAD_KEEP_MS); the line for the log.
    pub fn restart(&mut self, why: &str, lead_ms: u32, queued_ms: u64, playing: bool) -> String {
        let before = self.extra_ns;
        let what = if lead_ms == 0 {
            "no extra lead (restart_lead_ms=0)".to_string()
        } else if !playing {
            "media not playing: no extra lead".to_string()
        } else {
            let target = (lead_ms as u64).min(queued_ms.saturating_sub(LEAD_KEEP_MS)) * 1_000_000;
            self.extra_ns = self.extra_ns.max(target);
            self.hold = LEAD_HOLD_NS;
            format!("PCM lead {} -> {} ms ahead of schedule (asked {lead_ms} ms; {queued_ms} ms queued from the iPhone), held 5 s, then back by 20 ms/s", before / 1_000_000, self.extra_ns / 1_000_000)
        };
        self.watch = Some((LEAD_WATCH_NS, 0, 0, 0, self.extra_ns));
        format!("screen restart ({why}): {what}")
    }
    /// The 2 s watch after a screen restart runs (its lock-wait timing is wanted only then).
    pub fn watching(&self) -> bool {
        self.watch.is_some()
    }
    /// The lead is being lowered (no longer held): the schedule runs 2 % behind the clock.
    pub fn decaying(&self) -> bool {
        self.hold == 0 && self.extra_ns > 0
    }
    pub fn behind(&mut self, ns: u64) {
        if let Some(w) = self.watch.as_mut() {
            w.2 = w.2.max(ns);
        }
    }
    pub fn lock_wait(&mut self, ns: u64) {
        if let Some(w) = self.watch.as_mut() {
            w.3 = w.3.max(ns);
        }
    }
    /// Each wake (`gap_ns` since the last): the lead held, then lowered; the watch's line once it is over.
    pub fn tick(&mut self, gap_ns: u64) -> Option<String> {
        if self.hold > 0 {
            self.hold = self.hold.saturating_sub(gap_ns);
        } else if self.extra_ns > 0 {
            self.extra_ns = self.extra_ns.saturating_sub(gap_ns / 50);
        }
        let w = self.watch.as_mut()?;
        w.1 = w.1.max(gap_ns);
        w.0 = w.0.saturating_sub(gap_ns);
        if w.0 > 0 {
            return None;
        }
        let (_, g, b, l, lead) = self.watch.take()?;
        Some(format!(
            "after the screen restart (2 s): longest gap between our wakes {} ms, worst behind the radio's need {} ms, longest lock wait {:.1} ms, lead {} ms then, {} ms now",
            g / 1_000_000, b / 1_000_000, l as f64 / 1e6, lead / 1_000_000, self.extra_ns / 1_000_000
        ))
    }
}

// ---------- 100 / 101: Opus -> PCM, as it comes ----------

pub struct VoiceSpec {
    pub ty: i64,
    pub fmt: Format,
    /// channels towards the radio (2 = the mono is duplicated)
    pub out_channels: usize,
    pub order: Order,
    pub scid: u64,
}

/// Opus from the iPhone on `phone_side` -> PCM to the radio's `radio_data` from `radio_side`.
pub fn spawn_voice_down(phone_side: UdpSocket, radio_side: UdpSocket, radio_data: SocketAddr, key: [u8; 32], spec: VoiceSpec, stats: Arc<Stats>, alive: Alive) {
    stats.codec_active.store(true, Ordering::Relaxed);
    crate::thr::spawn(format!("a{}-dn", spec.ty), move || {
        let ty = spec.ty;
        super::media::audio_priority(&format!("audio {ty} voice"));
        let Some(mut dec) = OpusDecoder::new(spec.fmt.rate, spec.fmt.channels) else {
            return log(&format!("audio {ty}: the Opus decoder does not open for {} Hz; audio dropped", spec.fmt.rate));
        };
        let mut out = PcmSender::new(ty as u8, spec.out_channels, spec.fmt.rate, spec.order, ssrc_for(spec.scid));
        let _ = phone_side.set_read_timeout(Some(POLL));
        let mut b = [0u8; 4096];
        let mut last_seq: Option<u16> = None;
        let mut last_frames = (spec.fmt.rate / 50) as usize;
        let mut first = true;
        let mut pcm = Vec::new();
        // samples not yet sent: every packet to the radio has the same size (a 48 kHz Opus frame of 960 is not a
        // multiple of 352); the rest waits for the next Opus packet (at most 351 frames, 7 ms)
        let mut carry: Vec<i16> = Vec::new();
        let step = out.frames * spec.out_channels;
        while alive.on() {
            let (n, from) = match phone_side.recv_from(&mut b) {
                Ok(x) => x,
                Err(e) if is_timeout(&e) => continue,
                Err(_) => break,
            };
            let Some(plain) = open_audio(&key, &b[..n]) else {
                if stats.audio_bad.fetch_add(1, Ordering::Relaxed) == 0 {
                    log(&format!("audio {ty}: packet from {from} does NOT decrypt ({n} bytes), dropped"));
                }
                continue;
            };
            stats.audio_down.fetch_add(1, Ordering::Relaxed);
            let seq = u16::from_be_bytes([plain[2], plain[3]]);
            pcm.clear();
            if let Some(l) = last_seq {
                let gap = seq.wrapping_sub(l);
                if gap == 0 || gap > 0x8000 {
                    continue; // duplicate or late
                }
                // up to 5 lost packets: Opus conceals them
                for _ in 1..gap.min(6) {
                    stats.plc.fetch_add(1, Ordering::Relaxed);
                    let at = pcm.len();
                    if dec.decode(&[], &mut pcm).is_err() {
                        pcm.truncate(at);
                        pcm.resize(at + last_frames * spec.fmt.channels, 0);
                    }
                }
            }
            last_seq = Some(seq);
            let at = pcm.len();
            match timed(&stats, false, || dec.decode(&plain[RTP_HEADER..], &mut pcm)) {
                Ok(f) => last_frames = f.max(1),
                Err(_) => {
                    pcm.truncate(at);
                    pcm.resize(at + last_frames * spec.fmt.channels, 0);
                }
            }
            let samples = if spec.out_channels == 2 && spec.fmt.channels == 1 { to_stereo(&pcm) } else { std::mem::take(&mut pcm) };
            carry.extend_from_slice(&samples);
            let whole = carry.len() / step * step;
            for p in out.packets(&carry[..whole]) {
                if radio_side.send_to(&p, radio_data).is_ok() {
                    stats.pcm_out.fetch_add(1, Ordering::Relaxed);
                }
            }
            carry.drain(..whole);
            if first {
                first = false;
                log(&format!(
                    "audio {ty}: first Opus packet from {from} ({} bytes) -> {} frames of PCM {}/16/{} to the radio {radio_data}, {}-endian",
                    plain.len() - RTP_HEADER,
                    samples.len() / spec.out_channels,
                    spec.fmt.rate,
                    spec.out_channels,
                    if spec.order == Order::Big { "big" } else { "little" }
                ));
            }
            pcm = samples;
        }
    });
}

// ---------- 100 microphone: PCM -> Opus ----------

/// Samples per channel in one microphone Opus packet: always 20 ms. The iPhone rejects shorter packets: mofman's
/// Desay mod (public docs) saw every 5 ms microphone chunk refused ("decode error 'bada'") until it sent full 20 ms
/// Opus frames. The iPhone's own `spf` is only logged.
pub fn mic_frame(rate: u32) -> usize {
    (rate / 50) as usize
}

/// The radio's microphone PCM arrives in packets of any size; Opus gets only whole frames of `step` samples.
pub struct MicFramer {
    fifo: Vec<i16>,
    step: usize,
}

impl MicFramer {
    pub fn new(step: usize) -> MicFramer {
        MicFramer { fifo: Vec::new(), step: step.max(1) }
    }
    /// Add samples; returns every complete frame (the rest waits for the next packet). After a stall upstream
    /// only the newest second (50 frames) is kept.
    pub fn push(&mut self, samples: &[i16]) -> Vec<Vec<i16>> {
        self.fifo.extend_from_slice(samples);
        if self.fifo.len() > self.step * 50 {
            let cut = self.fifo.len() - self.step * 50;
            self.fifo.drain(..cut);
        }
        let mut out = Vec::new();
        while self.fifo.len() >= self.step {
            out.push(self.fifo.drain(..self.step).collect());
        }
        out
    }
}

pub struct MicSpec {
    pub rate: u32,
    pub channels: usize,
    /// samples per channel per Opus packet (mic_frame: 20 ms)
    pub frame: usize,
    pub bitrate: u32,
    pub order: Order,
}

/// The radio's microphone RTP on `radio_side` -> Opus, sealed with `input_key`, to the iPhone's `uplink` from `phone_side`.
pub fn spawn_mic(radio_side: UdpSocket, phone_side: UdpSocket, uplink: SocketAddr, input_key: [u8; 32], spec: MicSpec, stats: Arc<Stats>, alive: Alive) {
    stats.codec_active.store(true, Ordering::Relaxed);
    crate::thr::spawn("a100-mic", move || {
        super::media::audio_priority("audio 100 microphone");
        let Some(mut enc) = OpusEncoder::new(spec.rate, spec.channels, spec.bitrate) else {
            return log(&format!("audio 100: the Opus encoder does not open for {} Hz; no microphone", spec.rate));
        };
        let _ = radio_side.set_read_timeout(Some(POLL));
        let mut b = [0u8; 4096];
        let mut framer = MicFramer::new(spec.frame * spec.channels);
        let (mut seq, mut ts, mut counter) = (0u16, 0u32, 0u64);
        while alive.on() {
            let n = match radio_side.recv_from(&mut b) {
                Ok((n, _)) => n,
                Err(e) if is_timeout(&e) => continue,
                Err(_) => break,
            };
            if n <= RTP_HEADER {
                continue;
            }
            for frame in framer.push(&get_samples(&b[RTP_HEADER..n], spec.order)) {
                let Ok(pkt) = timed(&stats, true, || enc.encode(&frame)) else { continue };
                let mut rtp = vec![0x80, 100];
                rtp.extend_from_slice(&seq.to_be_bytes());
                rtp.extend_from_slice(&ts.to_be_bytes());
                rtp.extend_from_slice(&0u32.to_be_bytes());
                rtp.extend_from_slice(&pkt);
                match seal_audio(&input_key, &rtp, counter) {
                    Some(p) => {
                        if stats.audio_up.fetch_add(1, Ordering::Relaxed) == 0 {
                            log(&format!("audio 100: first microphone packet -> Opus {} bytes ({} samples at {} Hz) -> iPhone {uplink}", pkt.len(), spec.frame, spec.rate));
                        }
                        let _ = phone_side.send_to(&p, phone_dest(&phone_side, uplink));
                    }
                    None => {
                        stats.audio_seal_bad.fetch_add(1, Ordering::Relaxed);
                    }
                }
                counter += 1;
                seq = seq.wrapping_add(1);
                ts = ts.wrapping_add(spec.frame as u32);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The paced sender's sleep: one packet's time after a packet sent on time, less if woken late, the 0.5 ms
    /// floor when already due, never more than a packet; 2 % longer while the lead is lowered.
    #[test]
    fn pcm_sleep_until_due() {
        let (fpp, rate) = (352u64, 48000u32);
        let packet_ns = fpp * 1_000_000_000 / rate as u64; // 7.33 ms
        let sent = 10 * fpp;
        let due_now = (sent * 1_000_000_000).div_ceil(rate as u64);
        let d0 = pcm_sleep(due_now, 0, 0, false, sent, fpp, rate).as_nanos() as u64;
        assert!(d0.abs_diff(packet_ns) <= 1, "{d0} vs {packet_ns}");
        let d = pcm_sleep(due_now + 3_000_000, 0, 0, false, sent, fpp, rate).as_nanos() as u64;
        assert!(d.abs_diff(packet_ns - 3_000_000) <= 1, "{d}");
        assert_eq!(pcm_sleep(due_now + 9_000_000, 0, 0, false, sent, fpp, rate), Duration::from_micros(500));
        assert_eq!(pcm_sleep(due_now, 0, 150_000_000, false, sent, fpp, rate), Duration::from_micros(500), "a lead: due at once");
        assert_eq!(pcm_sleep(0, 0, 0, false, u64::MAX / 4_000_000_000, fpp, rate), Duration::from_nanos(packet_ns), "never more than a packet");
        // after the sleep the next round finds one packet due (the loop's own sum)
        let el = due_now + d0;
        assert!((el * rate as u64 / 1_000_000_000).saturating_sub(sent) >= fpp);
        // lowering the lead: 50/49 of the gap (+1 us), and the round's own time already lowered it
        let x = 3_000_000u64;
        let d = pcm_sleep(due_now + packet_ns - 2_000_000 - x, 0, x, true, sent, fpp, rate).as_nanos() as u64;
        assert!(d.abs_diff(2_000_000 * 50 / 49 + 1_000) <= 3, "{d}");
        let d = pcm_sleep(due_now + packet_ns - 2_000_000 - x, 500_000, x, true, sent, fpp, rate).as_nanos() as u64;
        assert!(d.abs_diff((2_000_000 + 10_000) * 50 / 49 + 1_000) <= 3, "{d}");
    }

    /// The paced wake against the fixed 4 ms on a simulated clock, through a screen restart's lead (150 ms
    /// held 5 s, then lowered): the same packets, none later than the fixed loop sent it (but the restart's burst,
    /// noticed up to one packet later), about one wake per packet instead of ~1.7.
    #[test]
    fn paced_wake_sends_what_the_fixed_one_did() {
        let (fpp, rate) = (352u64, 48000u32);
        let packet_ns = fpp * 1_000_000_000 / rate as u64;
        let restart_at = 3_001_234_567u64;
        let sim = |paced: bool| {
            let (mut t, mut sent, mut last_wake, mut wakes) = (0u64, 0u64, 0u64, 0u64);
            let (mut lead, mut restarted) = (Lead::default(), false);
            let mut times = Vec::new();
            while t < 15_000_000_000 {
                wakes += 1;
                let gap = t - last_wake;
                last_wake = t;
                if !restarted && t >= restart_at {
                    restarted = true;
                    lead.restart("sim", 150, 900, true);
                }
                lead.tick(gap);
                let due = ((t + lead.extra_ns) * rate as u64 / 1_000_000_000).saturating_sub(sent);
                let mut sent_now = 0;
                while due - sent_now >= fpp {
                    times.push(t);
                    sent_now += fpp;
                }
                sent += sent_now;
                let cost = 60_000 + (sent / fpp % 7) * 90_000; // a round's own time (decodes now and then)
                t += cost + if paced { pcm_sleep(t + cost, cost, lead.extra_ns, lead.decaying(), sent, fpp, rate).as_nanos() as u64 } else { 4_000_000 };
            }
            (times, wakes)
        };
        let ((fixed, fw), (paced, pw)) = (sim(false), sim(true));
        assert!(fixed.len().abs_diff(paced.len()) <= 1, "{} vs {}", fixed.len(), paced.len());
        let burst = fixed.iter().filter(|t| (restart_at..restart_at + 10_000_000).contains(*t)).count();
        assert!(burst > 15, "the lead's burst: {burst} packets");
        for (k, (f, p)) in fixed.iter().zip(&paced).enumerate() {
            let slack = if (restart_at..restart_at + 10_000_000).contains(f) { packet_ns } else { 200_000 };
            assert!(*p <= f + slack, "packet {k}: paced {p} fixed {f}");
        }
        let n = paced.len() as f64;
        assert!((pw as f64) < n * 1.1 && (fw as f64) > n * 1.6, "wakes: paced {pw}, fixed {fw}, packets {n}");
    }

    /// The kept-buffer packet and the in-place byte order give the same bytes as the simple per-sample copy.
    #[test]
    fn packet_into_and_samples_unchanged() {
        fn old_put(out: &mut Vec<u8>, pcm: &[i16], order: Order) {
            for s in pcm {
                out.extend_from_slice(&if order == Order::Big { s.to_be_bytes() } else { s.to_le_bytes() });
            }
        }
        let pcm: Vec<i16> = (0..704).map(|i| (i * 977 - 30000) as i16).chain([i16::MIN, i16::MAX, -1, 0, 1]).collect();
        for order in [Order::Big, Order::Little] {
            let (mut a, mut b) = (vec![1u8, 2, 3], vec![1u8, 2, 3]);
            old_put(&mut a, &pcm, order);
            put_samples(&mut b, &pcm, order);
            assert_eq!(a, b);
            let mut x = PcmSender::new(100, 2, 48000, order, 0x1234_5678);
            let mut y = PcmSender::new(100, 2, 48000, order, 0x1234_5678);
            let mut buf = vec![9u8; 3];
            for c in pcm[..704].chunks(352 * 2).cycle().take(4) {
                let p = x.packet(c);
                y.packet_into(c, &mut buf);
                assert_eq!(p, buf);
            }
            assert_eq!((x.seq, x.ts), (y.seq, y.ts));
        }
    }

    /// The lead around a screen restart: capped by what is queued, held 5 s, lowered by 20 ms/s, watched 2 s.
    #[test]
    fn restart_lead() {
        let mut l = Lead::default();
        let s = l.restart("129:1", 150, 500, true);
        assert!(s.contains("PCM lead 0 -> 150 ms ahead") && s.starts_with("screen restart (129:1)"), "{s}");
        let mut l2 = Lead::default();
        l2.restart("x", 150, 180, true);
        assert_eq!(l2.extra_ns, 80_000_000, "only what is queued, less 100 ms");
        let mut l3 = Lead::default();
        assert!(l3.restart("x", 150, 500, false).contains("not playing") && l3.extra_ns == 0);
        assert!(l3.restart("x", 0, 500, true).contains("restart_lead_ms=0") && l3.extra_ns == 0);
        l.behind(30_000_000);
        l.lock_wait(2_000_000);
        let mut line = None;
        for _ in 0..500 {
            if let Some(x) = l.tick(4_000_000) { line = Some(x); }
        }
        let line = line.expect("the watch line after 2 s");
        assert!(line.contains("longest gap between our wakes 4 ms, worst behind the radio's need 30 ms, longest lock wait 2.0 ms, lead 150 ms then, 150 ms now"), "{line}");
        for _ in 0..1250 { l.tick(4_000_000); } // to 7 s: held 5 s, then 2 s at 20 ms/s
        assert!((105_000_000..=115_000_000).contains(&l.extra_ns), "{}", l.extra_ns);
        for _ in 0..3000 { l.tick(4_000_000); }
        assert_eq!(l.extra_ns, 0, "back to the plain schedule");
    }

    #[test]
    fn prebuffer_grows_after_underruns() {
        assert_eq!(grown_prebuffer(200, 600), 300);
        assert_eq!(grown_prebuffer(550, 600), 600);
        assert_eq!(grown_prebuffer(600, 600), 600);
        assert_eq!(grown_prebuffer(200, 200), 200, "prebuffer_max_ms = prebuffer_ms: a fixed prebuffer");
        assert_eq!(grown_prebuffer(300, 100), 300, "never shrinks");
    }
    #[test]
    fn later_streams_start_with_the_grown_prebuffer() {
        assert_eq!(starting_prebuffer(300, 0, 600), 300, "first stream: the configured value");
        assert_eq!(starting_prebuffer(300, 500, 600), 500, "later: what the earlier one grew to");
        assert_eq!(starting_prebuffer(300, 900, 600), 600, "never above the maximum");
        assert_eq!(starting_prebuffer(400, 300, 600), 400, "never below the configured value");
        assert_eq!(starting_prebuffer(200, 500, 200), 200, "max = configured: a fixed prebuffer");
    }

    #[test]
    fn samples_in_both_orders() {
        let mut v = Vec::new();
        put_samples(&mut v, &[0x0102, -2], Order::Big);
        assert_eq!(v, [0x01, 0x02, 0xff, 0xfe]);
        assert_eq!(get_samples(&v, Order::Big), [0x0102, -2]);
        v.clear();
        put_samples(&mut v, &[0x0102], Order::Little);
        assert_eq!(v, [0x02, 0x01]);
        assert_eq!(to_stereo(&[1, 2]), [1, 1, 2, 2]);
    }

    #[test]
    fn packets_fit_the_radio_and_count_frames() {
        let mut s = PcmSender::new(100, 2, 48000, Order::Big, 0x1234_5678);
        assert_eq!(s.frames, 352);
        let ts0 = s.ts;
        let seq0 = s.seq;
        let pk = s.packets(&vec![7i16; 1024 * 2]);
        assert_eq!(pk.len(), 3);
        assert!(pk.iter().all(|p| p.len() <= RTP_HEADER + MAX_PAYLOAD));
        assert_eq!(pk[0].len(), RTP_HEADER + 352 * 4);
        assert_eq!(&pk[0][..2], &[0x80, 100]);
        assert_eq!(u16::from_be_bytes([pk[2][2], pk[2][3]]), seq0.wrapping_add(2));
        assert_eq!(u32::from_be_bytes([pk[1][4], pk[1][5], pk[1][6], pk[1][7]]), ts0.wrapping_add(352));
        assert_eq!(s.ts, ts0.wrapping_add(1024));
        let v = PcmSender::new(100, 1, 16000, Order::Big, 1);
        assert_eq!(v.frames, 320, "20 ms at 16 kHz");
        let m = PcmSender::new(101, 2, 48000, Order::Big, 1);
        assert!(m.frames * 4 <= MAX_PAYLOAD);
    }

    /// Only whole 20 ms frames reach Opus, whatever size the radio's packets have (the Desay finding above).
    #[test]
    fn mic_frames_are_always_whole_20_ms() {
        assert_eq!(mic_frame(16000), 320);
        assert_eq!(mic_frame(24000), 480);
        assert_eq!(mic_frame(48000), 960);
        let mut f = MicFramer::new(mic_frame(16000));
        let mut frames = Vec::new();
        let mut next = 0i16;
        for chunk in [80usize, 80, 100, 7, 320, 640, 1, 33] {
            let s: Vec<i16> = (0..chunk).map(|_| {
                next = next.wrapping_add(1);
                next
            }).collect();
            frames.extend(f.push(&s));
        }
        assert_eq!(frames.len(), (80 + 80 + 100 + 7 + 320 + 640 + 1 + 33) / 320);
        assert!(frames.iter().all(|x| x.len() == 320));
        let all: Vec<i16> = frames.concat();
        assert!(all.iter().enumerate().all(|(i, v)| *v == i as i16 + 1), "in order, nothing lost or repeated");
        assert!(f.push(&[0; 5]).is_empty(), "a short rest waits");
    }

    /// The lock-up seen on the radio: one timestamp step of +512 (not a whole AAC unit). Without the realign every
    /// slot plays silence and then drops the unit as late, for good. The loop's pick realigns to the front and every
    /// later unit decodes; a backward off-grid step realigns too; a plain lost unit still gives one silent slot.
    fn play(j: &mut Jitter, next: &mut Option<i64>, slots: usize) -> (usize, usize, usize) {
        let (mut got, mut silent, mut moved) = (0, 0, 0);
        for _ in 0..slots {
            let Some((want, m)) = pick_want(*next, j.front_ts(), 1024, 44100) else { break };
            if m != Moved::No {
                moved += 1;
            }
            match j.take(want) {
                Some(Some(_)) => got += 1,
                Some(None) => silent += 1,
                None => break,
            }
            *next = Some(want + 1024);
        }
        (got, silent, moved)
    }

    #[test]
    fn off_grid_step_realigns() {
        // +512 step after unit 3: units 4.. sit half a unit off the grid
        let mut j = Jitter::default();
        for i in 0..4u32 {
            j.push(i * 1024, vec![i as u8], 200);
        }
        for i in 4..40u32 {
            j.push(i * 1024 + 512, vec![i as u8], 200);
        }
        let mut next = None;
        let (got, silent, moved) = play(&mut j, &mut next, 40);
        assert_eq!((got, silent, moved), (40, 0, 1), "every unit decoded, one realign");
        // the same without the off-grid realign locks up: shown for the record
        let mut j = Jitter::default();
        for i in 0..4u32 {
            j.push(i * 1024, vec![0], 200);
        }
        for i in 4..40u32 {
            j.push(i * 1024 + 512, vec![0], 200);
        }
        let (mut want, mut dec) = (0i64, 0);
        for _ in 0..36 {
            if let Some(Some(_)) = j.take(want) {
                dec += 1;
            }
            want += 1024;
        }
        assert_eq!(dec, 4, "old rule: only the units before the step decode");
        // a backward off-grid step (-300): realigned too
        let mut j = Jitter::default();
        for i in 0..4u32 {
            j.push(10_000 + i * 1024, vec![0], 200);
        }
        for i in 4..20u32 {
            j.push(10_000 + i * 1024 - 300, vec![0], 200);
        }
        let mut next = None;
        let (got, silent, moved) = play(&mut j, &mut next, 20);
        assert_eq!((got, silent, moved), (20, 0, 1));
        // a plain lost unit (on the grid): one silent slot, no realign
        let mut j = Jitter::default();
        for i in [0u32, 1, 2, 4, 5] {
            j.push(i * 1024, vec![0], 200);
        }
        let mut next = None;
        assert_eq!(play(&mut j, &mut next, 6), (5, 1, 0));
        // a hole of more than 1 s: continue from the front
        assert_eq!(pick_want(Some(0), Some(50_000), 1024, 44100), Some((50_000, Moved::Hole)));
        assert_eq!(pick_want(Some(0), Some(512), 1024, 44100), Some((512, Moved::OffGrid(512))));
        assert_eq!(pick_want(Some(2048), Some(2048 - 300), 1024, 44100), Some((1748, Moved::OffGrid(-300))));
        assert_eq!(pick_want(Some(0), Some(3072), 1024, 44100), Some((0, Moved::No)));
        assert_eq!(pick_want(None, Some(7), 1024, 44100), Some((7, Moved::No)));
        assert_eq!(pick_want(None, None, 1024, 44100), None);
        assert_eq!(pick_want(Some(5), None, 1024, 44100), Some((5, Moved::No)));
        // a stale unit of the old grid more than one unit behind: no step back (take drops it as late)
        assert_eq!(pick_want(Some(10_000), Some(10_000 - 1324), 1024, 44100), Some((10_000, Moved::No)));
        let mut j = Jitter::default();
        j.push(10_000 - 1324, vec![0], 200);
        for i in 0..5u32 {
            j.push(10_000 + i * 1024, vec![0], 200);
        }
        let mut next = Some(10_000);
        assert_eq!(play(&mut j, &mut next, 5), (5, 0, 0), "stale unit dropped, the grid kept");
    }

    #[test]
    fn jitter_orders_drops_late_and_marks_holes() {
        let mut j = Jitter::default();
        j.push(1024, vec![2], 100);
        j.push(0, vec![1], 100);
        j.push(3072, vec![4], 100);
        assert_eq!(j.push(1024, vec![9], 100), 0, "duplicate dropped");
        assert_eq!(j.len(), 3);
        assert_eq!(j.take(0), Some(Some(vec![1])));
        assert_eq!(j.take(1024), Some(Some(vec![2])));
        assert_eq!(j.take(2048), Some(None), "missing unit: play silence");
        assert_eq!(j.take(3072), Some(Some(vec![4])));
        assert_eq!(j.take(4096), None);
        // timestamps wrap past 2^32
        let mut w = Jitter::default();
        w.push(u32::MAX - 1023, vec![1], 100);
        w.push(0, vec![2], 100);
        let a = w.front_ts().unwrap();
        assert_eq!(w.take(a), Some(Some(vec![1])));
        assert_eq!(w.take(a + 1024), Some(Some(vec![2])));
        // overflow keeps the newest
        let mut o = Jitter::default();
        for i in 0..10u32 {
            o.push(i * 1024, vec![i as u8], 8);
        }
        assert_eq!((o.len(), o.front_ts()), (8, Some(2048)));
        // late units are dropped
        assert_eq!(o.take(5 * 1024), Some(Some(vec![5])));
    }

    /// (measurement) The real 102 media path (`spawn_media`) over loopback: sealed AAC-LC units from
    /// tests/sim/audio fed like the iPhone (1 s ahead, then in real time), PCM received as the radio would. Prints the
    /// `a102-pcm` thread's CPU per PCM packet (decode and the rest), its wakes, and (with the test-only LD_PRELOAD
    /// counter wcpshim.so, if loaded) its clock reads, sleeps, sends and allocations per packet; a hash of the first
    /// 1000 PCM packets (header + samples: the same hash = the same bytes on the wire) and the pacing of the arrivals.
    /// `A102_BENCH_SECS` (default 12), `A102_WAKE=fixed|paced`. Counting shim and runner: build/cpu-bench/ (private,
/// not in the repository). Run alone:
    /// `cargo test --release --features codecs -- --ignored --nocapture a102_pcm_bench`
    #[cfg(feature = "codecs")]
    #[test]
    #[ignore]
    fn a102_pcm_bench() {
        use super::super::audio::{Codec, Format};
        use super::super::keys::seal_audio;
        use super::super::media::Stats;
        use std::net::UdpSocket;
        let secs: u64 = std::env::var("A102_BENCH_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(12).max(6);
        let b = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/sim/audio/tone-aaclc-48k-stereo.au")).unwrap();
        let (mut aus, mut i) = (Vec::new(), 0);
        while i + 2 <= b.len() {
            let n = u16::from_be_bytes([b[i], b[i + 1]]) as usize;
            aus.push(b[i + 2..i + 2 + n].to_vec());
            i += 2 + n;
        }
        let key = [7u8; 32];
        let lo = "127.0.0.1:0";
        let (data, control, out, radio) = (UdpSocket::bind(lo).unwrap(), UdpSocket::bind(lo).unwrap(), UdpSocket::bind(lo).unwrap(), UdpSocket::bind(lo).unwrap());
        let data_at = data.local_addr().unwrap();
        let sink: Sink = Arc::new(Mutex::new(Some(radio.local_addr().unwrap())));
        let alive = Alive { session: Arc::new(AtomicBool::new(true)), stream: Arc::new(AtomicBool::new(true)) };
        let stats = Arc::new(Stats::default());
        let spec = MediaSpec { fmt: Format { codec: Codec::AacLc, rate: 48000, channels: 2, bits: 16 }, spf: 1024, order: Order::Big, prebuffer_ms: 500, prebuffer_max_ms: 800, restart_lead_ms: 150, pcm_paced: std::env::var("A102_WAKE").map_or(true, |v| v != "fixed"), aac_fixed: false, scid: 0x1234_5678_9abc, flush: Arc::new(AtomicBool::new(false)) };
        let t0 = Instant::now();
        spawn_media(data, control, out, sink, key, spec, stats.clone(), alive.clone());
        // the iPhone: ~1 s ahead at once, then one unit per 1024 frames in real time
        let feed_alive = alive.clone();
        let feeder = std::thread::spawn(move || {
            let s = UdpSocket::bind(lo).unwrap();
            let mut k = 0u64;
            while feed_alive.on() {
                let due = t0 + Duration::from_nanos(k.saturating_sub(47) * 1024 * 1_000_000_000 / 48000);
                if let Some(w) = due.checked_duration_since(Instant::now()) {
                    std::thread::sleep(w);
                }
                let mut rtp = vec![0x80, 96];
                rtp.extend_from_slice(&(k as u16).to_be_bytes());
                rtp.extend_from_slice(&((k * 1024) as u32).to_be_bytes());
                rtp.extend_from_slice(&0x0bad_cafeu32.to_be_bytes());
                rtp.extend_from_slice(&aus[k as usize % aus.len()]);
                let _ = s.send_to(&seal_audio(&key, &rtp, k).unwrap(), data_at);
                k += 1;
            }
        });
        // the radio: every packet's arrival and bytes
        let _ = radio.set_read_timeout(Some(Duration::from_millis(200)));
        let rx_alive = alive.clone();
        let rx = std::thread::spawn(move || {
            let mut got: Vec<(Instant, Vec<u8>)> = Vec::new();
            let mut b = [0u8; 2048];
            while rx_alive.on() {
                if let Ok(n) = radio.recv(&mut b) {
                    got.push((Instant::now(), b[..n].to_vec()));
                }
            }
            got
        });
        fn tid_of(name: &str) -> Option<String> {
            std::fs::read_dir("/proc/self/task").ok()?.flatten().find_map(|e| {
                let c = std::fs::read_to_string(e.path().join("comm")).ok()?;
                (c.trim() == name).then(|| e.file_name().to_string_lossy().into_owned())
            })
        }
        fn shim(name: &str) -> Option<u64> {
            let c = std::ffi::CString::new(name).ok()?;
            let p = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c.as_ptr()) } as *const u64;
            (!p.is_null()).then(|| unsafe { std::ptr::read_volatile(p) })
        }
        #[derive(Clone, Copy, Debug)]
        struct Snap { run_ns: u64, vol: u64, invol: u64, dec_ns: u64, dec: u64, pcm: u64, clock: Option<u64>, sleep: Option<u64>, send: Option<u64>, alloc: Option<u64>, at: Instant }
        let snap = |tid: &str| {
            let sched = std::fs::read_to_string(format!("/proc/self/task/{tid}/schedstat")).unwrap_or_default();
            let st = std::fs::read_to_string(format!("/proc/self/task/{tid}/status")).unwrap_or_default();
            let g = |k: &str| st.lines().find_map(|l| l.strip_prefix(k)).and_then(|v| v.trim().parse().ok()).unwrap_or(0);
            Snap {
                run_ns: sched.split_whitespace().next().and_then(|v| v.parse().ok()).unwrap_or(0),
                vol: g("voluntary_ctxt_switches:"),
                invol: g("nonvoluntary_ctxt_switches:"),
                dec_ns: stats.dec_ns.load(Ordering::Relaxed),
                dec: stats.dec_pkts.load(Ordering::Relaxed),
                pcm: stats.pcm_out.load(Ordering::Relaxed),
                clock: shim("wcpshim_clock"),
                sleep: shim("wcpshim_sleep"),
                send: shim("wcpshim_send"),
                alloc: shim("wcpshim_alloc"),
                at: Instant::now(),
            }
        };
        std::thread::sleep(Duration::from_secs(3)); // prebuffer, start, steady
        let tid = tid_of("a102-pcm").expect("a102-pcm thread");
        let a = snap(&tid);
        std::thread::sleep(Duration::from_secs(secs - 3));
        let z = snap(&tid);
        alive.stream.store(false, Ordering::Relaxed);
        let got = rx.join().unwrap();
        feeder.join().unwrap();
        let pk = (z.pcm - a.pcm).max(1) as f64;
        let wall = z.at.duration_since(a.at).as_secs_f64();
        let per = |x: Option<u64>, y: Option<u64>| match (x, y) { (Some(x), Some(y)) => format!("{:.2}", (y - x) as f64 / pk), _ => "n/a (no wcpshim.so)".into() };
        let dec_ns = z.dec_ns - a.dec_ns;
        println!("a102_pcm_bench: {} PCM packets in {wall:.2} s ({:.1}/s), {} AAC units decoded", z.pcm - a.pcm, pk / wall, z.dec - a.dec);
        println!("a102_pcm_bench: CPU {:.1} us per PCM packet (decode {:.1}, rest {:.1}); {:.3} % of this core", (z.run_ns - a.run_ns) as f64 / pk / 1e3, dec_ns as f64 / pk / 1e3, (z.run_ns - a.run_ns - dec_ns.min(z.run_ns - a.run_ns)) as f64 / pk / 1e3, (z.run_ns - a.run_ns) as f64 / wall / 1e7);
        println!("a102_pcm_bench: wakes {:.1}/s (voluntary switches; {} involuntary); per PCM packet: clock reads {}, sleeps {}, sends {}, allocations {}", (z.vol - a.vol) as f64 / wall, z.invol - a.invol, per(a.clock, z.clock), per(a.sleep, z.sleep), per(a.send, z.send), per(a.alloc, z.alloc));
        // the wire: sizes, sequence, timestamps, the bytes of the first 1000 packets, the pacing
        assert!(got.len() > 1000, "only {} packets", got.len());
        assert_eq!(stats.underruns.load(Ordering::Relaxed), 0, "underrun: the comparison needs a clean run");
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for (_, p) in &got[..1000] {
            assert_eq!(p.len(), RTP_HEADER + 352 * 4);
            for x in p {
                h = (h ^ *x as u64).wrapping_mul(0x100_0000_01b3);
            }
        }
        for w in got.windows(2) {
            let (s0, s1) = (u16::from_be_bytes([w[0].1[2], w[0].1[3]]), u16::from_be_bytes([w[1].1[2], w[1].1[3]]));
            let (t0, t1) = (u32::from_be_bytes(w[0].1[4..8].try_into().unwrap()), u32::from_be_bytes(w[1].1[4..8].try_into().unwrap()));
            assert_eq!((s1, t1), (s0.wrapping_add(1), t0.wrapping_add(352)));
        }
        let first = got[0].0;
        let offs: Vec<f64> = got.iter().enumerate().map(|(k, (t, _))| t.duration_since(first).as_secs_f64() * 1e3 - k as f64 * 352.0 * 1e3 / 48000.0).collect();
        let gaps: Vec<f64> = got.windows(2).map(|w| w[1].0.duration_since(w[0].0).as_secs_f64() * 1e3).collect();
        let mean = offs.iter().sum::<f64>() / offs.len() as f64;
        let (lo_, hi_) = offs.iter().fold((f64::MAX, f64::MIN), |(l, h), x| (l.min(*x), h.max(*x)));
        let gmax = gaps.iter().cloned().fold(0.0, f64::max);
        let rate = (got.len() - 1) as f64 * 352.0 / got.last().unwrap().0.duration_since(first).as_secs_f64();
        println!("a102_pcm_bench: wire hash (first 1000 packets) {h:016x}; {} packets of {} bytes; arrival vs the ideal 7.333 ms grid (from the first): mean {mean:+.2} ms, range {lo_:+.2}..{hi_:+.2} ms; longest gap {gmax:.2} ms; {rate:.0} frames/s", got.len(), RTP_HEADER + 352 * 4);
    }
}
