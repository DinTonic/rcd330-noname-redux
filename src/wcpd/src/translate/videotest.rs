//! Parked-only picture test (docs/carplay-video.md, "Picture test"): plays up to three H.264 clips from the SD card on
//! the radio's screen stream (type 110) during a wireless session, then gives the stream back to the iPhone.
//!
//! PARKED CAR ONLY: nothing here knows the car's speed. This is no video feature and has no speed lock.
//!
//! - run.sh leaves a request in RAM (`WCP_VIDEOCLIPS`) when a card with `wcp-videoclips` goes in while a session runs
//!   (the file renamed first); it is deleted before anything starts and is only good for `REQUEST_MAX`.
//! - Every clip is read and checked before the radio is touched.
//! - carplayd takes the picture size when the decoder starts, once per stream: each clip gets a stream of its own
//!   (TEARDOWN + SETUP of 110 on the radio side; the iPhone is not told).
//! - The screen thread (media.rs) keeps opening the iPhone's frames meanwhile (their cipher counts frames).
//! - Back: a new stream, the iPhone's saved configuration, then a keyframe. carplayd asks for one itself
//!   (`forceKeyFrame`, relayed by events.rs) once it has refused `REFUSED_ASK` frames.
use super::keys::RadioScreen;
use super::plist::{self, Value};
use super::rtsp::Msg;
use super::{log, media, skipenc, Conn, PLIST};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const CLIPS: [&str; 3] = ["wcp-clip1.h264", "wcp-clip2.h264", "wcp-clip3.h264"];
const FPS: u32 = 30;
const FILE_MAX: u64 = 6 << 20;
const FRAMES_MAX: usize = 450;
const FRAME_MAX: usize = 512 << 10;
const WIDTH_MAX: u32 = 1280;
const HEIGHT_MAX: u32 = 720;
/// The request's age (uptime) at which it is dropped: a later drive must not find it.
const REQUEST_MAX: f64 = 60.0;
/// The iPhone's own picture runs this long first.
const SETTLE: Duration = Duration::from_secs(5);
const LOAD_MAX: Duration = Duration::from_secs(20);
const WRITE_MAX: Duration = Duration::from_secs(2);
const CALL_MAX: Duration = Duration::from_secs(5);
/// The last picture stays this long.
const LINGER: Duration = Duration::from_millis(700);
/// A clip may take this much longer than its own length.
const SLACK: Duration = Duration::from_secs(8);
const KEY_ASK: Duration = Duration::from_secs(3);
const KEY_MAX: Duration = Duration::from_secs(12);
const REFUSED_ASK: usize = 16;
/// Between a TEARDOWN's answer and the next SETUP (an iPhone never leaves less).
const GAP: Duration = Duration::from_millis(600);

// ---------- the clip file ----------

#[derive(Debug)]
pub struct Clip {
    pub width: u32,
    pub height: u32,
    pub profile: u8,
    pub b_frames: usize,
    pub avcc: Vec<u8>,
    /// one per picture, in file order: (keyframe, NAL units with 4-byte lengths)
    pub frames: Vec<(bool, Vec<u8>)>,
}

/// Bits of a NAL unit's payload, emulation prevention bytes left out.
struct Bits<'a> {
    b: &'a [u8],
    at: usize,
    zeros: u8,
    cur: u8,
    left: u8,
}

impl<'a> Bits<'a> {
    fn new(b: &'a [u8]) -> Bits<'a> {
        Bits { b, at: 0, zeros: 0, cur: 0, left: 0 }
    }
    fn bit(&mut self) -> Option<u32> {
        if self.left == 0 {
            let mut v = *self.b.get(self.at)?;
            self.at += 1;
            if self.zeros >= 2 && v == 3 {
                self.zeros = 0;
                v = *self.b.get(self.at)?;
                self.at += 1;
            }
            self.zeros = if v == 0 { self.zeros + 1 } else { 0 };
            self.cur = v;
            self.left = 8;
        }
        self.left -= 1;
        Some((self.cur >> self.left & 1) as u32)
    }
    fn bits(&mut self, n: u32) -> Option<u32> {
        (0..n).try_fold(0u32, |a, _| Some(a << 1 | self.bit()?))
    }
    fn ue(&mut self) -> Option<u32> {
        let mut n = 0;
        while self.bit()? == 0 {
            n += 1;
            if n > 31 {
                return None;
            }
        }
        Some(((1u64 << n) - 1) as u32 + self.bits(n)?)
    }
}

/// (width, height) of a sequence parameter set (with its NAL byte); only what the radio's decoder is given anyway:
/// 8-bit 4:2:0, frames only.
fn sps_size(sps: &[u8]) -> Result<(u32, u32), String> {
    fn go(sps: &[u8]) -> Option<Result<(u32, u32), String>> {
        let mut b = Bits::new(sps.get(1..)?);
        let profile = b.bits(8)?;
        b.bits(16)?;
        b.ue()?;
        if [100, 110, 122, 244, 44, 83, 86, 118, 128].contains(&profile) {
            if (b.ue()?, b.ue()?, b.ue()?) != (1, 0, 0) {
                return Some(Err("not 8-bit 4:2:0".into()));
            }
            b.bit()?;
            if b.bit()? == 1 {
                return Some(Err("own scaling lists".into()));
            }
        }
        b.ue()?;
        match b.ue()? {
            0 => {
                b.ue()?;
            }
            1 => {
                b.bit()?;
                b.ue()?;
                b.ue()?;
                let n = b.ue()?;
                if n > 255 {
                    return None;
                }
                for _ in 0..n {
                    b.ue()?;
                }
            }
            2 => {}
            _ => return None,
        }
        b.ue()?;
        b.bit()?;
        let (w, h) = (b.ue()?, b.ue()?);
        if w >= 512 || h >= 512 {
            return Some(Err("too large".into()));
        }
        if b.bit()? == 0 {
            return Some(Err("interlaced".into()));
        }
        b.bit()?;
        let (w, h) = ((w + 1) * 16, (h + 1) * 16);
        let crop = if b.bit()? == 1 { [b.ue()?, b.ue()?, b.ue()?, b.ue()?] } else { [0; 4] };
        let cut = |a: u32, b: u32| a.checked_add(b)?.checked_mul(2);
        Some(match (cut(crop[0], crop[1]).and_then(|c| w.checked_sub(c)), cut(crop[2], crop[3]).and_then(|c| h.checked_sub(c))) {
            (Some(w), Some(h)) => Ok((w, h)),
            _ => Err("bad cropping".into()),
        })
    }
    go(sps).unwrap_or_else(|| Err("damaged".into())).map_err(|e| format!("sequence parameter set: {e}"))
}

/// The NAL units of an Annex B stream.
fn nals(b: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= b.len() {
        if b[i..i + 3] == [0, 0, 1] {
            starts.push(i);
            i += 3;
        } else {
            i += 1;
        }
    }
    let ends = starts.iter().skip(1).copied().chain([b.len()]);
    starts.iter().zip(ends).map(|(s, e)| {
        let n = &b[s + 3..e];
        &n[..n.iter().rposition(|x| *x != 0).map_or(0, |p| p + 1)]
    }).filter(|n| !n.is_empty()).collect()
}

pub fn parse(file: &[u8]) -> Result<Clip, String> {
    let (mut sps, mut pps): (Option<&[u8]>, Option<&[u8]>) = (None, None);
    let mut frames: Vec<(bool, Vec<u8>)> = Vec::new();
    let mut b_frames = 0;
    let one = |have: &mut Option<&[u8]>, n, what: &str| match have {
        Some(h) if *h != n => Err(format!("more than one {what} parameter set")),
        _ => Ok(()),
    };
    for n in nals(file) {
        match n[0] & 0x1f {
            7 => {
                one(&mut sps, n, "sequence")?;
                sps = Some(n);
            }
            8 => {
                one(&mut pps, n, "picture")?;
                pps = Some(n);
            }
            t @ (1 | 5) => {
                let mut b = Bits::new(&n[1..]);
                let (Some(first), Some(kind)) = (b.ue(), b.ue()) else { return Err(format!("picture {}: damaged slice", frames.len() + 1)) };
                if first == 0 {
                    if frames.len() == FRAMES_MAX {
                        return Err(format!("more than {FRAMES_MAX} pictures"));
                    }
                    frames.push((t == 5, Vec::with_capacity(n.len() + 4)));
                    b_frames += (kind % 5 == 1) as usize;
                }
                let Some((_, f)) = frames.last_mut() else { return Err("starts in the middle of a picture".into()) };
                if f.len() + 4 + n.len() > FRAME_MAX {
                    return Err(format!("a picture over {} KiB", FRAME_MAX >> 10));
                }
                f.extend_from_slice(&(n.len() as u32).to_be_bytes());
                f.extend_from_slice(n);
            }
            2..=4 => return Err("data partitioning".into()),
            _ => {}
        }
    }
    let (Some(sps), Some(pps)) = (sps, pps) else { return Err("no H.264 parameter sets (raw Annex B .h264 wanted)".into()) };
    if !frames.first().is_some_and(|f| f.0) {
        return Err("does not start with a keyframe".into());
    }
    let (width, height) = sps_size(sps)?;
    if width > WIDTH_MAX || height > HEIGHT_MAX || width < 64 || height < 64 {
        return Err(format!("{width}x{height}: outside 64x64 to {WIDTH_MAX}x{HEIGHT_MAX}"));
    }
    if sps.len() > 256 || pps.len() > 256 {
        return Err("parameter sets too long".into());
    }
    // avcC: 4-byte NAL lengths (carplayd writes start codes over them), one SPS, one PPS
    let mut avcc = vec![1, sps[1], sps[2], sps[3], 0xff, 0xe1];
    for (p, count) in [(sps, None), (pps, Some(1u8))] {
        avcc.extend(count);
        avcc.extend_from_slice(&(p.len() as u16).to_be_bytes());
        avcc.extend_from_slice(p);
    }
    Ok(Clip { width, height, profile: sps[1], b_frames, avcc, frames })
}

fn load(p: &Path) -> Result<Clip, String> {
    let f = std::fs::File::open(p).map_err(|e| e.to_string())?;
    let m = f.metadata().map_err(|e| e.to_string())?;
    if !m.is_file() || m.len() > FILE_MAX {
        return Err(format!("not a file of at most {} MiB", FILE_MAX >> 20));
    }
    let mut b = Vec::with_capacity(m.len() as usize);
    f.take(FILE_MAX).read_to_end(&mut b).map_err(|e| e.to_string())?;
    parse(&b)
}

/// A keyframe among NAL units with 4-byte lengths.
fn has_idr(mut b: &[u8]) -> bool {
    while let Some((l, rest)) = b.split_first_chunk::<4>() {
        let n = u32::from_be_bytes(*l) as usize;
        if rest.first().is_some_and(|x| x & 0x1f == 5) {
            return true;
        }
        let Some(r) = rest.get(n..) else { return false };
        b = r;
    }
    false
}

// ---------- the screen stream, shared with the screen thread ----------

/// A radio screen connection with its cipher state.
pub struct Feed {
    pub car: TcpStream,
    pub rs: RadioScreen,
    pub plain: bool,
}

impl Feed {
    /// One message: `hdr` with its size set, `body` in the stream's cipher if it is video.
    fn send(&mut self, hdr: &[u8; 128], body: &[u8]) -> std::io::Result<()> {
        let mut m = Vec::with_capacity(128 + body.len());
        m.extend_from_slice(hdr);
        m[..4].copy_from_slice(&(body.len() as u32).to_le_bytes());
        m.extend_from_slice(body);
        if hdr[4] == 0 && !self.plain {
            self.rs.apply(&mut m[128..]);
        }
        self.car.write_all(&m)
    }

    /// Video frames with nothing to show (an access unit delimiter): before a keyframe carplayd refuses them, and
    /// asks the iPhone for a keyframe.
    fn ask_key(&mut self, time: u64) -> std::io::Result<()> {
        let mut h = [0u8; 128];
        h[8..16].copy_from_slice(&time.to_le_bytes());
        (0..REFUSED_ASK).try_for_each(|_| self.send(&h, &[0, 0, 0, 2, 9, 0xf0]))
    }
}

const LIVE: u8 = 0;
/// the iPhone's frames are opened and dropped
const HELD: u8 = 1;
/// back on the iPhone's frames, no keyframe seen yet
const WAIT_KEY: u8 = 2;

pub enum Step {
    Drop,
    Send,
    /// from this frame on, to this connection
    Switch(Feed),
}

/// Between the screen thread and the test. A normal session only saves the configuration message in it.
#[derive(Default)]
pub struct Tap {
    mode: AtomicU8,
    /// the last video frame's time field, as it came
    time: AtomicU64,
    config: Mutex<Option<Vec<u8>>>,
    back: Mutex<Option<Feed>>,
    /// the screen thread's connection to the radio, to close it before the TEARDOWN
    car: Mutex<Option<TcpStream>>,
}

impl Tap {
    pub fn busy(&self) -> bool {
        self.mode.load(Ordering::Acquire) != LIVE
    }
    pub fn held(&self) -> bool {
        self.mode.load(Ordering::Acquire) == HELD
    }
    /// Every message from the iPhone, header and body as they came.
    pub fn note(&self, m: &[u8]) {
        match m[4] {
            0 => self.time.store(u64::from_le_bytes(m[8..16].try_into().unwrap()), Ordering::Relaxed),
            1 if m.len() <= 4096 => *self.config.lock().unwrap_or_else(|e| e.into_inner()) = Some(m.to_vec()),
            _ => {}
        }
    }
    /// While `busy`: what to do with this opened message.
    pub fn step(&self, m: &[u8]) -> Step {
        let mut r = Step::Send;
        if self.held() {
            match self.back.lock().unwrap_or_else(|e| e.into_inner()).take() {
                Some(f) => {
                    self.mode.store(WAIT_KEY, Ordering::Release);
                    r = Step::Switch(f);
                }
                None => return Step::Drop,
            }
        }
        if m[4] == 0 && has_idr(&m[128..]) {
            self.mode.store(LIVE, Ordering::Release);
        }
        r
    }
    pub fn set_car(&self, car: &TcpStream) {
        *self.car.lock().unwrap_or_else(|e| e.into_inner()) = car.try_clone().ok();
    }
    fn config(&self) -> Option<Vec<u8>> {
        self.config.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// The running 110 stream of a session.
pub struct ScreenRun {
    /// its SETUP entry as the radio got it
    pub entry: Value,
    pub tap: Arc<Tap>,
    pub since: Instant,
}

impl ScreenRun {
    pub fn new(entry: Value) -> ScreenRun {
        ScreenRun { entry, tap: Arc::default(), since: Instant::now() }
    }
}

// ---------- playing one clip ----------

#[derive(Default, Debug)]
struct Outcome {
    sent: usize,
    took: Duration,
    write_sum: Duration,
    write_max: Duration,
    late_max: Duration,
    back: usize,
    back_first: String,
    err: Option<String>,
}

/// The iPhone's time field (32.32 seconds) moved on by `d`.
fn later(t: u64, d: Duration) -> u64 {
    t.wrapping_add((d.as_nanos() << 32).div_euclid(1_000_000_000) as u64)
}

/// The clip's configuration message: the iPhone's own header with the clip's size (little-endian floats at 16 and 20).
fn config_header(phone: &[u8], c: &Clip) -> [u8; 128] {
    let mut h = [0u8; 128];
    h.copy_from_slice(&phone[..128]);
    h[16..20].copy_from_slice(&(c.width as f32).to_le_bytes());
    h[20..24].copy_from_slice(&(c.height as f32).to_le_bytes());
    h
}

/// What carplayd sent back, without waiting. Err: it closed the connection.
fn drain(s: &TcpStream, o: &mut Outcome) -> Result<(), String> {
    use std::os::fd::AsRawFd;
    let mut b = [0u8; 1024];
    // SAFETY: recv writes at most b.len() bytes into b
    let n = unsafe { libc::recv(s.as_raw_fd(), b.as_mut_ptr() as *mut libc::c_void, b.len(), libc::MSG_DONTWAIT) };
    match n {
        0 => Err("carplayd closed the screen connection".into()),
        n if n > 0 => {
            if o.back == 0 {
                o.back_first = b[..n.min(16) as usize].iter().map(|x| format!("{x:02x}")).collect();
            }
            o.back += n as usize;
            Ok(())
        }
        _ => match std::io::Error::last_os_error() {
            e if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::Interrupted => Ok(()),
            e => Err(format!("screen connection: {e}")),
        },
    }
}

fn play(c: &Clip, feed: &mut Feed, phone_config: &[u8], time: u64, go: &dyn Fn() -> bool) -> Outcome {
    let mut o = Outcome::default();
    let start = Instant::now();
    let deadline = start + Duration::from_secs(1) * c.frames.len() as u32 / FPS + SLACK;
    let mut run = || -> Result<(), String> {
        let mut conf = config_header(phone_config, c);
        conf[8..16].copy_from_slice(&time.to_le_bytes());
        feed.send(&conf, &c.avcc).map_err(|e| format!("configuration: {e}"))?;
        for (i, (key, body)) in c.frames.iter().enumerate() {
            let due = start + Duration::from_secs(1) * i as u32 / FPS;
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
            if !go() {
                return Err("stopped".into());
            }
            let t = Instant::now();
            if t > deadline {
                return Err("too slow".into());
            }
            o.late_max = o.late_max.max(t.saturating_duration_since(due));
            let mut h = [0u8; 128];
            h[6] = if *key { 0x10 } else { 0 };
            h[8..16].copy_from_slice(&later(time, due - start).to_le_bytes());
            feed.send(&h, body).map_err(|e| format!("frame {}: {e}", i + 1))?;
            let w = t.elapsed();
            o.write_sum += w;
            o.write_max = o.write_max.max(w);
            o.sent += 1;
            drain(&feed.car, &mut o)?;
        }
        std::thread::sleep(LINGER);
        drain(&feed.car, &mut o)
    };
    let r = run();
    o.err = r.err();
    o.took = start.elapsed();
    o
}

// ---------- the test, on the control thread ----------

type Slot<T> = Arc<Mutex<Option<T>>>;

enum Stage {
    Load(Instant, Slot<Vec<(usize, Clip)>>),
    Play(Instant, usize, Slot<Outcome>),
    Back { since: Instant, asked: Instant },
}

pub struct Run {
    stage: Stage,
    clips: std::vec::IntoIter<(usize, Clip)>,
    stop: Arc<AtomicBool>,
    /// streams set up so far: each gets a connection id (and so a key) of its own
    streams: i64,
    /// the running clip's connection
    car: Option<TcpStream>,
}

impl Run {
    fn end_clip(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(c) = self.car.take() {
            let _ = c.shutdown(std::net::Shutdown::Both);
        }
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.end_clip();
    }
}

enum Fail {
    /// the control connection to the radio is no longer in step: end the session
    Link(String),
    Step(String),
}

/// The request in RAM (`up=` the uptime it was made at, `dir=` the card), deleted. None: none, or not usable.
fn request() -> Option<PathBuf> {
    static FILE: OnceLock<Option<PathBuf>> = OnceLock::new();
    static BROKEN: AtomicBool = AtomicBool::new(false);
    let f = FILE.get_or_init(|| std::env::var_os("WCP_VIDEOCLIPS").filter(|v| !v.is_empty()).map(PathBuf::from)).as_ref()?;
    if BROKEN.load(Ordering::Relaxed) || !f.is_file() {
        return None;
    }
    let text = std::fs::read_to_string(f).unwrap_or_default();
    if std::fs::remove_file(f).is_err() || f.exists() {
        BROKEN.store(true, Ordering::Relaxed);
        log("video test: the request cannot be deleted: not started");
        return None;
    }
    let up = std::fs::read_to_string("/proc/uptime").unwrap_or_default();
    let r = parse_request(&text, up.split_whitespace().next().and_then(|v| v.parse().ok()));
    if let Err(e) = &r {
        log(&format!("video test: not started: {e}"));
    }
    r.ok()
}

fn parse_request(text: &str, now: Option<f64>) -> Result<PathBuf, String> {
    let field = |k: &str| text.lines().find_map(|l| l.strip_prefix(k));
    let at: f64 = field("up=").and_then(|v| v.trim().parse().ok()).ok_or("bad request")?;
    let age = now.ok_or("no uptime")? - at;
    if !(0.0..=REQUEST_MAX).contains(&age) {
        return Err(format!("the request is {age:.0} s old (at most {REQUEST_MAX:.0})"));
    }
    field("dir=").filter(|d| d.starts_with('/')).map(PathBuf::from).ok_or("bad request".into())
}

impl Conn {
    /// After every request of the iPhone and every TICK. Some(why): the session must end.
    pub(super) fn videotest_step(&mut self) -> Option<String> {
        let s = self.sess.as_mut()?;
        let Some(mut run) = s.test.take() else {
            let sc = s.screen.as_ref()?;
            if s.torn_down || sc.since.elapsed() < SETTLE || sc.tap.time.load(Ordering::Relaxed) == 0 || sc.tap.config().is_none() {
                return None;
            }
            let dir = request()?;
            let profile = sc.tap.config().and_then(|c| c.get(129..132).map(|b| format!("{} {:02x} {}", b[0], b[1], b[2]))).unwrap_or_default();
            log(&format!("[{}] video test: PARKED CAR ONLY (it does not know the car's speed); reading the clips from {}; the iPhone's own H.264 profile, flags, level: {profile}", self.id, dir.display()));
            let slot: Slot<Vec<(usize, Clip)>> = Arc::default();
            let out = slot.clone();
            crate::thr::spawn("videotest-load", move || {
                let mut ok = Vec::new();
                for (i, name) in CLIPS.iter().enumerate() {
                    match load(&dir.join(name)) {
                        Ok(c) => ok.push((i, c)),
                        Err(e) => log(&format!("video test: {name} left out: {e}")),
                    }
                }
                *out.lock().unwrap_or_else(|e| e.into_inner()) = Some(ok);
            });
            s.test = Some(Run { stage: Stage::Load(Instant::now(), slot), clips: Vec::new().into_iter(), stop: Arc::default(), streams: 0, car: None });
            return None;
        };
        let id = self.id;
        // Some(ok): this stage is over
        let next = match &run.stage {
            Stage::Load(t, slot) => match slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
                Some(c) if c.is_empty() => {
                    log(&format!("[{id}] video test: no usable clip; the iPhone's picture was not touched"));
                    return None;
                }
                Some(c) => {
                    run.clips = c.into_iter();
                    Some(true)
                }
                None if t.elapsed() > LOAD_MAX => {
                    log(&format!("[{id}] video test: the card is too slow; the iPhone's picture was not touched"));
                    return None;
                }
                None => None,
            },
            Stage::Play(end, i, slot) => match slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
                Some(o) => {
                    let avg = o.write_sum.as_secs_f64() * 1e3 / o.sent.max(1) as f64;
                    log(&format!("[{id}] video test: {} end: {} frames sent in {:.1} s; write {avg:.1} ms on average, {:.1} ms at most; {:.0} ms late at most; carplayd sent back {} bytes{}{}; {}",
                        CLIPS[*i], o.sent, o.took.as_secs_f64(), o.write_max.as_secs_f64() * 1e3, o.late_max.as_secs_f64() * 1e3, o.back,
                        if o.back > 0 { ": " } else { "" }, o.back_first, o.err.as_deref().unwrap_or("no error")));
                    Some(o.err.is_none())
                }
                None if Instant::now() > *end => {
                    log(&format!("[{id}] video test: {} end: did not finish in time", CLIPS[*i]));
                    Some(false)
                }
                None => None,
            },
            Stage::Back { since, asked } => {
                let sc = s.screen.as_ref()?;
                if !sc.tap.busy() {
                    log(&format!("[{id}] video test: over; the iPhone's picture is back (keyframe {} ms after its stream)", since.elapsed().as_millis()));
                    return None;
                }
                if since.elapsed() > KEY_MAX {
                    return Some(format!("video test: no keyframe from the iPhone in {} s", KEY_MAX.as_secs()));
                }
                if asked.elapsed() >= KEY_ASK {
                    // nothing came since (a still screen): ask again. Once frames flow carplayd asks by itself
                    if let Some(f) = sc.tap.back.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                        if let Err(e) = f.ask_key(sc.tap.time.load(Ordering::Relaxed)) {
                            return Some(format!("video test: the iPhone's new screen stream failed ({e})"));
                        }
                    }
                    run.stage = Stage::Back { since: *since, asked: Instant::now() };
                }
                None
            }
        };
        let Some(ok) = next else {
            s.test = Some(run);
            return None;
        };
        let clip = if ok { run.clips.next() } else { None };
        let r = match clip {
            Some((i, c)) => match self.test_play(&mut run, i, c) {
                Err(Fail::Step(e)) => {
                    log(&format!("[{id}] video test: {}: {e}", CLIPS[i]));
                    self.test_back(&mut run)
                }
                r => r,
            },
            None => self.test_back(&mut run),
        };
        match r {
            Ok(()) => {
                self.sess.as_mut()?.test = Some(run);
                None
            }
            Err(Fail::Link(e) | Fail::Step(e)) => Some(format!("video test: {e}")),
        }
    }

    /// The iPhone starts or stops its screen stream itself: the test is over, nothing more is set up.
    pub(super) fn videotest_abort(&mut self, why: &str) {
        if let Some(s) = self.sess.as_mut() {
            s.screen = None;
            if s.test.take().is_some() {
                log(&format!("[{}] video test: stopped ({why})", self.id));
            }
        }
    }

    fn test_call(&mut self, method: &str, stream: Value) -> Result<Value, Fail> {
        let s = self.sess.as_mut().ok_or(Fail::Link("session gone".into()))?;
        let uri = if s.uri.is_empty() { "*".to_string() } else { s.uri.clone() };
        let body = plist::encode(&Value::dict(vec![("streams", Value::Array(vec![stream]))]));
        s.link.set_timeout(CALL_MAX);
        let r = s.link.call(Msg::request(method, &uri, vec![("Content-Type".into(), PLIST.into())], body));
        s.link.set_timeout(Duration::from_secs(15));
        let rep = r.map_err(|e| Fail::Link(format!("{method} to the radio failed ({e})")))?;
        if rep.status() != 200 {
            return Err(Fail::Step(format!("the radio answered {method} with {}", rep.status())));
        }
        Ok(plist::decode(&rep.body).unwrap_or(Value::dict(vec![])))
    }

    /// The radio's 110 stream set up anew, connected.
    fn test_stream(&mut self, run: &mut Run) -> Result<Feed, Fail> {
        let sc = self.sess.as_ref().and_then(|s| s.screen.as_ref()).ok_or(Fail::Step("no screen stream".into()))?;
        let mut entry = sc.entry.clone();
        sc.tap.mode.store(HELD, Ordering::Release);
        // the connection closes just before the TEARDOWN, as when the iPhone leaves (a frame being written gets out first)
        let car = sc.tap.car.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(c) = car {
            std::thread::sleep(Duration::from_millis(50));
            let _ = c.shutdown(std::net::Shutdown::Both);
        }
        run.end_clip();
        run.streams += 1;
        let scid = entry.get("streamConnectionID").and_then(Value::int).unwrap_or(0) ^ run.streams;
        entry.set("streamConnectionID", Value::Int(scid));
        self.test_call("TEARDOWN", Value::dict(vec![("type", Value::Int(110))]))?;
        std::thread::sleep(GAP);
        let nonce = skipenc::publish(scid as u64);
        let rv = self.test_call("SETUP", entry)?;
        let port = rv.get("streams").and_then(Value::array)
            .and_then(|l| l.iter().find(|e| e.get("type").and_then(Value::int) == Some(110)))
            .and_then(|e| e.get("dataPort")).and_then(Value::int)
            .ok_or(Fail::Step("the radio gave no screen port".into()))?;
        let s = self.sess.as_ref().ok_or(Fail::Link("session gone".into()))?;
        let car = TcpStream::connect_timeout(&SocketAddr::new(s.link.addr.ip(), port as u16), Duration::from_secs(3)).map_err(|e| Fail::Step(format!("screen port: {e}")))?;
        media::prepare_car(&car);
        car.set_write_timeout(Some(WRITE_MAX)).map_err(|e| Fail::Step(e.to_string()))?;
        let (plain, _) = skipenc::decide(scid as u64, nonce.as_deref());
        Ok(Feed { car, rs: RadioScreen::new(scid as u64), plain })
    }

    fn test_play(&mut self, run: &mut Run, i: usize, c: Clip) -> Result<(), Fail> {
        let mut feed = self.test_stream(run)?;
        let s = self.sess.as_ref().ok_or(Fail::Link("session gone".into()))?;
        let tap = &s.screen.as_ref().ok_or(Fail::Step("no screen stream".into()))?.tap;
        let config = tap.config().ok_or(Fail::Step("no configuration from the iPhone".into()))?;
        let time = tap.time.load(Ordering::Relaxed);
        log(&format!("[{}] video test: {} start: {}x{}, H.264 profile {}, {} frames at {FPS}/s, {} of them B-frames, {} KiB, {}",
            self.id, CLIPS[i], c.width, c.height, c.profile, c.frames.len(), c.b_frames,
            c.frames.iter().map(|f| f.1.len()).sum::<usize>() >> 10, if feed.plain { "sent plain" } else { "sent AES-CTR" }));
        let slot: Slot<Outcome> = Arc::default();
        run.stop = Arc::default();
        run.car = feed.car.try_clone().ok();
        let (out, stop, alive) = (slot.clone(), run.stop.clone(), s.alive.clone());
        let end = Instant::now() + Duration::from_secs(1) * c.frames.len() as u32 / FPS + SLACK + WRITE_MAX * 2;
        crate::thr::spawn("videotest", move || {
            let o = play(&c, &mut feed, &config, time, &|| alive.load(Ordering::Relaxed) && !stop.load(Ordering::Relaxed));
            *out.lock().unwrap_or_else(|e| e.into_inner()) = Some(o);
        });
        run.stage = Stage::Play(end, i, slot);
        Ok(())
    }

    fn test_back(&mut self, run: &mut Run) -> Result<(), Fail> {
        let mut feed = self.test_stream(run)?;
        let s = self.sess.as_ref().ok_or(Fail::Link("session gone".into()))?;
        let tap = &s.screen.as_ref().ok_or(Fail::Step("no screen stream".into()))?.tap;
        let config = tap.config().ok_or(Fail::Step("no configuration from the iPhone".into()))?;
        let mut h = [0u8; 128];
        h.copy_from_slice(&config[..128]);
        feed.send(&h, &config[128..])
            .and_then(|_| feed.ask_key(tap.time.load(Ordering::Relaxed)))
            .and_then(|_| feed.car.set_write_timeout(None))
            .map_err(|e| Fail::Step(format!("the iPhone's new screen stream: {e}")))?;
        s.stats.skipenc.store(if feed.plain { 2 } else { 1 }, Ordering::Relaxed);
        *tap.back.lock().unwrap_or_else(|e| e.into_inner()) = Some(feed);
        let now = Instant::now();
        run.stage = Stage::Back { since: now, asked: now };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bits written as text, for hand-made parameter sets and slices.
    fn nal(kind: u8, bits: &str) -> Vec<u8> {
        let b: Vec<u8> = bits.bytes().filter(|c| *c != b' ').collect();
        let mut v = vec![0, 0, 1, kind];
        v.extend(b.chunks(8).map(|c| c.iter().enumerate().fold(0, |a, (i, x)| a | (x - b'0') << (7 - i))));
        v
    }
    fn ue(v: u32) -> String {
        let b = format!("{:b}", v + 1);
        format!("{}{b}", "0".repeat(b.len() - 1))
    }
    fn sps(w: u32, h: u32, crop_bottom: u32) -> Vec<u8> {
        let crop = if crop_bottom > 0 { format!("1 1 1 1 {}", ue(crop_bottom)) } else { "0".into() };
        // baseline, level 3.1; ids, frame number and order type 2, one reference
        nal(0x67, &format!("01000010 11000000 00011111 1 1 {} {} 0 {} {} 1 1 {crop} 0 1", ue(2), ue(1), ue(w / 16 - 1), ue(h / 16 - 1)))
    }
    fn slice(kind: u8, first: u32, ty: u32) -> Vec<u8> {
        nal(kind, &format!("{} {} 1 1010101", ue(first), ue(ty)))
    }
    fn clip(parts: &[Vec<u8>]) -> Result<Clip, String> {
        parse(&parts.concat())
    }
    const PPS: [u8; 6] = [0, 0, 1, 0x68, 0xce, 0x3c];

    #[test]
    fn pictures_size_and_configuration() {
        let s = sps(1280, 720, 0);
        let c = clip(&[s.clone(), PPS.to_vec(), slice(0x65, 0, 7), slice(0x65, 9, 7), vec![0, 0, 1, 9, 0xf0], slice(0x41, 0, 5), slice(0x01, 0, 6)]).unwrap();
        assert_eq!((c.width, c.height, c.frames.len(), c.b_frames), (1280, 720, 3, 1));
        assert_eq!(c.frames.iter().map(|f| f.0).collect::<Vec<_>>(), [true, false, false]);
        let two = &c.frames[0].1;
        let n = u32::from_be_bytes(two[..4].try_into().unwrap()) as usize;
        assert_eq!((two[4], two[4 + n + 4]), (0x65, 0x65), "both slices, each with its length");
        assert!(has_idr(two) && !has_idr(&c.frames[1].1));
        assert_eq!(&c.avcc[..6], &[1, 0x42, 0xc0, 0x1f, 0xff, 0xe1]);
        assert_eq!(&c.avcc[8..8 + s.len() - 3], &s[3..]);
        assert_eq!(&c.avcc[c.avcc.len() - 6..], &[1, 0, 3, 0x68, 0xce, 0x3c]);
        assert_eq!(sps_size(&sps(800, 480, 4)[3..]), Ok((800, 472)), "cropped");
    }

    #[test]
    fn bad_clips_are_refused() {
        let (s, p, i) = (sps(800, 480, 0), PPS.to_vec(), slice(0x65, 0, 7));
        for (what, parts) in [
            ("empty", vec![]),
            ("text", vec![b"not a video at all".to_vec()]),
            ("no parameter sets", vec![i.clone()]),
            ("no keyframe", vec![s.clone(), p.clone(), slice(0x41, 0, 5)]),
            ("mid-picture", vec![s.clone(), p.clone(), slice(0x65, 9, 7)]),
            ("cut slice", vec![s.clone(), p.clone(), vec![0, 0, 1, 0x65, 0]]),
            ("cut sps", vec![s[..8].to_vec(), p.clone(), i.clone()]),
            ("1080", vec![sps(1920, 1088, 0), p.clone(), i.clone()]),
            ("crop over the picture", vec![sps(800, 480, 400), p.clone(), i.clone()]),
            ("two sizes", vec![s.clone(), p.clone(), i.clone(), sps(1280, 720, 0), i.clone()]),
            ("too many", [vec![s.clone(), p.clone()], vec![i.clone(); FRAMES_MAX + 1]].concat()),
        ] {
            assert!(clip(&parts).is_err(), "{what}");
        }
        // every cut and every flipped byte: an answer, never a panic
        let whole = [s, p, i].concat();
        for n in 0..whole.len() {
            let _ = parse(&whole[..n]);
            let mut x = whole.clone();
            x[n] ^= 0xff;
            let _ = parse(&x);
        }
        assert!(!has_idr(&[0xff, 0xff, 0xff, 0xff, 1]) && !has_idr(&[0, 0, 0, 0]));
    }

    #[test]
    fn a_request_is_only_good_for_a_while() {
        let r = "up=100.50\ndir=/media/card\n";
        assert_eq!(parse_request(r, Some(130.0)), Ok(PathBuf::from("/media/card")));
        assert!(parse_request(r, Some(900.0)).is_err(), "old");
        assert!(parse_request(r, Some(50.0)).is_err(), "from the future");
        assert!(parse_request(r, None).is_err() && parse_request("", Some(1.0)).is_err());
    }
}
