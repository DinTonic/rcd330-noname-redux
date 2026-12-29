//! Frame gap histograms of one session (logging only; docs/translator.md, "Gap lines").
//!
//! The screen thread adds to fixed atomic bins (relaxed adds, no lock, no allocation); the reporter (stats.rs)
//! writes a `gaps:` line every 10 s with frames, and `gaps total:` and `gapsum:` at the session's end. Every
//! frame is counted, so no line cap hides data. The bins do not depend on one threshold, unlike the hitch lines.
use std::sync::atomic::{AtomicU64, Ordering};

/// Gap bins (arrival, made, write, presentation step): <25, 25-40, 40-48, 48-56, 56-70, 70-100, >=100 ms.
pub const GAP_EDGES_US: [u64; 6] = [25_000, 40_000, 48_000, 56_000, 70_000, 100_000];
/// Signed difference bins (arrival gap minus made gap, made step minus write gap):
/// <-10, -10..-3, -3..3, 3..10, 10..20, 20..35, >=35 ms.
pub const DIFF_EDGES_US: [i64; 6] = [-10_000, -3_000, 3_000, 10_000, 20_000, 35_000];
/// Our hand-off (whole frame read to written to the radio): <0.5, 0.5-1, 1-2, 2-4, 4-8, 8-16, >=16 ms.
pub const HAND_EDGES_US: [u64; 6] = [500, 1_000, 2_000, 4_000, 8_000, 16_000];
/// A touch to the first frame after it: <10, 10-20, 20-35, 35-50, 50-100, >=100 ms.
pub const TOUCH_EDGES_US: [u64; 5] = [10_000, 20_000, 35_000, 50_000, 100_000];
/// Frame size classes by body bytes: s <10 KB, m 10-30 KB, b >=30 KB.
pub const SMALL_MAX: usize = 10 * 1024;
pub const MID_MAX: usize = 30 * 1024;
/// Gaps from this long are attributed in `gapsum`.
pub const ATTR_NS: u64 = 40_000_000;
/// Arrival later than made by this much or more = arrived late.
pub const LATE_NS: i64 = 10_000_000;
/// A touch counts for `touch` only when no frame had come for this long before it (a still screen).
pub const TOUCH_IDLE_NS: u64 = 50_000_000;

pub fn gap_bin(ns: u64) -> usize {
    let us = ns / 1000;
    GAP_EDGES_US.iter().filter(|e| us >= **e).count()
}
pub fn diff_bin(ns: i64) -> usize {
    let us = ns / 1000;
    DIFF_EDGES_US.iter().filter(|e| us >= **e).count()
}
pub fn hand_bin(ns: u64) -> usize {
    let us = ns / 1000;
    HAND_EDGES_US.iter().filter(|e| us >= **e).count()
}
pub fn touch_bin(ns: u64) -> usize {
    let us = ns / 1000;
    TOUCH_EDGES_US.iter().filter(|e| us >= **e).count()
}
pub fn size_class(bytes: usize) -> usize {
    if bytes < SMALL_MAX { 0 } else if bytes < MID_MAX { 1 } else { 2 }
}

/// Why a gap of ATTR_NS or more happened.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cause {
    /// the iPhone made no frame sooner (arrival gap within LATE_NS of its own gap)
    Made,
    /// made on time, arrived late (Wi-Fi or the iPhone's sending); size class of the frame
    Late(usize),
    /// made on time, and we were still busy with the previous frame for at least half the lateness
    Ours,
    /// no usable frame time
    Unknown,
}

/// Fixed priority: no time, made late, ours, arrived late. None below ATTR_NS.
pub fn attribute(gap: u64, own: Option<u64>, busy: u64, size: usize) -> Option<Cause> {
    if gap < ATTR_NS {
        return None;
    }
    let Some(o) = own else { return Some(Cause::Unknown) };
    let lag = gap as i64 - o as i64;
    if lag < LATE_NS {
        return Some(Cause::Made);
    }
    if busy.saturating_mul(2) >= lag as u64 {
        return Some(Cause::Ours);
    }
    Some(Cause::Late(size_class(size)))
}

// flat counter layout
const ARR: usize = 0; // [size 3][gap 7]
const OWN: usize = ARR + 21; // [size 3][gap 7]
const OWN_NONE: usize = OWN + 21;
const LAG: usize = OWN_NONE + 1; // [size 3][diff 7]
const BIG_ARR: usize = LAG + 21; // the frame after a >=30 KB one
const BIG_OWN: usize = BIG_ARR + 7;
const LATE_OWN: usize = BIG_OWN + 7; // own gap of the frame after one that arrived late
const TOUCH: usize = LATE_OWN + 7; // 6
const HAND: usize = TOUCH + 6; // 7
const WGAP: usize = HAND + 7; // 7
const PTSW: usize = WGAP + 7; // 7
const CAUSE: usize = PTSW + 7; // made, late s/m/b, ours, unknown
const CAUSE_MO: usize = CAUSE + 6; // the same, in motion
const FRAMES: usize = CAUSE_MO + 6;
const WRITTEN: usize = FRAMES + 1;
const PTS_CHANGED: usize = WRITTEN + 1;
const N: usize = PTS_CHANGED + 1;

/// The screen thread's state between frames of one stream.
#[derive(Default)]
pub struct Track {
    prev_big: bool,
    prev_late: bool,
}

pub struct GapCounters {
    win: [AtomicU64; N],
    tot: [AtomicU64; N],
}

impl Default for GapCounters {
    fn default() -> GapCounters {
        GapCounters { win: std::array::from_fn(|_| AtomicU64::new(0)), tot: std::array::from_fn(|_| AtomicU64::new(0)) }
    }
}

fn cause_ix(c: Cause) -> usize {
    match c {
        Cause::Made => 0,
        Cause::Late(s) => 1 + s.min(2),
        Cause::Ours => 4,
        Cause::Unknown => 5,
    }
}

impl GapCounters {
    fn add(&self, i: usize) {
        self.win[i].fetch_add(1, Ordering::Relaxed);
    }

    /// A video frame read from the iPhone (not the first of a stream): `gap` its arrival gap, `own` the iPhone's
    /// own gap, `size` body bytes, `busy` our time on the previous frame, `visible` the picture in motion.
    pub fn arrival(&self, tr: &mut Track, gap: u64, own: Option<u64>, size: usize, busy: u64, visible: bool) {
        let s = size_class(size);
        let g = gap_bin(gap);
        self.add(FRAMES);
        self.add(ARR + s * 7 + g);
        let mut late = false;
        match own {
            Some(o) => {
                self.add(OWN + s * 7 + gap_bin(o));
                let lag = gap as i64 - o as i64;
                self.add(LAG + s * 7 + diff_bin(lag));
                late = lag >= LATE_NS;
                if tr.prev_late {
                    self.add(LATE_OWN + gap_bin(o));
                }
            }
            None => self.add(OWN_NONE),
        }
        if tr.prev_big {
            self.add(BIG_ARR + g);
            if let Some(o) = own {
                self.add(BIG_OWN + gap_bin(o));
            }
        }
        if let Some(c) = attribute(gap, own, busy, size) {
            self.add(CAUSE + cause_ix(c));
            if visible {
                self.add(CAUSE_MO + cause_ix(c));
            }
        }
        tr.prev_big = s == 2;
        tr.prev_late = late;
    }

    /// The first frame after a touch sent on a still screen, `ns` after the touch.
    pub fn touch(&self, ns: u64) {
        self.add(TOUCH + touch_bin(ns));
    }

    /// A video frame written to the radio: `hand` from read in to written, `wgap` since the previous write,
    /// `pts_step` its frame time step against the previous written frame, `pts_same` its header time unchanged.
    pub fn written(&self, hand: u64, wgap: Option<u64>, pts_step: Option<u64>, pts_same: bool) {
        self.add(WRITTEN);
        self.add(HAND + hand_bin(hand));
        if let Some(w) = wgap {
            self.add(WGAP + gap_bin(w));
            if let Some(p) = pts_step {
                self.add(PTSW + diff_bin(p as i64 - w as i64));
            }
        }
        if !pts_same {
            self.add(PTS_CHANGED);
        }
    }

    /// The window's line (counters moved into the totals); None when it had no frame.
    pub fn take_line(&self, t_secs: f64) -> Option<String> {
        let v: Vec<u64> = (0..N).map(|i| {
            let x = self.win[i].swap(0, Ordering::Relaxed);
            self.tot[i].fetch_add(x, Ordering::Relaxed);
            x
        }).collect();
        if v[FRAMES] == 0 && v[WRITTEN] == 0 && v[TOUCH..TOUCH + 6].iter().all(|x| *x == 0) {
            return None;
        }
        Some(format!("gaps: t={t_secs:.0} {}", fields(&v)))
    }

    /// The session's totals (call `take_line` first so the last window is in).
    pub fn total_line(&self) -> String {
        let v: Vec<u64> = (0..N).map(|i| self.tot[i].load(Ordering::Relaxed)).collect();
        format!("gaps total: {}", fields(&v))
    }

    /// The session's attribution of gaps from ATTR_NS.
    pub fn sum_line(&self) -> String {
        let v: Vec<u64> = (0..N).map(|i| self.tot[i].load(Ordering::Relaxed)).collect();
        let part = |b: usize| {
            let c = &v[b..b + 6];
            format!("made_late={} arrived_late={} (s/m/b {}/{}/{}) ours={} unknown={}", c[0], c[1] + c[2] + c[3], c[1], c[2], c[3], c[4], c[5])
        };
        let n: u64 = v[CAUSE..CAUSE + 6].iter().sum();
        let nm: u64 = v[CAUSE_MO..CAUSE_MO + 6].iter().sum();
        format!(
            "gapsum: gaps from {} ms: {n} of {} frames: {}; in motion {nm}: {}; pts to the radio = the iPhone's frame times, changed {}",
            ATTR_NS / 1_000_000, v[FRAMES], part(CAUSE), part(CAUSE_MO), v[PTS_CHANGED]
        )
    }
}

fn bins(v: &[u64]) -> String {
    v.iter().map(|x| x.to_string()).collect::<Vec<_>>().join("/")
}

fn fields(v: &[u64]) -> String {
    let h = |b: usize, k: usize| bins(&v[b..b + k]);
    format!(
        "n={} arr_s={} arr_m={} arr_b={} own_s={} own_m={} own_b={} own_none={} lag_s={} lag_m={} lag_b={} afterbig_arr={} afterbig_own={} afterlate_own={} touch={} out={} hand={} wgap={} ptsw={} pts_changed={}",
        v[FRAMES], h(ARR, 7), h(ARR + 7, 7), h(ARR + 14, 7), h(OWN, 7), h(OWN + 7, 7), h(OWN + 14, 7), v[OWN_NONE],
        h(LAG, 7), h(LAG + 7, 7), h(LAG + 14, 7), h(BIG_ARR, 7), h(BIG_OWN, 7), h(LATE_OWN, 7), h(TOUCH, 6),
        v[WRITTEN], h(HAND, 7), h(WGAP, 7), h(PTSW, 7), v[PTS_CHANGED]
    )
}
