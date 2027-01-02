//! Protection from a chip that crashes on our commands: it may take the whole radio down, and the next start would do
//! the same again. A mark on flash before the first command that changes anything, gone once the chip has lived with it.

use std::path::PathBuf;
use std::time::Duration;

/// Starts in a row that may end without the proof (the radio can also lose its power by chance).
const TRIES: u32 = 3;
const LIVES: Duration = Duration::from_secs(20);

pub struct Proof {
    path: Option<PathBuf>,
    /// another build may try again
    build: String,
    since: Option<Duration>,
    done: bool,
}

/// This program file's size and time.
fn build() -> String {
    let m = std::fs::metadata("/proc/self/exe").ok();
    let t = m.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
    format!("{}-{}", m.map_or(0, |m| m.len()), t.map_or(0, |t| t.as_secs()))
}

impl Proof {
    pub fn new(path: Option<PathBuf>) -> Proof {
        Proof { path, build: build(), since: None, done: false }
    }

    fn open(&self) -> u32 {
        let text = self.path.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        let mut w = text.split_whitespace();
        let n = w.next().and_then(|n| n.parse().ok()).unwrap_or(0);
        if w.next() == Some(&self.build) { n } else { 0 }
    }

    /// The chip has our bridge and gets its first real command next. Err: leave it alone.
    pub fn begin(&mut self, now: Duration) -> Result<(), String> {
        if self.done || self.since.is_some() {
            return Ok(());
        }
        let Some(p) = &self.path else { return Ok(()) };
        let n = self.open();
        if n >= TRIES {
            return Err(format!("the last {n} starts ended soon after the first command to the chip ({} keeps this; another build tries again)", p.display()));
        }
        crate::bt::private_write(&p.to_string_lossy(), format!("{} {}\n", n + 1, self.build).as_bytes())
            .map_err(|e| format!("no mark on flash, so no command to the chip: {e}"))?;
        self.since = Some(now);
        Ok(())
    }

    pub fn alive(&mut self, now: Duration) {
        if self.since.is_some_and(|s| now >= s + LIVES) {
            self.good();
        }
    }

    pub fn good(&mut self) {
        if let (Some(_), Some(p)) = (self.since.take(), &self.path) {
            let _ = std::fs::remove_file(p);
            self.done = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_bad_starts_then_hands_off() {
        let s = Duration::from_secs;
        let p = std::env::temp_dir().join(format!("wcpd-proof-{}", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let start = || Proof::new(Some(p.clone()));
        for _ in 0..2 {
            assert!(start().begin(s(1)).is_ok());
        }
        let mut a = start();
        assert!(a.begin(s(1)).is_ok());
        a.alive(s(20));
        assert!(p.exists());
        a.alive(s(21));
        assert!(!p.exists() && a.begin(s(30)).is_ok() && !p.exists(), "proven: no more writing in this run");
        for _ in 0..3 {
            assert!(start().begin(s(1)).is_ok());
        }
        assert!(start().begin(s(1)).is_err());
        let mut other = start();
        other.build = "another".into();
        assert!(other.begin(s(1)).is_ok());
        other.good();
        assert!(!p.exists());
        assert!(Proof::new(Some("/nonexistent/x".into())).begin(s(1)).is_err());
        assert!(Proof::new(None).begin(s(1)).is_ok());
    }
}
