//! Road data for the sign camera, as the factory navigation sends it when it knows nothing, and what the camera says
//! about it. A test: only with a bridge that can send it. The log gets a line when something changes.

use std::time::Duration;

/// No position, no map. The camera gets this pair from a factory navigation at every start.
const NOTHING: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0x20, 0, 0, 0, 0, 0, 0, 0, 0];
/// Later in the drive the country goes with it, to see if the camera asks for that.
const COUNTRY_FROM: Duration = Duration::from_secs(300);
const COUNTRY: u8 = 243;
/// The chip stops after 5 s without a command.
const AGAIN: Duration = Duration::from_secs(2);
const LATER: Duration = Duration::from_secs(1);
const LINES_MAX: u32 = 400;
/// The camera's part of the car's protocol.
const SIGNS: u8 = 0x21;
const LONG_MAX: usize = 130;

#[derive(Default)]
pub struct Road {
    on: bool,
    /// the chip sends it
    there: bool,
    since: Option<Duration>,
    next: Duration,
    country: bool,
    lines: u32,
    frames: u32,
    /// the last value of each function
    seen: Vec<(u8, Vec<u8>)>,
    long: Option<(u8, usize, Vec<u8>)>,
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" ")
}

fn name(f: u8) -> &'static str {
    match f {
        0x0D => "on or off",
        0x0E => "setup",
        0x0F => "state",
        0x10 => "signs",
        0x11 => "filter",
        0x12 => "trailer",
        0x13 => "message",
        _ => "other",
    }
}

impl Road {
    pub fn begin(&mut self) {
        self.on = true;
    }
    pub fn end(&mut self) {
        (self.on, self.there) = (false, false);
    }

    /// The values for the chip, if they are due.
    pub fn poll(&mut self, now: Duration) -> Option<[u8; 16]> {
        if !self.on || now < self.next {
            return None;
        }
        self.next = now + AGAIN;
        let mut v = NOTHING;
        if self.since.is_some_and(|s| now >= s + COUNTRY_FROM) {
            v[9] = COUNTRY;
        }
        Some(v)
    }

    pub fn answer(&mut self, sent: &[u8], result: u8, now: Duration) -> Option<String> {
        match result {
            0 => {
                let country = sent.get(9).is_some_and(|c| *c != 0);
                let new = !std::mem::replace(&mut self.there, true);
                self.since.get_or_insert(now);
                let news = new || country != self.country;
                self.country = country;
                news.then(|| format!("road data for the camera goes out{}", if country { ", now with the country" } else { ", with nothing known" }))
            }
            // ignition off, asleep
            1 | 8 => {
                (self.there, self.next) = (false, now + LATER);
                None
            }
            r => {
                self.end();
                Some(format!("road data off: the chip refused it with result {r}"))
            }
        }
    }

    /// One frame of the camera.
    pub fn camera(&mut self, f: &[u8]) -> Option<String> {
        self.frames = self.frames.saturating_add(1);
        let (head, body) = match f {
            [a, b, rest @ ..] if *a < 0x80 => ([*a, *b], rest.to_vec()),
            [a, n, c, d, rest @ ..] if *a < 0xC0 => {
                let want = (usize::from(a & 15) << 8 | usize::from(*n)).min(LONG_MAX);
                self.long = None;
                if c & 15 == SIGNS >> 2 && d >> 6 == SIGNS & 3 {
                    self.long = Some((d & 63, want, rest.to_vec()));
                }
                return self.whole();
            }
            [_, rest @ ..] => {
                self.long.as_mut()?.2.extend_from_slice(rest);
                return self.whole();
            }
            [] => return None,
        };
        (head[0] & 15 == SIGNS >> 2 && head[1] >> 6 == SIGNS & 3).then(|| self.value(head[1] & 63, body)).flatten()
    }

    fn whole(&mut self) -> Option<String> {
        if self.long.as_ref().is_none_or(|l| l.2.len() < l.1) {
            return None;
        }
        let (f, n, mut b) = self.long.take()?;
        b.truncate(n);
        self.value(f, b)
    }

    fn value(&mut self, f: u8, v: Vec<u8>) -> Option<String> {
        match self.seen.iter_mut().find(|s| s.0 == f) {
            Some(s) if s.1 == v => return None,
            Some(s) => s.1 = v.clone(),
            None => self.seen.push((f, v.clone())),
        }
        self.lines += 1;
        (self.lines <= LINES_MAX).then(|| format!("the camera: {} ({f:02X}) {}", name(f), hex(&v)))
    }

    pub fn summary(&self) -> String {
        format!("the camera sent {} frames, {} changes", self.frames, self.lines)
    }
}

#[cfg(test)]
mod tests {
    use super::super::bap::unhex;
    use super::*;

    #[test]
    fn what_goes_out() {
        let (mut r, s) = (Road::default(), Duration::from_secs);
        assert_eq!(r.poll(s(1)), None);
        r.begin();
        assert_eq!(r.poll(s(1)), Some(NOTHING));
        assert!(r.poll(s(2)).is_none() && r.answer(&NOTHING, 0, s(2)).unwrap().contains("nothing known"));
        assert_eq!(r.poll(s(3)), Some(NOTHING));
        assert_eq!(r.answer(&NOTHING, 0, s(3)), None);
        let v = r.poll(s(302)).unwrap();
        assert_eq!(v[..], unhex("00 00 00 00 00 00 00 20 00 F3 00 00 00 00 00 00"));
        assert!(r.answer(&v, 0, s(302)).unwrap().contains("country"));
        assert_eq!(r.answer(&v, 8, s(303)), None);
        assert!(r.poll(s(304)).is_some());
        assert!(r.answer(&v, 10, s(304)).unwrap().contains("result 10") && r.poll(s(400)).is_none());
    }

    #[test]
    fn what_the_camera_says() {
        let mut r = Road::default();
        let mut c = |h: &str| r.camera(&unhex(h));
        assert_eq!(c("38 4D 10").unwrap(), "the camera: on or off (0D) 10");
        assert_eq!(c("48 4D 10"), None);
        assert!(c("38 53 02").unwrap().ends_with("message (13) 02"));
        assert_eq!((c("80 0C 38 50 01 02 03 04"), c("C0 05 06 07 08 09 0A 0B")), (None, None));
        assert!(c("C1 0C").unwrap().ends_with("signs (10) 01 02 03 04 05 06 07 08 09 0A 0B 0C"));
        assert_eq!((c("80 0C 38 50 01 02 03 04"), c("C0 05 06 07 08 09 0A 0B"), c("C1 0C")), (None, None, None));
        assert_eq!((c("3C 91 00"), c("C0 01"), c(""), c("80 02"), c("38")), (None, None, None, None, None));
        assert_eq!(r.frames, 14);
    }
}
