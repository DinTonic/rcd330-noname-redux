//! Named threads: the radio's cpu.log and our own per-thread CPU line (translate/stats.rs) show
//! what each wcpd thread is (seen on the radio: an unnamed thread used ~8 % of the core for the whole start).

/// `std::thread::spawn` with a name (at most 15 bytes reach the kernel); the kernel's name is set by the thread
/// itself (prctl PR_SET_NAME), whatever the Rust runtime does.
pub fn spawn<F, T>(name: impl Into<String>, f: F) -> std::thread::JoinHandle<T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    let n: String = name.into();
    let k = n.clone();
    std::thread::Builder::new()
        .name(n)
        .spawn(move || {
            set_name(&k);
            let r = f();
            exited();
            r
        })
        .expect("failed to spawn thread")
}

/// Threads that ended: (tid, name, CPU ticks), the newest EXITED_MAX; with the count of all so far.
const EXITED_MAX: usize = 256;
static EXITED: std::sync::Mutex<(u64, std::collections::VecDeque<(u32, String, u64)>)> =
    std::sync::Mutex::new((0, std::collections::VecDeque::new()));

/// Records the calling thread's CPU as it ends (for the session's per-thread line).
fn exited() {
    #[cfg(target_os = "linux")]
    {
        let tid = unsafe { libc::syscall(libc::SYS_gettid) } as u32;
        let Some((name, t)) = std::fs::read_to_string(format!("/proc/self/task/{tid}/stat")).ok().as_deref().and_then(crate::translate::stats::thread_ticks) else { return };
        let mut g = EXITED.lock().unwrap_or_else(|e| e.into_inner());
        g.0 += 1;
        g.1.push_back((tid, name, t));
        if g.1.len() > EXITED_MAX {
            g.1.pop_front();
        }
    }
}

/// How many threads have ended so far.
pub fn exited_count() -> u64 {
    EXITED.lock().unwrap_or_else(|e| e.into_inner()).0
}

/// The threads that ended after `exited_count()` was `from` (as many as are still kept).
pub fn exited_since(from: u64) -> Vec<(u32, String, u64)> {
    let g = EXITED.lock().unwrap_or_else(|e| e.into_inner());
    let skip = from.saturating_add(g.1.len() as u64).saturating_sub(g.0) as usize;
    g.1.iter().skip(skip).cloned().collect()
}

/// The calling thread's kernel name (comm), cut to 15 bytes.
pub fn set_name(name: &str) {
    #[cfg(target_os = "linux")]
    {
        let mut b = [0u8; 16];
        let n = name.len().min(15);
        b[..n].copy_from_slice(&name.as_bytes()[..n]);
        // SAFETY: a NUL-terminated buffer of 16 bytes
        unsafe { libc::prctl(libc::PR_SET_NAME, b.as_ptr() as libc::c_ulong, 0, 0, 0) };
    }
    #[cfg(not(target_os = "linux"))]
    let _ = name;
}

/// This thread's involuntary context switches so far (it was preempted: something more urgent ran); None off Linux.
pub fn preempted() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let tid = unsafe { libc::syscall(libc::SYS_gettid) };
        let s = std::fs::read_to_string(format!("/proc/self/task/{tid}/status")).ok()?;
        s.lines().find_map(|l| l.strip_prefix("nonvoluntary_ctxt_switches:")).and_then(|v| v.trim().parse().ok())
    }
    #[cfg(not(target_os = "linux"))]
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn named_threads_reach_the_kernel() {
        let h = super::spawn("wcpd-name-test-long", || {
            #[cfg(target_os = "linux")]
            {
                let tid = unsafe { libc::syscall(libc::SYS_gettid) };
                return std::fs::read_to_string(format!("/proc/self/task/{tid}/comm")).unwrap();
            }
            #[allow(unreachable_code)]
            String::from("wcpd-name-test-\n")
        });
        assert_eq!(h.join().unwrap(), "wcpd-name-test-\n");
        #[cfg(target_os = "linux")]
        assert!(super::spawn("x", super::preempted).join().unwrap().is_some());
    }
}
