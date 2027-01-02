// SPDX-License-Identifier: GPL-3.0-or-later
//
// From navsd.rs of https://github.com/DinTonic/rcd330-desay-redux (THIRD-PARTY.md). Changed for this project: answers
// before updates, a hold after the Reset, other arrows with the junction's side streets, signed exit angles, the compass,
// the current street, a plainer input, other tests.
//
//! The server side of BAP navigation (LSG 0x32, data format 3.0) for a PQ cluster. No I/O; the time is passed in.
//!   - at start a Reset on BAP_Config;
//!   - Get is answered with Status, GetAll with every property in function order (byte sequences with a 16-bit LE
//!     length);
//!   - the arrow (0x16) is an array: a change is announced, the cluster asks, the whole array is the answer;
//!   - nothing sent for 1 s: one heartbeat with the next property in turn;
//!   - a request for a function we do not have gets no answer.

use super::{bap, font};
use std::collections::BTreeMap;
use std::time::Duration;

pub const LSG: u8 = 0x32;

const GETALL: u8 = 0x01;
const BAP_CONFIG: u8 = 0x02;
const FUNCTION_LIST: u8 = 0x03;
const HEARTBEAT: u8 = 0x04;
const OP_STATE: u8 = 0x0F;
const COMPASS: u8 = 0x10;
const RG_STATUS: u8 = 0x11;
const DIST_NEXT: u8 = 0x12;
const POSITION: u8 = 0x13;
const TURN_TO: u8 = 0x14;
const DIST_TIME: u8 = 0x15;
const MANEUVER: u8 = 0x16;

const RAW: [u8; 5] = [BAP_CONFIG, HEARTBEAT, OP_STATE, COMPASS, RG_STATUS]; // no length in the GetAll answer
const SEGMENTED: [u8; 7] = [GETALL, FUNCTION_LIST, DIST_NEXT, POSITION, TURN_TO, DIST_TIME, MANEUVER];
/// The arrow before the texts: a long name takes many frames.
const UPDATE_ORDER: [u8; 8] = [OP_STATE, COMPASS, RG_STATUS, MANEUVER, DIST_NEXT, TURN_TO, POSITION, DIST_TIME];
const TEXT_MAX: usize = 74;
/// The current street is cut shorter: the GetAll answer carries both texts.
const HERE_MAX: usize = 40;
/// The bar runs over the last stretch before a turn, metres.
const BAR_MAX: u32 = 300;
const BAR_MIN: u32 = 50;
/// Farther from the turn the page without an arrow is shown: only that one has the arrival time.
const ARROW_FROM: u32 = 1500;
/// Letters that fit into the street line.
const ROOM: usize = 17;
const SIDES_MAX: usize = 16;

const BEAT: Duration = Duration::from_millis(1000);
/// After a Reset new values wait for the first GetAll, at most this long: its answer stays short.
const HOLD: Duration = Duration::from_secs(2);
/// The cluster's time to fetch a new arrow before anything else goes out.
const ARROW_FIRST: Duration = Duration::from_millis(300);
/// An announced arrow nobody asked for: announced once more, as "all changed".
const ASK_WAIT: Duration = Duration::from_secs(2);

// Main elements
pub const NO_SYMBOL: u8 = 0x00;
pub const ARRIVED: u8 = 0x03;
pub const FOLLOW: u8 = 0x0B;
pub const TURN: u8 = 0x0D;
pub const EXIT_RIGHT: u8 = 0x0F;
pub const EXIT_LEFT: u8 = 0x10;
pub const FORK: u8 = 0x13;
pub const ROUNDABOUT_RIGHT: u8 = 0x15; // right-hand traffic
pub const ROUNDABOUT_LEFT: u8 = 0x16;
pub const UTURN: u8 = 0x19;
const LAST_ELEMENT: u8 = 0x1F;
/// The phone's type for straight on.
const STRAIGHT: u32 = 3;

// Directions: 360/256 degrees a step, counter-clockwise from straight ahead
pub const AHEAD: u8 = 0x00;
pub const HALF_LEFT: u8 = 0x20;
pub const LEFT: u8 = 0x40;
pub const SHARP_LEFT: u8 = 0x60;
pub const BACK: u8 = 0x80;
pub const SHARP_RIGHT: u8 = 0xA0;
pub const RIGHT: u8 = 0xC0;
pub const HALF_RIGHT: u8 = 0xE0;
/// As a direction of FOLLOW: none. As a side street of an exit: the main road.
pub const ROAD: u8 = 0xFF;

pub const METER: u8 = 0;
pub const KILOMETER: u8 = 1;
pub const YARD: u8 = 2;
pub const FEET: u8 = 3;
pub const MILE: u8 = 4;

/// One arrow: main element, direction, side streets (directions).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sign {
    pub main: u8,
    pub dir: u8,
    pub sides: Vec<u8>,
}

impl Sign {
    pub fn new(main: u8, dir: u8, sides: &[u8]) -> Sign {
        Sign { main, dir, sides: sides.to_vec() }
    }
}

/// A local time of day and its date.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clock {
    pub minute: u8,
    pub hour: u8,
    pub day: u8,
    pub month: u8,
    /// of the century
    pub year: u8,
}

/// Seconds since 1970 in UTC and the zone's minutes; None outside 2020..2099.
pub fn clock(utc: u64, zone: i32) -> Option<Clock> {
    if !(1_577_836_800..4_070_908_800).contains(&utc) || zone.abs() > 14 * 60 {
        return None;
    }
    let min = (utc / 60) as i64 + i64::from(zone);
    // days to a date, years from 1 March
    let (z, m) = (min.div_euclid(1440) + 719_468, min.rem_euclid(1440));
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    Some(Clock { minute: (m % 60) as u8, hour: (m / 60) as u8, day: (doy - (153 * mp + 2) / 5 + 1) as u8, month: month as u8, year: (year % 100) as u8 })
}

/// What the cluster should show. Distances are (value x 10, unit).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Guidance {
    pub active: bool,
    pub sign: Option<Sign>,
    pub distance: Option<(i32, u8)>,
    /// 0-100 %, empty at the turn.
    pub bar: Option<u8>,
    pub street: String,
    /// the street the car is on
    pub here: String,
    pub dest_distance: Option<(i32, u8)>,
    pub dest_minutes: Option<u32>,
    /// shown in place of the minutes left
    pub arrival: Option<Clock>,
    /// Symbol (0-15, clockwise from north) and degrees.
    pub compass: Option<(u8, Option<u16>)>,
}

impl Guidance {
    pub fn shows_something(&self) -> bool {
        self.active || self.compass.is_some()
    }

    /// The bar hides the cluster's own number, which never goes below 100 m: the distance goes before the street.
    fn turn_to(&self) -> String {
        match self.distance.filter(|d| d.0 > 0 && self.bar.is_some()) {
            Some((v, unit)) => {
                let unit = match unit {
                    METER => "m",
                    KILOMETER => "km",
                    YARD => "yd",
                    FEET => "ft",
                    _ => "mi",
                };
                let d = format!("{} {unit} ", f64::from(v) / 10.0);
                format!("{d}{}", font::street(&self.street, ROOM - d.len().min(ROOM))).trim_end().to_string()
            }
            None => font::street(&self.street, ROOM),
        }
    }

    fn properties(&self) -> Vec<(u8, Vec<u8>)> {
        let idle = Guidance::default();
        let g = if self.active { self } else { &idle };
        let compass = match self.compass {
            Some((symbol, deg)) => {
                let d = deg.unwrap_or(0xFFFF).to_le_bytes();
                vec![symbol, d[0], d[1]]
            }
            None => vec![0xFF; 3],
        };
        vec![
            (OP_STATE, vec![0]),
            (COMPASS, compass),
            (RG_STATUS, vec![g.active as u8]),
            (TURN_TO, text(&g.turn_to(), TEXT_MAX)),
            (POSITION, text(&font::street(&g.here, ROOM), HERE_MAX)),
            (DIST_NEXT, dist_next(g.distance, g.bar)),
            (DIST_TIME, dist_time(g.dest_distance, g.dest_minutes, g.arrival)),
            (MANEUVER, array(g.sign.as_ref())),
        ]
    }
}

/// A length byte, then UTF-8 cut on a character boundary; control characters become spaces.
fn text(s: &str, max: usize) -> Vec<u8> {
    let clean: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let mut cut = clean.len().min(max);
    while !clean.is_char_boundary(cut) {
        cut -= 1;
    }
    let mut v = vec![cut as u8];
    v.extend_from_slice(&clean.as_bytes()[..cut]);
    v
}

fn function_list() -> Vec<u8> {
    let mut b = vec![0u8; 8];
    for f in [BAP_CONFIG, FUNCTION_LIST, HEARTBEAT, OP_STATE, COMPASS, RG_STATUS, DIST_NEXT, POSITION, TURN_TO, DIST_TIME, MANEUVER] {
        b[(f / 8) as usize] |= 0x80 >> (f % 8);
    }
    b
}

fn dist_next(d: Option<(i32, u8)>, bar: Option<u8>) -> Vec<u8> {
    let (v, unit) = d.unwrap_or((-1, 0xFF));
    let mut b = v.to_le_bytes().to_vec();
    b.push(unit);
    b.extend(match bar {
        Some(p) => [1, ((p.min(100) as u32 * 254 + 50) / 100) as u8],
        None => [0, 0],
    });
    b
}

fn dist_time(d: Option<(i32, u8)>, minutes: Option<u32>, arrival: Option<Clock>) -> Vec<u8> {
    let (v, unit) = d.unwrap_or((-1, 0));
    let mut b = v.to_le_bytes().to_vec();
    if let Some(c) = arrival {
        b.extend([unit, 0x10, c.minute, c.hour, c.day, c.month, c.year]); // 1 = arrival, 0 = 24 hours
        return b;
    }
    b.extend([unit, 0]); // 0 = time left
    b.extend(match minutes {
        Some(m) => [(m % 60) as u8, (m / 60).min(254) as u8],
        None => [0xFF, 0xFF],
    });
    b.extend([0xFF; 3]);
    b
}

/// Header [0, start 0, count 1], then the record; an empty record clears.
fn array(s: Option<&Sign>) -> Vec<u8> {
    let mut v = vec![0, 0, 1];
    match s {
        Some(s) if s.main <= LAST_ELEMENT => {
            let sides = &s.sides[..s.sides.len().min(SIDES_MAX)];
            v.extend([s.main, s.dir, 0, sides.len() as u8]);
            v.extend_from_slice(sides);
        }
        Some(_) => v.extend([FOLLOW, ROAD, 0, 0]),
        None => v.extend([NO_SYMBOL, 0, 0, 0]),
    }
    v
}

/// What the cluster asked for so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Asked {
    pub config: u32,
    pub all: u32,
    pub arrow: u32,
    pub other: u32,
}

pub struct NavSd {
    rx: bap::Reassembler,
    props: BTreeMap<u8, Vec<u8>>, // all but the array
    array: Vec<u8>,
    wanted: Guidance,
    reset: bool,
    hold: Option<Duration>, // until
    answers: Vec<u8>,       // functions asked for
    changed: Vec<u8>,
    announced: Option<Duration>, // the arrow, not asked for yet
    last_tx: Duration,
    beat: usize,
    pub asked: Asked,
}

impl NavSd {
    pub fn new() -> NavSd {
        let mut n = NavSd {
            rx: bap::Reassembler::default(),
            props: BTreeMap::from([(BAP_CONFIG, vec![3, 0, LSG, 0, 3, 0]), (FUNCTION_LIST, function_list()), (HEARTBEAT, vec![10])]),
            array: Vec::new(),
            wanted: Guidance::default(),
            reset: false,
            hold: None,
            answers: Vec::new(),
            changed: Vec::new(),
            announced: None,
            last_tx: Duration::ZERO,
            beat: 0,
            asked: Asked::default(),
        };
        n.apply(&Guidance::default());
        n.changed.clear();
        n
    }

    /// On the bus (again): a Reset, then everything from idle values on.
    pub fn start(&mut self) {
        self.rx = bap::Reassembler::default();
        self.apply(&Guidance::default());
        self.answers.clear();
        self.changed.clear();
        self.announced = None;
        self.reset = true;
    }

    pub fn set(&mut self, g: &Guidance) {
        self.wanted = g.clone();
        if !self.reset && self.hold.is_none() {
            self.apply(g);
        }
    }

    fn apply(&mut self, g: &Guidance) {
        for (f, v) in g.properties() {
            let old = if f == MANEUVER { Some(std::mem::replace(&mut self.array, v.clone())) } else { self.props.insert(f, v.clone()) };
            if old.as_ref() != Some(&v) && !self.changed.contains(&f) {
                self.changed.push(f);
            }
        }
    }

    fn release(&mut self) {
        if self.hold.take().is_some() {
            let g = self.wanted.clone();
            self.apply(&g);
        }
    }

    /// Something may have been lost: every value goes out again.
    pub fn resend(&mut self) {
        self.changed = UPDATE_ORDER.to_vec();
    }

    /// True when the cluster has been told everything and has fetched the arrow.
    pub fn settled(&self) -> bool {
        !self.reset && self.hold.is_none() && self.answers.is_empty() && self.changed.is_empty() && self.announced.is_none()
    }

    /// One frame of CAN 0x67C, whatever its LSG.
    pub fn feed(&mut self, frame: &[u8], now: Duration) {
        let Some(m) = self.rx.feed(frame, now) else { return };
        if m.lsg != LSG || m.op != bap::GET {
            return;
        }
        // extra bytes after a Get are padding
        match m.fct {
            BAP_CONFIG => self.asked.config += 1,
            GETALL => self.asked.all += 1,
            MANEUVER => self.asked.arrow += 1,
            _ => self.asked.other += 1,
        }
        let known = m.fct == GETALL || m.fct == MANEUVER || self.props.contains_key(&m.fct);
        if known && !self.answers.contains(&m.fct) {
            self.answers.push(m.fct);
        }
    }

    fn out(&mut self, op: u8, fct: u8, data: &[u8], now: Duration) -> Vec<Vec<u8>> {
        self.last_tx = now;
        bap::encode(op, LSG, fct, data, 0, SEGMENTED.contains(&fct))
    }

    fn all(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (f, v) in &self.props {
            if !RAW.contains(f) {
                out.extend_from_slice(&(v.len() as u16).to_le_bytes());
            }
            out.extend_from_slice(v);
        }
        out
    }

    /// The Reset, or the answer to the oldest request.
    pub fn answer(&mut self, now: Duration) -> Option<Vec<Vec<u8>>> {
        if std::mem::take(&mut self.reset) {
            self.hold = Some(now + HOLD);
            let v = self.props[&BAP_CONFIG].clone();
            return Some(self.out(bap::RESET, BAP_CONFIG, &v, now));
        }
        if self.answers.is_empty() {
            return None;
        }
        let f = self.answers.remove(0);
        let data = match f {
            GETALL => self.all(),
            MANEUVER => self.array.clone(),
            _ => self.props[&f].clone(),
        };
        if f == GETALL {
            self.changed.retain(|c| *c == MANEUVER);
            self.release();
        } else {
            self.changed.retain(|c| *c != f);
        }
        if f == MANEUVER {
            self.announced = None;
        }
        Some(self.out(bap::STATUS, f, &data, now))
    }

    /// The next changed value, else a heartbeat when one is due.
    pub fn update(&mut self, now: Duration) -> Option<Vec<Vec<u8>>> {
        if self.hold.is_some_and(|t| now >= t) {
            self.release();
        }
        if self.announced.is_some_and(|t| now < t + ARROW_FIRST) {
            return None;
        }
        if let Some(f) = UPDATE_ORDER.into_iter().find(|f| self.changed.contains(f)) {
            self.changed.retain(|c| *c != f);
            if f == MANEUVER {
                self.announced = Some(now);
                let head = self.array[..3].to_vec();
                return Some(self.out(bap::HEARTBEAT, f, &head, now));
            }
            let v = self.props[&f].clone();
            return Some(self.out(bap::STATUS, f, &v, now));
        }
        if self.announced.is_some_and(|t| now >= t + ASK_WAIT) {
            self.announced = None;
            return Some(self.out(bap::HEARTBEAT, MANEUVER, &[0, 0, 0xFF], now));
        }
        if now < self.last_tx + BEAT {
            return None;
        }
        let (f, v) = self.props.iter().nth(self.beat % self.props.len()).map(|(f, v)| (*f, v.clone()))?;
        self.beat += 1;
        Some(self.out(bap::HEARTBEAT, f, &v, now))
    }
}

// ---- from the phone's route guidance

/// Route guidance as the iPhone gives it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NavInput {
    pub active: bool,
    /// iAP2's manoeuvre type.
    pub maneuver: u32,
    pub left_traffic: bool,
    /// Degrees from straight ahead, negative = left.
    pub angle: Option<i32>,
    /// The junction's other roads, degrees as above.
    pub arms: Vec<i32>,
    /// From the turn before to this one.
    pub step_m: Option<u32>,
    pub dist_m: Option<u32>,
    /// The phone's own figure: value x 10 and unit.
    pub shown: Option<(i32, u8)>,
    pub dest_m: Option<u32>,
    pub time_s: Option<u32>,
    pub arrival: Option<Clock>,
    pub road: String,
    pub here: String,
}

/// An exit angle as one of the eight directions; left and right are wide, the diagonals narrow.
fn sector(angle: i32) -> u8 {
    match angle.rem_euclid(360) {
        0..=33 | 327..=359 => AHEAD,
        34..=56 => HALF_RIGHT,
        57..=123 => RIGHT,
        124..=168 => SHARP_RIGHT,
        169..=191 => BACK,
        192..=236 => SHARP_LEFT,
        237..=303 => LEFT,
        _ => HALF_LEFT,
    }
}

/// A road of a junction as the nearest of the eight directions.
fn eighth(angle: i32) -> u8 {
    let clockwise = (angle.rem_euclid(360) * 2 + 45) / 90 % 8;
    ((8 - clockwise) % 8 * 0x20) as u8
}

/// The crossing roads for an arrow; of a roundabout only the exits passed before ours. The road we come from is never one.
fn side_roads(s: &Sign, left_traffic: bool, angle: Option<i32>, arms: &[i32]) -> Vec<u8> {
    let turned = |a: i32| (a + 180).rem_euclid(360) - 180; // -180..180
    let code = match s.main {
        TURN => eighth,
        ROUNDABOUT_RIGHT | ROUNDABOUT_LEFT if angle.is_some() => sector,
        _ => return Vec::new(),
    };
    let passed = |a: i32| s.main == TURN || s.dir == BACK || angle.is_none_or(|e| if left_traffic { turned(a) < turned(e) } else { turned(a) > turned(e) });
    let there: Vec<u8> = arms.iter().filter(|a| passed(**a)).map(|a| code(*a)).collect();
    [AHEAD, HALF_LEFT, HALF_RIGHT, LEFT, RIGHT, SHARP_LEFT, SHARP_RIGHT].into_iter().filter(|c| *c != s.dir && there.contains(c)).collect()
}

/// The arrow for a manoeuvre type.
pub fn sign(kind: u32, left_traffic: bool, angle: Option<i32>) -> Sign {
    let angle = angle.filter(|a| (-360..=360).contains(a));
    // without an angle: U-turns cross the other lane, ramps are on the slow side
    // (straight back has no side either)
    let to_left = |default: bool| angle.filter(|a| a % 180 != 0).map_or(default, |a| a < 0);
    let exit = |left: bool| if left { Sign::new(EXIT_LEFT, LEFT, &[ROAD]) } else { Sign::new(EXIT_RIGHT, RIGHT, &[ROAD]) };
    let roundabout = |guess: u8| {
        let dir = match angle {
            Some(a) => sector(a),
            None if left_traffic => guess.wrapping_neg(),
            None => guess,
        };
        Sign::new(if left_traffic { ROUNDABOUT_LEFT } else { ROUNDABOUT_RIGHT }, dir, &[])
    };
    // the side is the type's, how sharp is the angle's
    let turn = |left: bool| {
        let dir = match angle.filter(|a| a % 180 != 0 && (*a < 0) == left).map_or(90, i32::abs) {
            0..=67 => HALF_LEFT,
            113..=180 => SHARP_LEFT,
            _ => LEFT,
        };
        Sign::new(TURN, if left { dir } else { dir.wrapping_neg() }, &[])
    };
    match kind {
        1 | 20 => turn(true),
        2 | 21 => turn(false),
        47 => Sign::new(TURN, SHARP_LEFT, &[]),
        48 => Sign::new(TURN, SHARP_RIGHT, &[]),
        49 => Sign::new(TURN, HALF_LEFT, &[]),
        50 => Sign::new(TURN, HALF_RIGHT, &[]),
        13 => Sign::new(FORK, LEFT, &[]), // keep left; the drawing has the other road
        14 => Sign::new(FORK, RIGHT, &[]),
        4 | 18 | 26 => Sign::new(UTURN, if to_left(!left_traffic) { LEFT } else { RIGHT }, &[]),
        8 | 9 => exit(to_left(left_traffic)),
        22 | 52 => exit(true),
        23 | 53 => exit(false),
        6 | 7 => roundabout(AHEAD),
        19 => roundabout(BACK),
        28 => roundabout(RIGHT), // exit 1, then 2, 3, later ones
        29 => roundabout(AHEAD),
        30 => roundabout(LEFT),
        31..=46 => roundabout(SHARP_LEFT),
        24 => Sign::new(ARRIVED, LEFT, &[]),
        25 => Sign::new(ARRIVED, RIGHT, &[]),
        10 | 12 | 27 => Sign::new(ARRIVED, AHEAD, &[]),
        _ => Sign::new(FOLLOW, ROAD, &[]),
    }
}

/// Metres as (value x 10, unit): steps of 10 m, one decimal from 1 to 10 km or miles, feet below 0.1 mi.
fn in_units(m: u32, imperial: bool) -> (i32, u8) {
    let m = m.min(100_000_000);
    if !imperial {
        return match m {
            0..=994 => ((m as i32 + 5) / 10 * 100, METER),
            995..=9999 => (((m + 50) / 100) as i32, KILOMETER),
            _ => (((m + 500) / 1000 * 10) as i32, KILOMETER),
        };
    }
    let mi = m as f64 / 1609.344;
    if mi >= 10.0 {
        (mi.round() as i32 * 10, MILE)
    } else if mi >= 0.095 {
        ((mi * 10.0).round() as i32, MILE)
    } else {
        let ft = m as f64 * 3.28084;
        let step = if ft < 100.0 { 10.0 } else { 50.0 };
        (((ft / step).round() * step * 10.0) as i32, FEET)
    }
}

/// The cluster's picture of the phone's guidance: the phone's own figures, but metres to the turn are ours.
pub fn guidance(n: &NavInput) -> Guidance {
    if !n.active {
        return Guidance::default();
    }
    let mut sign = sign(n.maneuver, n.left_traffic, n.angle);
    if n.maneuver == STRAIGHT {
        // over a junction: drawn only with its roads
        let ahead = Sign::new(TURN, AHEAD, &[]);
        if !side_roads(&ahead, n.left_traffic, n.angle, &n.arms).is_empty() {
            sign = ahead;
        }
    }
    let sides = side_roads(&sign, n.left_traffic, n.angle, &n.arms);
    if !sides.is_empty() {
        sign.sides = sides;
    }
    if sign.main != ARRIVED && n.dist_m.is_some_and(|d| d > ARROW_FROM) {
        sign = Sign::new(FOLLOW, ROAD, &[]);
    }
    let full = n.step_m.unwrap_or(BAR_MAX).clamp(BAR_MIN, BAR_MAX);
    let bar = n.dist_m.filter(|d| *d <= full && !matches!(sign.main, ARRIVED | FOLLOW)).map(|d| (d * 100 / full) as u8);
    let imperial = matches!(n.shown, Some((_, YARD | FEET | MILE)));
    Guidance {
        active: true,
        distance: if sign.main == ARRIVED { None } else { n.shown.filter(|s| s.1 != METER || n.dist_m.is_none()).or(n.dist_m.map(|m| in_units(m, imperial))) },
        sign: Some(sign),
        bar,
        street: n.road.trim().to_string(),
        here: n.here.trim().to_string(),
        dest_distance: n.dest_m.map(|m| if imperial { ((m as f64 / 160.9344).round() as i32, MILE) } else if m < 1000 { ((m / 10 * 100) as i32, METER) } else { ((m / 100) as i32 + (m % 100 >= 50) as i32, KILOMETER) }),
        dest_minutes: n.time_s.map(|s| s.div_ceil(60).max(n.dest_m.is_some_and(|m| m > 0) as u32)),
        arrival: n.arrival,
        compass: None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::bap::unhex;
    use super::*;

    fn ms(t: u64) -> Duration {
        Duration::from_millis(t)
    }
    fn frames(s: &str) -> Option<Vec<Vec<u8>>> {
        Some(s.split('|').map(unhex).collect())
    }
    fn input(kind: u32) -> NavInput {
        NavInput { active: true, maneuver: kind, dist_m: Some(250), dest_m: Some(12_300), time_s: Some(17 * 60), road: "Main Street".into(), ..Default::default() }
    }
    /// A server that has sent its Reset and answered the first GetAll.
    fn running() -> NavSd {
        let mut n = NavSd::new();
        n.start();
        n.answer(ms(0));
        n.feed(&unhex("1C 81"), ms(100));
        n.answer(ms(100));
        n
    }

    #[test]
    fn a_whole_exchange() {
        let mut n = NavSd::new();
        n.set(&guidance(&input(2)));
        n.start();
        assert_eq!(n.answer(ms(0)), frames("0C 82 03 00 32 00 03 00"));
        assert_eq!(n.update(ms(50)), None, "new values wait for the first GetAll");
        n.feed(&unhex("1C 81 00 00 00 00 00 00"), ms(100)); // padded
        assert_eq!(
            n.answer(ms(100)),
            frames("80 32 4C 81 03 00 32 00|C0 03 00 08 00 38 01 FE|C1 00 00 00 00 00 0A 00|C2 FF FF FF 00 07 00 FF|\
                    C3 FF FF FF FF 00 00 01|C4 00 00 01 00 00 0B 00|C5 FF FF FF FF 00 00 FF|C6 FF FF FF FF")
        );
        assert_eq!(n.update(ms(200)), frames("4C 91 01"));
        assert_eq!(n.update(ms(200)), frames("80 03 3C 96 00 00 01"));
        n.feed(&unhex("1C 82"), ms(210));
        assert_eq!(n.answer(ms(210)), frames("4C 82 03 00 32 00 03 00"), "an answer overtakes the updates");
        assert_eq!(n.update(ms(220)), None, "the arrow before the texts");
        n.feed(&unhex("80 03 1C 96 00 00 03"), ms(240));
        assert_eq!(n.answer(ms(240)), frames("80 07 4C 96 00 00 01 0D|C0 C0 00 00"));
        assert_eq!(n.update(ms(240)), frames("80 07 4C 92 C4 09 00 00|C0 00 01 D3"));
        assert_eq!(n.update(ms(240)), frames("80 12 4C 94 11 32 35 30|C0 20 6D 20 4D 61 69 6E|C1 20 53 74 72 65 65 74"));
        assert_eq!(n.update(ms(240)), frames("80 0B 4C 95 7B 00 00 00|C0 01 00 11 00 FF FF FF"));
        assert!(n.settled());
        assert_eq!((n.update(ms(1200)), n.update(ms(1240))), (None, frames("3C 82 03 00 32 00 03 00")));
        assert_eq!(n.asked, Asked { config: 1, all: 1, arrow: 1, other: 0 });
    }

    #[test]
    fn arrows_on_the_wire() {
        for (kind, angle, want) in [
            (13, None, "80 07 4C 96 00 00 01 13|C0 40 00 00"),
            (23, None, "80 08 4C 96 00 00 01 0F|C0 C0 00 01 FF"),
            (5, None, "80 07 4C 96 00 00 01 0B|C0 FF 00 00"),
            (6, Some(0), "80 07 4C 96 00 00 01 15|C0 00 00 00"),
        ] {
            let mut n = running();
            n.set(&guidance(&NavInput { angle, ..input(kind) }));
            n.feed(&unhex("80 03 1C 96 00 00 03"), ms(200));
            assert_eq!(n.answer(ms(200)), frames(want), "type {kind}");
        }
    }

    #[test]
    fn directions() {
        let dir = |kind, lht, angle| sign(kind, lht, angle).dir;
        for (a, want) in [(33, AHEAD), (34, HALF_RIGHT), (57, RIGHT), (124, SHARP_RIGHT), (180, BACK), (-169, BACK), (-168, SHARP_LEFT), (-90, LEFT), (-34, HALF_LEFT), (-33, AHEAD)] {
            assert_eq!(dir(28, false, Some(a)), want, "{a}");
            assert_eq!(dir(28, true, Some(a)), want, "{a}: the angle is real in left-hand traffic too");
        }
        assert_eq!([28, 29, 30, 19].map(|k| dir(k, false, None)), [RIGHT, AHEAD, LEFT, BACK]);
        assert_eq!([28, 29, 30, 19].map(|k| dir(k, true, None)), [LEFT, AHEAD, RIGHT, BACK]);
        assert_eq!((dir(4, false, None), dir(4, true, None), dir(4, false, Some(170))), (LEFT, RIGHT, RIGHT));
        assert_eq!([180, -180].map(|a| (dir(4, false, Some(a)), dir(4, true, Some(a)))), [(LEFT, RIGHT); 2]);
        assert_eq!(dir(28, false, Some(1000)), RIGHT, "no real angle");
    }

    #[test]
    fn side_roads_and_the_bar() {
        let g = |kind, angle, arms: &[i32]| guidance(&NavInput { angle, arms: arms.to_vec(), ..input(kind) }).sign.unwrap();
        assert_eq!(g(1, Some(-90), &[0, 90]), Sign::new(TURN, LEFT, &[AHEAD, RIGHT]));
        assert_eq!(g(2, Some(90), &[-45, 0, 85, 180, 2]), Sign::new(TURN, RIGHT, &[AHEAD, HALF_LEFT]), "never our own exit, the way back or one twice");
        assert_eq!((g(2, Some(50), &[]).dir, g(2, Some(-90), &[]).dir, g(1, Some(-140), &[]).dir), (HALF_RIGHT, RIGHT, SHARP_LEFT));
        assert_eq!((g(3, Some(0), &[90]), g(3, Some(0), &[]).main), (Sign::new(TURN, AHEAD, &[RIGHT]), FOLLOW));
        assert_eq!(g(14, Some(20), &[-20]), Sign::new(FORK, RIGHT, &[]));
        assert_eq!(g(29, Some(0), &[90, -90]), Sign::new(ROUNDABOUT_RIGHT, AHEAD, &[RIGHT]), "only exits passed");
        assert_eq!(g(30, Some(-90), &[90, 0, 135]).sides, [AHEAD, RIGHT, SHARP_RIGHT]);
        let bar = |kind, d, step_m| guidance(&NavInput { dist_m: Some(d), step_m, ..input(kind) }).bar;
        assert_eq!([bar(2, 301, None), bar(2, 300, None), bar(2, 150, None), bar(2, 0, None)], [None, Some(100), Some(50), Some(0)]);
        assert_eq!([bar(2, 100, Some(100)), bar(2, 120, Some(100)), bar(5, 100, None)], [Some(100), None, None]);
    }

    #[test]
    fn compass_and_a_lost_arrow_request() {
        let mut n = running();
        n.set(&Guidance { compass: Some((8, None)), ..Default::default() });
        assert_eq!(n.update(ms(200)), frames("4C 90 08 FF FF"));
        n.set(&Guidance { compass: Some((8, Some(158))), ..Default::default() });
        assert_eq!(n.update(ms(300)), frames("4C 90 08 9E 00"));
        n.set(&Guidance { sign: Some(Sign::new(TURN, LEFT, &[])), active: true, ..Default::default() });
        let mut t = 400;
        while n.update(ms(t)) != frames("80 03 3C 96 00 00 01") {
            t += 1;
            assert!(t < 1000);
        }
        let again: Vec<_> = (t + 1..t + 2500).filter_map(|t| n.update(ms(t))).collect();
        assert!(again.contains(&frames("80 03 3C 96 00 00 FF").unwrap()));
    }

    #[test]
    fn arrival_time() {
        let c = |minute, hour, day, month, year| Some(Clock { minute, hour, day, month, year });
        assert_eq!(clock(1_798_934_399, 60), c(59, 0, 3, 1, 27));
        assert_eq!(clock(1_835_395_200, 0), c(0, 0, 29, 2, 28), "a leap day");
        assert_eq!(clock(1_830_297_600, -300), c(0, 19, 31, 12, 27));
        assert_eq!((clock(0, 0), clock(1_798_934_399, 9999)), (None, None));
        assert_eq!(dist_time(Some((123, KILOMETER)), Some(17), c(35, 14, 2, 1, 27)), unhex("7B 00 00 00 01 10 23 0E 02 01 1B"));
    }

    #[test]
    fn texts_and_units() {
        assert_eq!(text("a\tb", 74), [3, b'a', b' ', b'b']);
        let long = text(&"\u{e4}x".repeat(40), 74);
        assert!(long[0] <= 74 && std::str::from_utf8(&long[1..]).is_ok());
        assert_eq!([250, 1290, 12_345].map(|m| in_units(m, false)), [(2500, METER), (13, KILOMETER), (120, KILOMETER)]);
        assert_eq!([25, 483, 20_000].map(|m| in_units(m, true)), [(800, FEET), (3, MILE), (120, MILE)]);
        assert_eq!(guidance(&NavInput { shown: Some((3, MILE)), ..input(2) }).distance, Some((3, MILE)), "the phone's figure");
        let metres = |m| guidance(&NavInput { dist_m: Some(m), shown: Some((1500, METER)), ..input(2) }).distance;
        assert_eq!([0, 4, 7, 143, 207, 994, 999].map(metres).map(Option::unwrap),
            [(0, METER), (0, METER), (100, METER), (1400, METER), (2100, METER), (9900, METER), (10, KILOMETER)]);
        let street = |d, bar, s: &str| Guidance { distance: d, bar, street: s.into(), ..Default::default() }.turn_to();
        assert_eq!(street(Some((800, METER)), Some(30), "Hill Road"), "80 m Hill Road");
        assert_eq!(street(Some((800, METER)), Some(30), "Ulica Kulina bana"), "80 m Ul. Kulina bana");
        let main = |d| guidance(&NavInput { dist_m: Some(d), ..input(2) }).sign.unwrap().main;
        assert_eq!([1501, 1500].map(main), [FOLLOW, TURN]);
        assert_eq!((street(Some((800, METER)), Some(30), ""), street(Some((1, MILE)), Some(30), "A")), ("80 m".into(), "0.1 mi A".into()));
        assert_eq!((street(Some((0, METER)), Some(0), "A"), street(Some((4000, METER)), None, "A"), street(None, Some(9), "A")), ("A".into(), "A".into(), "A".into()));
        assert_eq!(dist_next(None, Some(100)), unhex("FF FF FF FF FF 01 FE"));
    }
}
