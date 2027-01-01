//! With the turn directions' test switch on: how fast and how reliably the radio's CAN chip answers, with its stock
//! software. Twenty echoes, once per start of the radio, when CarPlay has run for a while.
use crate::routeinfo::{note, once};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// The echo's message and its answer's group. Never anything else in the chip's group: it has other messages.
const ECHO: (u8, u8) = (143, 255);
const ANSWER: (u8, u8) = (188, 0);
/// The first byte of every echo: nothing but an echo may begin with it.
const FIRST: u8 = 17;
const COUNT: u8 = 20;
const GAP: Duration = Duration::from_millis(500);
const ANSWER_MAX: Duration = Duration::from_secs(1);
const LOST_MAX: u32 = 3;
/// How long CarPlay must have run without a break.
const SETTLED: Duration = Duration::from_secs(60);

fn request(no: u8) -> String {
    format!("send {} {} {FIRST} {no}\n", ECHO.0, ECHO.1)
}

/// The number of the echo that a helper line answers (`msg G S LEN HH HH ..`).
fn answered(line: &str) -> Option<u8> {
    let w: Vec<&str> = line.split_whitespace().collect();
    let head = ["msg".to_string(), ANSWER.0.to_string(), ANSWER.1.to_string()];
    let byte = |i: usize| w.get(i).and_then(|t| u8::from_str_radix(t, 16).ok());
    (w.len() >= 6 && w[..3] == head && byte(4) == Some(FIRST)).then(|| byte(5)).flatten()
}

/// A line that says a send failed (`err ..`, or `sent G S LEN RC` with a negative RC).
fn failed(line: &str) -> bool {
    line.starts_with("err") || line.starts_with("sent") && line.split_whitespace().nth(4).is_some_and(|r| r.starts_with('-'))
}

/// Waits in the background for a settled session, then measures.
pub fn spawn(helper: String) {
    crate::thr::spawn("chip-echo", move || {
        let mut since: Option<(u64, Instant)> = None;
        loop {
            std::thread::sleep(Duration::from_secs(2));
            let run = crate::translate::active_session().filter(|_| !crate::translate::STANDBY.load(Ordering::Relaxed));
            since = run.map(|id| since.filter(|s| s.0 == id).unwrap_or((id, Instant::now())));
            if since.is_some_and(|s| s.1.elapsed() >= SETTLED) {
                break;
            }
        }
        if !once("echo") {
            return;
        }
        versions();
        match Helper::start(&mut Command::new(&helper)) {
            Ok(mut h) => {
                note(&h.measure());
                h.stop();
            }
            Err(e) => note(&format!("chip echo: {e}")),
        }
    });
}

/// The chip's versions as the radio keeps them (only the version lines: the file has more).
fn versions() {
    let t = std::fs::read("/opt/stdplus.ini").unwrap_or_default();
    let l = version_lines(&String::from_utf8_lossy(&t));
    note(&format!("chip versions: {}", if l.is_empty() { "not available".into() } else { l.join(", ") }));
}

fn version_lines(ini: &str) -> Vec<String> {
    let mut here = false;
    ini.lines().map(str::trim).filter(|l| {
        if l.starts_with('[') {
            here = *l == "[VIP]";
        }
        here && l.split_once('=').is_some_and(|(k, _)| k.trim().ends_with("_VER"))
    }).map(|l| l.chars().take(60).collect()).collect()
}

struct Helper {
    child: Child,
    to: ChildStdin,
    from: Receiver<String>,
}

impl Helper {
    fn start(c: &mut Command) -> Result<Helper, String> {
        let e = |e: std::io::Error| format!("cannot start the helper: {e}");
        let mut child = c.arg(ANSWER.0.to_string()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(e)?;
        let (Some(to), Some(out)) = (child.stdin.take(), child.stdout.take()) else { return Err("the helper has no pipes".into()) };
        let (tx, from) = channel();
        crate::thr::spawn("chip-echo-rx", move || {
            for l in BufReader::new(out).lines().map_while(Result::ok) {
                if tx.send(l).is_err() {
                    return;
                }
            }
        });
        let mut h = Helper { child, to, from };
        match h.from.recv_timeout(Duration::from_secs(12)) {
            Ok(l) if l.starts_with("ready") => Ok(h),
            other => {
                h.stop();
                Err(match other { Ok(l) => format!("the helper says: {l}"), Err(_) => "the helper is not ready".into() })
            }
        }
    }

    fn measure(&mut self) -> String {
        let (mut times, mut lost, mut sent) = (Vec::new(), 0, 0);
        for no in 1..=COUNT {
            if sent > 0 {
                std::thread::sleep(GAP);
            }
            let t = Instant::now();
            if self.to.write_all(request(no).as_bytes()).and_then(|_| self.to.flush()).is_err() {
                return format!("chip echo: the helper ended after {sent}");
            }
            sent += 1;
            let got = loop {
                match self.from.recv_timeout(ANSWER_MAX.saturating_sub(t.elapsed())) {
                    Ok(l) if answered(&l) == Some(no) => break true,
                    Ok(l) if failed(&l) => note(&format!("chip echo: the helper says: {l}")),
                    Ok(_) => {}
                    Err(RecvTimeoutError::Timeout) => break false,
                    Err(RecvTimeoutError::Disconnected) => return format!("chip echo: the helper ended after {sent}"),
                }
            };
            if got {
                times.push(t.elapsed().as_millis());
            } else {
                lost += 1;
                if lost == LOST_MAX {
                    break;
                }
            }
        }
        times.sort_unstable();
        let at = |i: usize| times.get(i).copied().unwrap_or(0);
        format!("chip echo: {sent} sent, {} answered, {lost} lost; {} / {} / {} ms (least, middle, most)", times.len(), at(0), at(times.len() / 2), at(times.len().saturating_sub(1)))
    }

    fn stop(&mut self) {
        let _ = self.to.write_all(b"quit\n");
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(3) {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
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
    fn only_echoes_are_sent() {
        for no in 1..=COUNT {
            assert_eq!(request(no), format!("send 143 255 17 {no}\n"));
        }
    }

    #[test]
    fn answers_are_matched_by_number() {
        assert_eq!(answered("msg 188 0 4 11 0a 00 00"), Some(10));
        for l in ["msg 188 0 4 12 0a 00 00", "msg 188 1 4 11 0a 00 00", "msg 200 1 4 11 0a 00 00", "sent 143 255 2 28", "msg 188 0 1 11", ""] {
            assert_eq!(answered(l), None, "{l}");
        }
        assert!(failed("sent 143 255 2 -1") && failed("err x") && !failed("sent 143 255 2 28"));
    }

    #[test]
    fn version_lines_only() {
        assert_eq!(version_lines("[MPU]\nX_VER=1\n[VIP]\r\nVIP_VER=12\r\nSERIAL=secret\n[Z]\nA_VER=2"), ["VIP_VER=12"]);
    }

    /// A shell stand-in for the helper: answers, except for the numbers it drops.
    #[test]
    fn measures_and_stops_after_three_losses() {
        let run = |drop: &str| {
            let s = format!("echo ready; while read a g s x n; do [ \"$a\" = quit ] && exit 0; echo sent; case $n in {drop}) ;; *) printf 'msg 188 0 4 %02x %02x 00 00\\n' $x $n ;; esac; done");
            let mut h = Helper::start(Command::new("sh").arg("-c").arg(s)).unwrap();
            let r = h.measure();
            h.stop();
            r
        };
        let all = std::thread::scope(|s| {
            let a = s.spawn(|| run("none"));
            (run("[1-9]"), a.join().unwrap())
        });
        assert!(all.0.starts_with("chip echo: 3 sent, 0 answered, 3 lost"), "{}", all.0);
        assert!(all.1.starts_with("chip echo: 20 sent, 20 answered, 0 lost"), "{}", all.1);
    }
}
