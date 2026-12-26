//! Why the screen hitches happen. Measured on the radio: 483 of 502 frames "held up before us" were 50-59 ms late, nearly
//! all small. Two suspects with the same fingerprint:
//! (a) our kernel holds back its ACK (delayed ACK, 40 ms at least on the radio's 3.0 kernel) and the iPhone's Nagle
//!     rule holds the frame's small last piece until it comes;
//! (b) the access point's 50 TU beacon (51.2 ms, fastwake) or the iPhone's power save: our ACK or the iPhone's next
//!     data waits for a beacon / a wake-up.
//! What this module adds (all off with WCP_HITCHLOG=0, card wcp-nohitchlog; on by default):
//! - per hitch line: the screen socket's TCP_INFO (`tcp_snapshot`: the delayed-ACK timeout `ato` among others);
//! - a headers-only capture of the screen connection's packets (`Capture`): a kernel filter on its port, the kernel
//!   writes ~100 bytes per packet into a ring we share with it (no system call per packet); a low-priority thread
//!   empties it every 50 ms into the last `KEEP` packets and, for each hitch, finds the gap in the iPhone's data and
//!   when our ACK for the data before the gap left: late ACK = (a); ACK at once but the data much later = (b) or the
//!   iPhone; the iPhone going on without our ACK = not Nagle;
//! - at the stream end: how hitch arrival times lock to the beacon period (`phase_lock`).
//! Packet times are the kernel's (when a packet passed the capture point: in = from the driver, out = to the driver),
//! not air times: an ACK held in the access point's power-save queue counts as "left at once".
use super::log;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The wall clock in ns (the capture's packet times are wall-clock times).
pub fn now_real_ns() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0)
}

// ---------- TCP_INFO per hitch ----------

/// The screen socket's TCP state for a hitch line: the delayed-ACK timeout (`ato`, what the kernel would wait before
/// an ACK now), the receive segment size, the receive window space, the round trips, when data last came in, and
/// retransmissions. Fields as Linux 3.0 fills them (tcp_get_info). None on an error.
pub fn tcp_snapshot(fd: i32) -> Option<String> {
    if fd < 0 {
        return None;
    }
    // SAFETY: zeroed plain struct, its size passed
    let mut t: libc::tcp_info = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::tcp_info>() as libc::socklen_t;
    let r = unsafe { libc::getsockopt(fd, libc::IPPROTO_TCP, libc::TCP_INFO, &mut t as *mut _ as *mut libc::c_void, &mut len) };
    if r != 0 {
        return None;
    }
    Some(format!(
        "tcp: ato {} ms, rcv_mss {}, rcv_space {}, rcv_rtt {:.1} ms, rtt {:.1} ms, data in {} ms ago, retrans {}",
        t.tcpi_ato / 1000, t.tcpi_rcv_mss, t.tcpi_rcv_space, t.tcpi_rcv_rtt as f64 / 1000.0, t.tcpi_rtt as f64 / 1000.0,
        t.tcpi_last_data_recv, t.tcpi_total_retrans
    ))
}

// ---------- packets ----------

pub const ACK: u8 = 0x10;
pub const PSH: u8 = 0x08;

/// One captured TCP packet of the screen connection: wall-clock ns, out = sent by us, sequence and ACK numbers, payload
/// bytes, TCP flags.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pkt {
    pub t_ns: u64,
    pub out: bool,
    pub seq: u32,
    pub ack: u32,
    pub len: u32,
    pub flags: u8,
    /// the TCP timestamp option (TSval, TSecr), when the packet has one
    pub ts: Option<(u32, u32)>,
}

fn be16(b: &[u8], i: usize) -> u32 {
    u16::from_be_bytes([b[i], b[i + 1]]) as u32
}
fn be32(b: &[u8], i: usize) -> u32 {
    u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

/// The TCP header of an IPv4 or IPv6 packet (starting at its IP header, possibly cut short after the TCP header).
pub fn parse_tcp(ip: &[u8], out: bool, t_ns: u64) -> Option<Pkt> {
    let (tcp, ip_payload) = match ip.first()? >> 4 {
        4 if ip.len() >= 20 && ip[9] == 6 => {
            let ihl = (ip[0] & 0xf) as usize * 4;
            (ip.get(ihl..)?, be16(ip, 2).checked_sub(ihl as u32)?)
        }
        6 if ip.len() >= 40 && ip[6] == 6 => (&ip[40..], be16(ip, 4)),
        _ => return None,
    };
    if tcp.len() < 14 {
        return None;
    }
    let doff = (tcp[12] >> 4) as u32 * 4;
    let ts = tcp_timestamps(tcp.get(20..(doff as usize).min(tcp.len())).unwrap_or(&[]));
    Some(Pkt { t_ns, out, seq: be32(tcp, 4), ack: be32(tcp, 8), len: ip_payload.checked_sub(doff)?, flags: tcp[13], ts })
}

/// The timestamp option (kind 8, length 10) among TCP options `o` (the bytes after the fixed
/// 20-byte header, already cut to the header length and to what was captured): (TSval, TSecr).
pub fn tcp_timestamps(o: &[u8]) -> Option<(u32, u32)> {
    let mut i = 0;
    while i < o.len() {
        match o[i] {
            0 => return None,
            1 => i += 1,
            k => {
                let l = *o.get(i + 1)? as usize;
                if l < 2 || i + l > o.len() {
                    return None;
                }
                if k == 8 && l == 10 {
                    return Some((be32(o, i + 2), be32(o, i + 6)));
                }
                i += l;
            }
        }
    }
    None
}

/// What the iPhone's own TCP timestamp (TSval: when its TCP sent the segment) says about the
/// iPhone's data gap: did its TCP send the first segment after the gap late (held on the iPhone), or on time (the
/// delay is below its TCP: its Wi-Fi driver or power save, the air, or our receive side)?
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendStep {
    /// TSval step about as long as the arrival gap: the iPhone's TCP sent it late
    Held,
    /// TSval step 20 ms or more shorter than the arrival gap: sent on time, delayed below the iPhone's TCP
    Below,
    /// in between
    Between,
    /// the first segment after the gap repeats data sent before (a retransmission carries a new TSval)
    Resent,
    /// no timestamps on these packets
    NoTs,
}

/// The TSecr of the iPhone's first segment after the gap against the TSval of our ACK for the
/// data before it: did the iPhone have our ACK when it sent?
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Echo {
    /// it echoes our ACK's TSval (or a newer one): the iPhone had our ACK and still waited
    Had,
    /// it echoes an older TSval: our ACK had not reached the iPhone (our TX, the air, power save)
    NotYet,
    /// it echoes our ACK's TSval, but an earlier ACK of ours (not covering the data) carried the same TSval: the
    /// radio's clock (HZ=100) did not tick in between, so it cannot tell
    Undecided,
    /// no ACK from us in the gap, or no timestamps
    NA,
}

impl SendStep {
    fn text(self) -> &'static str {
        match self {
            SendStep::Held => "the iPhone's TCP sent it late (held on the iPhone)",
            SendStep::Below => "the iPhone's TCP sent it on time (delay below its TCP: its Wi-Fi/power save, the air, or our receive)",
            SendStep::Between => "in between",
            SendStep::Resent => "a retransmission (new TSval: no send-time answer)",
            SendStep::NoTs => "no timestamps",
        }
    }
}
impl Echo {
    fn text(self) -> &'static str {
        match self {
            Echo::Had => "the iPhone HAD our ACK",
            Echo::NotYet => "our ACK had NOT reached the iPhone",
            Echo::Undecided => "undecided (our clock did not tick between our ACKs)",
            Echo::NA => "n/a",
        }
    }
}

/// The timestamp checks for the gap between the iPhone's segments `g0` and `g1`, with our ACK `ack` for `g0`'s
/// data (None: no such ACK) and the packets `w` around it; `tpms` = the iPhone's TS clock in ticks per ms (measured
/// over the stream; None: 1 tick per ms assumed). Returns both classes and their text.
pub fn ts_check(w: &[&Pkt], g0: &Pkt, g1: &Pkt, ack: Option<&Pkt>, tpms: Option<f64>) -> (SendStep, Echo, String) {
    let end = g0.seq.wrapping_add(g0.len);
    let gap_ms = g1.t_ns.saturating_sub(g0.t_ns) as f64 / 1e6;
    let (send, step_txt) = match (g0.ts, g1.ts) {
        (Some((a, _)), Some((b, _))) => {
            let ticks = b.wrapping_sub(a) as i32;
            let ms = ticks as f64 / tpms.unwrap_or(1.0);
            let s = if (g1.seq.wrapping_sub(end) as i32) < 0 {
                SendStep::Resent
            } else if ms >= gap_ms - 10.0 {
                SendStep::Held
            } else if ms + 20.0 <= gap_ms {
                SendStep::Below
            } else {
                SendStep::Between
            };
            (s, format!("iPhone TSval step {ticks} ticks ({ms:.1} ms{}) over the {gap_ms:.1} ms arrival gap", if tpms.is_some() { "" } else { ", 1 ms ticks assumed" }))
        }
        _ => (SendStep::NoTs, "no TSval".to_string()),
    };
    let echo = match (ack.and_then(|a| a.ts.map(|t| (a, t.0))), g1.ts) {
        (Some((a, ours)), Some((_, e))) => {
            if (e.wrapping_sub(ours) as i32) < 0 {
                Echo::NotYet
            } else if e == ours
                && w.iter().any(|p| p.out && p.t_ns < a.t_ns && p.flags & ACK != 0 && (p.ack.wrapping_sub(end) as i32) < 0 && p.ts.map(|t| t.0) == Some(ours))
            {
                Echo::Undecided
            } else {
                Echo::Had
            }
        }
        _ => Echo::NA,
    };
    (send, echo, format!("TS: {step_txt} -> {}; echo: {}", send.text(), echo.text()))
}

/// What one hitch's packets say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// our ACK for the data before the gap left 30 ms or more after it: suspect (a)
    AckLate,
    /// our ACK left at once, the iPhone's next data came 30 ms or more after it: suspect (b) or the iPhone
    DataLate,
    /// the iPhone went on without an ACK from us for the data before the gap: not Nagle waiting for us
    NoAck,
    /// no gap of 30 ms or more among the captured packets, or nothing clear
    Unclear,
    /// too few packets captured
    NoPackets,
}

impl Verdict {
    fn text(self) -> &'static str {
        match self {
            Verdict::AckLate => "OUR ACK LATE (delayed ACK, suspect a)",
            Verdict::DataLate => "ACK at once, the iPhone's DATA LATE (power save / beacon (b), or the iPhone)",
            Verdict::NoAck => "the iPhone went on WITHOUT our ACK (not Nagle waiting for us)",
            Verdict::Unclear => "unclear",
            Verdict::NoPackets => "too few packets captured",
        }
    }
}

const MS: u64 = 1_000_000;
/// how far back a hitch looks, and the gap that counts
const LOOK_BACK_NS: u64 = 250 * MS;
const GAP_NS: u64 = 30 * MS;
/// packets shown per dumped hitch
const SHOW: usize = 12;

/// The packets around a hitch whose frame was read at `ref_ns` (wall clock), `gap_ns` after the frame before it: the
/// verdict and a short text (the largest gap in the iPhone's data within this frame gap, our ACK in that gap, the last
/// `SHOW` packets). Only the frame gap is searched (from the last data at or before its start): an earlier pause of
/// the iPhone's (nothing to draw) must not be taken for this hitch.
pub fn analyse(pkts: &[Pkt], ref_ns: u64, gap_ns: u64) -> (Verdict, String) {
    let (v, _, _, t) = analyse_ts(pkts, ref_ns, gap_ns, None);
    (v, t)
}

/// `analyse` plus the TCP timestamp classes (SendStep::NoTs / Echo::NA when there is no gap to look at).
pub fn analyse_ts(pkts: &[Pkt], ref_ns: u64, gap_ns: u64, tpms: Option<f64>) -> (Verdict, SendStep, Echo, String) {
    let w: Vec<&Pkt> = pkts.iter().filter(|p| p.t_ns + LOOK_BACK_NS >= ref_ns && p.t_ns <= ref_ns + 2 * MS).collect();
    let rel = |t: u64| (t as i64 - ref_ns as i64) as f64 / 1e6;
    let shown: Vec<String> = w.iter().rev().take(SHOW).rev()
        .map(|p| if p.out {
            format!("{:.1}<{}", rel(p.t_ns), if p.len > 0 { p.len.to_string() } else { "ack".into() })
        } else {
            format!("{:.1}>{}{}", rel(p.t_ns), p.len, if p.flags & PSH != 0 { "P" } else { "" })
        })
        .collect();
    let list = format!("packets (ms before the frame was read; > iPhone, < us; P = push): {}", if shown.is_empty() { "none".into() } else { shown.join(" ") });
    let all: Vec<&&Pkt> = w.iter().filter(|p| !p.out && p.len > 0).collect();
    // from the last data at or before the frame gap's start (2 ms leeway: the read follows the packet)
    let from = ref_ns.saturating_sub(gap_ns) + 2 * MS;
    let first = all.iter().rposition(|p| p.t_ns <= from).unwrap_or(0);
    let data = &all[first..];
    if data.len() < 2 {
        return (Verdict::NoPackets, SendStep::NoTs, Echo::NA, list);
    }
    let i = (0..data.len() - 1).max_by_key(|&i| data[i + 1].t_ns.saturating_sub(data[i].t_ns)).unwrap_or(0);
    let (g0, g1) = (data[i], data[i + 1]);
    let gap = g1.t_ns.saturating_sub(g0.t_ns);
    if gap < GAP_NS {
        return (Verdict::Unclear, SendStep::NoTs, Echo::NA, format!("no gap of 30 ms in the iPhone's data (largest {:.1} ms); {list}", gap as f64 / 1e6));
    }
    let end = g0.seq.wrapping_add(g0.len);
    let ack = w.iter().find(|p| p.out && p.flags & ACK != 0 && p.t_ns >= g0.t_ns && p.t_ns <= g1.t_ns && (p.ack.wrapping_sub(end) as i32) >= 0);
    let head = format!("gap {:.1} ms in the iPhone's data after {} bytes", gap as f64 / 1e6, g0.len);
    let (v, mid) = match ack {
        None => (Verdict::NoAck, "no ACK from us for them before it went on".to_string()),
        Some(a) => {
            let (d, after) = (a.t_ns - g0.t_ns, g1.t_ns.saturating_sub(a.t_ns));
            let v = if d >= GAP_NS { Verdict::AckLate } else if after >= GAP_NS { Verdict::DataLate } else { Verdict::Unclear };
            (v, format!("our ACK {:.1} ms after them, its next data {:.1} ms after our ACK", d as f64 / 1e6, after as f64 / 1e6))
        }
    };
    let (send, echo, tst) = ts_check(&w, g0, g1, ack.copied(), tpms);
    (v, send, echo, format!("{head}; {mid} -> {}; {tst}; {list}", v.text()))
}

// ---------- the capture ----------

const SOL_PACKET: libc::c_int = 263;
const PACKET_RX_RING: libc::c_int = 5;
const PACKET_STATISTICS: libc::c_int = 6;
const PACKET_VERSION: libc::c_int = 10;
const TPACKET_V2: libc::c_int = 1;
const TP_STATUS_USER: u32 = 1;
const PACKET_OUTGOING: u8 = 4;
const ETH_P_ALL: u16 = 3;
/// ring: 16 blocks of 8 KiB, 256-byte frames (512 packets, ~0.4 s at the busiest video); bytes kept per packet
const BLOCK: u32 = 8192;
const BLOCKS: u32 = 16;
const FRAME: u32 = 256;
const SNAP: u32 = 96;
/// how often the ring is emptied, packets kept for the hitches, hitches dumped in full (the first, then every 10th)
const SWEEP: Duration = Duration::from_millis(50);
const KEEP: usize = 400;
const DUMP_FIRST: u64 = 30;

/// Classic BPF on the network header (a SOCK_DGRAM packet socket): IPv4 (not a fragment) or IPv6 (TCP right after the
/// fixed header), TCP, source or destination port `port`; keeps SNAP bytes. Jumps by label (resolved below).
pub fn filter(port: u16) -> Vec<libc::sock_filter> {
    const ACCEPT: usize = 18;
    const DROP: usize = 19;
    const V6: usize = 11;
    // (code, true target, false target, k); target usize::MAX = next
    let n = usize::MAX;
    let p = port as u32;
    let prog: [(u16, usize, usize, u32); 20] = [
        (0x28, n, n, 0xfffff000), // 0  ldh [proto] (SKF_AD_PROTOCOL)
        (0x15, n, V6, 0x0800),    // 1  IPv4?
        (0x30, n, n, 9),          // 2  ldb [9] protocol
        (0x15, n, DROP, 6),       // 3  TCP?
        (0x28, n, n, 6),          // 4  ldh [6] fragment
        (0x45, DROP, n, 0x1fff),  // 5  a fragment: drop
        (0xb1, n, n, 0),          // 6  ldxb 4*([0]&0xf)
        (0x48, n, n, 0),          // 7  ldh [x+0] source port
        (0x15, ACCEPT, n, p),     // 8
        (0x48, n, n, 2),          // 9  ldh [x+2] destination port
        (0x15, ACCEPT, DROP, p),  // 10
        (0x15, n, DROP, 0x86dd),  // 11 IPv6?
        (0x30, n, n, 6),          // 12 ldb [6] next header
        (0x15, n, DROP, 6),       // 13 TCP?
        (0x28, n, n, 40),         // 14 ldh [40] source port
        (0x15, ACCEPT, n, p),     // 15
        (0x28, n, n, 42),         // 16 ldh [42] destination port
        (0x15, ACCEPT, DROP, p),  // 17
        (0x06, n, n, SNAP),       // 18 keep SNAP bytes
        (0x06, n, n, 0),          // 19 drop
    ];
    prog.iter().enumerate().map(|(i, &(code, jt, jf, k))| {
        let off = |t: usize| if t == usize::MAX { 0 } else { (t - i - 1) as u8 };
        libc::sock_filter { code, jt: off(jt), jf: off(jf), k }
    }).collect()
}

/// The interface that has `ip` (0 = none found: every interface).
pub fn ifindex_of(ip: std::net::IpAddr) -> u32 {
    let want = match ip {
        std::net::IpAddr::V6(v6) => v6.to_ipv4_mapped().map(std::net::IpAddr::V4).unwrap_or(ip),
        v4 => v4,
    };
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills a list freed below; only read while it lives
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        return 0;
    }
    let mut found = 0;
    let mut p = head;
    while !p.is_null() {
        let a = unsafe { &*p };
        if !a.ifa_addr.is_null() {
            let fam = unsafe { (*a.ifa_addr).sa_family } as libc::c_int;
            let got = if fam == libc::AF_INET {
                let s = unsafe { &*(a.ifa_addr as *const libc::sockaddr_in) };
                Some(std::net::IpAddr::V4(std::net::Ipv4Addr::from(u32::from_be(s.sin_addr.s_addr))))
            } else if fam == libc::AF_INET6 {
                let s = unsafe { &*(a.ifa_addr as *const libc::sockaddr_in6) };
                Some(std::net::IpAddr::V6(std::net::Ipv6Addr::from(s.sin6_addr.s6_addr)))
            } else {
                None
            };
            if got == Some(want) {
                found = unsafe { libc::if_nametoindex(a.ifa_name) };
                break;
            }
        }
        p = a.ifa_next;
    }
    unsafe { libc::freeifaddrs(head) };
    found
}

struct Ring {
    fd: libc::c_int,
    base: *mut u8,
    size: usize,
    next: u32,
}
// SAFETY: the ring is used by one thread at a time (moved into the capture thread)
unsafe impl Send for Ring {}

impl Ring {
    fn open(port: u16, ifindex: u32) -> std::io::Result<Ring> {
        let err = std::io::Error::last_os_error;
        // protocol 0: nothing comes until the bind below, after the filter and the ring are in place
        let fd = unsafe { libc::socket(libc::AF_PACKET, libc::SOCK_DGRAM, 0) };
        if fd < 0 {
            return Err(err());
        }
        let mut r = Ring { fd, base: std::ptr::null_mut(), size: 0, next: 0 };
        let set = |lvl, opt, v: *const libc::c_void, len: usize| unsafe { libc::setsockopt(fd, lvl, opt, v, len as libc::socklen_t) };
        let ver: libc::c_int = TPACKET_V2;
        if set(SOL_PACKET, PACKET_VERSION, &ver as *const _ as *const libc::c_void, 4) != 0 {
            return Err(err());
        }
        let mut prog = filter(port);
        let fp = libc::sock_fprog { len: prog.len() as u16, filter: prog.as_mut_ptr() };
        if set(libc::SOL_SOCKET, libc::SO_ATTACH_FILTER, &fp as *const _ as *const libc::c_void, std::mem::size_of::<libc::sock_fprog>()) != 0 {
            return Err(err());
        }
        // struct tpacket_req: block size, block count, frame size, frame count
        let req: [u32; 4] = [BLOCK, BLOCKS, FRAME, BLOCK / FRAME * BLOCKS];
        if set(SOL_PACKET, PACKET_RX_RING, req.as_ptr() as *const libc::c_void, 16) != 0 {
            return Err(err());
        }
        r.size = (BLOCK * BLOCKS) as usize;
        // SAFETY: the kernel's ring for this socket, unmapped in Drop
        let m = unsafe { libc::mmap(std::ptr::null_mut(), r.size, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, fd, 0) };
        if m == libc::MAP_FAILED {
            r.size = 0;
            return Err(err());
        }
        r.base = m as *mut u8;
        let mut sll: libc::sockaddr_ll = unsafe { std::mem::zeroed() };
        sll.sll_family = libc::AF_PACKET as u16;
        sll.sll_protocol = ETH_P_ALL.to_be();
        sll.sll_ifindex = ifindex as i32;
        if unsafe { libc::bind(fd, &sll as *const _ as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_ll>() as u32) } != 0 {
            return Err(err());
        }
        Ok(r)
    }

    /// Every packet the kernel has finished, oldest first, handed back to it.
    fn sweep(&mut self, mut each: impl FnMut(Pkt)) -> usize {
        let frames = BLOCK / FRAME * BLOCKS;
        let per = BLOCK / FRAME;
        let mut n = 0;
        while n < frames as usize {
            let i = self.next;
            // SAFETY: inside the mapped ring; the status word is shared with the kernel (atomic, acquire/release)
            let f = unsafe { self.base.add(((i / per) * BLOCK + (i % per) * FRAME) as usize) };
            let st = unsafe { &*(f as *const AtomicU32) };
            if st.load(Ordering::Acquire) & TP_STATUS_USER == 0 {
                break;
            }
            let h = unsafe { std::slice::from_raw_parts(f as *const u8, FRAME as usize) };
            let u32_at = |o: usize| u32::from_ne_bytes([h[o], h[o + 1], h[o + 2], h[o + 3]]);
            let snap = u32_at(8) as usize;
            let net = u16::from_ne_bytes([h[14], h[15]]) as usize;
            let t = u32_at(16) as u64 * 1_000_000_000 + u32_at(20) as u64;
            let out = h[32 + 10] == PACKET_OUTGOING; // sockaddr_ll after the 32-byte header: sll_pkttype
            if net < FRAME as usize {
                if let Some(p) = parse_tcp(&h[net..(net + snap).min(FRAME as usize)], out, t) {
                    each(p);
                }
            }
            st.store(0, Ordering::Release);
            self.next = (i + 1) % frames;
            n += 1;
        }
        n
    }

    /// (packets, dropped) since the last call (the kernel resets them on reading).
    fn stats(&self) -> (u32, u32) {
        let mut s = [0u32; 2];
        let mut len = 8 as libc::socklen_t;
        unsafe { libc::getsockopt(self.fd, SOL_PACKET, PACKET_STATISTICS, s.as_mut_ptr() as *mut libc::c_void, &mut len) };
        (s[0], s[1])
    }
}

impl Drop for Ring {
    fn drop(&mut self) {
        if self.size > 0 {
            unsafe { libc::munmap(self.base as *mut libc::c_void, self.size) };
        }
        unsafe { libc::close(self.fd) };
    }
}

#[derive(Default)]
struct Asks {
    /// (wall-clock ns of the frame, its gap after the frame before in ns, hitch number)
    hitches: VecDeque<(u64, u64, u64)>,
    done: bool,
}

/// The capture of one screen stream (its thread runs until `finish` or the session's end).
pub struct Capture {
    asks: Arc<Mutex<Asks>>,
}

/// The counts of the verdicts, for the stream-end line.
#[derive(Default, Debug, PartialEq)]
pub struct Tally {
    pub ack_late: u64,
    pub data_late: u64,
    pub no_ack: u64,
    pub unclear: u64,
    pub none: u64,
    /// Send classes: held, below, between, resent, no timestamps
    pub send: [u64; 5],
    /// Echo classes: had, not yet, undecided, n/a
    pub echo: [u64; 4],
}

impl Tally {
    pub fn add(&mut self, v: Verdict) {
        match v {
            Verdict::AckLate => self.ack_late += 1,
            Verdict::DataLate => self.data_late += 1,
            Verdict::NoAck => self.no_ack += 1,
            Verdict::Unclear => self.unclear += 1,
            Verdict::NoPackets => self.none += 1,
        }
    }
    pub fn add_ts(&mut self, s: SendStep, e: Echo) {
        self.send[match s { SendStep::Held => 0, SendStep::Below => 1, SendStep::Between => 2, SendStep::Resent => 3, SendStep::NoTs => 4 }] += 1;
        self.echo[match e { Echo::Had => 0, Echo::NotYet => 1, Echo::Undecided => 2, Echo::NA => 3 }] += 1;
    }
    /// the timestamp part of the stream-end line; `tpms` the iPhone's TS clock measured over the stream
    pub fn ts_line(&self, tpms: Option<f64>) -> String {
        format!(
            "; timestamps: the iPhone's TCP sent late {}, sent on time (delay below its TCP) {}, in between {}, resent {}, no timestamps {}; \
             echo: the iPhone had our ACK {}, our ACK had not reached it {}, undecided {}, n/a {}; iPhone TS clock {}",
            self.send[0], self.send[1], self.send[2], self.send[3], self.send[4], self.echo[0], self.echo[1], self.echo[2], self.echo[3],
            tpms.map(|r| format!("{r:.3} ticks/ms")).unwrap_or("not measured".into())
        )
    }
    pub fn line(&self, packets: u64, dropped: u64, sweep_us: u64, sweeps: u64) -> String {
        format!(
            "screen: hitch packets: our ACK late (suspect a) {}, ACK at once + the iPhone's data late (suspect b or the iPhone) {}, \
             the iPhone went on without our ACK {}, unclear {}, too few packets {}; capture: {packets} packets, {dropped} lost (ring full), \
             emptying the ring {} us per 50 ms on average ({} times)",
            self.ack_late, self.data_late, self.no_ack, self.unclear, self.none,
            if sweeps > 0 { sweep_us / sweeps } else { 0 }, sweeps
        )
    }
}

/// The iPhone's TCP timestamp clock rate, from its timestamped segments (unwrapped tick count against wall
/// time); None until 2 s of them were seen (the "1 ms per tick" of iOS is not verified: this measures it).
#[derive(Default)]
pub struct TsClock {
    first: Option<(u64, u32)>,
    last: Option<(u64, u32)>,
    ticks: i64,
}
impl TsClock {
    pub fn add(&mut self, p: &Pkt) {
        let Some((v, _)) = p.ts.filter(|_| !p.out) else { return };
        match self.last {
            None => {
                self.first = Some((p.t_ns, v));
                self.last = Some((p.t_ns, v));
            }
            Some((t, l)) if p.t_ns >= t => {
                let d = v.wrapping_sub(l) as i32;
                // (review) a jump far beyond any clock (another connection's random offset): not counted
                let wall_ms = (p.t_ns - t) / 1_000_000;
                if d >= 0 && (d as u64) <= 4 * wall_ms + 1000 {
                    self.ticks += d as i64;
                    self.last = Some((p.t_ns, v));
                }
            }
            _ => {}
        }
    }
    pub fn ticks_per_ms(&self) -> Option<f64> {
        let (f, l) = (self.first?, self.last?);
        let span = l.0.saturating_sub(f.0);
        (span >= 2_000_000_000 && self.ticks > 0).then(|| self.ticks as f64 / (span as f64 / 1e6))
    }
}

/// packets the capture parsed, all streams (stats.rs: per second in the stat line)
pub static CAPTURE_PKTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

impl Capture {
    /// Start capturing the screen connection with local port `port` on interface `ifindex` (0 = every interface).
    /// The thread ends when `alive` drops or `finish` is called; it logs its stream-end line then.
    pub fn start(port: u16, ifindex: u32, alive: Arc<AtomicBool>) -> std::io::Result<Capture> {
        let mut ring = Ring::open(port, ifindex)?;
        let asks: Arc<Mutex<Asks>> = Arc::default();
        let a2 = asks.clone();
        crate::thr::spawn("capture", move || {
            let _ = super::media::thread_nice(10);
            let mut kept: VecDeque<Pkt> = VecDeque::with_capacity(KEEP + 1);
            let mut tally = Tally::default();
            let (mut packets, mut dropped, mut sweep_ns, mut sweeps) = (0u64, 0u64, 0u64, 0u64);
            // the iPhone's TS clock: its first and latest timestamped segment (wall ns, TSval, ticks so far)
            let mut clk = TsClock::default();
            loop {
                let t0 = std::time::Instant::now();
                ring.sweep(|p| {
                    clk.add(&p);
                    kept.push_back(p);
                    if kept.len() > KEEP {
                        kept.pop_front();
                    }
                });
                let (todo, done) = {
                    let mut g = a2.lock().unwrap_or_else(|e| e.into_inner());
                    (std::mem::take(&mut g.hitches), g.done)
                };
                // copied only when there is a hitch to look at (Pkt grew by the timestamps)
                let pk: Vec<Pkt> = if todo.is_empty() { Vec::new() } else { kept.iter().copied().collect() };
                for (r, gap, no) in todo {
                    let (v, se, ec, text) = analyse_ts(&pk, r, gap, clk.ticks_per_ms());
                    tally.add(v);
                    tally.add_ts(se, ec);
                    if no <= DUMP_FIRST || no % 10 == 0 {
                        log(&format!("screen: hitch #{no} {text}"));
                    }
                }
                sweep_ns += t0.elapsed().as_nanos() as u64;
                sweeps += 1;
                let (p, d) = ring.stats();
                packets += p as u64;
                CAPTURE_PKTS.fetch_add(p as u64, Ordering::Relaxed);
                dropped += d as u64;
                if done || !alive.load(Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(SWEEP);
            }
            log(&format!("{}{}", tally.line(packets, dropped, sweep_ns / 1000, sweeps), tally.ts_line(clk.ticks_per_ms())));
        });
        Ok(Capture { asks })
    }

    /// A hitch: the frame was read at `ref_ns` (wall clock), `gap_ns` after the one before; its packets are looked at
    /// on the next sweep.
    pub fn hitch(&self, ref_ns: u64, gap_ns: u64, no: u64) {
        let mut g = self.asks.lock().unwrap_or_else(|e| e.into_inner());
        if g.hitches.len() < 64 {
            g.hitches.push_back((ref_ns, gap_ns, no));
        }
    }

    /// The stream ended: one last sweep, then the stream-end line.
    pub fn finish(&self) {
        self.asks.lock().unwrap_or_else(|e| e.into_inner()).done = true;
    }
}

// ---------- phase lock to the beacon ----------

/// How strongly event times (ns, one clock) lock to a fixed phase of `period_ns`, in windows of `window_ns` (the
/// radio's clock and the Wi-Fi chip's drift apart over minutes): the mean resultant length R of each window with 3 or
/// more events (0 = spread evenly, 1 = all at one phase), weighted by its count; with what evenly spread times would
/// give (about sqrt(pi/4n)) and the count. None with no window of 3.
pub fn phase_lock(times_ns: &[u64], period_ns: u64, window_ns: u64) -> Option<(f64, f64, usize)> {
    let mut wins: std::collections::BTreeMap<u64, (f64, f64, usize)> = Default::default();
    for &t in times_ns {
        let a = (t % period_ns) as f64 / period_ns as f64 * std::f64::consts::TAU;
        let e = wins.entry(t / window_ns).or_insert((0.0, 0.0, 0));
        e.0 += a.cos();
        e.1 += a.sin();
        e.2 += 1;
    }
    let (mut r, mut rnd, mut n) = (0.0, 0.0, 0usize);
    for (c, s, k) in wins.values().filter(|w| w.2 >= 3) {
        let kf = *k as f64;
        r += (c * c + s * s).sqrt();
        rnd += (std::f64::consts::PI / 4.0 * kf).sqrt();
        n += k;
    }
    (n > 0).then(|| (r / n as f64, rnd / n as f64, n))
}

/// The stream-end text: phase lock against the 25 TU (25.6 ms, the default `dongle` profile), 50 TU (51.2 ms,
/// fastwake/nodongle) and 100 TU (102.4 ms) beacon periods. A lock to 51.2 or 102.4 ms also shows at 25.6 ms (its
/// multiples), not the other way round: the longest period with a high R is the one.
pub fn phase_text(times_ns: &[u64]) -> Option<String> {
    let w = 60_000 * MS;
    let (q, ra, n) = phase_lock(times_ns, 25_600_000, w)?;
    let (a, _, _) = phase_lock(times_ns, 51_200_000, w)?;
    let (b, _, _) = phase_lock(times_ns, 102_400_000, w)?;
    Some(format!("hitch arrival phase lock (60 s windows, {n} hitches): 25.6 ms beacon R={q:.2}, 51.2 ms R={a:.2}, 102.4 ms R={b:.2} (evenly spread would give about {ra:.2}; near 1 = locked to the beacon; a lock at 51.2 or 102.4 ms also shows at 25.6 ms)"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v4(sport: u16, dport: u16, seq: u32, ack: u32, flags: u8, payload: u16) -> Vec<u8> {
        let mut p = vec![0u8; 40];
        p[0] = 0x45;
        p[2..4].copy_from_slice(&(40 + payload).to_be_bytes());
        p[9] = 6;
        p[20..22].copy_from_slice(&sport.to_be_bytes());
        p[22..24].copy_from_slice(&dport.to_be_bytes());
        p[24..28].copy_from_slice(&seq.to_be_bytes());
        p[28..32].copy_from_slice(&ack.to_be_bytes());
        p[32] = 5 << 4;
        p[33] = flags;
        p
    }

    #[test]
    fn tcp_headers_v4_and_v6() {
        let p = parse_tcp(&v4(7000, 50000, 100, 200, ACK | PSH, 1448), false, 5).unwrap();
        assert_eq!(p, Pkt { t_ns: 5, out: false, seq: 100, ack: 200, len: 1448, flags: ACK | PSH, ts: None });
        let mut q = vec![0u8; 72];
        q[0] = 0x60;
        q[4..6].copy_from_slice(&32u16.to_be_bytes()); // a pure ACK with 12 bytes of options
        q[6] = 6;
        q[40 + 4..40 + 8].copy_from_slice(&7u32.to_be_bytes());
        q[40 + 8..40 + 12].copy_from_slice(&9u32.to_be_bytes());
        q[40 + 12] = 8 << 4;
        q[40 + 13] = ACK;
        assert_eq!(parse_tcp(&q, true, 1).unwrap(), Pkt { t_ns: 1, out: true, seq: 7, ack: 9, len: 0, flags: ACK, ts: None });
        // the 12-byte timestamp option as Linux and iOS send it: NOP NOP kind 8 len 10 TSval TSecr
        q[60..64].copy_from_slice(&[1, 1, 8, 10]);
        q[64..68].copy_from_slice(&0x0102_0304u32.to_be_bytes());
        q[68..72].copy_from_slice(&0x0a0b_0c0du32.to_be_bytes());
        assert_eq!(parse_tcp(&q, true, 1).unwrap().ts, Some((0x0102_0304, 0x0a0b_0c0d)));
        // cut short by the capture: no timestamps (no read past the end)
        assert_eq!(parse_tcp(&q[..70], true, 1).unwrap().ts, None);
        assert_eq!(tcp_timestamps(&[8, 10, 0, 0]), None);
        assert_eq!(tcp_timestamps(&[2, 4, 5, 180, 8, 10, 0, 0, 0, 1, 0, 0, 0, 2]), Some((1, 2)), "after an MSS option");
        assert_eq!(tcp_timestamps(&[3, 0, 8, 10]), None, "a bad length ends the walk");
        q[6] = 17;
        assert_eq!(parse_tcp(&q, true, 1), None, "not TCP");
        assert_eq!(parse_tcp(&q[..30], true, 1), None);
    }

    fn pin(t_ms: f64, seq: u32, len: u32) -> Pkt {
        Pkt { t_ns: (t_ms * 1e6) as u64, out: false, seq, ack: 0, len, flags: ACK | PSH, ts: None }
    }
    fn pack(t_ms: f64, ack: u32) -> Pkt {
        Pkt { t_ns: (t_ms * 1e6) as u64, out: true, seq: 0, ack, len: 0, flags: ACK, ts: None }
    }

    #[test]
    fn verdicts() {
        let r = 1_000_000_000u64 * 1000; // the frame read at 1000 s
        let at = |ms: f64| 1_000_000.0 - ms; // ms before the frame, as a time in ms
        // (a) a full piece, our ACK 41 ms later, the tail 1 ms after the ACK
        let a = [pin(at(60.0), 1000, 1448), pack(at(19.0), 2448), pin(at(18.0), 2448, 300), pin(at(0.5), 2748, 200)];
        let (v, t) = analyse(&a, r, 70 * MS);
        assert_eq!(v, Verdict::AckLate, "{t}");
        assert!(t.contains("gap 42.0 ms in the iPhone's data after 1448 bytes; our ACK 41.0 ms after them, its next data 1.0 ms after our ACK -> OUR ACK LATE"), "{t}");
        assert!(t.contains("-60.0>1448P -19.0<ack -18.0>300P -0.5>200P"), "{t}");
        // (b) our ACK at once, the data 50 ms later
        let b = [pin(at(60.0), 1000, 1448), pack(at(59.8), 2448), pin(at(9.0), 2448, 300)];
        assert_eq!(analyse(&b, r, 70 * MS).0, Verdict::DataLate);
        // the iPhone went on without our ACK (our ACK came only after its data)
        let c = [pin(at(60.0), 1000, 1448), pin(at(9.0), 2448, 300), pack(at(8.0), 2748)];
        assert_eq!(analyse(&c, r, 70 * MS).0, Verdict::NoAck);
        // an ACK for older data does not count
        let d = [pin(at(60.0), 1000, 1448), pack(at(59.0), 1000), pin(at(9.0), 2448, 300)];
        assert_eq!(analyse(&d, r, 70 * MS).0, Verdict::NoAck);
        // no long gap; too few; outside the window
        assert_eq!(analyse(&[pin(at(20.0), 1, 10), pin(at(1.0), 11, 10)], r, 70 * MS).0, Verdict::Unclear);
        // an earlier, longer pause of the iPhone's (120 ms, nothing to draw) is not this hitch's gap (41 ms, late ACK)
        let e = [pin(at(200.0), 1, 100), pin(at(80.0), 101, 1448), pack(at(80.0), 1549), pin(at(60.0), 1549, 1448), pack(at(19.0), 2997), pin(at(18.0), 2997, 300)];
        let (v, t) = analyse(&e, r, 62 * MS);
        assert_eq!(v, Verdict::AckLate, "{t}");
        assert!(t.contains("gap 42.0 ms"), "{t}");
        assert_eq!(analyse(&[pin(at(20.0), 1, 10)], r, 70 * MS).0, Verdict::NoPackets);
        assert_eq!(analyse(&[pin(at(900.0), 1, 10), pin(at(800.0), 11, 10)], r, 70 * MS).0, Verdict::NoPackets);
        let mut tally = Tally::default();
        tally.add(Verdict::AckLate);
        tally.add(Verdict::DataLate);
        tally.add(Verdict::DataLate);
        assert!(tally.line(10, 0, 300, 3).starts_with("screen: hitch packets: our ACK late (suspect a) 1, ACK at once + the iPhone's data late (suspect b or the iPhone) 2,"));
    }

    /// the timestamp classes of a "data late" hitch
    #[test]
    fn timestamp_checks() {
        let r = 1_000_000_000u64 * 1000;
        let at = |ms: f64| 1_000_000.0 - ms;
        let t = |mut p: Pkt, v: u32, e: u32| { p.ts = Some((v, e)); p };
        // the iPhone's TSval moves 2 ticks over a 50 ms gap (sent on time), its echo = our ACK's TSval 700 (had it);
        // our earlier ACK (for older data) had TSval 690: decided
        let a = [t(pack(at(80.0), 1000), 690, 5000), t(pin(at(60.0), 1000, 1448), 5000, 690), t(pack(at(59.8), 2448), 700, 5000), t(pin(at(9.0), 2448, 300), 5002, 700)];
        let (v, se, ec, txt) = analyse_ts(&a, r, 70 * MS, None);
        assert_eq!((v, se, ec), (Verdict::DataLate, SendStep::Below, Echo::Had), "{txt}");
        assert!(txt.contains("TS: iPhone TSval step 2 ticks (2.0 ms, 1 ms ticks assumed) over the 51.0 ms arrival gap -> the iPhone's TCP sent it on time"), "{txt}");
        // held on the iPhone (TSval step 51), echo older than our ACK (not reached)
        let b = [t(pin(at(60.0), 1000, 1448), 5000, 690), t(pack(at(59.8), 2448), 700, 5000), t(pin(at(9.0), 2448, 300), 5051, 690)];
        let (_, se, ec, _) = analyse_ts(&b, r, 70 * MS, None);
        assert_eq!((se, ec), (SendStep::Held, Echo::NotYet));
        // the same echo, but our earlier ACK (not covering the data) carried the same TSval 700: undecided
        let c = [t(pack(at(70.0), 1000), 700, 5000), t(pin(at(60.0), 1000, 1448), 5000, 700), t(pack(at(59.8), 2448), 700, 5000), t(pin(at(9.0), 2448, 300), 5040, 700)];
        let (_, se, ec, _) = analyse_ts(&c, r, 70 * MS, None);
        assert_eq!((se, ec), (SendStep::Between, Echo::Undecided));
        // a retransmission after the gap; the clock measured at 2 ticks/ms
        let d = [t(pin(at(60.0), 1000, 1448), 5000, 690), t(pack(at(59.8), 1000), 700, 5000), t(pin(at(9.0), 1000, 1448), 5102, 700)];
        let (_, se, _, txt) = analyse_ts(&d, r, 70 * MS, Some(2.0));
        assert_eq!(se, SendStep::Resent, "{txt}");
        // no timestamps at all
        let (_, se, ec, _) = analyse_ts(&[pin(at(60.0), 1000, 1448), pack(at(59.8), 2448), pin(at(9.0), 2448, 300)], r, 70 * MS, None);
        assert_eq!((se, ec), (SendStep::NoTs, Echo::NA));
        let mut tally = Tally::default();
        tally.add_ts(SendStep::Below, Echo::Had);
        assert!(tally.ts_line(Some(1.0)).contains("sent on time (delay below its TCP) 1,") && tally.ts_line(None).ends_with("iPhone TS clock not measured"));
        // the clock: 1000 ticks over 2 s of segments = 0.5 ticks/ms; ours (out) ignored
        let mut k = TsClock::default();
        k.add(&t(pin(0.0, 0, 1), u32::MAX - 10, 0));
        k.add(&t(pack(500.0, 0), 1, 0));
        assert_eq!(k.ticks_per_ms(), None);
        k.add(&t(pin(2000.0, 0, 1), 989, 0));
        assert!((k.ticks_per_ms().unwrap() - 0.5).abs() < 1e-9, "{:?}", k.ticks_per_ms());
    }

    #[test]
    fn phase_lock_tells_locked_from_spread() {
        let p = 51_200_000u64;
        // locked: every 3rd beacon, +-1 ms
        let locked: Vec<u64> = (0..200u64).map(|i| i * 3 * p + 10_000_000 + (i % 3) * 1_000_000).collect();
        let (r, rnd, n) = phase_lock(&locked, p, 60_000_000_000).unwrap();
        assert!(r > 0.95 && rnd < 0.3 && n == 200, "{r} {rnd} {n}");
        // spread: steps of 37 ms (no relation to 51.2)
        let spread: Vec<u64> = (0..200u64).map(|i| i * 37_000_000 + i * i * 13).collect();
        let (r, _, _) = phase_lock(&spread, p, 60_000_000_000).unwrap();
        assert!(r < 0.3, "{r}");
        assert_eq!(phase_lock(&[1, 2], p, 60_000_000_000), None);
        let t = phase_text(&locked).unwrap();
        assert!(t.starts_with("hitch arrival phase lock (60 s windows, 200 hitches): 25.6 ms beacon R=0.9") && t.contains(", 51.2 ms R=0.9"), "{t}");
        // locked to 25.6 ms (the default beacon): high at 25.6, not at 51.2 when the hitches fall on both halves
        let q = 25_600_000u64;
        let locked25: Vec<u64> = (0..200u64).map(|i| i * q + 5_000_000 + (i % 3) * 500_000).collect();
        let t = phase_text(&locked25).unwrap();
        assert!(t.contains("25.6 ms beacon R=0.9") && !t.contains("51.2 ms R=0.9"), "{t}");
    }

    #[test]
    fn filter_jumps_stay_inside() {
        let f = filter(7000);
        assert_eq!(f.len(), 20);
        for (i, ins) in f.iter().enumerate() {
            if ins.code & 0x07 == 0x05 {
                assert!(i + 1 + (ins.jt.max(ins.jf) as usize) < f.len(), "jump out at {i}");
            }
        }
        assert_eq!((f[18].code, f[18].k), (0x06, SNAP));
    }

    /// (measurement; `cargo test --release -- --ignored capture_cost --nocapture`) What the capture costs per packet:
    /// 100-byte writes on a loopback connection (each one a packet, seen twice on lo: out and in), timed without and
    /// with the ring on that port, and our sweep's own time per packet. The build machine's kernel, not the radio's.
    #[test]
    #[ignore]
    fn capture_cost() {
        use std::io::{Read, Write};
        let run = |capture: bool| -> (Duration, u64, u64, Duration) {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = l.local_addr().unwrap().port();
            let mut ring = capture.then(|| Ring::open(port, ifindex_of("127.0.0.1".parse().unwrap())).unwrap());
            let mut w = std::net::TcpStream::connect(l.local_addr().unwrap()).unwrap();
            w.set_nodelay(true).unwrap();
            let (mut r, _) = l.accept().unwrap();
            let reader = std::thread::spawn(move || {
                let mut b = [0u8; 65536];
                while r.read(&mut b).map_or(false, |n| n > 0) {}
            });
            let (mut got, mut sweep) = (0u64, Duration::ZERO);
            let t0 = std::time::Instant::now();
            for i in 0..100_000 {
                w.write_all(&[3u8; 100]).unwrap();
                // emptied often enough that the ring (512) never fills: at most ~100 packets between sweeps
                if i % 50 == 0 {
                    if let Some(rg) = ring.as_mut() {
                        let t = std::time::Instant::now();
                        rg.sweep(|_| got += 1);
                        sweep += t.elapsed();
                    }
                }
            }
            let el = t0.elapsed();
            drop(w);
            reader.join().unwrap();
            let mut lost = 0;
            if let Some(rg) = ring.as_mut() {
                let t = std::time::Instant::now();
                rg.sweep(|_| got += 1);
                sweep += t.elapsed();
                lost = rg.stats().1 as u64;
            }
            (el, got, lost, sweep)
        };
        // alternating, best of five each (the machine's other work only adds)
        let (mut off, mut on) = (Duration::MAX, (Duration::MAX, 0, 0, Duration::ZERO));
        for _ in 0..5 {
            off = off.min(run(false).0);
            let x = run(true);
            if x.0 < on.0 {
                on = x;
            }
        }
        let (on, got, lost, sweep) = on;
        println!("capture cost: 100000 writes in {:?} without, {:?} with the ring ({} packets captured, {} lost); {:.0} ns more per captured packet (kernel and ours), our sweep {:.0} ns per packet",
            off, on, got, lost, (on.as_nanos() as f64 - off.as_nanos() as f64) / got.max(1) as f64, sweep.as_nanos() as f64 / got.max(1) as f64);
    }

    /// The real kernel path on the loopback (needs CAP_NET_RAW: the build container is root): the ring sees a
    /// connection's packets both ways, the filter keeps other ports out.
    #[test]
    fn capture_on_loopback() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let lo = ifindex_of("127.0.0.1".parse().unwrap());
        assert!(lo > 0);
        let mut ring = match Ring::open(port, lo) {
            Ok(r) => r,
            Err(e) if e.raw_os_error() == Some(libc::EPERM) => return eprintln!("no CAP_NET_RAW here: skipped"),
            Err(e) => panic!("{e}"),
        };
        let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut o = std::net::TcpStream::connect(other.local_addr().unwrap()).unwrap();
        o.write_all(&[1; 100]).unwrap();
        let mut w = std::net::TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let (mut r, _) = l.accept().unwrap();
        w.write_all(&[2; 1000]).unwrap();
        let mut b = [0u8; 1000];
        r.read_exact(&mut b).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        let mut got = Vec::new();
        let t0 = std::time::Instant::now();
        ring.sweep(|p| got.push(p));
        let us = t0.elapsed().as_micros();
        assert!(got.iter().any(|p| p.len == 1000), "{got:?}");
        assert!(got.iter().all(|p| p.len == 1000 || p.len == 0), "only this connection: {got:?}");
        let now = now_real_ns();
        assert!(got.iter().all(|p| p.t_ns <= now && p.t_ns + 5_000_000_000 > now), "wall-clock times");
        let (n, d) = ring.stats();
        assert!(n as usize >= got.len() && d == 0, "{n} {d}");
        eprintln!("capture on lo: {} packets, swept in {us} us", got.len());
    }
}
