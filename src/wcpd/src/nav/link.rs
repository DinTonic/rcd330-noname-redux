//! The way to the CAN chip: an own `wcp-vmf` process, apart from the translator's.

use super::bridge::helper_line;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// Messages from the chip.
const GROUP: &str = "188";
/// The helper itself tries for 10 s to reach the message bus.
const READY_MAX: Duration = Duration::from_secs(12);
const LINES_MAX: usize = 256;

pub struct Link {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
}

pub enum Event {
    Payload(Vec<u8>),
    Nothing,
    Closed,
}

/// `msg 188 0 <len> <hex> ...`
fn parse(line: &str) -> Option<Vec<u8>> {
    let mut w = line.split_whitespace();
    if (w.next()?, w.next()?, w.next()?) != ("msg", GROUP, "0") {
        return None;
    }
    w.next()?;
    w.map(|h| u8::from_str_radix(h, 16).ok()).collect()
}

impl Link {
    pub fn open(helper: &str) -> Result<Link, String> {
        // its own process group: a Ctrl-C ends us first, and we still need it for the disarm
        let mut child = Command::new(helper).arg(GROUP).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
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
            Ok(l) => parse(&l).map_or(Event::Nothing, Event::Payload),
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
        assert_eq!(parse("msg 188 0 4 c7 5a 00 00"), Some(vec![0xC7, 0x5A, 0, 0]));
        for l in ["msg 188 1 1 c7", "msg 18 0 1 c7", "sent 143 255 4 0", "msg 188 0 1 zz", ""] {
            assert_eq!(parse(l), None, "{l}");
        }
    }

    #[test]
    fn a_missing_or_silent_helper_is_an_error() {
        assert!(Link::open("/nonexistent/wcp-vmf").is_err());
        assert!(Link::open("/usr/bin/true").is_err());
    }
}
