//! MP4 (ISO 14496-12, -14, -15) into H.264 and AAC units. The whole file is untrusted: every length is checked against
//! the bytes there, nothing is allocated from a count in the file, and the sample tables are read in place.
use super::out::{AudioConfig, VideoConfig};
use std::ops::Range;

#[derive(Clone, Debug, PartialEq)]
pub enum Bad {
    /// Any DRM: refused, never worked around.
    Protected,
    Unsupported(&'static str),
    Broken(&'static str),
}
use Bad::{Broken, Unsupported};

/// The index (`moov`) may be this big: about two hours of video with sound.
pub const MAX_MOOV: u64 = 4 << 20;
/// One frame or packet.
pub const MAX_SAMPLE: u32 = 2 << 20;
const MAX_SAMPLES: u32 = 2_000_000;
const MAX_W: u16 = 1920;
const MAX_H: u16 = 1088;

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at.checked_add(2)?)?.try_into().ok()?))
}
fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?))
}
fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(at..at.checked_add(8)?)?.try_into().ok()?))
}

/// A top-level box header off the front of `b` (16 bytes are enough): type, header length, whole length (None: to the
/// end of the file).
pub fn header(b: &[u8]) -> Result<([u8; 4], u64, Option<u64>), Bad> {
    let (Some(n), Some(ty)) = (u32_at(b, 0), b.get(4..8)) else { return Err(Broken("box header")) };
    let ty: [u8; 4] = ty.try_into().unwrap();
    let (head, len) = match n {
        0 => return Ok((ty, 8, None)),
        1 => (16, u64_at(b, 8).ok_or(Broken("box header"))?),
        n => (8, n as u64),
    };
    if len < head {
        return Err(Broken("box length"));
    }
    Ok((ty, head, Some(len)))
}

/// The boxes inside `r` of `b`, each as (type, contents).
fn boxes(b: &[u8], r: Range<usize>) -> Result<Vec<([u8; 4], Range<usize>)>, Bad> {
    let mut out = Vec::new();
    let mut at = r.start;
    // fewer than 8 bytes left over: padding (QuickTime ends some lists with a zero word)
    while r.end - at >= 8 {
        let (ty, head, len) = header(&b[at..r.end])?;
        let len = len.unwrap_or((r.end - at) as u64);
        if len > (r.end - at) as u64 {
            return Err(Broken("box longer than its parent"));
        }
        out.push((ty, at + head as usize..at + len as usize));
        if out.len() > 1024 {
            return Err(Broken("too many boxes"));
        }
        at += len as usize;
    }
    Ok(out)
}

fn find(l: &[([u8; 4], Range<usize>)], ty: &[u8; 4]) -> Option<Range<usize>> {
    l.iter().find(|(t, _)| t == ty).map(|(_, r)| r.clone())
}

/// A sample table inside the index: `count` entries of `width` bytes from `at`, checked to be there.
#[derive(Clone, Copy, Default)]
struct Table {
    at: usize,
    count: u32,
    width: usize,
}

impl Table {
    /// A full box (version, flags), then a count, then the entries.
    fn new(b: &[u8], r: &Range<usize>, skip: usize, width: usize) -> Result<Table, Bad> {
        let c = &b[r.clone()];
        let count = u32_at(c, 4 + skip).ok_or(Broken("table header"))?;
        let need = (count as u64) * width as u64;
        if count > MAX_SAMPLES || need > (c.len() - 8 - skip) as u64 {
            return Err(Broken("table longer than its box"));
        }
        Ok(Table { at: r.start + 8 + skip, count, width })
    }
    /// Word `w` of entry `i` (i < count).
    fn get(&self, b: &[u8], i: u32, w: usize) -> u32 {
        u32_at(b, self.at + i as usize * self.width + w * 4).unwrap_or(0)
    }
}

/// One track's tables.
pub struct Track {
    timescale: u32,
    samples: u32,
    /// 0: sizes in `stsz`
    fixed: u32,
    stsz: Table,
    stts: Table,
    ctts: Option<Table>,
    ctts_signed: bool,
    stsc: Table,
    stco: Table,
    stss: Option<Table>,
    /// the edit list's shift, microseconds
    shift_us: i64,
}

pub struct Movie {
    b: Vec<u8>,
    pub video: Track,
    pub video_config: VideoConfig,
    pub audio: Option<(Track, AudioConfig)>,
    /// Why a sound track there is left out, if it is.
    pub no_audio: Option<&'static str>,
    pub duration_us: i64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub offset: u64,
    pub size: u32,
    pub dts_us: i64,
    pub pts_us: i64,
    pub key: bool,
}

/// A position in a track.
#[derive(Clone, Copy, Default)]
pub struct Cursor {
    i: u32,
    dts: u64,
    stts: (u32, u32),
    ctts: (u32, u32),
    stss: u32,
    stsc: u32,
    chunk: u32,
    in_chunk: u32,
    into: u64,
}

fn us(t: i128, timescale: u32) -> i64 {
    (t * 1_000_000 / timescale.max(1) as i128).clamp(-(1 << 60), 1 << 60) as i64
}

impl Track {
    /// A frame is shown before one that is decoded earlier (a damaged table ends the look; playing finds it again).
    fn reorders(&self, m: &[u8]) -> bool {
        let (mut c, mut last) = (Cursor::default(), i64::MIN);
        while let Ok(Some(s)) = self.next(m, &mut c) {
            if s.pts_us < last {
                return true;
            }
            last = s.pts_us;
        }
        false
    }

    /// The next sample; None at the end.
    pub fn next(&self, m: &[u8], c: &mut Cursor) -> Result<Option<Sample>, Bad> {
        if c.i >= self.samples {
            return Ok(None);
        }
        let size = if self.fixed > 0 { self.fixed } else { self.stsz.get(m, c.i, 0) };
        if size > MAX_SAMPLE {
            return Err(Broken("a sample too large"));
        }
        // the chunk: how many samples it holds is in the last stsc entry at or before it
        while c.stsc + 1 < self.stsc.count && self.stsc.get(m, c.stsc + 1, 0) <= c.chunk + 1 {
            c.stsc += 1;
        }
        if c.chunk >= self.stco.count {
            return Err(Broken("more samples than chunks hold"));
        }
        if self.stsc.get(m, c.stsc, 2) != 1 {
            return Err(Unsupported("a track that changes its format"));
        }
        let base = if self.stco.width == 8 { ((self.stco.get(m, c.chunk, 0) as u64) << 32) | self.stco.get(m, c.chunk, 1) as u64 } else { self.stco.get(m, c.chunk, 0) as u64 };
        let offset = base.checked_add(c.into).ok_or(Broken("chunk offset"))?;
        // times
        while c.stts.0 < self.stts.count && c.stts.1 >= self.stts.get(m, c.stts.0, 0) {
            c.stts = (c.stts.0 + 1, 0);
        }
        let delta = if c.stts.0 < self.stts.count { self.stts.get(m, c.stts.0, 1) } else { 0 };
        let mut shift = 0i64;
        if let Some(t) = &self.ctts {
            while c.ctts.0 < t.count && c.ctts.1 >= t.get(m, c.ctts.0, 0) {
                c.ctts = (c.ctts.0 + 1, 0);
            }
            if c.ctts.0 < t.count {
                let v = t.get(m, c.ctts.0, 1);
                shift = if self.ctts_signed { v as i32 as i64 } else { v as i64 };
            }
            c.ctts.1 = c.ctts.1.saturating_add(1);
        }
        let key = match &self.stss {
            None => true,
            Some(t) => {
                while c.stss < t.count && t.get(m, c.stss, 0) < c.i + 1 {
                    c.stss += 1;
                }
                c.stss < t.count && t.get(m, c.stss, 0) == c.i + 1
            }
        };
        let s = Sample {
            offset,
            size,
            dts_us: us(c.dts as i128, self.timescale) + self.shift_us,
            pts_us: us(c.dts as i128 + shift as i128, self.timescale) + self.shift_us,
            key,
        };
        // on to the next
        c.i += 1;
        c.dts = c.dts.saturating_add(delta as u64);
        c.stts.1 = c.stts.1.saturating_add(1);
        c.in_chunk += 1;
        c.into += size as u64;
        if c.in_chunk >= self.stsc.get(m, c.stsc, 1) {
            c.chunk += 1;
            c.in_chunk = 0;
            c.into = 0;
        }
        Ok(Some(s))
    }
}

impl Movie {
    /// `b`: the contents of the `moov` box.
    pub fn parse(b: Vec<u8>) -> Result<Movie, Bad> {
        let top = boxes(&b, 0..b.len())?;
        if find(&top, b"pssh").is_some() {
            return Err(Bad::Protected);
        }
        if find(&top, b"mvex").is_some() {
            return Err(Unsupported("fragmented MP4"));
        }
        if find(&top, b"cmov").is_some() {
            return Err(Unsupported("a compressed index"));
        }
        let mvhd = find(&top, b"mvhd").ok_or(Broken("no mvhd"))?;
        let (movie_ts, movie_dur) = times(&b[mvhd])?;
        let (mut video, mut audio, mut no_audio) = (None, None, None);
        let mut other = None;
        for (_, r) in top.iter().filter(|(t, _)| t == b"trak") {
            let trak = boxes(&b, r.clone())?;
            let Some(mdia) = find(&trak, b"mdia") else { continue };
            let mdia = boxes(&b, mdia)?;
            let handler = find(&mdia, b"hdlr").and_then(|h| b.get(h.start + 8..h.start + 12).filter(|_| h.end >= h.start + 12)).unwrap_or(b"");
            let (is_video, is_audio) = (handler == b"vide", handler == b"soun");
            if !(is_video && video.is_none() || is_audio && audio.is_none()) {
                continue;
            }
            let minf = find(&mdia, b"minf").ok_or(Broken("no minf"))?;
            let stbl = find(&boxes(&b, minf)?, b"stbl").ok_or(Broken("no stbl"))?;
            let stbl = boxes(&b, stbl)?;
            let entry = sample_entry(&b, &stbl)?;
            let track = |keys: bool| track(&b, &trak, &mdia, &stbl, movie_ts, keys);
            if is_video {
                match video_config(&b, entry) {
                    Ok(mut c) => {
                        let t = track(true)?;
                        c.reorders = t.ctts.is_some() && t.reorders(&b);
                        video = Some((t, c));
                    }
                    Err(Bad::Protected) => return Err(Bad::Protected),
                    Err(e) => other = Some(e),
                }
            } else {
                match audio_config(&b, entry) {
                    Ok(c) => audio = Some((track(false)?, c)),
                    Err(Bad::Protected) => return Err(Bad::Protected),
                    Err(Unsupported(w)) | Err(Broken(w)) => no_audio = Some(w),
                }
            }
        }
        let Some((video, video_config)) = video else { return Err(other.unwrap_or(Unsupported("no video track"))) };
        if audio.is_some() {
            no_audio = None;
        }
        Ok(Movie { duration_us: us(movie_dur as i128, movie_ts), b, video, video_config, audio, no_audio })
    }

    pub fn next_video(&self, c: &mut Cursor) -> Result<Option<Sample>, Bad> {
        self.video.next(&self.b, c)
    }
    pub fn next_audio(&self, c: &mut Cursor) -> Result<Option<Sample>, Bad> {
        self.audio.as_ref().map_or(Ok(None), |(t, _)| t.next(&self.b, c))
    }

    /// The last key frame at or before `at_us`, and the sound from there: (video, audio, the key frame's time).
    pub fn seek(&self, at_us: i64) -> Result<(Cursor, Cursor, i64), Bad> {
        let (mut c, mut best, mut t) = (Cursor::default(), Cursor::default(), None);
        loop {
            let here = c;
            match self.next_video(&mut c)? {
                Some(s) if s.pts_us > at_us && t.is_some() => break,
                Some(s) if s.key || t.is_none() => (best, t) = (here, Some(s.dts_us)),
                Some(_) => {}
                None => break,
            }
        }
        let from = t.unwrap_or(0);
        let mut a = Cursor::default();
        loop {
            let here = a;
            match self.next_audio(&mut a)? {
                Some(s) if s.dts_us < from => {}
                _ => return Ok((best, here, from)),
            }
        }
    }
}

/// mvhd, mdhd: (timescale, duration).
fn times(b: &[u8]) -> Result<(u32, u64), Bad> {
    let v1 = b.first() == Some(&1);
    let r = if v1 { u32_at(b, 20).zip(u64_at(b, 24)) } else { u32_at(b, 12).zip(u32_at(b, 16).map(u64::from)) };
    match r {
        Some((0, _)) | None => Err(Broken("time header")),
        // all ones: unknown
        Some((t, d)) if d == u64::MAX || (!v1 && d == u32::MAX as u64) => Ok((t, 0)),
        Some(x) => Ok(x),
    }
}

/// The first edit with media, and an empty one before it: the shift of every time, in microseconds.
fn edit_shift(b: &[u8], trak: &[([u8; 4], Range<usize>)], movie_ts: u32, track_ts: u32) -> Result<i64, Bad> {
    let Some(edts) = find(trak, b"edts") else { return Ok(0) };
    let Some(r) = find(&boxes(b, edts)?, b"elst") else { return Ok(0) };
    let v1 = b.get(r.start) == Some(&1);
    let t = Table::new(b, &r, 0, if v1 { 20 } else { 12 })?;
    let mut shift = 0i64;
    for i in 0..t.count.min(2) {
        let e = t.at + i as usize * t.width;
        let (dur, media) = if v1 { (u64_at(b, e), u64_at(b, e + 8).map(|v| v as i64)) } else { (u32_at(b, e).map(u64::from), u32_at(b, e + 4).map(|v| v as i32 as i64)) };
        let (Some(dur), Some(media)) = (dur, media) else { return Err(Broken("edit list")) };
        if media >= 0 {
            return Ok(shift.saturating_sub(us(media as i128, track_ts)));
        }
        shift = us(dur as i128, movie_ts);
    }
    Ok(shift)
}

fn track(b: &[u8], trak: &[([u8; 4], Range<usize>)], mdia: &[([u8; 4], Range<usize>)], stbl: &[([u8; 4], Range<usize>)], movie_ts: u32, keys: bool) -> Result<Track, Bad> {
    let (timescale, _) = times(&b[find(mdia, b"mdhd").ok_or(Broken("no mdhd"))?])?;
    let need = |ty: &[u8; 4]| find(stbl, ty).ok_or(Broken("a sample table is missing"));
    let sz = need(b"stsz")?;
    let fixed = u32_at(&b[sz.clone()], 4).ok_or(Broken("stsz"))?;
    let samples = u32_at(&b[sz.clone()], 8).ok_or(Broken("stsz"))?;
    if samples > MAX_SAMPLES {
        return Err(Broken("too many samples"));
    }
    let stsz = if fixed > 0 { Table::default() } else { Table::new(b, &sz, 4, 4)? };
    let stco = match find(stbl, b"stco") {
        Some(r) => Table::new(b, &r, 0, 4)?,
        None => Table::new(b, &need(b"co64")?, 0, 8)?,
    };
    let stsc = Table::new(b, &need(b"stsc")?, 0, 12)?;
    // first chunks go up from 1, no chunk is empty: then every step of a cursor moves on
    let mut last = 0;
    for i in 0..stsc.count {
        let first = stsc.get(b, i, 0);
        if (i == 0 && first != 1) || first <= last || stsc.get(b, i, 1) == 0 {
            return Err(Broken("stsc"));
        }
        last = first;
    }
    if samples > 0 && stsc.count == 0 {
        return Err(Broken("stsc"));
    }
    let ctts = find(stbl, b"ctts");
    Ok(Track {
        timescale,
        samples,
        fixed,
        stsz,
        stts: Table::new(b, &need(b"stts")?, 0, 8)?,
        ctts_signed: ctts.as_ref().is_some_and(|r| b.get(r.start) == Some(&1)),
        ctts: ctts.map(|r| Table::new(b, &r, 0, 8)).transpose()?,
        stsc,
        stco,
        stss: if keys { find(stbl, b"stss").map(|r| Table::new(b, &r, 0, 4)).transpose()? } else { None },
        shift_us: edit_shift(b, trak, movie_ts, timescale)?,
    })
}

/// The first sample entry: (type, contents).
fn sample_entry(b: &[u8], stbl: &[([u8; 4], Range<usize>)]) -> Result<([u8; 4], Range<usize>), Bad> {
    let r = find(stbl, b"stsd").ok_or(Broken("no stsd"))?;
    if r.len() < 8 {
        return Err(Broken("stsd"));
    }
    boxes(b, r.start + 8..r.end)?.into_iter().next().ok_or(Broken("stsd"))
}

/// The boxes after a sample entry's fixed part; anything protected is refused here.
fn entry_boxes(b: &[u8], ty: &[u8; 4], r: &Range<usize>, fixed: usize) -> Result<Vec<([u8; 4], Range<usize>)>, Bad> {
    if matches!(ty, b"encv" | b"enca" | b"drmi" | b"drms") {
        return Err(Bad::Protected);
    }
    if r.len() < fixed {
        return Err(Broken("sample entry"));
    }
    let l = boxes(b, r.start + fixed..r.end)?;
    if find(&l, b"sinf").is_some() {
        return Err(Bad::Protected);
    }
    Ok(l)
}

fn video_config(b: &[u8], (ty, r): ([u8; 4], Range<usize>)) -> Result<VideoConfig, Bad> {
    match &ty {
        b"hvc1" | b"hev1" | b"dvh1" | b"dvhe" => return Err(Unsupported("HEVC video")),
        b"avc1" | b"encv" | b"drmi" => {}
        _ => return Err(Unsupported("video that is not H.264")),
    }
    let l = entry_boxes(b, &ty, &r, 78)?;
    let e = &b[r];
    let (width, height) = (u16_at(e, 24).unwrap_or(0), u16_at(e, 26).unwrap_or(0));
    if width == 0 || height == 0 {
        return Err(Broken("picture size"));
    }
    if width > MAX_W || height > MAX_H {
        return Err(Unsupported("a picture larger than 1080p"));
    }
    let avcc = b[find(&l, b"avcC").ok_or(Broken("no avcC"))?].to_vec();
    let nal_len = check_avcc(&avcc).ok_or(Broken("avcC"))?;
    Ok(VideoConfig { width, height, avcc, nal_len, reorders: false })
}

/// An avcC record with at least one SPS and PPS, all inside it; returns the NAL length size.
fn check_avcc(c: &[u8]) -> Option<usize> {
    if *c.first()? != 1 {
        return None;
    }
    let nal_len = (*c.get(4)? & 3) as usize + 1;
    let mut at = 5;
    for mask in [0x1f, 0xff] {
        let n = *c.get(at)? & mask;
        at += 1;
        if n == 0 {
            return None;
        }
        for _ in 0..n {
            let len = u16_at(c, at)? as usize;
            at += 2 + len;
            if len == 0 || at > c.len() {
                return None;
            }
        }
    }
    (nal_len != 3).then_some(nal_len)
}

/// A frame is a run of length-prefixed NAL units that fill it exactly.
pub fn check_frame(f: &[u8], nal_len: usize) -> bool {
    let mut at = 0;
    while at < f.len() {
        let Some(l) = f.get(at..at + nal_len) else { return false };
        let n = l.iter().fold(0usize, |a, x| (a << 8) | *x as usize);
        at += nal_len;
        if n == 0 || n > f.len() - at {
            return false;
        }
        at += n;
    }
    !f.is_empty()
}

fn audio_config(b: &[u8], (ty, r): ([u8; 4], Range<usize>)) -> Result<AudioConfig, Bad> {
    if !matches!(&ty, b"mp4a" | b"enca" | b"drms") {
        return Err(Unsupported("sound that is not AAC"));
    }
    // QuickTime's longer entries (version 1 and 2) hide the esds elsewhere
    if u16_at(&b[r.clone()], 8).unwrap_or(0) != 0 && !matches!(&ty, b"enca" | b"drms") {
        return Err(Unsupported("sound in a QuickTime entry"));
    }
    let l = entry_boxes(b, &ty, &r, 28)?;
    let e = &b[find(&l, b"esds").ok_or(Broken("no esds"))?];
    let asc = esds_asc(e.get(4..).unwrap_or(&[])).ok_or(Unsupported("sound that is not MPEG-4 AAC"))?;
    let (rate, channels) = asc_lc(&asc).ok_or(Unsupported("AAC that is not AAC-LC, mono or stereo"))?;
    Ok(AudioConfig { asc, rate, channels })
}

/// One MPEG-4 descriptor off the front: (tag, contents, the rest).
fn descriptor(b: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (mut len, mut at) = (0usize, 1);
    for _ in 0..4 {
        let x = *b.get(at)?;
        at += 1;
        len = (len << 7) | (x & 0x7f) as usize;
        if x & 0x80 == 0 {
            break;
        }
    }
    let end = at.checked_add(len)?;
    Some((b[0], b.get(at..end)?, &b[end..]))
}

fn esds_asc(b: &[u8]) -> Option<Vec<u8>> {
    let (3, es, _) = descriptor(b)? else { return None };
    let flags = *es.get(2)?;
    let mut at = 3;
    if flags & 0x80 != 0 {
        at += 2;
    }
    if flags & 0x40 != 0 {
        at += 1 + *es.get(at)? as usize;
    }
    if flags & 0x20 != 0 {
        at += 2;
    }
    let (4, dc, _) = descriptor(es.get(at..)?)? else { return None };
    // 0x40: MPEG-4 audio
    if *dc.first()? != 0x40 {
        return None;
    }
    let (5, asc, _) = descriptor(dc.get(13..)?)? else { return None };
    (2..=64).contains(&asc.len()).then(|| asc.to_vec())
}

fn asc_lc(a: &[u8]) -> Option<(u32, u8)> {
    const RATES: [u32; 12] = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000];
    let v = u16_at(a, 0)?;
    let (aot, fi, ch) = (v >> 11, (v >> 7) & 15, ((v >> 3) & 15) as u8);
    let rate = *RATES.get(fi as usize)?;
    (aot == 2 && (1..=2).contains(&ch)).then_some((rate, ch))
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn bx(ty: &[u8; 4], c: &[u8]) -> Vec<u8> {
        [&(c.len() as u32 + 8).to_be_bytes()[..], ty, c].concat()
    }
    fn words(w: &[u32]) -> Vec<u8> {
        w.iter().flat_map(|x| x.to_be_bytes()).collect()
    }
    fn full(ty: &[u8; 4], w: &[u32]) -> Vec<u8> {
        bx(ty, &[words(&[0]), words(w)].concat())
    }
    const AVCC: [u8; 17] = [1, 0x64, 0, 0x1f, 0xff, 0xe1, 0, 4, 0x67, 0x64, 0, 0x1f, 1, 0, 1, 0x68, 0xee];

    pub struct T {
        pub entry: [u8; 4],
        pub extra: Vec<u8>,
        pub stsc: Vec<u32>,
        pub vsizes: Vec<u32>,
    }
    impl Default for T {
        fn default() -> T {
            T { entry: *b"avc1", extra: vec![], stsc: vec![1, 2, 1], vsizes: vec![9, 5, 5, 9] }
        }
    }

    fn trak(handler: &[u8; 4], ts: u32, stbl: Vec<u8>) -> Vec<u8> {
        let hdlr = bx(b"hdlr", &[&[0; 8][..], handler, &[0; 13]].concat());
        let mdhd = full(b"mdhd", &[0, 0, ts, 0, 0]);
        bx(b"trak", &bx(b"mdia", &[mdhd, hdlr, bx(b"minf", &bx(b"stbl", &stbl))].concat()))
    }

    /// Two chunks of two frames at 10 fps (key frames 1 and 4) and two AAC packets after each; `at`: the chunks' offsets.
    pub fn moov(t: &T, at: [u32; 4]) -> Vec<u8> {
        let mut e = vec![0u8; 78];
        e[24..28].copy_from_slice(&[0x05, 0x00, 0x02, 0xd0]); // 1280x720
        e.extend(bx(b"avcC", &AVCC));
        e.extend(&t.extra);
        let n = t.vsizes.len() as u32;
        let vs = [
            bx(b"stsd", &[words(&[0, 1]), bx(&t.entry, &e)].concat()),
            full(b"stts", &[1, n, 100]),
            full(b"ctts", &[3, 1, 100, 1, 300, n - 2, 100]),
            full(b"stss", &[2, 1, 4]),
            full(b"stsc", &[&[t.stsc.len() as u32 / 3], &t.stsc[..]].concat()),
            full(b"stsz", &[&[0, n], &t.vsizes[..]].concat()),
            full(b"stco", &[2, at[0], at[2]]),
        ]
        .concat();
        let asc = [5u8, 2, 0x11, 0x90]; // AAC-LC 48 kHz stereo
        let dc = [&[4u8, 13 + 4, 0x40][..], &[0; 12], &asc].concat();
        let es = [&[3u8, 3 + dc.len() as u8, 0, 0, 0][..], &dc].concat();
        let mut a = vec![0u8; 28];
        a.extend(bx(b"esds", &[&[0; 4][..], &es].concat()));
        let au = [
            bx(b"stsd", &[words(&[0, 1]), bx(b"mp4a", &a)].concat()),
            full(b"stts", &[1, 4, 1024]),
            full(b"stsc", &[1, 1, 2, 1]),
            full(b"stsz", &[3, 4]),
            full(b"stco", &[2, at[1], at[3]]),
        ]
        .concat();
        [full(b"mvhd", &[0, 0, 1000, 400]), trak(b"vide", 1000, vs), trak(b"soun", 48000, au)].concat()
    }

    fn err(r: Result<Movie, Bad>) -> Bad {
        r.err().expect("must be refused")
    }

    #[test]
    fn samples_in_order_with_times_and_keys() {
        let m = Movie::parse(moov(&T::default(), [100, 114, 120, 134])).unwrap();
        assert_eq!((m.video_config.width, m.video_config.height, m.video_config.nal_len, m.video_config.reorders), (1280, 720, 4, true));
        assert_eq!(m.audio.as_ref().map(|(_, c)| (c.rate, c.channels)), Some((48000, 2)));
        assert_eq!(m.duration_us, 400_000);
        let mut c = Cursor::default();
        let mut v = Vec::new();
        while let Some(s) = m.next_video(&mut c).unwrap() {
            v.push((s.offset, s.size, s.dts_us, s.pts_us, s.key));
        }
        assert_eq!(v, vec![(100, 9, 0, 100_000, true), (109, 5, 100_000, 400_000, false), (120, 5, 200_000, 300_000, false), (125, 9, 300_000, 400_000, true)]);
        let mut c = Cursor::default();
        let a: Vec<u64> = std::iter::from_fn(|| m.next_audio(&mut c).unwrap()).map(|s| s.offset).collect();
        assert_eq!(a, vec![114, 117, 134, 137]);
        let (mut v, _, at) = m.seek(350_000).unwrap();
        assert_eq!((m.next_video(&mut v).unwrap().unwrap().offset, at), (100, 0));
        let (mut v, _, at) = m.seek(9_000_000).unwrap();
        assert_eq!((m.next_video(&mut v).unwrap().unwrap().offset, at), (125, 300_000));
    }

    #[test]
    fn protected_and_unplayable_files_are_refused() {
        let at = [0; 4];
        let with = |t: T| err(Movie::parse(moov(&t, at)));
        assert_eq!(with(T { entry: *b"encv", ..T::default() }), Bad::Protected);
        assert_eq!(with(T { extra: bx(b"sinf", &[]), ..T::default() }), Bad::Protected);
        assert_eq!(err(Movie::parse([moov(&T::default(), at), bx(b"pssh", &[0; 24])].concat())), Bad::Protected);
        assert_eq!(with(T { entry: *b"hvc1", ..T::default() }), Unsupported("HEVC video"));
        assert_eq!(err(Movie::parse([moov(&T::default(), at), bx(b"mvex", &[])].concat())), Unsupported("fragmented MP4"));
    }

    #[test]
    fn hostile_tables() {
        for stsc in [vec![], vec![1, 0, 1], vec![2, 1, 1], vec![1, 1, 1, 1, 1, 1]] {
            assert!(matches!(Movie::parse(moov(&T { stsc, ..T::default() }, [0; 4])), Err(Broken(_))));
        }
        // more samples than the chunks hold, and a sample too large: an error while reading, no loop
        let run = |t: T| {
            let m = Movie::parse(moov(&t, [0; 4])).unwrap();
            let mut c = Cursor::default();
            loop {
                match m.next_video(&mut c) {
                    Ok(Some(_)) => {}
                    Ok(None) => return None,
                    Err(e) => return Some(e),
                }
            }
        };
        assert!(run(T { vsizes: vec![5; 5], ..T::default() }).is_some());
        assert!(run(T { vsizes: vec![5, u32::MAX, 5, 5], ..T::default() }).is_some());
        // a count far past its box
        let good = moov(&T::default(), [0; 4]);
        let p = good.windows(4).position(|w| w == b"stsz").unwrap();
        let mut b = good.clone();
        b[p + 12..p + 16].copy_from_slice(&1_999_999u32.to_be_bytes());
        assert!(Movie::parse(b).is_err());
    }

    /// Every cut and every single changed byte of a small index: an answer, never a panic or a hang.
    #[test]
    fn damaged_files_never_panic() {
        let good = moov(&T::default(), [100, 114, 120, 134]);
        let walk = |b: Vec<u8>| {
            if let Ok(m) = Movie::parse(b) {
                let mut c = Cursor::default();
                while let Ok(Some(_)) = m.next_video(&mut c) {}
                let mut c = Cursor::default();
                while let Ok(Some(_)) = m.next_audio(&mut c) {}
                let _ = m.seek(200_000);
            }
        };
        for n in 0..good.len() {
            walk(good[..n].to_vec());
            for x in [0u8, 1, 0x7f, 0x80, 0xff] {
                let mut b = good.clone();
                b[n] = x;
                walk(b);
            }
        }
    }

    #[test]
    fn frames_and_headers() {
        assert!(check_frame(&[0, 0, 0, 1, 0x65, 0, 0, 0, 2, 1, 2], 4));
        for f in [&[][..], &[0, 0, 0], &[0, 0, 0, 0], &[0, 0, 0, 9, 1], &[0xff, 0xff, 0xff, 0xff, 1]] {
            assert!(!check_frame(f, 4));
        }
        assert_eq!(header(&[0, 0, 0, 7, b'f', b'r', b'e', b'e']), Err(Broken("box length")));
        assert_eq!(header(&[0, 0, 0, 1, b'm', b'd', b'a', b't']), Err(Broken("box header")));
        assert_eq!(header(&[0, 0, 0, 0, b'm', b'd', b'a', b't']), Ok((*b"mdat", 8, None)));
    }
}
