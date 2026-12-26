//! What interrupted a system call. On the radio the Bluetooth bring-up right after the
//! firmware load failed twice with EINTR, which the 3.0 kernel only returns when a signal is pending for the calling
//! thread (or the freezer's fake wake-up). Called only after such a failure: it reads this thread's signal masks from
//! /proc (pending, process pending, blocked, ignored, caught), and the last lines of the kernel log (klogctl, read only;
//! nothing is cleared). Text for the log; never fails.

use std::sync::atomic::{AtomicI32, Ordering};

/// The last stop signal (TERM/INT) wcpd's own handler received, 0 = none (set by main.rs's handler).
pub static LAST_STOP_SIGNO: AtomicI32 = AtomicI32::new(0);

/// Signal numbers in a /proc status mask ("0000000000004002" -> [2, 15]).
pub fn mask_signals(hex: &str) -> Vec<u32> {
    let v = u64::from_str_radix(hex.trim(), 16).unwrap_or(0);
    (0..64).filter(|b| v & (1u64 << b) != 0).map(|b| b + 1).collect()
}

fn fmt_list(v: &[u32]) -> String {
    if v.is_empty() { "none".into() } else { v.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(",") }
}

/// One line: this thread's signal state, from /proc/self/task/<tid>/status.
pub fn thread_signals() -> String {
    let tid = unsafe { libc::syscall(libc::SYS_gettid) };
    let path = format!("/proc/self/task/{tid}/status");
    let Ok(text) = std::fs::read_to_string(&path) else { return format!("signals: cannot read {path}") };
    let mut out = Vec::new();
    for (key, name) in [("SigPnd", "pending (thread)"), ("ShdPnd", "pending (process)"), ("SigBlk", "blocked"),
                        ("SigIgn", "ignored"), ("SigCgt", "caught")] {
        let val = text.lines().find_map(|l| l.strip_prefix(key).and_then(|r| r.strip_prefix(':'))).unwrap_or("?");
        out.push(format!("{name} {}", fmt_list(&mask_signals(val))));
    }
    let stop = LAST_STOP_SIGNO.load(Ordering::SeqCst);
    format!("signals of thread {tid}: {}; stop signal received: {}", out.join("; "),
            if stop == 0 { "no".to_string() } else { stop.to_string() })
}

/// The last `n` kernel log lines, without the Wi-Fi driver's register dumps ("RTW: 0x...").
pub fn kernel_tail(n: usize) -> Vec<String> {
    const READ_ALL: libc::c_int = 3; // SYSLOG_ACTION_READ_ALL: read the ring buffer, clear nothing
    let mut buf = vec![0u8; 64 * 1024];
    let r = unsafe { libc::klogctl(READ_ALL, buf.as_mut_ptr() as *mut libc::c_char, buf.len() as libc::c_int) };
    if r <= 0 { return vec![format!("kernel log: cannot read ({})", std::io::Error::last_os_error())]; }
    let text = String::from_utf8_lossy(&buf[..r as usize]);
    let lines: Vec<&str> = text.lines().filter(|l| !l.contains("RTW: 0x")).collect();
    lines[lines.len().saturating_sub(n)..].iter().map(|l| l.to_string()).collect()
}

/// Seconds since boot, for the log.
pub fn uptime() -> String {
    std::fs::read_to_string("/proc/uptime").ok().and_then(|s| s.split_whitespace().next().map(str::to_string))
        .unwrap_or_else(|| "?".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn masks() {
        assert_eq!(mask_signals("0000000000000000"), Vec::<u32>::new());
        assert_eq!(mask_signals("0000000000004002"), vec![2, 15]);
        assert_eq!(mask_signals("0000000300000000"), vec![33, 34]); // musl SIGCANCEL, SIGSYNCCALL
        assert_eq!(mask_signals("garbage"), Vec::<u32>::new());
    }
    #[test]
    fn this_thread() {
        let s = thread_signals();
        assert!(s.starts_with("signals of thread ") || s.starts_with("signals: cannot read"), "{s}");
    }
}
