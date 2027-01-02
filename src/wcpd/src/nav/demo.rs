//! `wcpd --nav-demo [helper]`: a fixed, made-up route on the cluster, without an iPhone. The compass comes first.
//! Without our bridge in the chip it only says so.

use super::bridge::Bridge;
use super::link::{Event, Link};
use super::navsd::{self, guidance, Guidance, NavInput, Sign};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const STREET: &str = "Main Street";

struct Scene {
    secs: u64,
    what: String,
    /// Metres to the turn at the start and the end of the scene.
    metres: Option<(u32, u32)>,
    show: Guidance,
}

impl Scene {
    /// The picture after `s` seconds: the distance falls in steps of 10 m (100 m above 1 km).
    fn at(&self, s: u64) -> Guidance {
        let mut g = self.show.clone();
        if let Some((from, to)) = self.metres {
            let m = from - ((from - to) as u64 * s / (self.secs - 1).max(1)) as u32;
            let m = if m >= 1000 { m / 100 * 100 } else { m / 10 * 10 };
            let n = guidance(&NavInput { active: true, dist_m: Some(m), ..Default::default() });
            if g.distance.is_some() {
                g.distance = n.distance;
            }
            if g.bar.is_some() {
                g.bar = Some((m * 100 / from) as u8);
            }
        }
        g
    }
}

fn compass(secs: u64, name: &str, symbol: u8, degrees: Option<u16>) -> Scene {
    Scene { secs, what: format!("compass: {name}"), metres: None, show: Guidance { compass: Some((symbol, degrees)), ..Default::default() } }
}

/// A manoeuvre as the iPhone would give it; `left` = metres and minutes to the destination.
fn drive(secs: u64, what: &str, kind: u32, angle: Option<i32>, road: &str, metres: (u32, u32), left: (u32, u32)) -> Scene {
    let n = NavInput { active: true, maneuver: kind, angle, dist_m: Some(metres.0), dest_m: Some(left.0), time_s: Some(left.1 * 60), road: road.into(), ..Default::default() };
    Scene { secs, what: what.into(), metres: Some(metres), show: guidance(&n) }
}

/// The same thing drawn another way, to see which one this cluster likes.
fn other(what: &str, sign: Sign, number: bool, bar: bool) -> Scene {
    let show = Guidance { active: true, sign: Some(sign), distance: number.then_some((0, navsd::METER)), bar: bar.then_some(100), street: STREET.into(), ..Default::default() };
    Scene { secs: 5, what: format!("other look: {what}"), metres: Some((300, 100)), show }
}

fn route() -> Vec<Scene> {
    use navsd::*;
    let mut v = Vec::new();
    for (i, n) in ["north", "north-east", "east", "south-east", "south", "south-west", "west", "north-west"].iter().enumerate() {
        v.push(compass(2, n, i as u8 * 2, None));
    }
    v.push(compass(3, "symbol 8 with 158 degrees", 8, Some(158)));
    v.extend([
        drive(20, "turn right, 250 m to 0", 2, None, STREET, (250, 0), (12_300, 17)),
        drive(10, "turn left", 1, None, "Station Road", (200, 0), (11_900, 16)),
        drive(6, "keep left", 13, None, "Ring Road", (400, 200), (11_500, 15)),
        drive(6, "keep right", 14, None, "Ring Road", (400, 200), (11_000, 14)),
        drive(6, "roundabout, first exit, to the right", 28, Some(90), "Mill Lane", (150, 50), (10_300, 13)),
        drive(6, "roundabout, second exit, straight on", 29, Some(0), "Park Avenue", (150, 50), (9_800, 12)),
        drive(6, "roundabout, third exit, to the left", 30, Some(-90), "Hill Road", (150, 50), (9_200, 11)),
        drive(6, "roundabout, all the way round", 19, Some(180), "Hill Road", (150, 50), (8_900, 10)),
        drive(8, "motorway exit on the right, from 1.5 km", 23, None, "Exit 12", (1500, 800), (3_000, 4)),
        other("keep left as a slight turn", Sign::new(TURN, HALF_LEFT, &[HALF_RIGHT]), true, false),
        other("motorway exit, half right", Sign::new(EXIT_RIGHT, HALF_RIGHT, &[]), true, false),
        other("follow the road, as we do it", Sign::new(FOLLOW, ROAD, &[]), true, false),
        other("follow the road, with a direction", Sign::new(FOLLOW, AHEAD, &[]), true, false),
        other("turn right, number and bar", Sign::new(TURN, RIGHT, &[]), true, true),
        other("turn right, bar only", Sign::new(TURN, RIGHT, &[]), false, true),
        drive(5, "arrived, on the right", 25, None, STREET, (0, 0), (0, 0)),
        drive(5, "arrived", 12, None, STREET, (0, 0), (0, 0)),
    ]);
    v
}

/// The scene and the second in it at `t`; None when the route is over.
fn scene_at(route: &[Scene], t: Duration) -> Option<(usize, u64)> {
    let mut s = t.as_secs();
    for (i, x) in route.iter().enumerate() {
        if s < x.secs {
            return Some((i, s));
        }
        s -= x.secs;
    }
    None
}

/// The demo without its I/O.
struct Player {
    route: Vec<Scene>,
    bridge: Bridge,
    begun: Option<Duration>,
    scene: Option<usize>,
    over: bool,
}

impl Player {
    fn new() -> Player {
        Player { route: route(), bridge: Bridge::new(), begun: None, scene: None, over: false }
    }

    /// The next picture; lines to print come back.
    fn step(&mut self, now: Duration) -> Vec<String> {
        let mut say = self.bridge.take_log();
        if self.bridge.probing() || self.bridge.off() || self.over {
            return say;
        }
        let begun = *self.begun.get_or_insert(now);
        match scene_at(&self.route, now - begun) {
            Some((i, s)) => {
                if self.scene != Some(i) {
                    self.scene = Some(i);
                    say.push(self.route[i].what.clone());
                }
                self.bridge.show(&self.route[i].at(s), now);
            }
            None => {
                self.over = true;
                say.push("end of the route: idle values, then off".into());
                self.bridge.quit(now);
            }
        }
        say
    }
}

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_stop(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}

/// 0 played to the end or stopped, 1 no bridge in the chip, 2 gave up on the way.
pub fn main(args: &[String]) -> i32 {
    let say = |m: &str| println!("nav-demo: {m}");
    let helper = args.first().cloned().or_else(|| std::env::var("WCP_VMF_HELPER").ok()).unwrap_or_else(|| "/opt/wcp/wcp-vmf".into());
    for s in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        unsafe { libc::signal(s, on_stop as extern "C" fn(libc::c_int) as libc::sighandler_t) };
    }
    let mut link = match Link::open(&helper) {
        Ok(l) => l,
        Err(e) => {
            say(&format!("nothing sent: {e}"));
            return 1;
        }
    };
    let t0 = Instant::now();
    let mut p = Player::new();
    // the car switched off: the chip must be disarmed before the radio sleeps
    let power = std::env::var("WCP_POWER_FILE").ok();
    let mut look = Duration::ZERO;
    loop {
        let now = t0.elapsed();
        if let Some(f) = power.as_ref().filter(|_| now >= look) {
            look = now + Duration::from_millis(500);
            if !p.over && crate::power::read_state(f.as_ref()) == Some(crate::power::State::Standby) {
                say("the car is off: stopping");
                STOP.store(true, Ordering::SeqCst);
            }
        }
        if STOP.load(Ordering::SeqCst) && !p.over {
            p.over = true;
            p.bridge.quit(now);
        }
        for l in p.step(now) {
            say(&l);
        }
        if p.bridge.off() {
            break;
        }
        if let Some(b) = p.bridge.poll(now) {
            link.send(&b);
        }
        match link.wait(Duration::from_millis(10)) {
            Event::Payload(b) => p.bridge.receive(&b, t0.elapsed()),
            Event::Call(_) | Event::Nothing => {}
            Event::Closed => {
                say("the helper ended; the chip switches itself off after a few seconds");
                return 2;
            }
        }
    }
    if !p.bridge.found {
        return if STOP.load(Ordering::SeqCst) { 0 } else { 1 };
    }
    let a = p.bridge.asked();
    say(&format!("{} frames handed to the chip; the cluster asked {} times for the configuration, {} for everything, {} for the arrow, {} for other values",
        p.bridge.sent_frames, a.config, a.all, a.arrow, a.other));
    if a == Default::default() {
        say("the cluster never asked for anything");
    }
    if p.over { 0 } else { 2 }
}

#[cfg(test)]
mod tests {
    use super::super::bap::unhex;
    use super::super::bridge::fake::Chip;
    use super::*;

    fn play(c: &mut Chip) -> (Player, Vec<String>) {
        let (mut p, mut said) = (Player::new(), Vec::new());
        for t in (0..400_000).step_by(10) {
            let now = Duration::from_millis(t);
            said.extend(p.step(now));
            if p.bridge.off() {
                break;
            }
            if let Some(b) = p.bridge.poll(now) {
                for a in c.take(&b) {
                    p.bridge.receive(&a, now);
                }
            }
        }
        (p, said)
    }

    #[test]
    fn plays_the_route_and_leaves_the_cluster_empty() {
        let mut c = Chip::default();
        let (p, said) = play(&mut c);
        assert!(p.over && p.bridge.off() && !c.armed);
        assert_eq!((c.commands[..3].to_vec(), c.commands.last()), (vec![4, 1, 6], Some(&3)));
        let at = |f: &str| c.frames.iter().position(|x| *x == unhex(f)).unwrap_or_else(|| panic!("{f} was not sent"));
        let order = ["0C 82 03 00 32 00 03 00", "4C 90 02 FF FF", "4C 90 08 9E 00", "4C 91 01", "C0 C0 00 00", "80 0C 4C 94 0B 4D 61 69",
            "80 07 4C 96 00 00 01 13", "C0 80 00 00", "C0 C0 00 01 FF", "80 07 4C 96 00 00 01 03", "4C 91 00"].map(at);
        assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}");
        for number in ["80 07 4C 92 C4 09 00 00", "80 07 4C 92 00 00 00 00"] {
            at(number); // 250 m, 0 m
        }
        assert!(said.iter().all(|l| !l.contains(STREET)));
    }

    #[test]
    fn a_stock_chip_gets_one_line() {
        let mut c = Chip { stock: true, ..Default::default() };
        let (p, said) = play(&mut c);
        assert!(p.bridge.off() && !p.bridge.found);
        assert_eq!((c.commands, said.len()), (vec![4, 4, 4], 1), "{said:?}");
    }
}
