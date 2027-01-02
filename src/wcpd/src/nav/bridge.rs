//! The CAN chip's bridge: its commands and answers, and when to use them. No I/O; the time is passed in.
//! One command at a time; each is repeated with the same number until its answer comes.

use super::audio::Page;
use super::navsd::{Guidance, NavSd};
use super::road::Road;
use std::time::Duration;

/// The only message that may go to the chip: others switch it off or into its update mode.
const TO_CHIP: (u8, u8) = (143, 255);
const MAGIC: u8 = 0xC7;
const COMMAND: u8 = 0x5A;
const FROM_CLUSTER: u8 = 0x90;

const ARM: u8 = 1;
const DISARM: u8 = 3;
const STATUS: u8 = 4;
const SEND: u8 = 6;
const TAKE: u8 = 7;
const SET: u8 = 8;
const ROAD: u8 = 9;
/// What a DISARM stops.
const BOTH: u8 = 0;
const NAV: u8 = 1;
const AUDIO: u8 = 2;

const OK: u8 = 0;
const ASLEEP: u8 = 1;
const LOCKED: u8 = 2;
const FULL: u8 = 3;
const NOT_YET: u8 = 4;
const LOST: u8 = 7;
const CAR_OFF: u8 = 8;
/// In the answer's flags.
const PAGE_OURS: u8 = 1;

/// Bridges without a version count lost requests of the cluster as drops of ours.
const VERSION_MIN: u8 = 1;
const VERSION_AUDIO: u8 = 2;
const VERSION_ROAD: u8 = 3;

/// A text takes up to 0.7 s on the bus; all else is repeated, which also keeps the chip's page alive (it waits 5 s).
const TEXT_GAP: Duration = Duration::from_secs(1);
const BASICS: Duration = Duration::from_secs(2);
const TEXT_AGAIN: Duration = Duration::from_secs(10);
/// VW's server keeps the texts of the take to itself: soon again, until it has started.
const TEXT_EARLY: Duration = Duration::from_secs(2);
const EARLY: Duration = Duration::from_secs(5);
const LATER: Duration = Duration::from_secs(1);

const TRIES: u32 = 3;
const PROBE_GAP: Duration = Duration::from_secs(1);
const ANSWER_WAIT: Duration = Duration::from_millis(500);
const FULL_GAP: Duration = Duration::from_millis(30);
const FULL_MAX: u32 = 50;
/// One frame on the bus; updates also keep to 25 frames a second.
const FRAME: Duration = Duration::from_millis(30);
const FRAME_UPDATE: Duration = Duration::from_millis(40);
/// Idle values stay this long after a route.
const LINGER: Duration = Duration::from_secs(5);
const QUIT_MAX: Duration = Duration::from_secs(1);
/// No word from the input for this long: the picture is old.
const INPUT_MAX: Duration = Duration::from_secs(5);
const DROPS_MAX: u32 = 3;
const DROPS_FORGET: Duration = Duration::from_secs(10);
const FLOOD_PER_S: u32 = 50;
const FLOOD_S: u32 = 3;

/// A payload as wcp-vmf's input line.
pub fn helper_line(payload: &[u8]) -> String {
    let mut s = format!("send {} {}", TO_CHIP.0, TO_CHIP.1);
    for b in payload {
        s += &format!(" {b}");
    }
    s + "\n"
}

fn frames_payload(frames: &[Vec<u8>]) -> Vec<u8> {
    let mut v = Vec::new();
    for f in frames {
        let n = f.len().min(8);
        v.push(n as u8);
        v.extend_from_slice(&f[..n]);
        v.resize(v.len() + 8 - n, 0);
    }
    v
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum State {
    Probing,
    Idle,
    Arming,
    On,
    Ending(Duration), // until
    Disarming,
    Off,
}

struct Flight {
    cmd: u8,
    payload: Vec<u8>,
    frames: u32,
    due: Duration, // next repeat
    tries: u32,
    full: u32,
}

/// The audio page's side.
#[derive(Default)]
struct Audio {
    want: Option<Page>,
    /// the page in the chip; None: not ours
    there: Option<Page>,
    failed: bool,
    taken_at: Duration,
    text_at: Duration,
    any_at: Duration,
    not_before: Duration,
    /// a call over the radio's own Bluetooth: the page shows the caller, hands off
    call: bool,
    /// VW's server overwrote our values
    stale: bool,
    /// the chip lost the page: tell it to stop before the next take
    clear: bool,
}

pub struct Bridge {
    state: State,
    nav: NavSd,
    wanted: bool,
    input_at: Duration,
    flight: Option<Flight>,
    seq: u8,
    free_at: Duration,
    update_at: Duration,
    tick: u32,
    dropped: u16,
    drops: u32,
    drop_at: Duration,
    rearmed: bool,
    /// the chip restarted: tell it to stop before the next arm
    clear: bool,
    last: bool, // Off after the disarm
    second: u64,
    in_second: u32,
    flood: u32,
    pub sent_frames: u32,
    pub found: bool,
    failed: bool,
    audio: Audio,
    version: u8,
    road: Road,
    /// navigation gave up, the audio page goes on
    nav_off: bool,
    nav_at: Duration,
    log: Vec<String>,
}

impl Bridge {
    pub fn new() -> Bridge {
        Bridge {
            state: State::Probing,
            nav: NavSd::new(),
            wanted: false,
            input_at: Duration::ZERO,
            flight: None,
            seq: 0,
            free_at: Duration::ZERO,
            update_at: Duration::ZERO,
            tick: 0,
            dropped: 0,
            drops: 0,
            drop_at: Duration::ZERO,
            rearmed: false,
            clear: false,
            last: false,
            second: 0,
            in_second: 0,
            flood: 0,
            sent_frames: 0,
            found: false,
            failed: false,
            audio: Audio::default(),
            version: 0,
            road: Road::default(),
            nav_off: false,
            nav_at: Duration::ZERO,
            log: Vec::new(),
        }
    }

    pub fn off(&self) -> bool {
        self.state == State::Off
    }
    /// Off because it was told to, not because something failed.
    pub fn ended_well(&self) -> bool {
        self.off() && self.found && !self.failed
    }
    pub fn probing(&self) -> bool {
        self.state == State::Probing
    }
    /// This bridge sends the sign camera's road data: the chip is not let go without a route or song.
    pub fn has_road(&self) -> bool {
        self.version >= VERSION_ROAD && !self.last
    }
    pub fn road_summary(&self) -> Option<String> {
        (self.version >= VERSION_ROAD).then(|| self.road.summary())
    }
    pub fn asked(&self) -> super::navsd::Asked {
        self.nav.asked
    }
    pub fn take_log(&mut self) -> Vec<String> {
        std::mem::take(&mut self.log)
    }

    /// The input's picture, also when nothing changed: it says the input is alive.
    pub fn show(&mut self, g: &Guidance, now: Duration) {
        self.input_at = now;
        if self.last || self.off() {
            return;
        }
        self.nav.set(g);
        self.wanted = g.shows_something() && !self.nav_off;
        match self.state {
            State::On if !self.wanted => self.state = State::Ending(now + LINGER),
            State::Ending(_) if self.wanted => self.state = State::On,
            _ => {}
        }
    }

    /// The audio page's content; None: back to VW's own.
    pub fn play(&mut self, p: Option<&Page>) {
        self.audio.want = p.filter(|_| !self.last && !self.audio.failed).cloned();
    }

    /// VW's own call message. It reaches the chip and us together: the chip gets a moment before our values return.
    pub fn call(&mut self, on: bool, now: Duration) {
        let a = &mut self.audio;
        if a.call != on {
            self.log.push(format!("a call over the radio's Bluetooth {}", if on { "begins: the page is the caller's" } else { "ended" }));
        }
        (a.call, a.stale, a.not_before) = (on, true, now + LATER);
    }
    pub fn in_call(&self) -> bool {
        self.audio.call
    }

    /// Off for good: idle values if there is time, then the disarm.
    pub fn quit(&mut self, now: Duration) {
        if self.last {
            return;
        }
        self.last = true;
        self.wanted = false;
        self.audio.want = None;
        self.road.end();
        self.nav.set(&Guidance::default());
        let page = self.version >= VERSION_ROAD || self.audio.there.is_some() || self.flight.as_ref().is_some_and(|f| f.cmd == TAKE);
        match self.state {
            State::Idle if page => self.state = State::Disarming,
            State::On | State::Ending(_) => self.state = State::Ending(now + QUIT_MAX),
            State::Arming => self.state = State::Disarming,
            State::Probing | State::Idle => self.state = State::Off,
            State::Disarming | State::Off => {}
        }
    }

    fn give_up(&mut self, why: String, disarm: bool) {
        self.log.push(format!("navigation off: {why}"));
        if self.audio.there.is_some() && !self.last {
            (self.nav_off, self.wanted, self.flight) = (true, false, None);
            self.state = if disarm { State::Disarming } else { State::Idle };
            return;
        }
        self.end(disarm);
    }

    /// The chip itself does not do what it should: everything off.
    fn chip_gone(&mut self, why: String) {
        self.log.push(format!("cluster off: {why}"));
        self.end(false);
    }

    fn end(&mut self, disarm: bool) {
        (self.last, self.failed) = (true, true);
        self.flight = None;
        self.state = if disarm { State::Disarming } else { State::Off };
    }

    fn rearm(&mut self, why: &str) {
        if std::mem::replace(&mut self.rearmed, true) {
            return self.give_up(format!("{why}, again"), false);
        }
        self.log.push(format!("{why}: arming once more"));
        self.flight = None;
        self.state = if self.last { State::Off } else { State::Arming };
        self.clear = true;
    }

    fn command(&mut self, cmd: u8, frames: &[Vec<u8>], now: Duration) -> Option<Vec<u8>> {
        self.free_at = now + FRAME * frames.len() as u32;
        self.update_at = now + FRAME_UPDATE * frames.len() as u32;
        self.start(cmd, &frames_payload(frames), frames.len() as u32, now)
    }

    fn start(&mut self, cmd: u8, args: &[u8], frames: u32, now: Duration) -> Option<Vec<u8>> {
        self.seq = self.seq.wrapping_add(1);
        let mut payload = vec![MAGIC, COMMAND, cmd, self.seq];
        payload.extend(args);
        let wait = if cmd == STATUS { PROBE_GAP } else { ANSWER_WAIT };
        self.flight = Some(Flight { cmd, payload: payload.clone(), frames, due: now + wait, tries: 1, full: 0 });
        Some(payload)
    }

    /// The next payload for the chip, if one is due.
    pub fn poll(&mut self, now: Duration) -> Option<Vec<u8>> {
        if let Some(f) = &mut self.flight {
            if now < f.due {
                return None;
            }
            if f.tries < TRIES {
                f.tries += 1;
                f.due = now + if f.cmd == STATUS { PROBE_GAP } else { ANSWER_WAIT };
                return Some(f.payload.clone());
            }
            let why = if f.cmd == STATUS { "the chip has no bridge (it did not answer as one)" } else { "the chip stopped answering" };
            self.chip_gone(why.into());
            return None;
        }
        if matches!(self.state, State::On) && now > self.input_at + INPUT_MAX {
            self.log.push("no news from the input: clearing the cluster".into());
            self.wanted = false;
            self.nav.set(&Guidance::default());
            self.state = State::Ending(now + LINGER);
        }
        let nav = self.poll_nav(now);
        if nav.is_some() || self.flight.is_some() || matches!(self.state, State::Probing | State::Off) {
            return nav;
        }
        if let Some(v) = self.road.poll(now) {
            return self.start(ROAD, &v, 0, now);
        }
        self.poll_audio(now)
    }

    fn poll_audio(&mut self, now: Duration) -> Option<Vec<u8>> {
        if self.version < VERSION_AUDIO {
            return None;
        }
        if self.audio.call {
            // only a sign of life, or the chip gives the page back in the middle of the call
            if self.audio.there.is_none() || now < self.audio.any_at + BASICS {
                return None;
            }
            self.audio.any_at = now;
            return self.start(STATUS, &[], 0, now);
        }
        let Some(want) = self.audio.want.clone() else {
            return if self.audio.there.is_some() { self.start(DISARM, &[AUDIO], 0, now) } else { None };
        };
        let a = &mut self.audio;
        match &a.there {
            None if now >= a.not_before && std::mem::take(&mut a.clear) => self.start(DISARM, &[AUDIO], 0, now),
            None if now >= a.not_before => {
                (a.there, a.taken_at, a.text_at, a.any_at, a.stale) = (Some(want.clone()), now, now, now, false);
                self.start(TAKE, &want.start(), 0, now)
            }
            None => None,
            Some(_) if a.stale => {
                if now < a.not_before {
                    return None;
                }
                (a.there, a.text_at, a.any_at, a.stale) = (Some(want.clone()), now, now, false);
                self.start(SET, &want.values(), 0, now)
            }
            Some(t) => {
                let other = t.source != want.source;
                let new = other || t.lines != want.lines || t.label != want.label;
                let again = if now < a.taken_at + EARLY { TEXT_EARLY } else { TEXT_AGAIN };
                let text = other || now >= a.text_at + if new { TEXT_GAP } else { again };
                if !text && t.paused == want.paused && now < a.any_at + BASICS {
                    return None;
                }
                a.any_at = now;
                let args = if text {
                    (a.there, a.text_at) = (Some(want.clone()), now);
                    want.values()
                } else {
                    a.there = Some(Page { paused: want.paused, ..t.clone() });
                    want.basics()
                };
                self.start(SET, &args, 0, now)
            }
        }
    }

    fn audio_answer(&mut self, cmd: u8, result: u8, now: Duration) {
        let a = &mut self.audio;
        match result {
            OK if cmd == TAKE => self.log.push("the audio page is ours".into()),
            OK => {}
            // VW's server starts a little later; ignition off or a restart gives the page back to it
            NOT_YET | LOST | CAR_OFF | ASLEEP => (a.there, a.not_before, a.clear) = (None, now + LATER, result == LOST),
            r => {
                self.log.push(format!("audio page off: the chip refused command {cmd} with result {r}"));
                (a.failed, a.want) = (true, None);
                if cmd == TAKE {
                    a.there = None;
                }
            }
        }
    }

    fn poll_nav(&mut self, now: Duration) -> Option<Vec<u8>> {
        match self.state {
            State::Probing => self.command(STATUS, &[], now),
            State::Idle if self.wanted && now >= self.nav_at => {
                self.state = State::Arming;
                self.command(ARM, &[], now)
            }
            State::Arming if std::mem::take(&mut self.clear) => self.start(DISARM, &[NAV], 0, now),
            State::Arming => self.command(ARM, &[], now),
            State::Disarming => self.start(DISARM, &[if self.last { BOTH } else { NAV }], 0, now),
            State::Ending(until) if now >= until || (self.last && self.nav.settled() && now >= self.free_at + FRAME * 2) => {
                self.state = State::Disarming;
                self.start(DISARM, &[if self.last { BOTH } else { NAV }], 0, now)
            }
            State::On | State::Ending(_) if now >= self.free_at => {
                let m = match self.nav.answer(now) {
                    None if now >= self.update_at => self.nav.update(now),
                    m => m,
                };
                m.and_then(|m| self.command(SEND, &m, now))
            }
            _ => None,
        }
    }

    /// A payload from the chip.
    pub fn receive(&mut self, p: &[u8], now: Duration) {
        if p.len() < 14 || p[0] != MAGIC {
            return;
        }
        if p[1] == FROM_CLUSTER && p[3] == 1 {
            let l = self.road.camera(&p[6..14][..p[2].min(8) as usize]);
            return self.log.extend(l);
        }
        if p[1] == FROM_CLUSTER {
            return self.from_cluster(&p[6..14][..p[2].min(8) as usize], now);
        }
        // 14, 15: requests of the cluster the chip lost; 16: the bridge's version; a later one may add more
        let (cmd, seq, result) = (p[1].wrapping_sub(0x80), p[2], p[3]);
        let Some(f) = self.flight.take_if(|f| f.cmd == cmd && f.payload[3] == seq) else { return };
        let tick = u32::from_le_bytes([p[6], p[7], p[8], p[9]]);
        let dropped = u16::from_le_bytes([p[12], p[13]]);
        match (cmd, result) {
            // a sign of life during a call
            (STATUS, _) if self.state != State::Probing => {
                if p.get(17).is_some_and(|f| f & PAGE_OURS == 0) {
                    self.audio.there = None;
                }
            }
            (STATUS, _) if p.get(16).is_none_or(|v| *v < VERSION_MIN) => {
                self.found = true;
                self.give_up("the chip's bridge is too old".into(), false);
            }
            (STATUS, _) => {
                self.found = true;
                self.version = p[16];
                self.log.push(format!("the chip's bridge answers (version {}, armed {}, strikes {})", p[16], p[4], p[5]));
                self.state = State::Idle;
                if self.version >= VERSION_ROAD {
                    self.road.begin();
                }
            }
            (ROAD, r) => {
                let l = self.road.answer(&f.payload[4..], r, now);
                self.log.extend(l);
            }
            (DISARM, _) if f.payload[4] == AUDIO => {
                self.audio.there = None;
                self.log.push("the audio page is VW's again".into());
            }
            (DISARM, _) => {
                if f.payload[4] == BOTH {
                    self.audio.there = None;
                }
                let lost = p.get(14..16).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]));
                if lost > 0 {
                    self.log.push(format!("the chip lost {lost} requests of the cluster"));
                }
                self.state = match self.state {
                    _ if self.last => State::Off,
                    State::Arming => State::Arming,
                    _ => State::Idle,
                };
            }
            (_, LOCKED) => self.chip_gone("the chip's bridge is locked after crashes".into()),
            (TAKE | SET, r) => self.audio_answer(cmd, r, now),
            (ARM, CAR_OFF) => (self.state, self.nav_at) = (if self.last { State::Off } else { State::Idle }, now + LATER),
            (ARM, OK) => {
                (self.tick, self.dropped) = (tick, dropped);
                self.nav.start();
                // arming takes a moment: the picture or the end may have changed
                self.state = if self.last { State::Disarming } else if self.wanted { State::On } else { State::Ending(now + LINGER) };
            }
            (SEND, ASLEEP) => self.rearm("the chip disarmed itself"),
            (SEND, OK | FULL) if (tick.wrapping_sub(self.tick) as i32) < 0 => self.rearm("the chip restarted"),
            (SEND, FULL) if f.full < FULL_MAX => {
                self.tick = tick;
                self.flight = Some(Flight { due: now + FULL_GAP, tries: 0, full: f.full + 1, ..f });
            }
            (SEND, OK) => {
                self.tick = tick;
                self.sent_frames += f.frames;
                self.check_drops(dropped, now);
            }
            (_, r) => self.give_up(format!("the chip refused command {cmd} with result {r}"), cmd == SEND),
        }
    }

    fn check_drops(&mut self, dropped: u16, now: Duration) {
        if dropped == self.dropped {
            return;
        }
        self.dropped = dropped;
        self.drops = if now > self.drop_at + DROPS_FORGET { 1 } else { self.drops + 1 };
        self.drop_at = now;
        self.log.push(format!("the chip dropped frames ({dropped} so far)"));
        if self.drops >= DROPS_MAX {
            self.give_up("frames do not get out".into(), true);
        } else {
            self.nav.resend();
        }
    }

    fn from_cluster(&mut self, frame: &[u8], now: Duration) {
        if !matches!(self.state, State::On | State::Ending(_)) {
            return;
        }
        if now.as_secs() != self.second {
            let next = now.as_secs() == self.second + 1;
            self.flood = if next && self.in_second > FLOOD_PER_S { self.flood + 1 } else { 0 };
            (self.second, self.in_second) = (now.as_secs(), 0);
        }
        self.in_second += 1;
        if self.flood >= FLOOD_S {
            return self.give_up("too many requests from the cluster".into(), true);
        }
        self.nav.feed(frame, now);
    }
}

/// A chip for the tests: answers like the bridge, asks like a cluster.
#[cfg(test)]
pub(super) mod fake {
    use super::super::bap::unhex;
    use super::*;

    #[derive(Default)]
    pub struct Chip {
        pub stock: bool,
        pub armed: bool,
        pub tick: u32,
        pub dropped: u16,
        pub lost: u16,
        pub old: bool, // a bridge without a version
        pub slow: bool, // the cluster does not ask for the arrow by itself
        pub results: Vec<u8>, // for the next SENDs, instead of OK
        pub mute: u32,        // commands not answered
        pub commands: Vec<u8>,
        pub page: Option<Vec<u8>>, // the last list taken or set
        pub road: Option<Vec<u8>>,
        pub v3: bool, // a bridge with the road data
        pub v1: bool,             // a bridge without the audio page
        pub frames: Vec<Vec<u8>>,
    }

    impl Chip {
        pub fn cluster(frame: &[u8]) -> Vec<u8> {
            let mut p = vec![MAGIC, FROM_CLUSTER, frame.len() as u8, 0, 0, 0];
            p.extend_from_slice(frame);
            p.resize(14, 0xAA);
            p
        }

        /// One command in, the chip's messages out.
        pub fn take(&mut self, p: &[u8]) -> Vec<Vec<u8>> {
            assert_eq!(p[..2], [MAGIC, COMMAND]);
            self.commands.push(p[2]);
            if self.stock {
                return vec![vec![MAGIC, COMMAND, 0, 0]];
            }
            if self.mute > 0 {
                self.mute -= 1;
                return Vec::new();
            }
            self.tick += 1;
            let mut out = Vec::new();
            let mut result = OK;
            match p[2] {
                ARM => self.armed = true,
                DISARM => {
                    self.armed &= p[4] == AUDIO;
                    self.road = self.road.take().filter(|_| p[4] != BOTH);
                    self.page = self.page.take().filter(|_| p[4] == NAV);
                }
                TAKE | SET => {
                    result = if !self.results.is_empty() { self.results.remove(0) } else if p[2] == SET && self.page.is_none() { LOST } else { OK };
                    if result == OK {
                        self.page = Some(p[4..].to_vec());
                    }
                }
                ROAD => self.road = Some(p[4..].to_vec()),
                SEND => {
                    result = if self.results.is_empty() { OK } else { self.results.remove(0) };
                    if !self.armed {
                        result = ASLEEP;
                    }
                    if result == OK {
                        assert_eq!((p.len() - 4) % 9, 0);
                        for f in p[4..].chunks(9) {
                            let f = f[1..1 + f[0] as usize].to_vec();
                            match f[..] {
                                [0x0C, 0x82, ..] => out.push(Chip::cluster(&unhex("1C 81"))),
                                [_, _, 0x3C, 0x96, ..] if !self.slow => out.push(Chip::cluster(&unhex("80 03 1C 96 00 00 03"))),
                                _ => {}
                            }
                            self.frames.push(f);
                        }
                    }
                }
                _ => {}
            }
            let mut a = vec![MAGIC, 0x80 + p[2], p[3], result, self.armed as u8, 0];
            a.extend(self.tick.to_le_bytes());
            a.extend((self.frames.len() as u16).to_le_bytes());
            a.extend(self.dropped.to_le_bytes());
            if !self.old {
                a.extend(self.lost.to_le_bytes());
                a.extend([if self.v1 { 1 } else if self.v3 { VERSION_ROAD } else { VERSION_AUDIO }, self.page.is_some() as u8]);
            }
            out.insert(0, a);
            out
        }
    }

    /// Runs both from `from` to `to` ms in steps of 10 ms.
    pub fn run(b: &mut Bridge, c: &mut Chip, from: u64, to: u64, mut input: impl FnMut(&mut Bridge, Duration)) {
        for t in (from..to).step_by(10) {
            let now = Duration::from_millis(t);
            input(b, now);
            if let Some(p) = b.poll(now) {
                for a in c.take(&p) {
                    b.receive(&a, now);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::bap::unhex;
    use super::super::navsd::{Sign, LEFT, RIGHT, TURN};
    use super::fake::{run, Chip};
    use super::*;

    fn turn(dir: u8) -> Guidance {
        Guidance { active: true, sign: Some(Sign::new(TURN, dir, &[])), ..Default::default() }
    }
    fn has(c: &Chip, frame: &str) -> bool {
        c.frames.contains(&unhex(frame))
    }
    fn started() -> (Bridge, Chip) {
        let (mut b, mut c) = (Bridge::new(), Chip::default());
        run(&mut b, &mut c, 0, 2000, |b, t| b.show(&turn(RIGHT), t));
        assert!(b.state == State::On && has(&c, "80 07 4C 96 00 00 01 0D") && has(&c, "C0 C0 00 00"));
        (b, c)
    }

    #[test]
    fn road_data_beside_the_rest() {
        let (mut b, mut c) = (Bridge::new(), Chip { v3: true, ..Default::default() });
        run(&mut b, &mut c, 0, 3000, |_, _| {});
        assert!(c.road.is_some() && b.has_road() && c.page.is_none() && c.frames.is_empty());
        b.receive(&[MAGIC, FROM_CLUSTER, 3, 1, 0, 0, 0x38, 0x4D, 0x10, 0, 0, 0, 0, 0], Duration::from_secs(3));
        assert!(b.take_log().iter().any(|l| l.contains("the camera: on or off")));
        run(&mut b, &mut c, 3000, 9000, |b, t| {
            b.show(&turn(RIGHT), t);
            b.play(Some(&song("x", false)))
        });
        assert!(has(&c, "80 07 4C 96 00 00 01 0D") && c.page.is_some());
        assert!(c.commands.iter().filter(|c| **c == ROAD).count() >= 4);
        b.quit(Duration::from_secs(9));
        run(&mut b, &mut c, 9000, 12000, |_, _| {});
        assert!(b.ended_well() && c.road.is_none() && c.page.is_none());
        let (_, c) = started();
        assert!(!c.commands.contains(&ROAD));
    }

    #[test]
    fn the_line_for_the_helper() {
        let f = [unhex("80 07 4C 96 00 00 01 0D"), unhex("C0 C0 00 00")];
        let mut b = Bridge::new();
        assert_eq!(helper_line(&b.command(SEND, &f, Duration::ZERO).unwrap()),
            "send 143 255 199 90 6 1 8 128 7 76 150 0 0 1 13 4 192 192 0 0 0 0 0 0\n");
    }

    fn song(s: &str, paused: bool) -> Page {
        Page { paused, ..Page::new("CarPlay", [s.into(), "Artist".into(), "Album".into()]) }
    }

    #[test]
    fn the_audio_page_alone() {
        let (mut b, mut c) = (Bridge::new(), Chip { results: vec![NOT_YET], ..Default::default() });
        let (one, two) = (song("One", false), song("Two", true));
        run(&mut b, &mut c, 0, 1500, |b, _| b.play(Some(&one)));
        assert!(c.page == Some(one.start()) && !c.armed && c.frames.is_empty(), "asked again after a second");
        run(&mut b, &mut c, 1500, 6800, |b, _| b.play(Some(&two)));
        assert!(c.commands.contains(&SET) && c.page == Some(two.basics()), "texts, then only the small values");
        c.page = None; // the chip gave it back (ignition)
        run(&mut b, &mut c, 6800, 10_000, |b, _| b.play(Some(&two)));
        assert!(c.page.is_some());
        run(&mut b, &mut c, 10_000, 10_200, |b, _| b.play(None));
        assert!(c.page.is_none() && !b.off());
        run(&mut b, &mut c, 10_200, 10_500, |b, _| b.play(Some(&one)));
        b.quit(Duration::from_millis(10_500));
        run(&mut b, &mut c, 10_500, 11_000, |_, _| {});
        assert!(b.ended_well() && c.page.is_none());
    }

    #[test]
    fn a_call_keeps_the_page_and_the_song_returns() {
        let ms = Duration::from_millis;
        let (mut b, mut c) = (Bridge::new(), Chip::default());
        let (one, two) = (song("One", false), song("Two", false));
        run(&mut b, &mut c, 0, 1000, |b, _| b.play(Some(&one)));
        b.call(true, ms(1000));
        c.commands.clear();
        run(&mut b, &mut c, 1000, 10_000, |b, _| b.play(Some(&two)));
        run(&mut b, &mut c, 10_000, 20_000, |b, _| b.play(None));
        assert!(c.commands.len() >= 9 && c.commands.iter().all(|x| *x == STATUS), "{:?}", c.commands);
        b.call(false, ms(20_000));
        c.commands.clear();
        run(&mut b, &mut c, 20_000, 20_900, |b, _| b.play(Some(&two)));
        assert!(c.commands.is_empty(), "the chip first");
        run(&mut b, &mut c, 20_900, 21_200, |b, _| b.play(Some(&two)));
        assert!(c.commands == [SET] && c.page == Some(two.values()));
        // a call before the page is ours: it is not taken until the end
        let (mut b, mut c) = (Bridge::new(), Chip::default());
        b.call(true, ms(0));
        run(&mut b, &mut c, 0, 5000, |b, _| b.play(Some(&one)));
        assert_eq!(c.commands, [STATUS]);
        b.call(false, ms(5000));
        run(&mut b, &mut c, 5000, 6500, |b, _| b.play(Some(&one)));
        assert!(c.page.is_some());
    }

    #[test]
    fn a_call_does_not_stop_navigation() {
        let (mut b, mut c) = started();
        b.call(true, Duration::from_secs(2));
        c.frames.clear();
        run(&mut b, &mut c, 2000, 4000, |b, t| b.show(&turn(LEFT), t));
        assert!(has(&c, "C0 40 00 00") && b.state == State::On);
    }

    #[test]
    fn the_first_title_comes_soon() {
        let (mut b, mut c) = (Bridge::new(), Chip::default());
        let one = song("One", false);
        run(&mut b, &mut c, 0, 2400, |b, _| b.play(Some(&one)));
        assert_eq!(c.page, Some(one.values()), "the texts a second time");
        run(&mut b, &mut c, 2400, 9000, |b, _| b.play(Some(&one)));
        assert_eq!(c.page, Some(one.basics()), "then the slow beat");
    }

    #[test]
    fn audio_and_navigation_do_not_stop_each_other() {
        let (mut b, mut c) = started();
        let one = song("One", false);
        run(&mut b, &mut c, 2000, 4000, |b, t| {
            b.show(&turn(RIGHT), t);
            b.play(Some(&one))
        });
        assert!(c.armed && c.page.is_some());
        run(&mut b, &mut c, 4000, 12_000, |b, t| {
            b.show(&Guidance::default(), t);
            b.play(Some(&one))
        });
        assert!(!c.armed && c.page.is_some(), "the route ended, the music goes on");
        c.results = vec![9];
        run(&mut b, &mut c, 12_000, 14_000, |b, t| {
            b.show(&turn(LEFT), t);
            b.play(Some(&one))
        });
        assert!(!b.off() && c.page.is_some());
        let (mut b, mut c) = started();
        c.results = vec![5];
        run(&mut b, &mut c, 2000, 9000, |b, t| {
            b.show(&turn(RIGHT), t);
            b.play(Some(&one))
        });
        assert!(!b.off(), "a refusal of one kind is not the end of the other");
    }

    #[test]
    fn a_bridge_without_the_audio_page() {
        let (mut b, mut c) = (Bridge::new(), Chip { v1: true, ..Default::default() });
        run(&mut b, &mut c, 0, 3000, |b, _| b.play(Some(&song("One", false))));
        assert_eq!(c.commands, [STATUS]);
    }

    #[test]
    fn a_stock_chip_only_gets_the_question() {
        for (stock, mute) in [(true, 0), (false, 99)] {
            let (mut b, mut c) = (Bridge::new(), Chip { stock, mute, ..Default::default() });
            run(&mut b, &mut c, 0, 20_000, |b, t| b.show(&turn(RIGHT), t));
            assert!(b.off() && !b.found);
            assert_eq!(c.commands, [STATUS; 3]);
        }
    }

    #[test]
    fn a_route_from_start_to_disarm() {
        let (mut b, mut c) = started();
        run(&mut b, &mut c, 2000, 6900, |b, t| b.show(&Guidance::default(), t));
        assert!(has(&c, "4C 91 00") && c.armed);
        run(&mut b, &mut c, 6900, 7500, |b, t| b.show(&Guidance::default(), t));
        assert!(!c.armed && b.state == State::Idle);
        run(&mut b, &mut c, 7500, 8500, |b, t| b.show(&turn(LEFT), t));
        assert!(c.armed, "the next route arms again");
        b.quit(Duration::from_millis(8500));
        run(&mut b, &mut c, 8500, 9700, |_, _| {});
        assert!(!c.armed && b.off());
    }

    #[test]
    fn the_end_waits_for_the_arrow_request() {
        let (mut b, mut c) = started();
        run(&mut b, &mut c, 2000, 4000, |b, t| b.show(&turn(RIGHT), t));
        c.slow = true;
        c.frames.clear();
        b.quit(Duration::from_millis(4000));
        run(&mut b, &mut c, 4000, 4600, |_, _| {});
        assert!(has(&c, "80 03 3C 96 00 00 01") && c.armed);
        b.receive(&Chip::cluster(&unhex("80 03 1C 96 00 00 03")), Duration::from_millis(4600));
        run(&mut b, &mut c, 4600, 4900, |_, _| {});
        assert!(has(&c, "80 07 4C 96 00 00 01 00") && !c.armed && b.off());
    }

    #[test]
    fn lost_requests_are_no_drops_and_an_old_bridge_is_left_alone() {
        let (mut b, mut c) = started();
        for t in [2000, 3000, 4000, 5000] {
            c.lost += 1;
            run(&mut b, &mut c, t, t + 1000, |b, t| b.show(&turn(RIGHT), t));
        }
        assert!(b.state == State::On && c.armed);

        let (mut b, mut c) = (Bridge::new(), Chip { old: true, ..Default::default() });
        run(&mut b, &mut c, 0, 2000, |b, t| b.show(&turn(RIGHT), t));
        assert!(b.off() && c.commands == [STATUS]);
    }

    #[test]
    fn a_dead_input_clears_the_cluster() {
        let (mut b, mut c) = started();
        run(&mut b, &mut c, 2000, 13_000, |_, _| {});
        assert!(has(&c, "4C 91 00") && !c.armed);
    }

    #[test]
    fn a_full_queue_and_a_lost_answer_lose_nothing() {
        let (mut b, mut c) = started();
        (c.results, c.mute) = (vec![FULL, FULL], 1);
        c.frames.clear();
        run(&mut b, &mut c, 2000, 4000, |b, t| b.show(&turn(LEFT), t));
        assert!(has(&c, "C0 40 00 00") && !b.off());
    }

    #[test]
    fn one_new_start_then_off() {
        let (mut b, mut c) = started();
        c.armed = false;
        c.frames.clear();
        run(&mut b, &mut c, 2000, 5000, |b, t| b.show(&turn(RIGHT), t));
        assert!(c.armed && has(&c, "0C 82 03 00 32 00 03 00") && has(&c, "C0 C0 00 00"));
        assert!(c.commands.windows(2).any(|w| w == [DISARM, ARM]), "a clean start");
        c.tick = 0;
        run(&mut b, &mut c, 5000, 8000, |b, t| b.show(&turn(RIGHT), t));
        assert!(b.off());
    }

    #[test]
    fn a_locked_or_odd_chip_is_left_alone() {
        for r in [LOCKED, 6, 9] {
            let mut b = Bridge::new();
            b.state = State::Arming;
            let p = b.poll(Duration::ZERO).unwrap();
            b.receive(&[MAGIC, 0x80 + ARM, p[3], r, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 1], Duration::ZERO);
            assert!(b.off() && b.poll(Duration::from_secs(9)).is_none());
        }
    }

    #[test]
    fn the_third_drop_and_a_flood_disarm() {
        let (mut b, mut c) = started();
        run(&mut b, &mut c, 2000, 9000, |b, t| b.show(&turn(RIGHT), t));
        for t in [9000, 11_000, 13_000] {
            assert!(!b.off());
            c.dropped += 1;
            run(&mut b, &mut c, t, t + 2000, |b, t| b.show(&turn(RIGHT), t));
        }
        assert!(b.off() && !c.armed);

        let (mut b, mut c) = started();
        run(&mut b, &mut c, 2000, 8000, |b, t| {
            b.show(&turn(RIGHT), t);
            b.receive(&Chip::cluster(&unhex("1C 42")), t);
        });
        assert!(b.off() && !c.armed);
    }
}
