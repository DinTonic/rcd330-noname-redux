//! What the iPhone plays (iAP2 message 0x5001), for the cluster's audio page. Asked for only together with the turn
//! directions, over the same link. Titles and names are never logged, only how long they are.
use crate::routeinfo::{self, params, Name};
use carplay_iap2_core::spec::{MSG_NOW_PLAYING_UPDATE, MSG_START_NOW_PLAYING_UPDATES, MSG_STOP_NOW_PLAYING_UPDATES};
use std::sync::{Mutex, MutexGuard};

pub const START: u16 = MSG_START_NOW_PLAYING_UPDATES;
pub const STOP: u16 = MSG_STOP_NOW_PLAYING_UPDATES;
pub const UPDATE: u16 = MSG_NOW_PLAYING_UPDATE;

/// 0x5000 names every field it wants, or the iPhone stays silent: title, album, artist; status, app.
pub const WANTED: [(u16, &[u16]); 2] = [(0, &[1, 6, 12]), (1, &[0, 7])];

/// Updates hold only what changed, so a field stays until a new value comes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Playing {
    /// the link that brings the messages is up
    pub live: bool,
    pub title: Option<Name>,
    pub artist: Option<Name>,
    pub album: Option<Name>,
    /// 0 stopped, 1 playing, 2 paused, 3 and 4 winding
    pub status: Option<u8>,
    pub app: Option<Name>,
}

impl Playing {
    /// False: nothing readable in it.
    pub fn apply(&mut self, body: &[u8]) -> bool {
        let mut known = false;
        for (group, v) in params(body) {
            for (id, v) in params(v) {
                match (group, id) {
                    (0, 1) => self.title = Some(Name::new(v)),
                    (0, 6) => self.album = Some(Name::new(v)),
                    (0, 12) => self.artist = Some(Name::new(v)),
                    (1, 0) if v.len() == 1 => self.status = Some(v[0]),
                    (1, 7) => self.app = Some(Name::new(v)),
                    _ => continue,
                }
                known = true;
            }
        }
        known
    }
}

static NOW: Mutex<Option<Playing>> = Mutex::new(None);

fn now() -> MutexGuard<'static, Option<Playing>> {
    NOW.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn snapshot() -> Playing {
    now().clone().unwrap_or_default()
}

pub fn message(body: &[u8]) {
    let (old, new, known) = {
        let mut g = now();
        let p = g.get_or_insert_with(Playing::default);
        let old = p.clone();
        p.live = true;
        let known = p.apply(body);
        (old, p.clone(), known)
    };
    if !known {
        routeinfo::note(&format!("0x5001 with nothing known in it ({} bytes)", body.len()));
    } else if old != new {
        routeinfo::note(&format!("playing: {new:?}"));
    }
}

pub fn ended() {
    *now() = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(id: u16, v: &[u8]) -> Vec<u8> {
        [&(v.len() as u16 + 4).to_be_bytes()[..], &id.to_be_bytes(), v].concat()
    }

    #[test]
    fn updates_add_up() {
        let mut n = Playing::default();
        assert!(n.apply(&[p(0, &[p(1, b"Title\0"), p(12, b"Artist\0"), p(6, b"Album\0")].concat()), p(1, &[p(0, &[1]), p(7, b"Music\0")].concat())].concat()));
        assert!(n.apply(&p(1, &p(0, &[2]))));
        let t = |x: &Option<Name>| x.as_ref().unwrap().as_str().to_string();
        assert_eq!((t(&n.title), t(&n.artist), t(&n.album), t(&n.app), n.status), ("Title".into(), "Artist".into(), "Album".into(), "Music".into(), Some(2)));
        assert!(n.apply(&p(0, &[p(1, b"Next\0"), p(12, b"\0")].concat())));
        assert_eq!((t(&n.title), t(&n.artist)), ("Next".into(), String::new()));
        assert!(!format!("{n:?}").contains("Next"), "no title in a log line");
    }

    #[test]
    fn broken_messages() {
        let mut n = Playing::default();
        for b in [&[][..], &[0, 4, 0, 0], &[0, 9, 0, 0, 0, 200, 0, 1, 65], &[0, 3, 0, 0], &p(1, &p(0, &[]))] {
            assert!(!n.apply(b));
        }
        assert_eq!(n, Playing::default());
    }
}
