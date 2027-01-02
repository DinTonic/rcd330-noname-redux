//! Turn directions from the iPhone (iAP2 messages 0x5201, 0x5202, 0x5204): parser, the current guidance for the
//! instrument cluster, and the test switch (card: wcp-navtest.txt) with its own log. Off by default: nothing runs.
//! Road and place names are never logged, only that they are there and how long they are.
use carplay_iap2_core::spec::{route_guidance_update as rg, route_maneuver as rm};
use carplay_iap2_core::spec::{
    MSG_LANE_GUIDANCE_INFORMATION, MSG_ROUTE_GUIDANCE_MANEUVER_INFORMATION, MSG_ROUTE_GUIDANCE_UPDATE, MSG_START_ROUTE_GUIDANCE_UPDATES,
    MSG_STOP_ROUTE_GUIDANCE_UPDATES,
};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

pub const START: u16 = MSG_START_ROUTE_GUIDANCE_UPDATES;
pub const STOP: u16 = MSG_STOP_ROUTE_GUIDANCE_UPDATES;
pub const UPDATE: u16 = MSG_ROUTE_GUIDANCE_UPDATE;
pub const MANEUVER: u16 = MSG_ROUTE_GUIDANCE_MANEUVER_INFORMATION;
pub const LANES: u16 = MSG_LANE_GUIDANCE_INFORMATION;
/// Our display component's id, the same in the identification and in 0x5200.
pub const COMPONENT: u16 = 0x2C;
/// Manoeuvres and lane groups kept; the identification offers room for fewer.
const KEPT: usize = 128;

pub fn is_guidance(id: u16) -> bool {
    matches!(id, UPDATE | MANEUVER | LANES)
}

// ---------- the data ----------

/// A road, place or app name. Its Debug form is only the length, so no log line can show it.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Name(String);

impl Name {
    pub fn new(v: &[u8]) -> Name {
        let end = v.iter().position(|b| *b == 0).unwrap_or(v.len());
        Name(String::from_utf8_lossy(&v[..end]).into_owned())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Name {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "text({})", self.0.chars().count())
    }
}

/// 0x5202: one manoeuvre of the route, by its index.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Maneuver {
    pub description: Option<Name>,
    /// Apple's manoeuvre type, 0-53
    pub kind: Option<u8>,
    pub road_after: Option<Name>,
    pub distance_m: Option<u32>,
    pub shown_distance: Option<Name>,
    pub shown_unit: Option<u8>,
    /// 0 right-hand traffic, 1 left-hand
    pub driving_side: Option<u8>,
    /// 1 = roundabout
    pub junction: Option<u8>,
    /// the junction's other arms, degrees
    pub arms: Vec<i16>,
    /// the way out, degrees; negative = left
    pub exit_angle: Option<i16>,
    pub lanes: Option<u16>,
    pub exit_info: Option<Name>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lane {
    pub index: Option<u16>,
    pub status: Option<u8>,
    pub angles: Vec<i16>,
    pub highlighted: Option<i16>,
}

/// What the iPhone has said so far. Its updates hold only what changed, so a field stays until a new value comes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Guidance {
    /// the iAP2 link that brings the messages is up
    pub live: bool,
    /// counts every message taken: a reader sees at once whether something is new
    pub serial: u64,
    /// 0 no route, 1 route set, 2 arrived, 3 loading, 4 locating, 5 rerouting, 6 proceed to the route.
    /// 0 also comes for a moment while rerouting.
    pub route_state: Option<u8>,
    /// 0 continue, 1 initial, 2 prepare, 3 execute
    pub maneuver_state: Option<u8>,
    pub road: Option<Name>,
    pub destination: Option<Name>,
    /// arrival, seconds since 1970
    pub arrival: Option<u64>,
    pub time_left_s: Option<u64>,
    pub distance_left_m: Option<u32>,
    pub shown_left: Option<Name>,
    /// 0 km, 1 miles, 2 m, 3 yards, 4 feet
    pub shown_left_unit: Option<u8>,
    pub to_maneuver_m: Option<u32>,
    pub shown_to_maneuver: Option<Name>,
    pub shown_to_maneuver_unit: Option<u8>,
    /// indexes of the current manoeuvres, the next one first
    pub current: Vec<u16>,
    pub maneuver_count: Option<u16>,
    pub shown_in_app: Option<bool>,
    pub app: Option<Name>,
    pub app_supports_guidance: Option<bool>,
    pub utc_offset_min: Option<i16>,
    pub maneuvers: BTreeMap<u16, Maneuver>,
    pub lanes: BTreeMap<u16, Vec<Lane>>,
}

impl Guidance {
    /// The manoeuvre the driver comes to next, when its details have arrived.
    pub fn next(&self) -> Option<&Maneuver> {
        self.maneuvers.get(self.current.first()?)
    }

    /// Takes one message in; false = not a guidance message or nothing readable in it.
    pub fn apply(&mut self, id: u16, body: &[u8]) -> bool {
        let p = params(body);
        if p.is_empty() {
            return false;
        }
        match id {
            UPDATE => self.update(&p),
            MANEUVER => {
                let Some(i) = first(&p, rm::INDEX).and_then(num) else { return false };
                // a whole new manoeuvre (it has a type) takes the place of an older route's one of the same index
                let fresh = first(&p, rm::MANEUVER_TYPE).is_some();
                let i = i as u16;
                let mut m = if fresh { Maneuver::default() } else { self.maneuvers.remove(&i).unwrap_or_default() };
                m.update(&p);
                keep(&mut self.maneuvers, i, m, &self.current);
            }
            LANES => {
                let Some(i) = first(&p, 1).and_then(num) else { return false };
                let l = p.iter().filter(|(id, _)| *id == 2).map(|(_, v)| lane(v)).collect();
                keep(&mut self.lanes, i as u16, l, &[]);
            }
            _ => return false,
        }
        self.serial += 1;
        true
    }

    fn update(&mut self, p: &[(u16, &[u8])]) {
        for (id, v) in p {
            let n = num(v);
            match *id {
                rg::ROUTE_GUIDANCE_STATE => set(&mut self.route_state, n.map(|x| x as u8)),
                rg::MANEUVER_STATE => set(&mut self.maneuver_state, n.map(|x| x as u8)),
                rg::CURRENT_ROAD_NAME => self.road = Some(Name::new(v)),
                rg::DESTINATION_NAME => self.destination = Some(Name::new(v)),
                5 => set(&mut self.arrival, n),
                6 => set(&mut self.time_left_s, n),
                7 => set(&mut self.distance_left_m, n.map(|x| x as u32)),
                8 => self.shown_left = Some(Name::new(v)),
                9 => set(&mut self.shown_left_unit, n.map(|x| x as u8)),
                10 => set(&mut self.to_maneuver_m, n.map(|x| x as u32)),
                11 => self.shown_to_maneuver = Some(Name::new(v)),
                12 => set(&mut self.shown_to_maneuver_unit, n.map(|x| x as u8)),
                13 => self.current = v.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect(),
                14 => set(&mut self.maneuver_count, n.map(|x| x as u16)),
                15 => set(&mut self.shown_in_app, n.map(|x| x != 0)),
                19 => self.app = Some(Name::new(v)),
                20 => set(&mut self.app_supports_guidance, n.map(|x| x != 0)),
                21 => set(&mut self.utc_offset_min, n.map(|x| x as u16 as i16)),
                _ => {}
            }
        }
    }
}

impl Maneuver {
    fn update(&mut self, p: &[(u16, &[u8])]) {
        if first(p, rm::JUNCTION_ELEMENT_ANGLE).is_some() {
            self.arms.clear();
        }
        for (id, v) in p {
            let n = num(v);
            match *id {
                rm::MANEUVER_DESCRIPTION => self.description = Some(Name::new(v)),
                rm::MANEUVER_TYPE => set(&mut self.kind, n.map(|x| x as u8)),
                rm::AFTER_MANEUVER_ROAD_NAME => self.road_after = Some(Name::new(v)),
                rm::DISTANCE_BETWEEN_MANEUVER => set(&mut self.distance_m, n.map(|x| x as u32)),
                rm::DISTANCE_BETWEEN_MANEUVER_DISPLAY_STRING => self.shown_distance = Some(Name::new(v)),
                rm::DISTANCE_BETWEEN_MANEUVER_DISPLAY_UNITS => set(&mut self.shown_unit, n.map(|x| x as u8)),
                rm::DRIVING_SIDE => set(&mut self.driving_side, n.map(|x| x as u8)),
                rm::JUNCTION_TYPE => set(&mut self.junction, n.map(|x| x as u8)),
                rm::JUNCTION_ELEMENT_ANGLE => self.arms.extend(v.chunks_exact(2).map(|c| i16::from_be_bytes([c[0], c[1]]))),
                rm::JUNCTION_ELEMENT_EXIT_ANGLE => set(&mut self.exit_angle, n.map(|x| x as u16 as i16)),
                rm::LINKED_LANE_GUIDANCE_INFORMATION => set(&mut self.lanes, n.map(|x| x as u16)),
                rm::EXIT_INFO => self.exit_info = Some(Name::new(v)),
                _ => {}
            }
        }
    }
}

fn lane(v: &[u8]) -> Lane {
    let mut l = Lane::default();
    for (id, v) in params(v) {
        let n = num(v);
        match id {
            0 => set(&mut l.index, n.map(|x| x as u16)),
            1 => set(&mut l.status, n.map(|x| x as u8)),
            2 => l.angles.extend(v.chunks_exact(2).map(|c| i16::from_be_bytes([c[0], c[1]]))),
            3 => set(&mut l.highlighted, n.map(|x| x as u16 as i16)),
            _ => {}
        }
    }
    l
}

/// An unreadable value changes nothing.
fn set<T>(to: &mut Option<T>, v: Option<T>) {
    if v.is_some() {
        *to = v;
    }
}

/// Keeps at most KEPT entries: the lowest index that is not current goes first.
fn keep<T>(m: &mut BTreeMap<u16, T>, i: u16, v: T, current: &[u16]) {
    m.insert(i, v);
    if m.len() > KEPT {
        let old = m.keys().copied().find(|k| *k != i && !current.contains(k));
        if let Some(k) = old {
            m.remove(&k);
        }
    }
}

/// A big-endian number of 1 to 8 bytes.
fn num(v: &[u8]) -> Option<u64> {
    (1..=8).contains(&v.len()).then(|| v.iter().fold(0, |a, b| a << 8 | u64::from(*b)))
}

fn first<'a>(p: &[(u16, &'a [u8])], id: u16) -> Option<&'a [u8]> {
    p.iter().find(|(i, _)| *i == id).map(|(_, v)| *v)
}

/// The parameters in order: length (with its 4-byte head), id, value. A bad length ends the walk.
pub fn params(mut b: &[u8]) -> Vec<(u16, &[u8])> {
    let mut out = Vec::new();
    while b.len() >= 4 {
        let n = usize::from(u16::from_be_bytes([b[0], b[1]]));
        if n < 4 || n > b.len() {
            break;
        }
        out.push((u16::from_be_bytes([b[2], b[3]]), &b[4..n]));
        b = &b[n..];
    }
    out
}

// ---------- the test switch ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Off,
    /// asked over the Bluetooth iAP2 link
    Bluetooth,
    /// asked over an iAP2 link inside the AirPlay session
    Wifi,
}

impl Mode {
    pub fn from_word(w: &str) -> Mode {
        match w.trim() {
            "bluetooth" => Mode::Bluetooth,
            "wifi" => Mode::Wifi,
            _ => Mode::Off,
        }
    }
}

struct Setup {
    mode: Mode,
    /// in the RAM disk, as its `.off` and `.short` companions: they last until the radio's next start
    log: PathBuf,
}
static SETUP: OnceLock<Setup> = OnceLock::new();

/// Called once at the start, only when the switch is on.
pub fn init(mode: Mode, log: PathBuf) {
    if mode != Mode::Off && SETUP.set(Setup { mode, log }).is_ok() {
        note(&format!("mode {mode:?}{}", if off_mark().is_some() { ": stopped itself earlier, off until the next start" } else { "" }));
    }
}

/// The mode in use now: Off also after it stopped itself.
pub fn mode() -> Mode {
    match SETUP.get() {
        Some(s) if off_mark().is_none() => s.mode,
        _ => Mode::Off,
    }
}

fn beside(ext: &str) -> Option<PathBuf> {
    SETUP.get().map(|s| s.log.with_extension(ext))
}

fn off_mark() -> Option<PathBuf> {
    beside("off").filter(|p| p.exists())
}

/// True the first time in this start of the radio (a restarted wcpd does not get it again).
pub fn once(what: &str) -> bool {
    beside(what).is_some_and(|p| std::fs::OpenOptions::new().write(true).create_new(true).open(p).is_ok())
}

/// The mode stops itself until the radio's next start. Wireless CarPlay itself is never touched.
pub fn give_up(why: &str) {
    if let Some(p) = beside("off") {
        let _ = std::fs::write(p, why);
    }
    note(&format!("STOPPED until the next start: {why}"));
}

/// Sessions in a row that ended early with the channel offered, and after how many it is not offered again.
pub const SHORT: Duration = Duration::from_secs(30);
const SHORT_MAX: u32 = 2;

/// Counted when a session begins with the channel, so a crash counts too; taken back once it has lasted.
pub fn short_begin() {
    if let Some(p) = beside("short") {
        let _ = std::fs::write(&p, (shorts(&p) + 1).to_string());
    }
}
pub fn short_lasted() {
    if let Some(p) = beside("short") {
        let _ = std::fs::write(p, "0");
    }
}
/// True when the channel may be offered to a new session.
pub fn short_ok() -> bool {
    let Some(n) = beside("short").map(|p| shorts(&p)) else { return false };
    if n >= SHORT_MAX {
        give_up(&format!("{n} CarPlay sessions in a row ended within {} s", SHORT.as_secs()));
    }
    n < SHORT_MAX
}
fn shorts(p: &std::path::Path) -> u32 {
    std::fs::read_to_string(p).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0)
}

// ---------- its log ----------

const LOG_MAX: u64 = 256 * 1024;

/// One line in the test's own log.
pub fn note(m: &str) {
    let Some(s) = SETUP.get() else { return };
    let up = std::fs::read_to_string("/proc/uptime").unwrap_or_default();
    let up = up.split_whitespace().next().unwrap_or("?");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&s.log) {
        if f.metadata().map_or(0, |m| m.len()) < LOG_MAX {
            let _ = f.write_all(format!("[{up}] {m}\n").as_bytes());
        }
    }
}

// ---------- the current guidance ----------

#[derive(Default)]
struct Now {
    g: Guidance,
    counts: [u64; 3],
    said: Option<Instant>,
}
static NOW: Mutex<Option<Now>> = Mutex::new(None);

fn now() -> MutexGuard<'static, Option<Now>> {
    NOW.lock().unwrap_or_else(|e| e.into_inner())
}

/// The guidance as it is now, for the part that draws it.
pub fn snapshot() -> Guidance {
    now().as_ref().map(|n| n.g.clone()).unwrap_or_default()
}

/// Changes with every message, cheaper than the whole.
pub fn serial() -> u64 {
    now().as_ref().map_or(0, |n| n.g.serial)
}

/// A guidance message from the iPhone.
pub fn message(id: u16, body: &[u8]) {
    let lines = now().get_or_insert_with(Now::default).take(id, body);
    lines.iter().for_each(|l| note(l));
}

/// The link that brought the messages is gone: nothing here is current any more.
pub fn ended(asked: u32) {
    let n = now().take().unwrap_or_default();
    note(&format!("link over; 0x5200 sent x{asked}; received: 0x5201 x{}, 0x5202 x{}, 0x5204 x{}", n.counts[0], n.counts[1], n.counts[2]));
}

/// Parameter ids and lengths only.
fn shape(body: &[u8]) -> String {
    params(body).iter().map(|(i, v)| format!("{i}:{}", v.len())).collect::<Vec<_>>().join(" ")
}

impl Now {
    /// Takes the message in and returns what to log about it.
    fn take(&mut self, id: u16, body: &[u8]) -> Vec<String> {
        let mut out = Vec::new();
        let c = &mut self.counts[match id { UPDATE => 0, MANEUVER => 1, _ => 2 }];
        *c += 1;
        if *c <= 3 {
            out.push(format!("0x{id:04X} no. {c}, parameters (id:length) {}", shape(body)));
        }
        let (state, current) = (self.g.route_state, self.g.current.clone());
        self.g.live = true;
        if !self.g.apply(id, body) {
            out.push(format!("0x{id:04X}: nothing readable in {} bytes", body.len()));
            return out;
        }
        let g = &self.g;
        match id {
            UPDATE => {
                let changed = state != g.route_state || current != g.current;
                if changed || self.said.map_or(true, |t| t.elapsed() >= Duration::from_secs(10)) {
                    self.said = Some(Instant::now());
                    out.push(format!(
                        "route state {:?}, manoeuvre state {:?}, to the manoeuvre {:?} m (shown {:?} unit {:?}), left {:?} m {:?} s, current {:?} of {:?}, road {:?}, destination {:?}, app {:?} supports guidance {:?}",
                        g.route_state, g.maneuver_state, g.to_maneuver_m, g.shown_to_maneuver, g.shown_to_maneuver_unit, g.distance_left_m,
                        g.time_left_s, g.current, g.maneuver_count, g.road, g.destination, g.app, g.app_supports_guidance
                    ));
                }
            }
            MANEUVER => {
                let i = first(&params(body), rm::INDEX).and_then(num).unwrap_or(0) as u16;
                if let Some(m) = g.maneuvers.get(&i) {
                    out.push(format!(
                        "manoeuvre {i}: type {:?}, junction {:?}, exit angle {:?}, arms {:?}, side {:?}, {:?} m, road after {:?}, exit {:?}",
                        m.kind, m.junction, m.exit_angle, m.arms, m.driving_side, m.distance_m, m.road_after, m.exit_info
                    ));
                }
            }
            _ => {}
        }
        out
    }
}

/// Tests that use the one current guidance take turns.
#[cfg(test)]
pub static TEST: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;
    use carplay_iap2_core::message::Tlv;

    #[test]
    fn updates_merge_and_manoeuvres_follow_their_index() {
        let mut g = Guidance::default();
        let mut t = Tlv::new();
        t.u16v(0, COMPONENT);
        t.u8v(1, 1);
        t.str(3, "Examplestrasse");
        t.u32v(10, 450);
        t.bytes(13, &[0, 4, 0, 5]);
        assert!(g.apply(UPDATE, &t.0));
        let mut t = Tlv::new();
        t.u32v(10, 300);
        assert!(g.apply(UPDATE, &t.0));
        assert_eq!((g.route_state, g.to_maneuver_m, g.current.clone()), (Some(1), Some(300), vec![4, 5]));
        assert_eq!(g.road.as_ref().unwrap().as_str(), "Examplestrasse");
        assert!(g.next().is_none());

        let mut t = Tlv::new();
        t.u16v(1, 4);
        t.u8v(3, 1);
        t.u8v(9, 0);
        t.bytes(10, &90i16.to_be_bytes());
        t.bytes(10, &180i16.to_be_bytes());
        t.bytes(11, &(-90i16).to_be_bytes());
        assert!(g.apply(MANEUVER, &t.0));
        let m = g.next().unwrap();
        assert_eq!((m.kind, m.exit_angle, m.arms.clone()), (Some(1), Some(-90), vec![90, 180]));
        // only a name: the rest stays; a new type: the old angle goes
        let mut t = Tlv::new();
        t.u16v(1, 4);
        t.str(4, "B 1");
        g.apply(MANEUVER, &t.0);
        assert_eq!((g.next().unwrap().exit_angle, g.next().unwrap().road_after.as_ref().unwrap().as_str()), (Some(-90), "B 1"));
        let mut t = Tlv::new();
        t.u16v(1, 4);
        t.u8v(3, 2);
        g.apply(MANEUVER, &t.0);
        assert_eq!(g.next().unwrap(), &Maneuver { kind: Some(2), ..Maneuver::default() });
        assert_eq!(g.serial, 5);

        let (mut t, mut l) = (Tlv::new(), Tlv::new());
        l.u16v(0, 1);
        l.u8v(1, 2);
        t.u16v(1, 7);
        t.bytes(2, &l.0);
        assert!(g.apply(LANES, &t.0));
        assert_eq!(g.lanes[&7], vec![Lane { index: Some(1), status: Some(2), ..Lane::default() }]);
    }

    #[test]
    fn broken_messages_are_harmless() {
        let mut g = Guidance::default();
        for b in [&[][..], &[0], &[0, 3, 0, 1], &[0xff, 0xff, 0, 1, 1], &[0, 4, 0]] {
            assert!(!g.apply(UPDATE, b) && !g.apply(MANEUVER, b) && !g.apply(LANES, b));
        }
        assert!(!g.apply(0x5200, &[0, 5, 0, 1, 1]));
        // an empty number, a 9-byte number and a cut index list leave the fields as they were
        g.apply(UPDATE, &[0, 4, 0, 1, 0, 13, 0, 7, 1, 2, 3, 4, 5, 6, 7, 8, 9, 0, 7, 0, 13, 0, 2, 9]);
        assert_eq!((g.route_state, g.distance_left_m, g.current.clone()), (None, None, vec![2]));
        for i in 0..400u16 {
            let mut t = Tlv::new();
            t.u16v(1, i);
            g.apply(MANEUVER, &t.0);
        }
        assert!(g.maneuvers.len() <= KEPT && g.maneuvers.contains_key(&2) && g.maneuvers.contains_key(&399));
    }

    #[test]
    fn no_name_reaches_the_log() {
        let mut t = Tlv::new();
        for i in [3, 4, 8, 11, 19] {
            t.str(i, "Geheimweg");
        }
        t.u16v(1, 0);
        let mut n = Now::default();
        let mut l = n.take(UPDATE, &t.0);
        let mut t = Tlv::new();
        t.u16v(1, 0);
        for i in [2, 4, 6, 13] {
            t.str(i, "Geheimweg");
        }
        l.extend(n.take(MANEUVER, &t.0));
        let l = l.join("\n");
        assert!(l.contains("text(9)") && !l.contains("Geheim"), "{l}");
        assert!(!format!("{:?}", n.g).contains("Geheim"));
    }

    #[test]
    fn switch_words() {
        assert_eq!(Mode::from_word("wifi\r\n"), Mode::Wifi);
        assert_eq!(Mode::from_word("bluetooth"), Mode::Bluetooth);
        for w in ["", "off", "1", "WIFI please"] {
            assert_eq!(Mode::from_word(w), Mode::Off);
        }
    }
}
