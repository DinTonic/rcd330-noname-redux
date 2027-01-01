//! The iPhone's turn directions on the cluster. Runs only with the card's directions test on, and the chip is asked
//! only once a route or a song is there. Without our bridge in the chip it only logs which arrow it would show.
//!
//! `wcpd --nav-replay <helper> <file>` plays recorded messages (lines: milliseconds, id, hex) the same way.

use super::audio::Player;
use super::bridge::Bridge;
use super::link::{Event, Link};
use super::navsd::{self, NavInput};
use crate::nowplaying;
use crate::routeinfo::{self, Guidance, Name};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// State 0 also comes for a moment while the iPhone makes a new route: the picture stays this long.
const HOLD: Duration = Duration::from_secs(5);
/// Without a route the helper stays this long (the cluster gets its idle values first).
const IDLE_MAX: Duration = Duration::from_secs(20);
const LOOK: Duration = Duration::from_millis(500);
const TURN: Duration = Duration::from_millis(30);
/// A manoeuvre type without a turn.
const NO_TURN: u32 = 0;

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

/// None: no route.
fn picture(g: &Guidance) -> Option<navsd::Guidance> {
    let next = g.next();
    let mut n = NavInput {
        active: true,
        maneuver: next.and_then(|m| m.kind).map_or(NO_TURN, u32::from),
        left_traffic: next.and_then(|m| m.driving_side) == Some(1),
        angle: next.and_then(|m| m.exit_angle).map(i32::from),
        dist_m: g.to_maneuver_m,
        shown: shown(g.shown_to_maneuver.as_ref(), g.shown_to_maneuver_unit),
        dest_m: g.distance_left_m,
        time_s: g.time_left_s.map(|s| s.min(u32::MAX.into()) as u32),
        road: next.and_then(|m| m.road_after.as_ref()).map_or(String::new(), |r| r.as_str().into()),
    };
    match g.route_state? {
        // the last stretch is a road like any other, as on VW's radio; "arrived" only when the phone says so
        1 | 6 if matches!(n.maneuver, 10 | 12 | 24 | 25 | 27) => n.maneuver = NO_TURN,
        1 | 6 => {}
        2 => {
            // arrived: the side of the road when the phone gave one
            if !matches!(n.maneuver, 10 | 12 | 24 | 25 | 27) {
                n.maneuver = 12;
            }
        }
        // locating or making a new route: no old arrow
        4 | 5 => n = NavInput { active: true, dest_m: n.dest_m, time_s: n.time_s, ..Default::default() },
        _ => return None,
    }
    Some(navsd::guidance(&n))
}

/// The picture over time.
#[derive(Default)]
struct Feed {
    last: Option<(navsd::Guidance, Duration)>,
}

impl Feed {
    fn now(&mut self, g: &Guidance, now: Duration) -> navsd::Guidance {
        if !g.live {
            self.last = None; // the link is gone: nothing is true any more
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
        Some(s) => format!("element {:02X}, direction {:02X}, {} side street(s), distance {:?}, street {} letters", s.main, s.dir, s.sides.len(), g.distance, g.street.chars().count()),
        None => "nothing".into(),
    }
}

/// Runs until `stop`. `away`: the car is off or CarPlay is not running.
fn run(helper: &str, away: &dyn Fn() -> bool, stop: &dyn Fn() -> bool, say: &dyn Fn(&str)) {
    let (t0, mut feed, mut told) = (Instant::now(), Feed::default(), None);
    let mut chip: Option<(Link, Bridge)> = None;
    let (mut usable, mut idle, mut look) = (true, Duration::ZERO, Duration::ZERO);
    let mut pic = navsd::Guidance::default();
    let (mut player, mut page) = (Player::default(), None);
    while !(stop() && chip.is_none()) {
        let now = t0.elapsed();
        let end = stop() || away();
        if now >= look || end {
            look = now + LOOK;
            pic = if end { Default::default() } else { feed.now(&routeinfo::snapshot(), now) };
            if told != Some(pic.sign.clone()) {
                say(&format!("for the cluster: {}", arrow(&pic)));
                told = Some(pic.sign.clone());
            }
            page = if end { None } else { player.now(&nowplaying::snapshot(), now) };
            if pic.active || page.is_some() {
                idle = now;
            }
            if let Some((_, b)) = &mut chip {
                b.show(&pic, now);
                b.play(page.as_ref());
                if end || now >= idle + IDLE_MAX {
                    b.quit(now);
                }
            }
        }
        if chip.is_none() {
            if usable && (pic.active || page.is_some()) {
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
            say(&format!("the chip is let go; {} frames sent, the cluster asked {:?}", b.sent_frames, b.asked()));
            chip = None;
            continue;
        }
        if let Some(p) = b.poll(now) {
            link.send(&p);
        }
        match link.wait(TURN) {
            Event::Payload(p) => b.receive(&p, t0.elapsed()),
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
        let away = || crate::translate::STANDBY.load(Ordering::Relaxed) || crate::translate::active_session().is_none();
        run(&helper, &away, &|| false, &routeinfo::note);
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
    crate::thr::spawn("nav-replay", move || {
        let t0 = Instant::now();
        for (ms, id, body) in recorded(&text) {
            std::thread::sleep(Duration::from_millis(ms).saturating_sub(t0.elapsed()));
            // id 0: the iPhone's link ends
            match id {
                0 => {
                    routeinfo::ended(0);
                    nowplaying::ended()
                }
                nowplaying::UPDATE => nowplaying::message(&body),
                _ => routeinfo::message(id, &body),
            }
        }
        done.store(true, Ordering::SeqCst);
    });
    run(helper, &|| false, &|| over.load(Ordering::SeqCst), &|m| println!("nav-replay: {m}"));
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

    #[test]
    fn from_the_phone_to_the_bus_and_off_again() {
        let (mut b, mut c, mut f, mut g) = (Bridge::new(), Chip::default(), Feed::default(), route());
        turn_right(&mut g);
        play(&mut b, &mut c, 0, 4000, |b, t| b.show(&f.now(&g, t), t));
        for want in ["4C 91 01", "80 07 4C 92 C4 09 00 00", "80 07 4C 96 00 00 01 0D", "C0 C0 00 00"] {
            assert!(c.frames.contains(&unhex(want)), "{want}");
        }
        g = Guidance::default();
        play(&mut b, &mut c, 4000, 20_000, |b, t| b.show(&f.now(&g, t), t));
        assert!(!c.armed && c.frames.iter().rev().any(|x| *x == unhex("4C 91 00")));
        play(&mut b, &mut c, 20_000, 20_100, |b, t| b.quit(t));
        assert!(b.off() && b.ended_well());
    }

    #[test]
    fn recorded_lines() {
        assert_eq!(recorded("10 5201 0005000106\nbad\n20 0\n"), vec![(10, 0x5201, vec![0, 5, 0, 1, 6]), (20, 0, vec![])]);
    }
}
