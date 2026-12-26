//! Named threads: the radio's cpu.log / threads.log and our own per-thread CPU line (translate/stats.rs) show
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
            f()
        })
        .expect("failed to spawn thread")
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
