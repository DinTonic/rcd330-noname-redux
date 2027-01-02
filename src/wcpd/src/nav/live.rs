//! The iPhone's turn directions on the cluster. Runs only with the card's directions test on, and the chip is asked
//! only once a route or a song is there. Without our bridge in the chip it only logs which arrow it would show.
//!
//! `wcpd --nav-replay <helper> <file>` plays recorded messages (lines: milliseconds, id, hex) the same way.

use super::audio::{Page, Player};
use super::bridge::Bridge;
use super::link::{Event, Link};
use super::navsd::{self, NavInput};
use super::proof::Proof;
use super::radio;
use crate::{calls, nowplaying};
use crate::routeinfo::{self, Guidance, Name};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// State 0 also comes for a moment while the iPhone makes a new route: the picture stays this long.
const HOLD: Duration = Duration::from_secs(5);
/// Without a route the helper stays this long (the cluster gets its idle values first).
const IDLE_MAX: Duration = Duration::from_secs(20);
/// The radio's own sources come on this long after our start: a short ignition must not look like a crash.
const RADIO_FROM: Duration = Duration::from_secs(20);
const LOOK: Duration = Duration::from_millis(500);
/// After a message of the phone; its bursts arrive whole by then.
const LOOK_NEW: Duration = Duration::from_millis(100);
/// A step back to an earlier turn is believed after this long.
const BACK: Duration = Duration::from_secs(3);
/// The phone can say "arrived" until the car is switched off.
const ARRIVED_MAX: Duration = Duration::from_secs(15);
/// Starts that ended soon after our first command to the chip.
const TRIED: &str = "/pss2/wcp/cluster-try";
const TURN: Duration = Duration::from_millis(30);
/// A manoeuvre type without a turn.
const NO_TURN: u32 = 0;
/// On the way to the route's first road.
const START: u32 = 11;

/// The phone's own figure as value x 10 and the cluster's unit ("1,5" and "1.5" alike).
fn shown(text: Option<&Name>, unit: Option<u8>) -> Option<(i32, u8)> {
    let unit = match unit? {
        0 => navsd::KILOMETER,
        1 => navsd::MILE,
        2 => navsd::METER,
        3 => navsd::YARD,
        4 => navsd::FEET,
        _ => return None,
    };
    let v: f64 = text?.as_str().trim().replace(',', ".").parse().ok()?;
    (0.0..=100_000.0).contains(&v).then(|| ((v * 10.0).round() as i32, unit))
}

fn arrival(kind: u32) -> bool {
    matches!(kind, 10 | 12 | 24 | 25 | 27)
}

/// None: no route.
fn picture(g: &Guidance) -> Option<navsd::Guidance> {
    let next = g.next();
    let kind = next.and_then(|m| m.kind).map_or(NO_TURN, u32::from);
    let name = |n: Option<&Name>| n.map(|n| n.as_str().trim().to_string()).filter(|n| !n.is_empty());
    let named = next.and_then(|m| name(m.road_after.as_ref()).or_else(|| name(m.exit_info.as_ref())));
    let mut n = NavInput {
        active: true,
        maneuver: kind,
        left_traffic: next.and_then(|m| m.driving_side) == Some(1),
        angle: next.and_then(|m| m.exit_angle).map(i32::from),
        arms: next.map_or(Vec::new(), |m| m.arms.iter().map(|a| i32::from(*a)).collect()),
        step_m: next.and_then(|m| m.distance_m),
        dist_m: g.to_maneuver_m,
        shown: shown(g.shown_to_maneuver.as_ref(), g.shown_to_maneuver_unit),
        dest_m: g.distance_left_m,
        time_s: g.time_left_s.map(|s| s.min(u32::MAX.into()) as u32),
        arrival: g.arrival.zip(g.utc_offset_min).and_then(|(t, zone)| navsd::clock(t, zone.into())),
        road: named.unwrap_or_default(),
        here: name(g.road.as_ref()).unwrap_or_default(),
    };
    if (arrival(kind) || kind == START) && n.road.is_empty() {
        n.road = name(g.destination.as_ref()).unwrap_or_default();
    }
    if kind == START {
        (n.dist_m, n.shown) = (None, None); // a few metres to the road: says nothing
    } else if arrival(kind) && n.dist_m.unwrap_or(0) == 0 {
        // the phone is at its last step already, the car is not
        (n.dist_m, n.shown) = (g.distance_left_m, shown(g.shown_left.as_ref(), g.shown_left_unit));
    }
    match g.route_state? {
        // the last stretch is a road like any other, as on VW's radio; "arrived" only when the phone says so
        1 | 6 if arrival(kind) => n.maneuver = NO_TURN,
        1 | 6 => {}
        2 => {
            // arrived: the side of the road when the phone gave one
            if !arrival(kind) {
                n.maneuver = 12;
            }
        }
        // locating or making a new route: no old arrow
        4 | 5 => n = NavInput { active: true, dest_m: n.dest_m, time_s: n.time_s, arrival: n.arrival, here: n.here, ..Default::default() },
        _ => return None,
    }
    Some(navsd::guidance(&n))
}

/// The picture over time.
#[derive(Default)]
struct Feed {
    last: Option<(navsd::Guidance, Duration)>,
    /// the turn shown, its route's length, last seen
    turn: Option<(u16, Option<u16>, Duration)>,
    arrived: Option<Duration>,
}

impl Feed {
    /// In a junction the phone can go back to the turn just made for a second.
    fn back(&mut self, g: &Guidance, now: Duration) -> bool {
        let Some(i) = g.current.first().filter(|_| g.route_state == Some(1)) else {
            self.turn = None;
            return false;
        };
        if self.turn.is_some_and(|(top, n, at)| *i < top && n == g.maneuver_count && now < at + BACK) {
            return true;
        }
        self.turn = Some((*i, g.maneuver_count, now));
        false
    }

    fn now(&mut self, g: &Guidance, now: Duration) -> navsd::Guidance {
        if g.route_state != Some(2) {
            self.arrived = None;
        }
        let over = g.route_state == Some(2) && now >= *self.arrived.get_or_insert(now) + ARRIVED_MAX;
        if !g.live || over {
            *self = Feed { arrived: self.arrived.filter(|_| g.live), ..Default::default() }; // nothing is true any more
        } else if self.back(g, now) && self.last.is_some() {
            self.last.as_mut().unwrap().1 = now;
        } else if let Some(p) = picture(g) {
            self.last = Some((p, now));
        } else if self.last.as_ref().is_some_and(|l| now >= l.1 + HOLD) {
            self.last = None;
        }
        self.last.as_ref().map(|l| l.0.clone()).unwrap_or_default()
    }
}

fn arrow(g: &navsd::Guidance) -> String {
    match &g.sign {
        Some(s) => format!("element {:02X}, direction {:02X}, side streets {:02X?}, distance {:?}, bar {:?}, street {} letters, on {} letters", s.main, s.dir, s.sides, g.distance, g.bar, g.street.chars().count(), g.here.chars().count()),
        None => "nothing".into(),
    }
}

/// A call over CarPlay first, then CarPlay's song while it plays, then what the radio itself plays.
fn page(call: Option<&calls::Call>, song: Option<Page>, radio: &radio::Radio) -> Option<Page> {
    if let Some(c) = call {
        return Some(Page::call(c));
    }
    match radio.page() {
        Some(r) if song.as_ref().is_none_or(|s| s.paused) => Some(r),
        _ => song,
    }
}

/// Runs until `stop`. `off`: the car is off.
fn run(helper: &str, mut proof: Proof, off: &dyn Fn() -> bool, stop: &dyn Fn() -> bool, say: &dyn Fn(&str)) {
    let (t0, mut feed, mut told) = (Instant::now(), Feed::default(), None);
    let mut chip: Option<(Link, Bridge)> = None;
    let (mut usable, mut idle, mut look) = (true, Duration::ZERO, Duration::ZERO);
    let mut pic = navsd::Guidance::default();
    let (mut player, mut sound) = (Player::default(), None);
    let (mut seen, mut first) = (0, true);
    while !(stop() && chip.is_none()) {
        let now = t0.elapsed();
        let end = stop() || off();
        let news = routeinfo::serial();
        if now >= look || end || (news != seen && now + LOOK >= look + LOOK_NEW) {
            (look, seen) = (now + LOOK, news);
            pic = if end { Default::default() } else { feed.now(&routeinfo::snapshot(), now) };
            if told != Some(pic.sign.clone()) {
                say(&format!("for the cluster: {}", arrow(&pic)));
                told = Some(pic.sign.clone());
            }
            let own = if now < RADIO_FROM { Default::default() } else { radio::snapshot() };
            let song = player.now(&nowplaying::snapshot(), now);
            sound = if end { None } else { page(calls::current().as_ref(), song, &own) };
            if pic.active || sound.is_some() {
                idle = now;
            }
            if let Some((_, b)) = &mut chip {
                b.show(&pic, now);
                b.play(sound.as_ref());
                if end || (now >= idle + IDLE_MAX && !b.in_call() && !b.has_road()) {
                    b.quit(now);
                }
            }
        }
        if chip.is_none() {
            // the first look tells which bridge it is; the one with road data stays open
            let ask = first && now >= RADIO_FROM && !end;
            if usable && (ask || pic.active || sound.is_some()) {
                first = false;
                idle = now;
                match Link::open(helper) {
                    Ok(l) => chip = Some((l, Bridge::new())),
                    Err(e) => {
                        say(&format!("no way to the chip: {e}"));
                        usable = false;
                    }
                }
            } else {
                std::thread::sleep(LOOK);
            }
            continue;
        }
        let Some((link, b)) = &mut chip else { continue };
        b.take_log().iter().for_each(|l| say(l));
        if b.off() {
            // closed after a route: a new one opens it again; anything else stays off until the next start
            usable = b.ended_well();
            if usable {
                proof.good();
            }
            say(&format!("the chip is let go; {} frames sent, the cluster asked {:?}", b.sent_frames, b.asked()));
            b.road_summary().iter().for_each(|l| say(l));
            first = b.road_summary().is_some();
            chip = None;
            continue;
        }
        if b.found {
            if let Err(e) = proof.begin(now) {
                say(&format!("cluster off: {e}"));
                (usable, chip) = (false, None);
                continue;
            }
            proof.alive(now);
        }
        if let Some(p) = b.poll(now) {
            link.send(&p);
        }
        match link.wait(TURN) {
            Event::Payload(p) => b.receive(&p, t0.elapsed()),
            Event::Call(on) => b.call(on, t0.elapsed()),
            Event::Nothing => {}
            Event::Closed => {
                say("the helper ended; the chip switches itself off after a few seconds");
                (usable, chip) = (false, None);
            }
        }
    }
}

pub fn spawn(helper: String) {
    crate::thr::spawn("nav-live", move || {
        radio::spawn(helper.clone(), routeinfo::note);
        let off = || crate::translate::STANDBY.load(Ordering::Relaxed);
        run(&helper, Proof::new(Some(TRIED.into())), &off, &|| false, &routeinfo::note);
    });
}

fn recorded(text: &str) -> Vec<(u64, u16, Vec<u8>)> {
    text.lines().filter_map(|l| {
        let mut w = l.split_whitespace();
        let (ms, id, h) = (w.next()?.parse().ok()?, u16::from_str_radix(w.next()?, 16).ok()?, w.next().unwrap_or(""));
        let body = (0..h.len() / 2).map(|i| u8::from_str_radix(h.get(i * 2..i * 2 + 2)?, 16).ok()).collect::<Option<_>>()?;
        Some((ms, id, body))
    }).collect()
}

pub fn replay(args: &[String]) -> i32 {
    let [helper, file] = args else { return 1 };
    let Ok(text) = std::fs::read_to_string(file) else { return 1 };
    let over = Arc::new(AtomicBool::new(false));
    let done = over.clone();
    radio::spawn(helper.clone(), |m| println!("nav-replay: {m}"));
    crate::thr::spawn("nav-replay", move || {
        let t0 = Instant::now();
        for (ms, id, body) in recorded(&text) {
            std::thread::sleep(Duration::from_millis(ms).saturating_sub(t0.elapsed()));
            // id 0: the iPhone's link ends
            match id {
                0 => {
                    routeinfo::ended(0);
                    nowplaying::ended();
                    calls::ended()
                }
                nowplaying::UPDATE => nowplaying::message(&body),
                calls::UPDATE => calls::message(&body),
                _ => routeinfo::message(id, &body),
            }
        }
        done.store(true, Ordering::SeqCst);
    });
    run(helper, Proof::new(None), &|| false, &|| over.load(Ordering::SeqCst), &|m| println!("nav-replay: {m}"));
    0
}

#[cfg(test)]
mod tests {
    use super::super::bap::unhex;
    use super::super::bridge::fake::{run as play, Chip};
    use super::*;
    use crate::routeinfo::{MANEUVER, UPDATE};

    fn p(id: u16, v: &[u8]) -> Vec<u8> {
        let mut b = (v.len() as u16 + 4).to_be_bytes().to_vec();
        b.extend(id.to_be_bytes());
        b.extend(v);
        b
    }
    fn maneuver(i: u16, kind: u8, road: &str, angle: Option<i16>) -> Vec<u8> {
        let mut b = [p(1, &i.to_be_bytes()), p(3, &[kind]), p(4, road.as_bytes()), p(8, &[0]), p(9, &[0])].concat();
        if let Some(a) = angle {
            b.extend(p(11, &a.to_be_bytes()));
        }
        b
    }
    /// A route as the iPhone sent it in the car: first "proceed to the route", then on it.
    fn route() -> Guidance {
        let mut g = Guidance { live: true, ..Default::default() };
        g.apply(MANEUVER, &maneuver(0, 11, "", None));
        g.apply(MANEUVER, &maneuver(1, 1, "", None));
        g.apply(MANEUVER, &maneuver(2, 2, "Main Street", Some(90)));
        g.apply(UPDATE, &[p(1, &[6]), p(7, &4133u32.to_be_bytes()), p(6, &480u64.to_be_bytes()), p(10, &3u32.to_be_bytes()), p(11, b"3"), p(12, &[2]), p(13, &[0, 0, 0, 1])].concat());
        g
    }
    fn turn_right(g: &mut Guidance) {
        g.apply(UPDATE, &[p(1, &[1]), p(10, &250u32.to_be_bytes()), p(11, b"250"), p(12, &[2]), p(13, &[0, 2])].concat());
    }

    #[test]
    fn the_cars_route() {
        let mut g = route();
        let a = picture(&g).unwrap();
        assert_eq!(a.sign.unwrap().main, navsd::FOLLOW, "not on the route yet: no arrow");
        assert_eq!((a.dest_distance, a.dest_minutes), (Some((41, navsd::KILOMETER)), Some(8)));
        turn_right(&mut g);
        let a = picture(&g).unwrap();
        assert_eq!((a.sign, a.distance, a.street.as_str()), (Some(navsd::Sign::new(navsd::TURN, navsd::RIGHT, &[])), Some((2500, navsd::METER)), "Main Street"));
        g.apply(UPDATE, &p(13, &[0, 77]));
        assert_eq!(picture(&g).unwrap().sign.unwrap().main, navsd::FOLLOW, "details not here yet: never the old arrow");
        g.apply(UPDATE, &p(1, &[5]));
        let a = picture(&g).unwrap();
        assert!(a.active && a.distance.is_none() && a.sign.unwrap().main == navsd::FOLLOW);
        g.apply(MANEUVER, &maneuver(3, 25, "Hill Road", None));
        g.apply(UPDATE, &[p(1, &[1]), p(13, &[0, 3])].concat());
        let a = picture(&g).unwrap();
        assert_eq!((a.sign.unwrap().main, a.distance), (navsd::FOLLOW, Some((2500, navsd::METER))), "still on the way");
        g.apply(UPDATE, &[p(10, &0u32.to_be_bytes()), p(11, b"0"), p(7, &247u32.to_be_bytes()), p(8, b"250"), p(9, &[2])].concat());
        assert_eq!(picture(&g).unwrap().distance, Some((2500, navsd::METER)), "the last step runs on the distance left");
        g.apply(UPDATE, &p(1, &[2]));
        assert_eq!(picture(&g).unwrap().sign.unwrap().main, navsd::ARRIVED);
    }

    #[test]
    fn the_phones_figures() {
        let n = |s: &str| Some(Name::new(s.as_bytes()));
        for (t, u, want) in [("1,5", 0, Some((15, navsd::KILOMETER))), ("1.5", 0, Some((15, navsd::KILOMETER))), ("400", 4, Some((4000, navsd::FEET))),
            ("0.3", 1, Some((3, navsd::MILE))), ("x", 2, None), ("-5", 2, None), ("inf", 2, None), ("5", 9, None)] {
            assert_eq!(shown(n(t).as_ref(), Some(u)), want, "{t} {u}");
        }
    }

    #[test]
    fn a_short_gap_keeps_the_picture_a_lost_link_does_not() {
        let (mut f, mut g) = (Feed::default(), route());
        turn_right(&mut g);
        let s = Duration::from_secs;
        assert!(f.now(&g, s(1)).active);
        g.apply(UPDATE, &p(1, &[0]));
        assert!(f.now(&g, s(4)).active && !f.now(&g, s(7)).active);
        turn_right(&mut g);
        assert!(f.now(&g, s(8)).active);
        assert!(!f.now(&Guidance::default(), s(8)).active);
    }

    /// As at a junction in the car, and a new route there.
    #[test]
    fn a_step_back_waits() {
        let (mut f, mut g, s) = (Feed::default(), route(), Duration::from_secs);
        g.apply(MANEUVER, &maneuver(4, 1, "Hill Road", Some(-90)));
        let mut at = |t, cur: &[u8], count: u8| {
            g.apply(UPDATE, &[p(1, &[1]), p(13, cur), p(14, &[0, count])].concat());
            f.now(&g, s(t)).sign.unwrap().dir
        };
        assert_eq!([at(1, &[0, 2, 0, 4], 14), at(2, &[0, 4], 14), at(3, &[0, 2, 0, 4], 14), at(4, &[0, 4], 14)], [navsd::RIGHT, navsd::LEFT, navsd::LEFT, navsd::LEFT]);
        assert_eq!([at(5, &[0, 2], 14), at(8, &[0, 2], 14)], [navsd::LEFT, navsd::RIGHT], "it stays back: true");
        assert_eq!([at(9, &[0, 4], 14), at(10, &[0, 2], 5)], [navsd::LEFT, navsd::RIGHT], "another route: at once");
        g.apply(UPDATE, &p(1, &[2]));
        assert!(f.now(&g, s(20)).active && f.now(&g, s(34)).active && !f.now(&g, s(35)).active && !f.now(&g, s(99)).active);
    }

    #[test]
    fn from_the_phone_to_the_bus_and_off_again() {
        let (mut b, mut c, mut f, mut g) = (Bridge::new(), Chip::default(), Feed::default(), route());
        turn_right(&mut g);
        play(&mut b, &mut c, 0, 4000, |b, t| b.show(&f.now(&g, t), t));
        for want in ["4C 91 01", "80 07 4C 92 C4 09 00 00", "C0 00 01 D3", "80 07 4C 96 00 00 01 0D", "C0 C0 00 00"] {
            assert!(c.frames.contains(&unhex(want)), "{want}");
        }
        g = Guidance::default();
        play(&mut b, &mut c, 4000, 20_000, |b, t| b.show(&f.now(&g, t), t));
        assert!(!c.armed && c.frames.iter().rev().any(|x| *x == unhex("4C 91 00")));
        play(&mut b, &mut c, 20_000, 20_100, |b, t| b.quit(t));
        assert!(b.off() && b.ended_well());
    }

    #[test]
    fn whose_turn_on_the_audio_page() {
        let song = |paused| Some(Page { paused, ..Page::new("Music", ["One".into(), String::new(), String::new()]) });
        let (none, fm) = (radio::Radio::default(), radio::tests::fm());
        let label = |p: Option<Page>| p.map(|p| p.label).unwrap_or_default();
        assert_eq!(label(page(None, song(false), &fm)), "Music", "it plays");
        assert_eq!(label(page(None, song(true), &fm)), "FM");
        assert_eq!((label(page(None, song(true), &none)), label(page(None, None, &none))), ("Music".into(), String::new()));
        assert_eq!(page(Some(&calls::Call::default()), song(false), &fm).unwrap().lines[0], "Unknown number");
    }

    #[test]
    fn recorded_lines() {
        assert_eq!(recorded("10 5201 0005000106\nbad\n20 0\n"), vec![(10, 0x5201, vec![0, 5, 0, 1, 6]), (20, 0, vec![])]);
    }
}
