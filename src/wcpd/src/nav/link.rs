//! The way to the CAN chip: an own `wcp-vmf` process, apart from the translator's.

use super::bridge::helper_line;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// Messages from the chip, and to it: VW's own say when a call over the radio's Bluetooth begins and ends.
const GROUP: &str = "188";
const TO_CHIP: &str = "143";
/// The helper itself tries for 10 s to reach the message bus.
const READY_MAX: Duration = Duration::from_secs(12);
const LINES_MAX: usize = 256;

pub struct Link {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
}

#[derive(Debug, PartialEq)]
pub enum Event {
    Payload(Vec<u8>),
    Call(bool),
    Nothing,
    Closed,
}

/// `msg 188 0 <len> <hex> ...` from the bridge, `msg 143 36 <len> 6f <x> <state> ...` from VW's phone part.
fn parse(line: &str) -> Option<Event> {
    let mut w = line.split_whitespace();
    let from = (w.next()?, w.next()?, w.next()?);
    w.next()?;
    let bytes = || w.map(|h| u8::from_str_radix(h, 16).ok()).collect::<Option<Vec<u8>>>();
    match from {
        ("msg", GROUP, "0") => bytes().map(Event::Payload),
        ("msg", TO_CHIP, "36") => match bytes()?[..] {
            [0x6F, _, state, ..] => Some(Event::Call((1..=6).contains(&state))),
            _ => None,
        },
        _ => None,
    }
}

impl Link {
    pub fn open(helper: &str) -> Result<Link, String> {
        // its own process group: a Ctrl-C ends us first, and we still need it for the disarm
        let mut child = Command::new(helper).args([GROUP, TO_CHIP]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
            .process_group(0).spawn().map_err(|e| format!("cannot start {helper}: {e}"))?;
        let stdin = child.stdin.take();
        let (tx, lines) = sync_channel(LINES_MAX);
        if let Some(out) = child.stdout.take() {
            crate::thr::spawn("nav-link", move || {
                for l in BufReader::new(out).lines().map_while(Result::ok) {
                    // a full list loses the line; the cluster asks again
                    if let Err(std::sync::mpsc::TrySendError::Disconnected(_)) = tx.try_send(l) {
                        break;
                    }
                }
            });
        }
        if let Some(i) = &stdin {
            // a stuck helper must not hold us; a line is written whole or not at all
            unsafe {
                let fl = libc::fcntl(i.as_raw_fd(), libc::F_GETFL);
                libc::fcntl(i.as_raw_fd(), libc::F_SETFL, fl | libc::O_NONBLOCK);
            }
        }
        let link = Link { child, stdin, lines };
        let end = Instant::now() + READY_MAX;
        loop {
            match link.lines.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Ok(l) if l.starts_with("ready ") => return Ok(link),
                Ok(l) if l.starts_with("err ") => return Err(format!("the helper says: {l}")),
                Ok(_) => {}
                Err(_) => return Err("the helper did not get ready".into()),
            }
        }
    }

    /// A lost payload is repeated by the bridge's rules.
    pub fn send(&mut self, payload: &[u8]) {
        if let Some(i) = &mut self.stdin {
            let _ = i.write(helper_line(payload).as_bytes());
        }
    }

    pub fn wait(&self, max: Duration) -> Event {
        match self.lines.recv_timeout(max) {
            Ok(l) => parse(&l).unwrap_or(Event::Nothing),
            Err(RecvTimeoutError::Timeout) => Event::Nothing,
            Err(RecvTimeoutError::Disconnected) => Event::Closed,
        }
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.stdin = None; // the helper ends by itself
        for _ in 0..40 {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_chips_messages() {
        assert_eq!(parse("msg 188 0 4 c7 5a 00 00"), Some(Event::Payload(vec![0xC7, 0x5A, 0, 0])));
        assert_eq!(parse("msg 143 36 4 6f 01 05 01"), Some(Event::Call(true)));
        assert_eq!(parse("msg 143 36 4 6f 01 00 01"), Some(Event::Call(false)));
        for l in ["msg 188 1 1 c7", "msg 18 0 1 c7", "sent 143 255 4 0", "msg 143 255 3 6f 01 05", "msg 143 36 1 6f", "msg 188 0 1 zz", ""] {
            assert_eq!(parse(l), None, "{l}");
        }
    }

    #[test]
    fn a_missing_or_silent_helper_is_an_error() {
        assert!(Link::open("/nonexistent/wcp-vmf").is_err());
        assert!(Link::open("/usr/bin/true").is_err());
    }
}
