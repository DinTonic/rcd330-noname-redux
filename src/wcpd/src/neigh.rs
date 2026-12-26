//! The iPhone's link-layer address, learnt from its own TCP connection attempts on our access point, put into
//! the kernel's neighbour table at once.
//!
//! Seen on the radio (Wireless off then on, 183-201 s): the iPhone sent its SYN to port 7000 from its IPv6 link-local address
//! at 183.11. To answer, the radio's kernel needs the iPhone's Wi-Fi address and asks for it with neighbour
//! solicitations to the iPhone's solicited-node multicast group. Nine of them (183.12-193.89) got no answer; the iPhone
//! only became reachable when it sent its own solicitation at 196.93, and the connection came at 200.90: 18 s late.
//! Likely (not proven): multicast from the access point to a power-saving iPhone is lost. The SYN itself carries what
//! the kernel is missing (source address + source MAC). A packet socket sees it, and wcpd sets the neighbour entry
//! (RTM_NEWNEIGH, state STALE): the kernel then sends its SYN-ACK at once (to the MAC), also the one it already queued,
//! and later checks the entry by unicast solicitations, which a power-saving iPhone receives (buffered by the access
//! point). An entry that is already REACHABLE with the same address is left as it is (the kernel's own rule for STALE).
//!
//! The packet socket's kernel filter passes only TCP SYNs without ACK (IPv4 and IPv6), so the core is not woken by
//! the video. Off with WCP_NEIGH=0 (card wcp-noneigh). The SYNs to the translator's port also tell `netwatch` that the
//! iPhone is trying to connect (then the safety net waits instead of restarting Wi-Fi under a connection that comes).
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

fn log(m: &str) {
    println!("[neigh] {m}");
}

/// When a SYN to the translator's port last came from a phone (any address).
static LAST_SYN: Mutex<Option<Instant>> = Mutex::new(None);

/// A SYN from the iPhone to the translator's port came at or after `t`.
pub fn syn_since(t: Instant) -> bool {
    LAST_SYN.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|s| s >= t)
}

/// Classic BPF on Ethernet frames: TCP with SYN set and ACK clear, over IPv6 (TCP right after the fixed header) or
/// IPv4 (not a fragment); keeps the first 128 bytes. (code, jt, jf, k) as in `tcpdump -dd`.
pub const SYN_FILTER: [(u16, u8, u8, u32); 17] = [
    (0x28, 0, 0, 12),       //  0 ldh [12]            EtherType
    (0x15, 0, 4, 0x86dd),   //  1 jeq IPv6 else 6
    (0x30, 0, 0, 20),       //  2 ldb [20]            IPv6 next header
    (0x15, 0, 12, 6),       //  3 jeq TCP else drop
    (0x01, 0, 0, 40),       //  4 ldx #40             IPv6 header length
    (0x05, 0, 0, 6),        //  5 ja 12
    (0x15, 0, 9, 0x0800),   //  6 jeq IPv4 else drop
    (0x30, 0, 0, 23),       //  7 ldb [23]            IP protocol
    (0x15, 0, 7, 6),        //  8 jeq TCP else drop
    (0x28, 0, 0, 20),       //  9 ldh [20]            flags + fragment offset
    (0x45, 5, 0, 0x1fff),   // 10 jset fragment -> drop
    (0xb1, 0, 0, 14),       // 11 ldxb 4*([14]&0xf)   IPv4 header length
    (0x50, 0, 0, 27),       // 12 ldb [x + 27]        TCP flags (14 + header + 13)
    (0x54, 0, 0, 0x12),     // 13 and #SYN|ACK
    (0x15, 0, 1, 0x02),     // 14 jeq SYN only else drop
    (0x06, 0, 0, 128),      // 15 ret: keep 128 bytes
    (0x06, 0, 0, 0),        // 16 ret: drop
];

/// What a frame says: the sender's address and MAC, the TCP destination port; only a TCP SYN without ACK from a
/// unicast MAC that is not all zero (the same test as the filter, again in user space: frames before the filter
/// was attached come unfiltered).
pub fn parse_syn(f: &[u8]) -> Option<(IpAddr, [u8; 6], u16)> {
    if f.len() < 14 {
        return None;
    }
    let mac: [u8; 6] = f[6..12].try_into().ok()?;
    if mac == [0; 6] || mac[0] & 1 != 0 {
        return None;
    }
    let et = u16::from_be_bytes([f[12], f[13]]);
    let (ip, tcp) = match et {
        0x86dd if f.len() >= 14 + 40 + 14 && f[20] == 6 => {
            let a: [u8; 16] = f[22..38].try_into().ok()?;
            (IpAddr::from(a), &f[54..])
        }
        0x0800 if f.len() >= 14 + 20 => {
            let hl = ((f[14] & 15) as usize) * 4;
            if f[23] != 6 || u16::from_be_bytes([f[20], f[21]]) & 0x1fff != 0 || hl < 20 || f.len() < 14 + hl + 14 {
                return None;
            }
            let a: [u8; 4] = f[26..30].try_into().ok()?;
            (IpAddr::from(a), &f[14 + hl..])
        }
        _ => return None,
    };
    if tcp[13] & 0x12 != 0x02 || ip.is_unspecified() || ip.is_multicast() {
        return None;
    }
    Some((ip, mac, u16::from_be_bytes([tcp[2], tcp[3]])))
}

pub fn fmt_mac(m: &[u8; 6]) -> String {
    m.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(":")
}

const NUD_STALE: u16 = 0x04;
const RTM_NEWNEIGH: u16 = 28;
const NLM_F_REQUEST: u16 = 0x1;
const NLM_F_ACK: u16 = 0x4;
const NLM_F_REPLACE: u16 = 0x100;
const NLM_F_CREATE: u16 = 0x400;
const NDA_DST: u16 = 1;
const NDA_LLADDR: u16 = 2;

/// The RTM_NEWNEIGH request (pure, for the tests): nlmsghdr, ndmsg (family, ifindex, state STALE), NDA_DST, NDA_LLADDR.
pub fn newneigh_msg(ifindex: u32, ip: IpAddr, mac: [u8; 6], seq: u32) -> Vec<u8> {
    let (family, dst): (u8, Vec<u8>) = match ip {
        IpAddr::V4(a) => (libc::AF_INET as u8, a.octets().to_vec()),
        IpAddr::V6(a) => (libc::AF_INET6 as u8, a.octets().to_vec()),
    };
    let attr = |t: u16, v: &[u8]| {
        let mut b = Vec::new();
        b.extend_from_slice(&((4 + v.len()) as u16).to_ne_bytes());
        b.extend_from_slice(&t.to_ne_bytes());
        b.extend_from_slice(v);
        while b.len() % 4 != 0 {
            b.push(0);
        }
        b
    };
    let mut body = vec![family, 0, 0, 0];
    body.extend_from_slice(&(ifindex as i32).to_ne_bytes());
    body.extend_from_slice(&NUD_STALE.to_ne_bytes());
    body.extend_from_slice(&[0, 0]); // ndm_flags, ndm_type
    body.extend(attr(NDA_DST, &dst));
    body.extend(attr(NDA_LLADDR, &mac));
    let mut m = Vec::new();
    m.extend_from_slice(&((16 + body.len()) as u32).to_ne_bytes());
    m.extend_from_slice(&RTM_NEWNEIGH.to_ne_bytes());
    m.extend_from_slice(&(NLM_F_REQUEST | NLM_F_ACK | NLM_F_CREATE | NLM_F_REPLACE).to_ne_bytes());
    m.extend_from_slice(&seq.to_ne_bytes());
    m.extend_from_slice(&0u32.to_ne_bytes());
    m.extend(body);
    m
}

/// Set `ip` -> `mac` on interface `ifindex` (STALE). The kernel's answer: Ok, or its error.
pub fn set(ifindex: u32, ip: IpAddr, mac: [u8; 6]) -> std::io::Result<()> {
    use std::io::Error;
    static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    let fd = unsafe { libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC, libc::NETLINK_ROUTE) };
    if fd < 0 {
        return Err(Error::last_os_error());
    }
    let _owner = unsafe { <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(fd) };
    let tv = libc::timeval { tv_sec: 2, tv_usec: 0 };
    unsafe { libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_RCVTIMEO, &tv as *const _ as *const libc::c_void, std::mem::size_of::<libc::timeval>() as u32) };
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let m = newneigh_msg(ifindex, ip, mac, seq);
    let mut to: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
    to.nl_family = libc::AF_NETLINK as u16;
    let n = unsafe { libc::sendto(fd, m.as_ptr() as *const libc::c_void, m.len(), 0, &to as *const _ as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_nl>() as u32) };
    if n < 0 {
        return Err(Error::last_os_error());
    }
    let mut b = [0u8; 512];
    loop {
        let n = unsafe { libc::recv(fd, b.as_mut_ptr() as *mut libc::c_void, b.len(), 0) };
        if n < 0 {
            return Err(Error::last_os_error());
        }
        let n = n as usize;
        if n < 20 {
            return Err(Error::other("short netlink answer"));
        }
        let ty = u16::from_ne_bytes([b[4], b[5]]);
        let rseq = u32::from_ne_bytes([b[8], b[9], b[10], b[11]]);
        if rseq != seq {
            continue;
        }
        if ty == 2 {
            // NLMSG_ERROR: 0 = the acknowledgement
            let e = i32::from_ne_bytes([b[16], b[17], b[18], b[19]]);
            return if e == 0 { Ok(()) } else { Err(Error::from_raw_os_error(-e)) };
        }
        return Err(Error::other(format!("netlink answer type {ty}")));
    }
}

/// Seen phones: address, MAC, when last set. An entry is set again only for a new MAC or after REFRESH (SYNs are few:
/// one per connection attempt and its retries at 1, 3, 7 s; each retry sets it again, in case the kernel dropped it).
const REFRESH: Duration = Duration::from_secs(1);
const LOGGED: u32 = 30;

/// Start the learner on `iface` (not on the loopback). `port`: the translator's port (its SYNs are noted for
/// netwatch). Errors are logged; wcpd goes on without it.
pub fn start(iface: &str, port: u16, on: bool) {
    if !on {
        log("off (WCP_NEIGH=0, card wcp-noneigh): the kernel finds the iPhone's Wi-Fi address by itself");
        return;
    }
    let iface = iface.to_string();
    crate::thr::spawn("neigh", move || {
        if let Err(e) = run(&iface, port) {
            log(&format!("not running on {iface}: {e}"));
        }
    });
}

fn ifindex(iface: &str) -> u32 {
    let c = std::ffi::CString::new(iface).unwrap_or_default();
    unsafe { libc::if_nametoindex(c.as_ptr()) }
}

fn run(iface: &str, port: u16) -> std::io::Result<()> {
    use std::io::Error;
    const ETH_P_ALL: u16 = 0x0003;
    let mut idx = ifindex(iface);
    if idx == 0 {
        // wlan0 may come a moment after wcpd (wcpd starts together with the access point)
        for _ in 0..60 {
            std::thread::sleep(Duration::from_millis(500));
            idx = ifindex(iface);
            if idx != 0 {
                break;
            }
        }
        if idx == 0 {
            return Err(Error::other("no such interface"));
        }
    }
    let fd = unsafe { libc::socket(libc::AF_PACKET, libc::SOCK_RAW | libc::SOCK_CLOEXEC, (ETH_P_ALL).to_be() as libc::c_int) };
    if fd < 0 {
        return Err(Error::last_os_error());
    }
    let _owner = unsafe { <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(fd) };
    let mut prog: Vec<libc::sock_filter> = SYN_FILTER.iter().map(|&(code, jt, jf, k)| libc::sock_filter { code, jt, jf, k }).collect();
    let fp = libc::sock_fprog { len: prog.len() as u16, filter: prog.as_mut_ptr() };
    if unsafe { libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_ATTACH_FILTER, &fp as *const _ as *const libc::c_void, std::mem::size_of::<libc::sock_fprog>() as libc::socklen_t) } < 0 {
        return Err(Error::last_os_error());
    }
    let mut sll: libc::sockaddr_ll = unsafe { std::mem::zeroed() };
    sll.sll_family = libc::AF_PACKET as u16;
    sll.sll_protocol = ETH_P_ALL.to_be();
    sll.sll_ifindex = idx as i32;
    if unsafe { libc::bind(fd, &sll as *const _ as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_ll>() as u32) } < 0 {
        return Err(Error::last_os_error());
    }
    log(&format!("watching {iface} for the iPhone's TCP connection attempts (SYN): its address goes into the neighbour table at once"));
    let own = std::fs::read_to_string(format!("/sys/class/net/{iface}/address")).unwrap_or_default();
    let mut seen: Vec<(IpAddr, [u8; 6], Instant)> = Vec::new();
    let (mut logged, mut sets, mut fails) = (0u32, 0u64, 0u64);
    let mut b = [0u8; 256];
    loop {
        let mut from: libc::sockaddr_ll = unsafe { std::mem::zeroed() };
        let mut fl = std::mem::size_of::<libc::sockaddr_ll>() as u32;
        let n = unsafe { libc::recvfrom(fd, b.as_mut_ptr() as *mut libc::c_void, b.len(), 0, &mut from as *mut _ as *mut libc::sockaddr, &mut fl) };
        if n <= 0 {
            continue;
        }
        // incoming only (4 = PACKET_OUTGOING: our own SYNs)
        if from.sll_pkttype == 4 {
            continue;
        }
        let Some((ip, mac, dport)) = parse_syn(&b[..n as usize]) else { continue };
        if own.trim().eq_ignore_ascii_case(&fmt_mac(&mac)) {
            continue;
        }
        let now = Instant::now();
        if dport == port {
            *LAST_SYN.lock().unwrap_or_else(|e| e.into_inner()) = Some(now);
        }
        let due = match seen.iter().position(|(a, _, _)| *a == ip) {
            Some(i) => {
                let (_, m, t) = seen[i];
                let d = m != mac || now.duration_since(t) >= REFRESH;
                if d { seen[i] = (ip, mac, now); }
                d
            }
            None => {
                if seen.len() >= 16 { seen.remove(0); }
                seen.push((ip, mac, now));
                true
            }
        };
        if !due {
            continue;
        }
        let r = set(idx, ip, mac);
        match &r { Ok(()) => sets += 1, Err(_) => fails += 1 }
        if logged < LOGGED {
            logged += 1;
            log(&format!("up={}: {ip} is {} (its TCP SYN to port {dport}): neighbour entry {}{}", crate::sigdiag::uptime(), fmt_mac(&mac),
                match &r { Ok(()) => "set (the kernel answers it at once)".to_string(), Err(e) => format!("NOT set: {e}") },
                if logged == LOGGED { format!("; further ones only counted ({sets} set, {fails} failed so far)") } else { String::new() }));
        }
    }
}

/// `wcpd --neigh-set <iface> <address> <mac>`: one entry by hand (field checks; the emulator's kernel check).
pub fn cli(a: &[String]) -> i32 {
    let (Some(i), Some(ip), Some(m)) = (a.first(), a.get(1).and_then(|s| s.parse::<IpAddr>().ok()), a.get(2)) else {
        println!("usage: wcpd --neigh-set <iface> <address> <aa:bb:cc:dd:ee:ff>");
        return 2;
    };
    let v: Vec<u8> = m.split(':').filter_map(|x| u8::from_str_radix(x, 16).ok()).collect();
    let Ok(mac) = <[u8; 6]>::try_from(v) else {
        println!("not a MAC address: {m}");
        return 2;
    };
    let idx = ifindex(i);
    if idx == 0 {
        println!("no interface {i}");
        return 1;
    }
    match set(idx, ip, mac) {
        Ok(()) => { println!("{ip} is {} on {i}: set (STALE)", fmt_mac(&mac)); 0 }
        Err(e) => { println!("{ip} on {i}: not set: {e}"); 1 }
    }
}

/// `wcpd --neigh-watch <iface> [port]`: the learner alone, in the foreground (tests).
pub fn watch_cli(a: &[String]) -> ! {
    let iface = a.first().cloned().unwrap_or_else(|| "wlan0".into());
    let port = a.get(1).and_then(|p| p.parse().ok()).unwrap_or(7000);
    start(&iface, port, true);
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The classic-BPF instructions SYN_FILTER uses, run on a frame: the length it keeps (0 = dropped).
    fn bpf(p: &[u8]) -> u32 {
        let (mut a, mut x, mut pc) = (0u32, 0u32, 0usize);
        let h = |o: usize| if o + 2 <= p.len() { Some(u16::from_be_bytes([p[o], p[o + 1]]) as u32) } else { None };
        loop {
            let (code, jt, jf, k) = SYN_FILTER[pc];
            pc += 1;
            match code {
                0x28 => match h(k as usize) { Some(v) => a = v, None => return 0 },
                0x30 => match p.get(k as usize) { Some(v) => a = *v as u32, None => return 0 },
                0x50 => match p.get((x + k) as usize) { Some(v) => a = *v as u32, None => return 0 },
                0xb1 => match p.get(k as usize) { Some(v) => x = 4 * (*v as u32 & 15), None => return 0 },
                0x01 => x = k,
                0x05 => pc += k as usize,
                0x54 => a &= k,
                0x15 => pc += if a == k { jt } else { jf } as usize,
                0x45 => pc += if a & k != 0 { jt } else { jf } as usize,
                0x06 => return k,
                c => panic!("opcode {c:#x}"),
            }
        }
    }

    const PHONE: [u8; 6] = [0x02, 0x00, 0x00, 0x00, 0x00, 0x11];

    fn v6(flags: u8, nh: u8) -> Vec<u8> {
        let mut f = vec![0x02, 0x00, 0x00, 0x00, 0x00, 0x12];
        f.extend_from_slice(&PHONE);
        f.extend_from_slice(&[0x86, 0xdd]);
        let mut ip = vec![0x60, 0, 0, 0, 0, 40, nh, 64];
        ip.extend_from_slice(&"fe80::abcd:ef01:2345:6710".parse::<std::net::Ipv6Addr>().unwrap().octets());
        ip.extend_from_slice(&"fe80::ff:fe00:12".parse::<std::net::Ipv6Addr>().unwrap().octets());
        f.extend(ip);
        let mut t = vec![0u8; 20];
        t[0..2].copy_from_slice(&59753u16.to_be_bytes());
        t[2..4].copy_from_slice(&7000u16.to_be_bytes());
        t[12] = 0x50;
        t[13] = flags;
        f.extend(t);
        f
    }

    fn v4(flags: u8, frag: u16, ihl: u8) -> Vec<u8> {
        let mut f = vec![0u8; 6];
        f.extend_from_slice(&PHONE);
        f.extend_from_slice(&[0x08, 0x00]);
        let mut ip = vec![0u8; ihl as usize * 4];
        ip[0] = 0x40 | ihl;
        ip[6..8].copy_from_slice(&frag.to_be_bytes());
        ip[9] = 6;
        ip[12..16].copy_from_slice(&[192, 168, 43, 10]);
        ip[16..20].copy_from_slice(&[192, 168, 43, 1]);
        f.extend(ip);
        let mut t = vec![0u8; 20];
        t[2..4].copy_from_slice(&7000u16.to_be_bytes());
        t[13] = flags;
        f.extend(t);
        f
    }

    #[test]
    fn filter_keeps_only_syns() {
        // the SYN seen on the radio (IPv6 link-local, 183.11) and an IPv4 one (with IP options too): kept, and parsed
        assert_eq!(bpf(&v6(0x02, 6)), 128);
        let (ip, mac, port) = parse_syn(&v6(0x02, 6)).unwrap();
        assert_eq!((ip.to_string().as_str(), mac, port), ("fe80::abcd:ef01:2345:6710", PHONE, 7000));
        assert_eq!(bpf(&v4(0x02, 0x4000, 5)), 128);
        assert_eq!(bpf(&v4(0x02, 0, 6)), 128);
        assert_eq!(parse_syn(&v4(0x02, 0, 6)).unwrap().0.to_string(), "192.168.43.10");
        // SYN-ACK, plain ACK (every video packet), UDP, a later fragment, ARP, too short: dropped
        for f in [v6(0x12, 6), v6(0x10, 6), v6(0x02, 17), v4(0x12, 0, 5), v4(0x10, 0, 5), v4(0x02, 0x2001, 5)] {
            assert_eq!(bpf(&f), 0);
            assert!(parse_syn(&f).is_none());
        }
        let mut arp = v4(0x02, 0, 5);
        arp[12..14].copy_from_slice(&[0x08, 0x06]);
        assert_eq!(bpf(&arp), 0);
        assert_eq!(bpf(&v6(0x02, 6)[..60]), 0);
        // a multicast or all-zero source MAC (the loopback) is never learnt
        let mut lo = v6(0x02, 6);
        lo[6..12].copy_from_slice(&[0; 6]);
        assert!(parse_syn(&lo).is_none());
    }

    #[test]
    fn newneigh_message() {
        let ip: IpAddr = "fe80::abcd:ef01:2345:6710".parse().unwrap();
        let m = newneigh_msg(5, ip, PHONE, 9);
        // nlmsghdr 16 + ndmsg 12 + NDA_DST 4+16 + NDA_LLADDR 4+6+2 (padding)
        assert_eq!(m.len(), 16 + 12 + 20 + 12);
        assert_eq!(u32::from_ne_bytes(m[0..4].try_into().unwrap()) as usize, m.len());
        assert_eq!(u16::from_ne_bytes(m[4..6].try_into().unwrap()), RTM_NEWNEIGH);
        assert_eq!(u16::from_ne_bytes(m[6..8].try_into().unwrap()), 0x505); // request, ack, create, replace
        assert_eq!(m[16], libc::AF_INET6 as u8);
        assert_eq!(i32::from_ne_bytes(m[20..24].try_into().unwrap()), 5);
        assert_eq!(u16::from_ne_bytes(m[24..26].try_into().unwrap()), NUD_STALE);
        assert_eq!(u16::from_ne_bytes(m[30..32].try_into().unwrap()), NDA_DST);
        assert_eq!(&m[32..48], &match ip { IpAddr::V6(a) => a.octets(), _ => unreachable!() });
        assert_eq!(u16::from_ne_bytes(m[48..50].try_into().unwrap()), 10);
        assert_eq!(u16::from_ne_bytes(m[50..52].try_into().unwrap()), NDA_LLADDR);
        assert_eq!(&m[52..58], &PHONE);
        let m4 = newneigh_msg(3, "192.168.43.10".parse().unwrap(), PHONE, 1);
        assert_eq!((m4.len(), m4[16]), (16 + 12 + 8 + 12, libc::AF_INET as u8));
    }
}
