//! What the radio itself plays (FM, AM, Bluetooth, USB, SD), for the cluster's audio page: read along from the messages
//! VW's programs send each other, nothing is asked or sent. Its own helper process, apart from the chip's.
//! Titles and stations are never logged.

use super::audio::Page;
use crate::routeinfo::Name;
use std::io::{BufRead, BufReader};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

/// Tuner; Bluetooth; media player; the screen's word on the audio source; the power state.
const GROUPS: [&str; 6] = ["111", "31", "32", "42", "113", "12"];
const AGAIN: Duration = Duration::from_secs(15);
const STARTS_MAX: u32 = 5;
const SAID_MAX: u32 = 40;

// The screen's audio sources
const FM: u8 = 1;
const AM: u8 = 2;
const USB: u8 = 5;
const IPOD: u8 = 6;
const SD: u8 = 7;
const BLUETOOTH: u8 = 8;
/// A phone call, which only lies over the source.
const PHONE: [u8; 3] = [9, 14, 17];

#[derive(Clone, Debug, Default, PartialEq)]
struct Song {
    title: String,
    artist: String,
    album: String,
    file: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Radio {
    /// as the screen said; it says so only on a change, perhaps before we listened
    source: Option<u8>,
    /// until then: what plays
    guess: Option<u8>,
    /// switched off with its button, the car is on
    off: bool,
    /// kHz, station, AM
    tuner: Option<(u32, String, bool)>,
    bluetooth: Song,
    /// USB, SD, iPod
    media: [Song; 3],
}

fn text(v: &[u8]) -> String {
    Name::new(v).as_str().chars().filter(|c| !c.is_control() && *c != '\u{FFFD}').collect::<String>().trim().to_string()
}

/// A length byte, then the text, in a slot of 81 bytes.
fn slot(d: &[u8], i: usize) -> Option<String> {
    let s = d.get(i * 81..(i + 1) * 81)?;
    Some(text(&s[1..1 + usize::from(s[0]).min(80)]))
}

fn be(d: &[u8], i: usize) -> Option<usize> {
    Some(usize::from(u16::from_be_bytes([*d.get(i)?, *d.get(i + 1)?])))
}

/// Texts one after the other, each with its length from the head.
fn parts<const N: usize>(d: &[u8], from: usize) -> Option<[String; N]> {
    let (mut at, mut out) = (from, [const { String::new() }; N]);
    for (i, o) in out.iter_mut().enumerate() {
        let n = be(d, 2 + i * 2)?;
        *o = text(d.get(at..at + n)?);
        at += n;
    }
    Some(out)
}

impl Radio {
    fn take(&mut self, group: u8, sub: u8, d: &[u8]) -> Option<()> {
        match (group, sub, *d.first()?) {
            (113, 10, s) if !PHONE.contains(&s) => self.source = Some(s),
            (12, 1, mode) => self.off = matches!(mode, 7 | 10 | 11),
            (111, 0, 0x3D) if d.len() >= 14 => {
                let (f, am) = (u32::from(u16::from_le_bytes([d[1], d[2]])), d[11] >= 3);
                self.tuner = Some((if am { f } else { f * 10 }, if am { String::new() } else { text(&d[3..11]) }, am));
                self.guess = self.guess.filter(|g| *g > AM).or(Some(if am { AM } else { FM }));
            }
            (31 | 32, 0x0B, _) => {
                self.bluetooth = Song { title: slot(d, 0)?, artist: slot(d, 1)?, album: slot(d, 2)?, ..Default::default() };
                if !self.bluetooth.title.is_empty() {
                    self.guess = Some(BLUETOOTH);
                }
            }
            (42, 2, 0x0B) if *d.get(7)? == 1 => self.guess = Some([USB, SD, IPOD][device(*d.get(8)?)?]),
            (42, 2, 0x0F) => {
                let m = &mut self.media[device(*d.get(1)?)?];
                let [title, album, artist] = parts(d, 14)?;
                *m = Song { title, album, artist, file: std::mem::take(&mut m.file) };
            }
            (42, 2, 0x10) => self.media[device(*d.get(1)?)?].file = parts::<1>(d, 8)?[0].clone(),
            (42, 2, 0x17) => self.media[device(*d.get(1)?)?] = Song::default(),
            _ => {}
        }
        Some(())
    }

    /// One of the radio's own sources plays, as far as we know.
    pub fn plays(&self) -> Option<u8> {
        self.source.or(self.guess).filter(|s| !self.off && matches!(*s, FM | AM | USB..=BLUETOOTH))
    }

    pub fn page(&self) -> Option<Page> {
        let source = self.plays()?;
        let (label, song) = match source {
            FM | AM => {
                let (khz, station, am) = self.tuner.as_ref()?;
                let f = if *am { format!("{khz} kHz") } else { format!("{}.{} MHz", khz / 1000, khz % 1000 / 100) };
                let lines = if station.is_empty() { [f, String::new(), String::new()] } else { [station.clone(), f, String::new()] };
                return Some(Page::new(if *am { "AM" } else { "FM" }, lines));
            }
            BLUETOOTH => ("Bluetooth", &self.bluetooth),
            SD => ("SD", &self.media[1]),
            IPOD => ("iPod", &self.media[2]),
            _ => ("USB", &self.media[0]),
        };
        let title = [&song.title, &song.file].into_iter().find(|t| !t.is_empty()).map_or(label, |t| t);
        Some(Page::new(label, [title.to_string(), song.artist.clone(), song.album.clone()]))
    }
}

/// The player's number of a drive as our index.
fn device(d: u8) -> Option<usize> {
    (1..=3).contains(&d).then(|| usize::from(d) - 1)
}

static NOW: Mutex<Option<Radio>> = Mutex::new(None);

fn now() -> MutexGuard<'static, Option<Radio>> {
    NOW.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn snapshot() -> Radio {
    now().clone().unwrap_or_default()
}

fn parse(line: &str) -> Option<(u8, u8, Vec<u8>)> {
    let mut w = line.strip_prefix("msg ")?.split(' ');
    let (g, s) = (w.next()?.parse().ok()?, w.next()?.parse().ok()?);
    // most are of no use to us
    if !matches!((g, s), (113, 10) | (12, 1) | (111, 0) | (31 | 32, 11) | (42, 2)) {
        return None;
    }
    w.next()?;
    Some((g, s, w.map(|h| u8::from_str_radix(h, 16).ok()).collect::<Option<_>>()?))
}

/// Until the helper ends.
fn listen(helper: &str, say: &dyn Fn(&str), said: &mut u32) -> Result<(), String> {
    let mut child = Command::new(helper).args(GROUPS).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
        .process_group(0).spawn().map_err(|e| format!("cannot start {helper}: {e}"))?;
    let _open = child.stdin.take(); // it ends with its input
    for l in BufReader::new(child.stdout.take().ok_or("no output")?).lines().map_while(Result::ok) {
        let Some((g, s, d)) = parse(&l) else { continue };
        let mut n = now();
        let r = n.get_or_insert_with(Radio::default);
        let before = r.plays();
        r.take(g, s, &d);
        let after = (r.plays(), r.source);
        drop(n);
        if before != after.0 && *said < SAID_MAX {
            *said += 1;
            say(&format!("the radio's own source: {:?} (the screen said {:?})", after.0, after.1));
        }
    }
    drop(_open);
    let _ = child.kill();
    let _ = child.wait();
    Err("the helper ended".into())
}

pub fn spawn(helper: String, say: fn(&str)) {
    crate::thr::spawn("nav-radio", move || {
        let mut said = 0;
        for _ in 0..STARTS_MAX {
            if let Err(e) = listen(&helper, &say, &mut said) {
                say(&format!("the radio's own sources: {e}"));
            }
            *now() = None;
            std::thread::sleep(AGAIN);
        }
    });
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn fm() -> Radio {
        let mut r = Radio::default();
        r.take(111, 0, &tuner(9580, b"SWR3    ", 0));
        r
    }

    fn tuner(freq: u16, ps: &[u8; 8], band: u8) -> Vec<u8> {
        [&[0x3D][..], &freq.to_le_bytes(), ps, &[band, 0, 1, 0]].concat()
    }
    fn lines(r: &Radio) -> (String, [String; 3]) {
        r.page().map(|p| (p.label, p.lines)).unwrap_or_default()
    }
    fn want(label: &str, l: [&str; 3]) -> (String, [String; 3]) {
        (label.into(), l.map(String::from))
    }

    #[test]
    fn stations() {
        let mut r = Radio::default();
        assert_eq!(r.page(), None);
        r.take(111, 0, &tuner(9580, b"SWR3    ", 0));
        assert_eq!(lines(&r), want("FM", ["SWR3", "95.8 MHz", ""]), "not said yet: the tuner runs");
        r.take(111, 0, &tuner(10_005, &[0; 8], 2));
        assert_eq!(lines(&r), want("FM", ["100.0 MHz", "", ""]));
        r.take(113, 10, &[2, 0, 0, 0]);
        r.take(111, 0, &tuner(999, &[0; 8], 3));
        assert_eq!(lines(&r), want("AM", ["999 kHz", "", ""]));
        r.take(113, 10, &[9, 0, 0, 0]);
        assert_eq!(r.plays(), Some(AM), "a call is no source");
        r.take(113, 10, &[12, 0, 0, 0]);
        assert_eq!((r.plays(), r.page()), (None, None), "CarPlay");
        r.take(113, 10, &[1, 0, 0, 0]);
        r.take(12, 1, &[7, 0, 1, 0]);
        assert_eq!(r.page(), None, "switched off by hand");
        r.take(12, 1, &[3, 0, 1, 0]);
        assert!(r.page().is_some());
    }

    #[test]
    fn songs() {
        let mut r = Radio::default();
        let mut m = vec![0; 0xF3];
        for (i, t) in ["Title", "Artist", "Album"].iter().enumerate() {
            m[i * 81] = t.len() as u8;
            m[i * 81 + 1..i * 81 + 1 + t.len()].copy_from_slice(t.as_bytes());
        }
        r.take(111, 0, &tuner(9580, b"SWR3    ", 0));
        r.take(32, 0x0B, &m);
        r.take(111, 0, &tuner(9580, b"SWR3    ", 0));
        assert_eq!(lines(&r), want("Bluetooth", ["Title", "Artist", "Album"]));
        r.take(113, 10, &[USB, 0, 0, 0]);
        assert_eq!(lines(&r), want("USB", ["USB", "", ""]));
        r.take(42, 2, &[&[0x10, 1, 0, 5, 0, 2, 0, 0][..], b"a.mp3xy"].concat());
        assert_eq!(lines(&r).1[0], "a.mp3");
        r.take(42, 2, &[&[0x0F, 1, 0, 3, 0, 2, 0, 1, 0, 0, 0, 0, 0, 0][..], b"OneLPB"].concat());
        assert_eq!(lines(&r), want("USB", ["One", "B", "LP"]));
        r.take(42, 2, &[0x17, 1]);
        assert_eq!(lines(&r).1[0], "USB");
    }

    #[test]
    fn broken_messages_are_harmless() {
        let mut r = Radio::default();
        for (g, s, d) in [(42, 2, &[0x0F, 1, 255, 255][..]), (42, 2, &[0x0F, 1, 0, 9, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 65]), (42, 2, &[0x10, 7, 0, 0]),
            (42, 2, &[0x0B]), (31, 11, &[200, 1]), (111, 0, &[0x3D, 1]), (113, 10, &[])] {
            r.take(g, s, d);
        }
        assert_eq!(r.page(), None);
        assert_eq!(parse("msg 113 10 4 01 00 00 00"), Some((113, 10, vec![1, 0, 0, 0])));
        assert_eq!([parse("msg 113 10"), parse("msg 42 2 1 zz"), parse("ready rx=1"), parse("msg 31 6 1580 00")], [None, None, None, None]);
    }
}
