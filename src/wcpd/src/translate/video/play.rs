//! Plays one MP4: finds the index, reads the samples in file order with one range request, and hands them to the
//! output on the playback clock. Pausing stops the reading, so TCP holds the server back; nothing piles up here.
use super::fetch::Source;
use super::mp4::{self, Bad, Cursor, Movie, Sample};
use super::out::{Output, Unit};
use std::io::{Error, ErrorKind, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Units go out this long before their time, so sound and picture may lie this far apart in the file.
const LEAD_US: i64 = 3_000_000;
/// Later than this: the clock waits for the network.
const LATE_US: i64 = 300_000;
/// A gap up to this is read over; a longer one is a new request.
const SKIP_MAX: u64 = 256 * 1024;
const TRIES: u32 = 3;
const TOP_BOXES: usize = 64;
const TICK: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, Default)]
pub struct Status {
    pub ready: bool,
    pub playing: bool,
    pub pos_us: i64,
    pub dur_us: i64,
}

/// What the iPhone's commands and the player share.
#[derive(Default)]
pub struct Ctl {
    pub stop: Arc<AtomicBool>,
    m: Mutex<(Status, Option<i64>)>,
}

impl Ctl {
    fn with<T>(&self, f: impl FnOnce(&mut (Status, Option<i64>)) -> T) -> T {
        f(&mut self.m.lock().unwrap_or_else(|e| e.into_inner()))
    }
    pub fn status(&self) -> Status {
        self.with(|m| m.0)
    }
    pub fn play(&self, on: bool) {
        self.with(|m| m.0.playing = on);
    }
    pub fn seek(&self, us: i64) {
        self.with(|m| {
            m.0.pos_us = us;
            m.1 = Some(us);
        });
    }
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

#[derive(Debug, PartialEq)]
pub enum End {
    Stopped,
    Ended,
    /// The gate said no while it played.
    NotAllowed(&'static str),
    Network(String),
    Media(String),
}

impl From<Bad> for End {
    fn from(b: Bad) -> End {
        End::Media(match b {
            Bad::Protected => "protected video (DRM): refused".into(),
            Bad::Unsupported(w) => format!("not playable here: {w}"),
            Bad::Broken(w) => format!("a damaged file: {w}"),
        })
    }
}
impl From<Error> for End {
    fn from(e: Error) -> End {
        match e.kind() {
            ErrorKind::ConnectionAborted => End::Stopped,
            ErrorKind::Unsupported => End::Media(e.to_string()),
            _ => End::Network(e.to_string()),
        }
    }
}

/// Reads anywhere in the file, forwards on one connection as long as it can.
struct Feed<'a> {
    src: &'a mut dyn Source,
    ctl: &'a Ctl,
    r: Option<Box<dyn Read + Send>>,
    at: u64,
    bytes: u64,
    opens: u32,
    busy: Duration,
}

impl Feed<'_> {
    fn read_at(&mut self, at: u64, out: &mut [u8]) -> Result<(), Error> {
        let t = Instant::now();
        let r = self.fill(at, out);
        self.busy += t.elapsed();
        r
    }

    fn fill(&mut self, at: u64, out: &mut [u8]) -> Result<(), Error> {
        if at < self.at || at - self.at > SKIP_MAX {
            self.r = None;
        }
        let mut skip = [0u8; 4096];
        let (mut done, mut tries) = (0, 0);
        while done < out.len() {
            if self.r.is_none() {
                self.at = at + done as u64;
                self.opens += 1;
                match self.src.open(self.at) {
                    Ok(r) => self.r = Some(r),
                    Err(e) => {
                        self.again(e, &mut tries)?;
                        continue;
                    }
                }
            }
            let gap = (at + done as u64 - self.at).min(skip.len() as u64) as usize;
            let to = if gap > 0 { &mut skip[..gap] } else { &mut out[done..] };
            let r = self.r.as_mut().map_or(Ok(0), |r| r.read(to));
            match r {
                Ok(0) => self.again(Error::new(ErrorKind::UnexpectedEof, "the file ends too early"), &mut tries)?,
                Ok(n) => {
                    self.at += n as u64;
                    self.bytes += n as u64;
                    if gap == 0 {
                        done += n;
                    }
                    tries = 0;
                }
                Err(e) => self.again(e, &mut tries)?,
            }
        }
        Ok(())
    }

    /// A lost connection is opened again where it broke off, a few times in a row at most.
    fn again(&mut self, e: Error, tries: &mut u32) -> Result<(), Error> {
        self.r = None;
        *tries += 1;
        if matches!(e.kind(), ErrorKind::Unsupported | ErrorKind::ConnectionAborted) || *tries >= TRIES {
            return Err(e);
        }
        for _ in 0..20 {
            if self.ctl.stopped() {
                return Err(Error::new(ErrorKind::ConnectionAborted, "stopped"));
            }
            std::thread::sleep(TICK);
        }
        Ok(())
    }
}

fn index(f: &mut Feed) -> Result<Movie, End> {
    let mut at = 0u64;
    for n in 0..TOP_BOXES {
        if f.src.len().is_some_and(|l| at >= l) {
            break;
        }
        let mut h = [0u8; 16];
        f.read_at(at, &mut h[..8])?;
        if n == 0 && h.starts_with(b"#EXTM3U") {
            return Err(Bad::Unsupported("an HLS playlist").into());
        }
        if n == 0 && !matches!(&h[4..8], b"ftyp" | b"moov" | b"mdat" | b"free" | b"skip" | b"wide") {
            return Err(Bad::Unsupported("not an MP4 file").into());
        }
        if h[..4] == [0, 0, 0, 1] {
            f.read_at(at + 8, &mut h[8..])?;
        }
        let (ty, head, len) = mp4::header(&h)?;
        match (&ty, len) {
            (b"moof", _) => return Err(Bad::Unsupported("fragmented MP4").into()),
            (b"moov", Some(l)) if l - head <= mp4::MAX_MOOV => {
                let mut b = vec![0; (l - head) as usize];
                f.read_at(at + head, &mut b)?;
                return Ok(Movie::parse(b)?);
            }
            (b"moov", _) => return Err(Bad::Unsupported("an index too large").into()),
            (_, None) => break,
            (_, Some(l)) => at = at.checked_add(l).ok_or(Bad::Broken("box length"))?,
        }
    }
    Err(Bad::Broken("no index").into())
}

/// The playback clock: runs while playing.
struct Clock {
    base: i64,
    since: Option<Instant>,
}
impl Clock {
    fn now(&self) -> i64 {
        self.base + self.since.map_or(0, |t| t.elapsed().as_micros() as i64)
    }
    fn set(&mut self, us: i64) {
        self.base = us;
        self.since = self.since.map(|_| Instant::now());
    }
    fn run(&mut self, on: bool) {
        self.base = self.now();
        self.since = on.then(Instant::now);
    }
}

/// Plays until the end, an error, or a stop. `allowed` is asked every second. The log gets one line when the video is
/// known and one at its end.
pub fn run(src: &mut dyn Source, out: &mut dyn Output, ctl: &Ctl, start_us: i64, allowed: &dyn Fn() -> Result<(), &'static str>, log: &dyn Fn(&str)) -> End {
    let mut f = Feed { src, ctl, r: None, at: 0, bytes: 0, opens: 0, busy: Duration::ZERO };
    let mut stalls = 0;
    let t = Instant::now();
    let end = match play(&mut f, out, ctl, start_us, allowed, log, &mut stalls) {
        Ok(e) | Err(e) => e,
    };
    ctl.with(|m| m.0.playing = false);
    let kbs = f.bytes as f64 / 1024.0 / f.busy.as_secs_f64().max(0.001);
    let why = match &end {
        End::Stopped => "stopped".to_string(),
        End::Ended => "played to the end".into(),
        End::NotAllowed(w) => format!("not allowed any more: {w}"),
        End::Network(w) => format!("network error: {w}"),
        End::Media(w) => format!("refused: {w}"),
    };
    log(&format!("{why}, after {} s; read {} KiB in {} request(s) at {kbs:.0} KiB/s, waited for the network {stalls} time(s); {}", t.elapsed().as_secs(), f.bytes >> 10, f.opens, out.close()));
    end
}

fn play(f: &mut Feed, out: &mut dyn Output, ctl: &Ctl, start_us: i64, allowed: &dyn Fn() -> Result<(), &'static str>, log: &dyn Fn(&str), stalls: &mut u32) -> Result<End, End> {
    let movie = index(f)?;
    let vc = &movie.video_config;
    log(&format!("MP4, {} s, H.264 {}x{} profile {} level {}{}, {}", movie.duration_us / 1_000_000, vc.width, vc.height, vc.avcc[1], vc.avcc[3],
        if vc.reorders { " with B-frames" } else { "" },
        match (&movie.audio, movie.no_audio) {
            (Some((_, a)), _) => format!("AAC {} Hz {} ch", a.rate, a.channels),
            (None, Some(w)) => format!("no sound ({w})"),
            _ => "no sound".into(),
        }));
    out.open(vc, movie.audio.as_ref().map(|(_, a)| a)).map_err(End::Media)?;
    let (mut v, mut a) = (Cursor::default(), Cursor::default());
    let mut clock = Clock { base: 0, since: None };
    let mut next: [Option<Sample>; 2] = [None, None];
    let mut asked = Instant::now();
    let mut buf = Vec::new();
    ctl.with(|m| {
        m.0.dur_us = movie.duration_us;
        // a seek from before the index was there wins over the start position
        m.1 = m.1.or(Some(start_us));
    });
    loop {
        if ctl.stopped() {
            return Ok(End::Stopped);
        }
        if asked.elapsed() >= Duration::from_secs(1) {
            asked = Instant::now();
            if let Err(w) = allowed() {
                return Ok(End::NotAllowed(w));
            }
        }
        if let Some(to) = ctl.with(|m| m.1.take()) {
            let from;
            (v, a, from) = movie.seek(to)?;
            next = [movie.next_video(&mut v)?, movie.next_audio(&mut a)?];
            clock.set(from);
            out.flush();
            ctl.with(|m| {
                m.0.ready = true;
                m.0.pos_us = from;
            });
        }
        let playing = ctl.status().playing;
        if playing != clock.since.is_some() {
            clock.run(playing);
            out.paused(!playing);
        }
        // a seek that came meanwhile keeps its own position
        ctl.with(|m| if m.1.is_none() { m.0.pos_us = clock.now().clamp(0, movie.duration_us.max(0)) });
        if !playing {
            std::thread::sleep(TICK);
            continue;
        }
        // the next one in the file
        let i = match (&next[0], &next[1]) {
            (Some(x), Some(y)) => (y.offset < x.offset) as usize,
            (Some(_), None) => 0,
            (None, Some(_)) => 1,
            (None, None) if clock.now() >= movie.duration_us => return Ok(End::Ended),
            (None, None) => {
                std::thread::sleep(TICK);
                continue;
            }
        };
        let s = next[i].unwrap();
        if next[1 - i].is_some_and(|o| s.dts_us - o.dts_us > LEAD_US) {
            return Err(Bad::Unsupported("sound and picture too far apart in the file").into());
        }
        let early = s.dts_us - clock.now() - LEAD_US;
        if early > 0 {
            std::thread::sleep(TICK.min(Duration::from_micros(early as u64)));
            continue;
        }
        if f.src.len().is_some_and(|l| s.offset.checked_add(s.size as u64).is_none_or(|e| e > l)) {
            return Err(Bad::Broken("a sample past the end of the file").into());
        }
        buf.resize(s.size as usize, 0);
        f.read_at(s.offset, &mut buf)?;
        if s.dts_us + LATE_US < clock.now() {
            *stalls += 1;
            clock.set(s.dts_us);
        }
        let u = Unit { data: &buf, dts_us: s.dts_us, pts_us: s.pts_us, key: s.key, ahead_us: s.pts_us - clock.now() };
        if i == 0 {
            if !mp4::check_frame(&buf, movie.video_config.nal_len) {
                return Err(Bad::Broken("a frame's NAL units").into());
            }
            out.video(&u).map_err(End::Media)?;
            next[0] = movie.next_video(&mut v)?;
        } else {
            if !buf.is_empty() {
                out.audio(&u).map_err(End::Media)?;
            }
            next[1] = movie.next_audio(&mut a)?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::fetch::bad;
    use super::super::mp4::tests::{bx, moov, T};
    use super::super::out::{AudioConfig, Count, VideoConfig};
    use super::*;

    /// A file in memory; the first connection breaks after `cut` bytes.
    struct Mem(Vec<u8>, usize);
    impl Source for Mem {
        fn open(&mut self, from: u64) -> Result<Box<dyn Read + Send>, Error> {
            let from = from as usize;
            let b = self.0.get(from..).ok_or_else(|| bad("past the end"))?;
            let n = b.len().min(std::mem::replace(&mut self.1, usize::MAX));
            Ok(Box::new(std::io::Cursor::new(b[..n].to_vec())))
        }
        fn len(&self) -> Option<u64> {
            Some(self.0.len() as u64)
        }
    }

    /// Frames of one NAL unit and 3-byte packets, the index first or last.
    fn file(t: &T, last: bool) -> Vec<u8> {
        let mut media = Vec::new();
        for (i, s) in t.vsizes.iter().enumerate() {
            media.extend(((*s).max(4) - 4).to_be_bytes());
            media.resize(media.len() + (*s).max(4) as usize - 4, 1);
            if i % 2 == 1 {
                media.extend([2; 6]);
            }
        }
        let ftyp = bx(b"ftyp", b"isom");
        let before = ftyp.len() + if last { 0 } else { bx(b"moov", &moov(t, [0; 4])).len() } + 8;
        let c = |i: usize| before as u32 + i as u32;
        let m = bx(b"moov", &moov(t, [c(0), c(14), c(20), c(34)]));
        let d = bx(b"mdat", &media);
        if last { [ftyp, d, m].concat() } else { [ftyp, m, d].concat() }
    }

    fn go(b: Vec<u8>, cut: usize) -> (End, String) {
        let ctl = Ctl::default();
        ctl.play(true);
        let lines = Mutex::new(String::new());
        let e = run(&mut Mem(b, cut), &mut Count::default(), &ctl, 0, &|| Ok(()), &|l| lines.lock().unwrap().push_str(l));
        (e, lines.into_inner().unwrap())
    }

    #[test]
    fn a_whole_file_is_played() {
        for last in [false, true] {
            let (e, l) = go(file(&T::default(), last), usize::MAX);
            assert_eq!(e, End::Ended, "{l}");
            assert!(l.contains("H.264 1280x720") && l.contains("4 frames (2 key") && l.contains("4 AAC packets"), "{l}");
        }
        let (e, l) = go(file(&T::default(), false), 60);
        assert_eq!(e, End::Ended, "a broken connection is opened again: {l}");
    }

    #[test]
    fn what_is_not_a_playable_mp4_ends_cleanly() {
        let media = |b: Vec<u8>| matches!(go(b, usize::MAX).0, End::Media(_));
        assert!(media(b"#EXTM3U\n#EXT-X-VERSION:3\n".to_vec()));
        assert!(media(b"<!doctype html><html></html>".to_vec()));
        assert!(media(file(&T { entry: *b"encv", ..T::default() }, false)));
        assert!(media([bx(b"ftyp", b"isom"), vec![0xff, 0xff, 0xff, 0xff], b"moov".to_vec()].concat()));
        assert!(media(bx(b"free", &[]).repeat(100)), "a file of empty boxes ends");
        let good = file(&T::default(), false);
        assert!(media(good[..good.len() - 1].to_vec()), "cut short");
        let mut b = good.clone();
        let n = b.len();
        b[n - 40..].fill(0xff);
        assert!(media(b), "frames that are not NAL units");
    }

    /// The gate is asked again while a video plays or waits.
    #[test]
    fn the_gate_ends_a_running_video() {
        struct Quiet;
        impl Output for Quiet {
            fn open(&mut self, _: &VideoConfig, _: Option<&AudioConfig>) -> Result<(), String> {
                Ok(())
            }
            fn video(&mut self, _: &Unit) -> Result<(), String> {
                Ok(())
            }
            fn audio(&mut self, _: &Unit) -> Result<(), String> {
                Ok(())
            }
            fn close(&mut self) -> String {
                String::new()
            }
        }
        let e = run(&mut Mem(file(&T::default(), false), usize::MAX), &mut Quiet, &Ctl::default(), 0, &|| Err("moving"), &|_| {});
        assert_eq!(e, End::NotAllowed("moving"));
    }
}
