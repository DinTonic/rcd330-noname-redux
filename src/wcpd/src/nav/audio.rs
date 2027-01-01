//! The cluster's audio page: what goes into it, as the chip's bridge wants it. VW's own server in the chip sends it.

use crate::nowplaying::Playing;
use std::time::Duration;

const STATE: u8 = 0x0F;
const SOURCE: u8 = 0x10;
const MUTE: u8 = 0x13;
const TEXT: u8 = 0x15;
/// A line's most bytes.
const LINE: usize = 48;
/// Between two songs the page stays this long, paused music this long.
const HOLD: Duration = Duration::from_secs(10);
const PAUSE_MAX: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    /// title, artist, album
    pub lines: [String; 3],
    /// drawn as mute: the cluster has no sign for a pause
    pub paused: bool,
}

fn entry(out: &mut Vec<u8>, fct: u8, v: &[u8]) {
    out.extend([fct, v.len() as u8]);
    out.extend(v);
}

fn cut(s: &str) -> &str {
    let mut n = s.len().min(LINE);
    while !s.is_char_boundary(n) {
        n -= 1;
    }
    &s[..n]
}

impl Page {
    /// State, source and mute: also repeated alone, because a call over the radio's own Bluetooth overwrites them.
    pub fn basics(&self) -> Vec<u8> {
        let mut v = Vec::new();
        entry(&mut v, STATE, &[0]);
        entry(&mut v, SOURCE, &[0x10, 0, 0, 0]);
        entry(&mut v, MUTE, &[self.paused as u8]);
        v
    }
    pub fn values(&self) -> Vec<u8> {
        let (mut v, mut t) = (self.basics(), Vec::new());
        for l in &self.lines {
            let l = cut(l);
            t.push(l.len() as u8);
            t.extend(l.as_bytes());
        }
        t.extend([0; 3]);
        entry(&mut v, TEXT, &t);
        v
    }
    /// The start values: the function list and the label too.
    pub fn start(&self) -> Vec<u8> {
        let mut v = Vec::new();
        entry(&mut v, 0x03, &[0x38, 0x03, 0xD4, 0, 0, 0, 0, 0]);
        entry(&mut v, 0x0E, &[0xFF]);
        entry(&mut v, 0x11, b"\x07CarPlay");
        v.extend(self.values());
        v
    }
}

/// The page over time.
#[derive(Default)]
pub struct Player {
    last: Option<(Page, Duration)>,
    paused: Option<Duration>,
}

impl Player {
    pub fn now(&mut self, p: &Playing, now: Duration) -> Option<Page> {
        if !p.live {
            *self = Player::default();
            return None;
        }
        let line = |n: &Option<crate::routeinfo::Name>| n.as_ref().map_or(String::new(), |n| n.as_str().trim().to_string());
        let page = Page { lines: [line(&p.title), line(&p.artist), line(&p.album)], paused: p.status == Some(2) };
        if page.paused {
            let since = *self.paused.get_or_insert(now);
            if now >= since + PAUSE_MAX {
                self.last = None;
                return None;
            }
        } else {
            self.paused = None;
        }
        if p.status.is_some_and(|s| s != 0) && !page.lines[0].is_empty() {
            self.last = Some((page, now));
        } else if self.last.as_ref().is_some_and(|l| now >= l.1 + HOLD) {
            self.last = None;
        }
        self.last.as_ref().map(|l| l.0.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::super::bap::unhex;
    use super::*;
    use crate::routeinfo::Name;

    #[test]
    fn the_values() {
        let p = Page { lines: ["Title".into(), "Artist".into(), "Album".into()], paused: false };
        assert_eq!(p.values(), unhex("0F 01 00 10 04 10 00 00 00 13 01 00 15 16 05 54 69 74 6C 65 06 41 72 74 69 73 74 05 41 6C 62 75 6D 00 00 00"));
        assert_eq!(p.start()[..23], unhex("03 08 38 03 D4 00 00 00 00 00 0E 01 FF 11 08 07 43 61 72 50 6C 61 79"));
        let long = Page { lines: ["ž".repeat(60), "a".to_string() + &"ž".repeat(60), "x".repeat(200)], paused: true };
        let v = long.values();
        assert_eq!((v[11], v[13] as usize, v.len()), (1, v.len() - 14, 14 + 49 + 48 + 49 + 3), "cut between letters");
    }

    #[test]
    fn over_time() {
        let (mut p, s) = (Player::default(), Duration::from_secs);
        let on = |status| Playing { live: true, title: Some(Name::new(b"One")), status: Some(status), ..Default::default() };
        assert_eq!(p.now(&Playing { live: true, ..Default::default() }, s(0)), None);
        assert!(!p.now(&on(1), s(1)).unwrap().paused);
        assert!(p.now(&on(0), s(5)).is_some() && p.now(&on(0), s(12)).is_none());
        assert!(p.now(&on(2), s(20)).unwrap().paused && p.now(&on(2), s(79)).is_some() && p.now(&on(2), s(80)).is_none());
        assert!(p.now(&on(1), s(90)).is_some() && p.now(&Playing::default(), s(90)).is_none());
    }
}
