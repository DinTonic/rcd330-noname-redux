//! The iPhone's phone calls (iAP2 message 0x4155), for the cluster's audio page. Asked for only together with the turn
//! directions, over the same link. Names and numbers are never logged, only how long they are.
use crate::routeinfo::{self, params, Name};
use carplay_iap2_core::spec::{call_state as cs, MSG_CALL_STATE_UPDATE, MSG_START_CALL_STATE_UPDATES, MSG_STOP_CALL_STATE_UPDATES};
use std::sync::{Mutex, MutexGuard};

pub const START: u16 = MSG_START_CALL_STATE_UPDATES;
pub const STOP: u16 = MSG_STOP_CALL_STATE_UPDATES;
pub const UPDATE: u16 = MSG_CALL_STATE_UPDATE;

/// 0x4154 names every field it wants.
pub const WANTED: [u16; 5] = [cs::REMOTE_ID, cs::DISPLAY_NAME, cs::STATUS, cs::DIRECTION, cs::CALL_UUID];

const KEPT: usize = 8;

// Status values as VW's own CarPlay code reads them; others: the call is over
const DIALLING: u8 = 1;
const RINGING: u8 = 2;
const CONNECTING: u8 = 3;
const ACTIVE: u8 = 4;
const HELD: u8 = 5;
const INCOMING: u8 = 1;
const OUTGOING: u8 = 2;

/// Updates hold only what changed, so a field stays until a new value comes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Call {
    id: Name,
    pub number: Option<Name>,
    pub name: Option<Name>,
    status: Option<u8>,
    direction: Option<u8>,
}

impl Call {
    /// Somebody calls and is not answered yet.
    pub fn rings(&self) -> bool {
        match self.status {
            Some(RINGING) => self.direction != Some(OUTGOING),
            Some(CONNECTING) => self.direction == Some(INCOMING),
            _ => false,
        }
    }
    fn rank(&self) -> u8 {
        match self.status {
            _ if self.rings() => 0,
            Some(DIALLING | RINGING | CONNECTING) => 1,
            Some(ACTIVE) => 2,
            _ => 3,
        }
    }
}

#[derive(Default)]
struct Calls(Vec<Call>);

impl Calls {
    /// What to log; None: nothing new.
    fn take(&mut self, body: &[u8]) -> Option<String> {
        let p = params(body);
        let text = |id| p.iter().find(|(i, _)| *i == id).map(|(_, v)| Name::new(v));
        let byte = |id| p.iter().find(|(i, v)| *i == id && v.len() == 1).map(|(_, v)| v[0]);
        if p.is_empty() {
            return Some(format!("0x4155: nothing readable in {} bytes", body.len()));
        }
        let id = text(cs::CALL_UUID).unwrap_or_default();
        let old = self.0.iter().position(|c| c.id == id).map(|i| self.0.remove(i));
        let mut c = old.clone().unwrap_or(Call { id, ..Default::default() });
        c.number = text(cs::REMOTE_ID).or(c.number);
        c.name = text(cs::DISPLAY_NAME).or(c.name);
        c.status = byte(cs::STATUS).or(c.status);
        c.direction = byte(cs::DIRECTION).or(c.direction);
        let line = (old.as_ref() != Some(&c)).then(|| {
            format!("call: status {:?}, direction {:?}, name {:?}, number {:?}", c.status, c.direction, c.name, c.number)
        });
        if matches!(c.status, Some(DIALLING..=HELD)) {
            self.0.truncate(KEPT - 1);
            self.0.push(c);
        }
        line
    }

    /// The call to show: a new one before the one that runs, that before a held one.
    fn first(&self) -> Option<Call> {
        self.0.iter().min_by_key(|c| c.rank()).cloned()
    }
}

static NOW: Mutex<Calls> = Mutex::new(Calls(Vec::new()));

fn now() -> MutexGuard<'static, Calls> {
    NOW.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn current() -> Option<Call> {
    now().first()
}

pub fn message(body: &[u8]) {
    let line = now().take(body);
    if let Some(l) = line {
        routeinfo::note(&l);
    }
}

pub fn ended() {
    now().0.clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(id: u16, v: &[u8]) -> Vec<u8> {
        [&(v.len() as u16 + 4).to_be_bytes()[..], &id.to_be_bytes(), v].concat()
    }

    #[test]
    fn a_call_from_ring_to_end() {
        let mut c = Calls::default();
        let l = c.take(&[p(0, b"0611234\0"), p(1, b"Mum\0"), p(2, &[2]), p(3, &[1]), p(4, b"A\0")].concat()).unwrap();
        assert!(!l.contains("Mum") && !l.contains("0611"), "{l}");
        assert!(c.first().unwrap().rings());
        c.take(&[p(2, &[4]), p(4, b"A\0")].concat());
        let a = c.first().unwrap();
        assert_eq!((a.rings(), a.name.unwrap().as_str(), a.number.unwrap().as_str()), (false, "Mum", "0611234"));
        // a second one rings in, and is refused
        c.take(&[p(0, b"999\0"), p(2, &[2]), p(3, &[1]), p(4, b"B\0")].concat());
        assert_eq!(c.first().unwrap().number.unwrap().as_str(), "999");
        c.take(&[p(2, &[0]), p(4, b"B\0")].concat());
        assert_eq!(c.first().unwrap().number.unwrap().as_str(), "0611234");
        assert!(c.take(&[p(2, &[4]), p(4, b"A\0")].concat()).is_none(), "the same again");
        c.take(&[p(2, &[6]), p(4, b"A\0")].concat());
        assert_eq!(c.first(), None);
    }

    #[test]
    fn our_own_call_does_not_ring_and_rubbish_is_harmless() {
        let mut c = Calls::default();
        for (status, direction, rings) in [(1, 2, false), (2, 2, false), (3, 2, false), (3, 1, true), (2, 1, true), (5, 1, false)] {
            c.take(&[p(2, &[status]), p(3, &[direction])].concat());
            assert_eq!(c.first().unwrap().rings(), rings, "{status} {direction}");
        }
        for b in [&[][..], &[0, 9, 0, 0], &[0, 4, 0, 2]] {
            c.take(b);
        }
        for i in 0..40u8 {
            c.take(&[p(2, &[4]), p(4, &[i + 65])].concat());
        }
        assert!(c.0.len() <= KEPT);
    }
}
