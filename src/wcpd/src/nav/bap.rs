// SPDX-License-Identifier: GPL-3.0-or-later
//
// From bap.rs of https://github.com/DinTonic/rcd330-desay-redux (THIRD-PARTY.md). Changed for this project: a
// reassembly timeout, only the opcodes used here, other tests.
//
//! VW BAP over CAN. Header, big-endian: 0, opcode (3 bits), LSG (6 bits), function (6 bits).
//!   single frame       [hdr_hi, hdr_lo, data 0..6]
//!   segmented, start   [0x80 | ch << 4 | len >> 8, len & 0xFF, hdr_hi, hdr_lo, data 0..4]
//!   segmented, next    [0xC0 | ch << 4 | seq & 0xF, data 1..7]
//! `len` counts the data bytes after the header. Whether a function goes segmented is fixed per function, not by
//! its length: a receiver drops the wrong form.

use std::time::Duration;

pub const RESET: u8 = 0;
pub const GET: u8 = 1;
/// On an array: ChangedArray.
pub const HEARTBEAT: u8 = 3;
pub const STATUS: u8 = 4;

/// A message whose next frame takes longer is dropped.
const SEGMENT_TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Msg {
    pub op: u8,
    pub lsg: u8,
    pub fct: u8,
    pub data: Vec<u8>,
}

fn header(op: u8, lsg: u8, fct: u8) -> [u8; 2] {
    [((op & 7) << 4) | ((lsg >> 2) & 0xF), ((lsg & 3) << 6) | (fct & 0x3F)]
}

fn parse_header(b0: u8, b1: u8) -> (u8, u8, u8) {
    ((b0 >> 4) & 7, ((b0 & 0xF) << 2) | (b1 >> 6), b1 & 0x3F)
}

/// One message as CAN payloads; more than 6 data bytes go segmented regardless.
pub fn encode(op: u8, lsg: u8, fct: u8, data: &[u8], channel: u8, segmented: bool) -> Vec<Vec<u8>> {
    let h = header(op, lsg, fct);
    if !segmented && data.len() <= 6 {
        let mut f = h.to_vec();
        f.extend_from_slice(data);
        return vec![f];
    }
    let ch = (channel & 3) << 4;
    let n = data.len();
    let (head, rest) = data.split_at(n.min(4));
    let mut first = vec![0x80 | ch | ((n >> 8) as u8 & 0xF), n as u8, h[0], h[1]];
    first.extend_from_slice(head);
    let mut frames = vec![first];
    for (seq, part) in rest.chunks(7).enumerate() {
        let mut f = vec![0xC0 | ch | (seq & 0xF) as u8];
        f.extend_from_slice(part);
        frames.push(f);
    }
    frames
}

struct Partial {
    need: usize, // header included
    got: Vec<u8>,
    seq: u8,
    at: Duration,
}

/// Reassembles the messages of one CAN id, one per channel at a time. Give it every frame of the id: the later
/// frames of a message do not say which LSG they belong to.
#[derive(Default)]
pub struct Reassembler {
    part: [Option<Partial>; 4],
}

impl Reassembler {
    pub fn feed(&mut self, p: &[u8], now: Duration) -> Option<Msg> {
        if p.len() < 2 {
            return None;
        }
        let b0 = p[0];
        if b0 & 0x80 == 0 {
            let (op, lsg, fct) = parse_header(p[0], p[1]);
            return Some(Msg { op, lsg, fct, data: p[2..].to_vec() });
        }
        let slot = &mut self.part[((b0 >> 4) & 3) as usize];
        if b0 & 0x40 == 0 {
            let n = (((b0 & 0xF) as usize) << 8) | p[1] as usize;
            *slot = Some(Partial { need: n + 2, got: p[2..].to_vec(), seq: 0, at: now });
        } else {
            match slot {
                Some(s) if b0 & 0xF == s.seq && now.saturating_sub(s.at) <= SEGMENT_TIMEOUT => {
                    s.got.extend_from_slice(&p[1..]);
                    s.seq = (s.seq + 1) & 0xF;
                    s.at = now;
                }
                _ => {
                    *slot = None;
                    return None;
                }
            }
        }
        if slot.as_ref().is_some_and(|s| s.got.len() >= s.need) {
            let s = slot.take()?;
            let (op, lsg, fct) = parse_header(s.got[0], s.got[1]);
            return Some(Msg { op, lsg, fct, data: s.got[2..s.need].to_vec() });
        }
        None
    }
}

#[cfg(test)]
pub(super) fn unhex(s: &str) -> Vec<u8> {
    s.split_whitespace().map(|b| u8::from_str_radix(b, 16).unwrap()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: Duration = Duration::ZERO;

    /// Frames of a public recording of a VW Passat B7 (MIGINC BAP_RE, see THIRD-PARTY.md): (sender's text, message).
    #[test]
    fn decodes_a_real_car() {
        let msg = |op, fct, data: &str| Msg { op, lsg: 0x32, fct, data: unhex(data) };
        let cases: [(&[&str], Msg); 6] = [
            (&["1C 82"], msg(GET, 2, "")),
            (&["0C 82 03 00 32 00 03 00"], msg(RESET, 2, "03 00 32 00 03 00")),
            (&["80 03 1C 96 00 00 03"], msg(GET, 0x16, "00 00 03")),
            (&["4C 90 08 9E 00"], msg(STATUS, 0x10, "08 9E 00")),
            (&["90 07 4C 96 00 00 01 00", "D0 00 00 00"], msg(STATUS, 0x16, "00 00 01 00 00 00 00")),
            (
                &["80 32 4C 81 03 00 32 00", "C0 03 00 08 00 38 01 FE", "C1 00 00 00 00 00 0A 03", "C2 00 00 00 00 07 00 FF",
                  "C3 FF FF FF FF 00 00 01", "C4 00 00 01 00 00 0B 00", "C5 FF FF FF FF FF F0 00", "C6 00 00 00 00"],
                msg(STATUS, 1, "03 00 32 00 03 00 08 00 38 01 FE 00 00 00 00 00 0A 03 00 00 00 00 07 00 FF FF FF FF FF 00 00 \
                    01 00 00 01 00 00 0B 00 FF FF FF FF FF F0 00 00 00 00 00"),
            ),
        ];
        for (frames, want) in cases {
            let mut r = Reassembler::default();
            let got: Vec<Msg> = frames.iter().filter_map(|f| r.feed(&unhex(f), T0)).collect();
            assert_eq!(got, vec![want.clone()]);
            let channel = (unhex(frames[0])[0] >> 4) & 3;
            let segmented = frames[0].starts_with(['8', '9']);
            let again = encode(want.op, want.lsg, want.fct, &want.data, if segmented { channel } else { 0 }, segmented);
            assert_eq!(again, frames.iter().map(|f| unhex(f)).collect::<Vec<_>>(), "our encoder makes the car's frames");
        }
    }

    /// The same recording: a short message on channel 1 between the two frames of one on channel 0.
    #[test]
    fn channels_do_not_mix() {
        let mut r = Reassembler::default();
        let got: Vec<u8> = ["80 0B 4C 95 FF FF FF FF", "90 03 3C 96 00 00 FF", "C0 00 00 FF FF FF FF FF"]
            .iter().filter_map(|f| r.feed(&unhex(f), T0)).map(|m| m.fct).collect();
        assert_eq!(got, [0x16, 0x15]);
    }

    #[test]
    fn a_gap_in_sequence_or_time_drops_the_message() {
        let f = encode(STATUS, 0x32, 0x14, &[7; 20], 0, true);
        let mut r = Reassembler::default();
        assert_eq!((r.feed(&f[0], T0), r.feed(&f[2], T0), r.feed(&f[1], T0)), (None, None, None));
        let late = Duration::from_millis(501);
        assert_eq!((r.feed(&f[0], T0), r.feed(&f[1], late), r.feed(&f[2], late)), (None, None, None));
    }
}
