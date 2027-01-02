//! The cluster's audio page: what goes into it, as the chip's bridge wants it. VW's own server in the chip sends it.

use super::font;
use crate::calls::Call;
use crate::nowplaying::Playing;
use crate::routeinfo::Name;
use std::time::Duration;

const STATE: u8 = 0x0F;
const SOURCE: u8 = 0x10;
const LABEL: u8 = 0x11;
const MUTE: u8 = 0x13;
const TEXT: u8 = 0x15;
/// A line's most bytes.
const LINE: usize = 48;
/// The label without an app's name.
const APP: &str = "CarPlay";
const LABEL_MAX: usize = 24;
/// Sources: our own label, a call, a call that rings.
const OWN: u8 = 0x10;
const CALL: u8 = 0x11;
const RINGS: u8 = 0x12;
/// Between two songs the page stays this long, paused music this long.
const HOLD: Duration = Duration::from_secs(10);
const PAUSE_MAX: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    /// over the lines
    pub label: String,
    pub source: u8,
    /// as sent: the cluster draws the second one big, a lone one too
    pub lines: [String; 3],
    /// drawn as mute: the cluster has no sign for a pause
    pub paused: bool,
}

fn entry(out: &mut Vec<u8>, fct: u8, v: &[u8]) {
    out.extend([fct, v.len() as u8]);
    out.extend(v);
}

fn cut(s: &str, max: usize) -> &str {
    let mut n = s.len().min(max);
    while !s.is_char_boundary(n) {
        n -= 1;
    }
    &s[..n]
}

impl Page {
    pub fn new(label: &str, lines: [String; 3]) -> Page {
        Page { label: font::label(label), source: OWN, lines: lines.map(|l| font::plain(&l)), paused: false }
    }
    /// `big` in the big line.
    pub fn song(label: &str, big: &str, above: &str, below: &str) -> Page {
        let (big, above, below) = (&*font::plain(big), &*font::plain(above), &*font::plain(below));
        let lines = match (above.is_empty(), below.is_empty()) {
            (false, _) => [above, big, below],
            (true, false) => [below, big, ""],
            _ => [big, "", ""],
        };
        Page::new(label, lines.map(String::from))
    }
    /// Of a call the cluster shows one line only, the first.
    pub fn call(c: &Call) -> Page {
        let text = |n: &Option<Name>| n.as_ref().map(|n| n.as_str().trim().to_string()).filter(|n| !n.is_empty());
        let (name, number) = match (text(&c.name), text(&c.number)) {
            (Some(a), Some(b)) if a != b => (a, b),
            (a, b) => (a.or(b).unwrap_or("Unknown number".into()), String::new()),
        };
        Page { source: if c.rings() { RINGS } else { CALL }, ..Page::new(APP, [name, number, String::new()]) }
    }
    /// State, source and mute: also repeated alone, because a call over the radio's own Bluetooth overwrites them.
    pub fn basics(&self) -> Vec<u8> {
        let mut v = Vec::new();
        entry(&mut v, STATE, &[0]);
        entry(&mut v, SOURCE, &[self.source, 0, 0, 0]);
        entry(&mut v, MUTE, &[self.paused as u8]);
        v
    }
    pub fn values(&self) -> Vec<u8> {
        let (mut v, mut t, label) = (self.basics(), Vec::new(), cut(&self.label, LABEL_MAX));
        entry(&mut v, LABEL, &[&[label.len() as u8], label.as_bytes()].concat());
        for l in &self.lines {
            let l = cut(l, LINE);
            t.push(l.len() as u8);
            t.extend(l.as_bytes());
        }
        t.extend([0; 3]);
        entry(&mut v, TEXT, &t);
        v
    }
    /// The start values: the function list too.
    pub fn start(&self) -> Vec<u8> {
        let mut v = Vec::new();
        entry(&mut v, 0x03, &[0x38, 0x03, 0xD4, 0, 0, 0, 0, 0]);
        entry(&mut v, 0x0E, &[0xFF]);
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
        let line = |n: &Option<Name>| n.as_ref().map_or(String::new(), |n| n.as_str().trim().to_string());
        let app = Some(line(&p.app)).filter(|a| !a.is_empty()).unwrap_or(APP.into());
        let title = line(&p.title);
        let page = Page { paused: p.status == Some(2), ..Page::song(&app, &title, &line(&p.artist), &line(&p.album)) };
        if page.paused {
            let since = *self.paused.get_or_insert(now);
            if now >= since + PAUSE_MAX {
                self.last = None;
                return None;
            }
        } else {
            self.paused = None;
        }
        if p.status.is_some_and(|s| s != 0) && !title.is_empty() {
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

    #[test]
    fn the_values() {
        let p = Page::new("CarPlay", ["Title".into(), "Artist".into(), "Album".into()]);
        assert_eq!(p.values(), unhex("0F 01 00 10 04 10 00 00 00 13 01 00 11 08 07 43 61 72 50 6C 61 79 15 16 05 54 69 74 6C 65 06 41 72 74 69 73 74 05 41 6C 62 75 6D 00 00 00"));
        assert_eq!(p.start()[..13], unhex("03 08 38 03 D4 00 00 00 00 00 0E 01 FF"));
        let long = Page { paused: true, ..Page::new(&"ž".repeat(30), ["ž".repeat(60), "a".to_string() + &"ž".repeat(60), "x".repeat(200)]) };
        let v = long.values();
        assert_eq!((v[11], v[14], v[40] as usize, v.len()), (1, 24, v.len() - 41, 41 + 49 + 48 + 49 + 3), "cut between letters");
    }

    #[test]
    fn the_title_is_the_big_line() {
        let l = |artist, album| Page::song("", "Title", artist, album).lines;
        assert_eq!([l("Artist", "Album"), l("Artist", ""), l("", "Album"), l("", "")],
            [["Artist", "Title", "Album"], ["Artist", "Title", ""], ["Album", "Title", ""], ["Title", "", ""]].map(|l| l.map(String::from)));
    }

    #[test]
    fn the_app_and_a_caller() {
        let song = |app: &[u8]| Playing { live: true, title: Some(Name::new(b"One")), status: Some(1), app: Some(Name::new(app)), ..Default::default() };
        let label = |app| Player::default().now(&song(app), Duration::ZERO).unwrap().label;
        assert_eq!((label(b"Spotify"), label(b"")), ("Spotify".into(), "CarPlay".into()));
        let n = |s: &str| Some(Name::new(s.as_bytes()));
        for (name, number, want) in [(n("Mum"), n("061"), ["Mum", "061", ""]), (None, n("061"), ["061", "", ""]), (n("061"), n("061"), ["061", "", ""]), (n(""), None, ["Unknown number", "", ""])] {
            let mut c = Call::default();
            (c.name, c.number) = (name, number);
            let p = Page::call(&c);
            assert_eq!((p.lines, p.source), (want.map(String::from), CALL));
        }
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
