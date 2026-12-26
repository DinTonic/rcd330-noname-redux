//! Bluetooth pieces carplayd does not provide: remembered pairings, the last phone, and opening the
//! iAP2 link from the car. Reports from a comparable head-unit project say an iPhone waits for the
//! car to open iAP2 when the car made the Bluetooth connection. Based on mofman's wcp (https://github.com/mofman/vw-rcd330-desay-b-version-air, GPL-3.0); modified for the RCD 330 Noname.
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::mem::size_of;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::OpenOptionsExt;

const AF_BLUETOOTH: i32 = 31;
const BTPROTO_L2CAP: i32 = 0;
const BTPROTO_HCI: i32 = 1;
const BTPROTO_RFCOMM: i32 = 3;
const KEYS: &str = "/pss2/wcp/bt-keys";
const LAST_PHONE: &str = "/pss2/wcp/last-phone";
const OP_LOAD_LINK_KEYS: u16 = 0x000D;
const OP_REMOVE_KEY: u16 = 0x000E;
/// Mgmt Disconnect on the radio's 3.0 kernel (its mgmt.h: 0x000F, the body only the 6-byte address).
const OP_DISCONNECT: u16 = 0x000F;
const EV_CMD_COMPLETE: u16 = 0x0001;
const EV_CMD_STATUS: u16 = 0x0002;
const EV_NEW_LINK_KEY: u16 = 0x000A;
const KEY_SIZE: usize = 24;
const IAP2_UUID: [u8; 16] = [0, 0, 0, 0, 0xde, 0xca, 0xfa, 0xde, 0xde, 0xca, 0xde, 0xaf, 0xde, 0xca, 0xca, 0xff];
/// The phone-side iAP2 UUID (…decacafe; the accessory side is …decacaff). On the radio the iPhone answered a
/// search for the accessory UUID with an empty list (07000100050002350000), so look for this one first.
const IAP2_DEVICE_UUID: [u8; 16] = [0, 0, 0, 0, 0xde, 0xca, 0xfa, 0xde, 0xde, 0xca, 0xde, 0xaf, 0xde, 0xca, 0xca, 0xfe];

#[repr(C)]
#[derive(Clone, Copy)]
struct SockaddrRc { family: u16, bdaddr: [u8; 6], channel: u8 }
#[repr(C)]
struct SockaddrL2 { family: u16, psm: u16, bdaddr: [u8; 6], cid: u16, bdaddr_type: u8 }
#[repr(C)]
struct SockaddrHci { family: u16, dev: u16, channel: u16 }

fn log(m: &str) { println!("[bt] {m}"); }

pub fn private_write(path: &str, data: &[u8]) -> io::Result<()> {
    let tmp = format!("{path}.tmp");
    let mut f = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
    f.write_all(data)?;
    f.sync_all()?;
    fs::rename(tmp, path)?;
    // The rename itself onto the flash too (best effort: the file is in place already)
    let dir = std::path::Path::new(path).parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
    if let Ok(d) = File::open(dir) { let _ = d.sync_all(); }
    Ok(())
}

/// The stored link keys: a missing file is none; any other read error is an error (never "no keys").
fn read_keys_at(path: &str) -> io::Result<Vec<u8>> {
    match fs::read(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        r => r,
    }
}

/// The last key list read or written without error in this run: a later failed read merges into it instead
/// of into nothing (writing only the new phone's key after a failed read would lose every other phone).
static LAST_KEYS: std::sync::Mutex<Option<Vec<u8>>> = std::sync::Mutex::new(None);
fn note_keys(k: &[u8]) { *LAST_KEYS.lock().unwrap_or_else(|e| e.into_inner()) = Some(k.to_vec()); }

/// What a new key is merged into: the file as read, else the last good list of this run, else nothing to
/// merge into (None: the new key is not written; the kernel keeps it for this run).
pub fn merge_base(read: io::Result<Vec<u8>>, last_good: Option<Vec<u8>>) -> Option<Vec<u8>> {
    match read { Ok(k) => Some(k), Err(_) => last_good }
}

fn socket(kind: i32, proto: i32) -> io::Result<File> {
    let fd = unsafe { libc::socket(AF_BLUETOOTH, kind, proto) };
    if fd < 0 { return Err(io::Error::last_os_error()); }
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn connect_to<T>(s: &File, addr: &T) -> io::Result<()> {
    let r = unsafe { libc::connect(s.as_raw_fd(), addr as *const T as *const libc::sockaddr, size_of::<T>() as u32) };
    if r < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

pub fn peer_of(s: &File) -> Option<[u8; 6]> {
    let mut a: SockaddrRc = unsafe { std::mem::zeroed() };
    let mut n = size_of::<SockaddrRc>() as u32;
    let r = unsafe { libc::getpeername(s.as_raw_fd(), &mut a as *mut SockaddrRc as *mut libc::sockaddr, &mut n) };
    (r == 0).then_some(a.bdaddr)
}

pub fn save_phone(addr: [u8; 6]) {
    if let Err(e) = private_write(LAST_PHONE, &addr) { log(&format!("cannot save phone: {e}")); }
}

pub fn last_phone() -> Option<[u8; 6]> {
    fs::read(LAST_PHONE).ok()?.try_into().ok()
}

/// ServiceSearchAttribute request for the iAP2 UUID, asking for every attribute.
pub fn sdp_request() -> Vec<u8> { sdp_request_for(&IAP2_UUID) }

pub fn sdp_request_for(uuid: &[u8; 16]) -> Vec<u8> {
    let mut p = vec![0x35, 0x11, 0x1c];
    p.extend_from_slice(uuid);
    p.extend_from_slice(&[0x04, 0x00, 0x35, 0x05, 0x0a, 0x00, 0x00, 0xff, 0xff, 0x00]);
    let mut pdu = vec![0x06, 0x00, 0x01, 0, p.len() as u8];
    pdu.extend_from_slice(&p);
    pdu
}

/// The RFCOMM channel in an SDP reply: UUID16 0x0003 followed by a uint8.
pub fn rfcomm_channel(reply: &[u8]) -> Option<u8> {
    if reply.first() != Some(&0x07) { return None; }
    reply.windows(5).find(|w| w[..4] == [0x19, 0x00, 0x03, 0x08]).map(|w| w[4]).filter(|c| (1..=30).contains(c))
}

/// The phone's iAP2 RFCOMM channel as SDP last found it, one line per phone ("AABBCCDDEEFF <channel>", at most
/// eight), so the first call after a start can skip the SDP search (seen on the radio: the channel was the same every time).
const RFCOMM_CACHE: &str = "/pss2/wcp/rfcomm";
/// Phones whose remembered channel was already tried by this wcpd: every later call searches with SDP again, so a
/// channel that went stale (or now belongs to another service) costs one call per start at most.
static CACHE_TRIED: std::sync::Mutex<Vec<[u8; 6]>> = std::sync::Mutex::new(Vec::new());

fn addr_key(a: &[u8; 6]) -> String { a.iter().map(|b| format!("{b:02X}")).collect() }

/// The remembered channel of `addr` in a cache text.
pub fn cached_channel(text: &str, addr: &[u8; 6]) -> Option<u8> {
    let k = addr_key(addr);
    text.lines().find_map(|l| {
        let mut w = l.split_whitespace();
        (w.next()? == k).then(|| w.next()?.parse::<u8>().ok()).flatten()
    }).filter(|c| (1..=30).contains(c))
}

/// The cache text with `addr` on `channel` (the newest last, at most eight phones).
pub fn cache_with(text: &str, addr: &[u8; 6], channel: u8) -> String {
    let k = addr_key(addr);
    let mut lines: Vec<&str> = text.lines().filter(|l| l.split_whitespace().next().map_or(false, |w| w != k && w.len() == 12)).collect();
    let extra = lines.len().saturating_sub(7);
    lines.drain(..extra);
    let mut out: String = lines.iter().map(|l| format!("{l}\n")).collect();
    out.push_str(&format!("{k} {channel}\n"));
    out
}

fn remember_channel(addr: &[u8; 6], channel: u8) {
    let old = fs::read_to_string(RFCOMM_CACHE).unwrap_or_default();
    if cached_channel(&old, addr) == Some(channel) { return; }
    if let Err(e) = private_write(RFCOMM_CACHE, cache_with(&old, addr, channel).as_bytes()) {
        log(&format!("could not remember the RFCOMM channel: {e}"));
    }
}

fn rfcomm_open(addr: [u8; 6], channel: u8) -> io::Result<File> {
    let c = socket(libc::SOCK_STREAM, BTPROTO_RFCOMM)?;
    connect_to(&c, &SockaddrRc { family: AF_BLUETOOTH as u16, bdaddr: addr, channel })?;
    Ok(c)
}

/// Open RFCOMM to the phone's iAP2 service: on its remembered channel first (once per phone and wcpd start),
/// else (and on any failure there) found with SDP.
pub fn connect_phone(addr: [u8; 6]) -> io::Result<File> {
    let first = {
        let mut t = CACHE_TRIED.lock().unwrap_or_else(|e| e.into_inner());
        if t.contains(&addr) { false } else { t.push(addr); true }
    };
    if first {
        if let Some(ch) = cached_channel(&fs::read_to_string(RFCOMM_CACHE).unwrap_or_default(), &addr) {
            match rfcomm_open(addr, ch) {
                Ok(c) => { log(&format!("phone's iAP2 service on its remembered RFCOMM channel {ch} (no SDP search)")); return Ok(c); }
                Err(e) => log(&format!("remembered RFCOMM channel {ch} failed ({e}): searching with SDP")),
            }
        }
    }
    connect_phone_sdp(addr)
}

/// Find the phone's iAP2 service and open RFCOMM to it.
fn connect_phone_sdp(addr: [u8; 6]) -> io::Result<File> {
    let mut s = socket(libc::SOCK_SEQPACKET, BTPROTO_L2CAP)?;
    let timeout = libc::timeval { tv_sec: 8, tv_usec: 0 };
    unsafe { libc::setsockopt(s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_RCVTIMEO, &timeout as *const _ as *const libc::c_void, size_of::<libc::timeval>() as u32) };
    connect_to(&s, &SockaddrL2 { family: AF_BLUETOOTH as u16, psm: 1, bdaddr: addr, cid: 0, bdaddr_type: 0 })?;
    let mut b = [0u8; 1024];
    let mut channel = None;
    let mut replies = Vec::new();
    for (i, uuid) in [IAP2_DEVICE_UUID, IAP2_UUID].iter().enumerate() {
        let mut req = sdp_request_for(uuid);
        req[2] = i as u8 + 1; // transaction ID
        s.write_all(&req)?;
        let n = s.read(&mut b)?;
        replies.push(crate::control::hex(&b[..n.min(96)]));
        channel = rfcomm_channel(&b[..n]);
        if channel.is_some() { break; }
    }
    drop(s);
    // The radio has needed a manual Bluetooth connect each start: keep the phone's replies to see why.
    let channel = channel.ok_or_else(|| {
        io::Error::other(format!("phone has no iAP2 service record (replies {})", replies.join(" / ")))
    })?;
    log(&format!("phone's iAP2 service is on RFCOMM channel {channel}"));
    let c = rfcomm_open(addr, channel)?;
    remember_channel(&addr, channel);
    Ok(c)
}

fn mgmt_socket() -> io::Result<File> {
    let s = socket(libc::SOCK_RAW, BTPROTO_HCI)?;
    let a = SockaddrHci { family: AF_BLUETOOTH as u16, dev: 0xffff, channel: 1 }; // HCI_CHANNEL_CONTROL on 3.0
    let r = unsafe { libc::bind(s.as_raw_fd(), &a as *const SockaddrHci as *const libc::sockaddr, size_of::<SockaddrHci>() as u32) };
    if r < 0 { return Err(io::Error::last_os_error()); }
    Ok(s)
}

pub fn load_keys_command(index: u16, keys: &[u8]) -> Vec<u8> {
    let usable = keys.len() - keys.len() % KEY_SIZE;
    let mut c = OP_LOAD_LINK_KEYS.to_le_bytes().to_vec();
    c.extend_from_slice(&index.to_le_bytes());
    c.extend_from_slice(&((3 + usable) as u16).to_le_bytes());
    c.push(0);
    c.extend_from_slice(&((usable / KEY_SIZE) as u16).to_le_bytes());
    c.extend_from_slice(&keys[..usable]);
    c
}

/// Replace any stored key for the same phone, keeping at most eight phones.
pub fn merge_key(keys: &[u8], new: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = keys.chunks_exact(KEY_SIZE).filter(|k| k[..6] != new[..6]).flatten().copied().collect();
    out.extend_from_slice(new);
    let extra = out.len().saturating_sub(8 * KEY_SIZE);
    out.drain(..extra);
    out
}

/// The stored keys without this phone's.
pub fn drop_key(keys: &[u8], addr: &[u8; 6]) -> Vec<u8> {
    keys.chunks_exact(KEY_SIZE).filter(|k| k[..6] != addr[..]).flatten().copied().collect()
}

/// mgmt Remove Key: forget the key and drop the link if it is up.
pub fn unpair_command(index: u16, addr: &[u8; 6]) -> Vec<u8> {
    let mut c = OP_REMOVE_KEY.to_le_bytes().to_vec();
    c.extend_from_slice(&index.to_le_bytes());
    c.extend_from_slice(&7u16.to_le_bytes());
    c.extend_from_slice(addr);
    c.push(1); // disconnect
    c
}

/// Mgmt Disconnect: drop the Bluetooth connection (ACL) to `addr`, reason "remote user terminated".
pub fn disconnect_command(index: u16, addr: &[u8; 6]) -> Vec<u8> {
    let mut c = OP_DISCONNECT.to_le_bytes().to_vec();
    c.extend_from_slice(&index.to_le_bytes());
    c.extend_from_slice(&6u16.to_le_bytes());
    c.extend_from_slice(addr);
    c
}

/// What the kernel answered to our Disconnect, from one mgmt packet: None = not that answer.
pub fn disconnect_answer(b: &[u8], index: u16) -> Option<Result<(), u8>> {
    if b.len() < 6 || u16::from_le_bytes([b[2], b[3]]) != index {
        return None;
    }
    match u16::from_le_bytes([b[0], b[1]]) {
        EV_CMD_COMPLETE if b.len() >= 8 && u16::from_le_bytes([b[6], b[7]]) == OP_DISCONNECT => Some(Ok(())),
        EV_CMD_STATUS if b.len() >= 9 && u16::from_le_bytes([b[7], b[8]]) == OP_DISCONNECT => Some(if b[6] == 0 { Ok(()) } else { Err(b[6]) }),
        _ => None,
    }
}

/// (wcp-btdrop) Drop the Bluetooth connection to a phone; the adapter stays up (page scan on, so the phone can
/// come back, and our own calls can open it again). Waits up to 3 s for the kernel's answer; returns it in words.
pub fn disconnect(index: u16, addr: &[u8; 6]) -> String {
    let mut s = match mgmt_socket() {
        Ok(s) => s,
        Err(e) => return format!("no mgmt socket: {e}"),
    };
    let timeout = libc::timeval { tv_sec: 1, tv_usec: 0 };
    unsafe { libc::setsockopt(s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_RCVTIMEO, &timeout as *const _ as *const libc::c_void, size_of::<libc::timeval>() as u32) };
    if let Err(e) = s.write_all(&disconnect_command(index, addr)) {
        return format!("not sent: {e}");
    }
    let t = std::time::Instant::now();
    let mut b = [0u8; 512];
    while t.elapsed() < std::time::Duration::from_secs(3) {
        match s.read(&mut b) {
            Ok(n) => match disconnect_answer(&b[..n], index) {
                Some(Ok(())) => return format!("dropped ({} ms)", t.elapsed().as_millis()),
                // errno values as the 3.0 kernel's cmd_status sends them
                Some(Err(e)) if i32::from(e) == libc::ENOTCONN => return "no connection left (already dropped)".into(),
                Some(Err(e)) => return format!("refused: {}", io::Error::from_raw_os_error(i32::from(e))),
                None => {}
            },
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted) => {}
            Err(e) => return format!("no answer: {e}"),
        }
    }
    "sent, no answer within 3 s".into()
}

/// Forget a phone's pairing: in the saved keys, the kernel's copy and the last-phone note.
pub fn forget(index: u16, addr: &[u8; 6]) {
    let keys = fs::read(KEYS).unwrap_or_default();
    let left = drop_key(&keys, addr);
    if left.len() != keys.len() {
        match private_write(KEYS, &left) {
            Ok(()) => { note_keys(&left); log("removed pairing") }
            Err(e) => log(&format!("cannot remove pairing: {e}")),
        }
    }
    if last_phone().as_ref() == Some(addr) { let _ = fs::remove_file(LAST_PHONE); }
    match mgmt_socket().and_then(|mut s| s.write_all(&unpair_command(index, addr))) {
        Ok(()) => log("unpaired in the kernel"),
        Err(e) => log(&format!("cannot unpair in the kernel: {e}")),
    }
}

/// Forget while wcpd is not running (run.sh, `wcpd --forget-files <dir> <addr>`: wireless off, the screen's
/// Forget). The same file changes as `forget` + ui.rs `forget`: the phone's link key out of bt-keys, its line out of
/// phones, last-phone gone if it is that phone. Nothing is written unless both lists were read without error (a
/// missing file counts as empty). The adapter is off then: wcpd's next start loads the keys from the file.
pub fn forget_files(dir: &str, addr: &[u8; 6]) -> Result<String, String> {
    let (kp, pp, lp) = (format!("{dir}/bt-keys"), format!("{dir}/phones"), format!("{dir}/last-phone"));
    let keys = read_keys_at(&kp).map_err(|e| format!("cannot read bt-keys: {e}; nothing changed"))?;
    let mut reg = crate::phones::Registry::try_load_from(&pp).map_err(|e| format!("cannot read phones: {e}; nothing changed"))?;
    let left = drop_key(&keys, addr);
    let (had_key, had_entry) = (left.len() != keys.len(), reg.remove(addr));
    if had_key { private_write(&kp, &left).map_err(|e| format!("cannot write bt-keys: {e}"))?; }
    if had_entry { reg.save_to(&pp).map_err(|e| format!("cannot write phones: {e}"))?; }
    let last = fs::read(&lp).ok().and_then(|b| <[u8; 6]>::try_from(b).ok()).as_ref() == Some(addr);
    if last { fs::remove_file(&lp).map_err(|e| format!("cannot remove last-phone: {e}"))?; }
    Ok(format!("pairing {}, list entry {}, last phone {}; {} phone(s) left",
        if had_key { "removed" } else { "not there" }, if had_entry { "removed" } else { "not there" },
        if last { "cleared" } else { "another or none" }, left.len() / KEY_SIZE))
}

/// Phones with a stored pairing.
pub fn paired_phones() -> Vec<[u8; 6]> {
    fs::read(KEYS).unwrap_or_default().chunks_exact(KEY_SIZE).filter_map(|k| k[..6].try_into().ok()).collect()
}

/// Restore pairings, then keep saving new ones. Without this a phone must pair again every boot.
/// `on_new` hears each newly paired phone.
pub fn keep_link_keys(index: u16, on_new: impl Fn([u8; 6]) + Send + 'static) -> io::Result<()> {
    let mut s = mgmt_socket()?;
    let keys = match read_keys_at(KEYS) {
        Ok(k) => { note_keys(&k); k }
        Err(e) => { log(&format!("cannot read {KEYS}: {e}; no pairings restored")); Vec::new() }
    };
    s.write_all(&load_keys_command(index, &keys))?;
    log(&format!("restored {} paired phone(s)", keys.len() / KEY_SIZE));
    crate::thr::spawn("btkeys", move || {
        let mut b = [0u8; 512];
        while let Ok(n) = s.read(&mut b) {
            if n >= 6 + 1 + KEY_SIZE && u16::from_le_bytes([b[0], b[1]]) == EV_NEW_LINK_KEY && u16::from_le_bytes([b[2], b[3]]) == index {
                // From the file, not memory: a phone may have been forgotten since (forget). A failed read
                // merges into the last good list of this run, never into nothing.
                let read = read_keys_at(KEYS);
                if let Err(e) = &read { log(&format!("cannot read {KEYS}: {e}")); }
                let last = LAST_KEYS.lock().unwrap_or_else(|e| e.into_inner()).clone();
                match merge_base(read, last) {
                    Some(base) => {
                        let keys = merge_key(&base, &b[7..7 + KEY_SIZE]);
                        match private_write(KEYS, &keys) {
                            Ok(()) => { note_keys(&keys); log("saved pairing") }
                            Err(e) => log(&format!("cannot save pairing: {e}")),
                        }
                    }
                    None => log("pairing not saved: the stored list could not be read (kept by the adapter for this run)"),
                }
                if let Ok(a) = b[7..13].try_into() { on_new(a); }
            }
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sdp_request_lengths_are_consistent() {
        let r = sdp_request();
        assert_eq!(r[0], 6);
        assert_eq!(r[4] as usize, r.len() - 5);
        assert_eq!(&r[8..24], &IAP2_UUID);
    }
    #[test]
    fn finds_channel_in_reply() {
        let r = [7, 0, 1, 0, 9, 0x35, 5, 0x19, 0, 3, 8, 12, 0];
        assert_eq!(rfcomm_channel(&r), Some(12));
        assert_eq!(rfcomm_channel(&[1, 0, 1]), None);
    }

    #[test]
    fn rfcomm_cache() {
        let a = [1, 2, 3, 4, 5, 6];
        let b = [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF];
        assert_eq!(cached_channel("", &a), None);
        let t = cache_with("", &a, 1);
        assert_eq!(t, "010203040506 1\n");
        assert_eq!(cached_channel(&t, &a), Some(1));
        let t = cache_with(&t, &b, 12);
        assert_eq!(cached_channel(&t, &b), Some(12));
        let t = cache_with(&t, &a, 3);
        assert_eq!(cached_channel(&t, &a), Some(3));
        assert_eq!(t.lines().count(), 2);
        assert_eq!(cached_channel("010203040506 0\nAABBCCDDEEFF x\n", &a), None);
        assert_eq!(cached_channel("010203040506 31\n", &a), None);
        let mut many = String::new();
        for i in 0..12u8 { many = cache_with(&many, &[i, 0, 0, 0, 0, 0], 1); }
        assert_eq!(many.lines().count(), 8);
        assert_eq!(cached_channel(&many, &[11, 0, 0, 0, 0, 0]), Some(1));
        assert_eq!(cached_channel(&many, &[0, 0, 0, 0, 0, 0]), None);
    }
    #[test]
    fn link_keys_are_replaced_and_limited() {
        let k = |a: u8, v: u8| { let mut x = vec![v; KEY_SIZE]; x[..6].fill(a); x };
        let mut s = merge_key(&k(1, 1), &k(2, 2));
        s = merge_key(&s, &k(1, 3));
        assert_eq!(s.len(), 2 * KEY_SIZE);
        assert_eq!(s[KEY_SIZE + 6], 3);
        for i in 3..20 { s = merge_key(&s, &k(i, i)); }
        assert_eq!(s.len(), 8 * KEY_SIZE);
    }
    #[test]
    fn forgotten_key_is_dropped() {
        let k = |a: u8| { let mut x = vec![a; KEY_SIZE]; x[..6].fill(a); x };
        let s = [k(1), k(2), k(3)].concat();
        let left = drop_key(&s, &[2; 6]);
        assert_eq!(left, [k(1), k(3)].concat());
        assert_eq!(drop_key(&left, &[9; 6]), left);
    }
    #[test]
    fn unpair_command_layout() {
        let c = unpair_command(0, &[1, 2, 3, 4, 5, 6]);
        assert_eq!(&c[..2], &[0x0e, 0]);
        assert_eq!(u16::from_le_bytes([c[4], c[5]]), 7);
        assert_eq!(&c[6..], &[1, 2, 3, 4, 5, 6, 1]);
    }
    #[test]
    fn disconnect_command_and_answers() {
        let c = disconnect_command(0, &[1, 2, 3, 4, 5, 6]);
        assert_eq!(c, [0x0f, 0, 0, 0, 6, 0, 1, 2, 3, 4, 5, 6]);
        // cmd complete for 0x000F (+ the address), cmd status ENOTCONN, another command's answer, another adapter
        assert_eq!(disconnect_answer(&[1, 0, 0, 0, 8, 0, 0x0f, 0, 1, 2, 3, 4, 5, 6], 0), Some(Ok(())));
        assert_eq!(disconnect_answer(&[2, 0, 0, 0, 3, 0, libc::ENOTCONN as u8, 0x0f, 0], 0), Some(Err(libc::ENOTCONN as u8)));
        assert_eq!(disconnect_answer(&[2, 0, 0, 0, 3, 0, 0, 0x0f, 0], 0), Some(Ok(())));
        assert_eq!(disconnect_answer(&[1, 0, 0, 0, 2, 0, 0x0d, 0], 0), None);
        assert_eq!(disconnect_answer(&[1, 0, 1, 0, 2, 0, 0x0f, 0], 0), None);
        assert_eq!(disconnect_answer(&[1, 0], 0), None);
    }
    /// A failed read merges a new key into this run's last good list, or writes nothing
    #[test]
    fn a_failed_key_read_never_drops_other_phones() {
        let k = |a: u8| { let mut x = vec![a; KEY_SIZE]; x[..6].fill(a); x };
        let err = || Err(io::Error::new(io::ErrorKind::Other, "I/O error"));
        assert_eq!(merge_base(Ok(k(1)), None), Some(k(1)));
        assert_eq!(merge_base(Ok(Vec::new()), Some(k(1))), Some(Vec::new()), "a good read wins (a phone may have been forgotten)");
        assert_eq!(merge_base(err(), Some([k(1), k(2)].concat())), Some([k(1), k(2)].concat()));
        assert_eq!(merge_base(err(), None), None);
        let s = merge_key(&merge_base(err(), Some([k(1), k(2)].concat())).unwrap(), &k(3));
        assert_eq!(s, [k(1), k(2), k(3)].concat());
    }
    /// Run.sh's Forget while wcpd is off: the same three files; nothing written after a failed read
    #[test]
    fn forget_files_as_run_sh_does_it() {
        let k = |a: u8| { let mut x = vec![a; KEY_SIZE]; x[..6].fill(a); x };
        let d = std::env::temp_dir().join(format!("wcp-forget-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let ds = d.to_str().unwrap();
        fs::write(d.join("bt-keys"), [k(1), k(2)].concat()).unwrap();
        fs::write(d.join("phones"), "02:02:02:02:02:02\t5\t-\tTwo\n01:01:01:01:01:01\t4\t-\tOne\n").unwrap();
        fs::write(d.join("last-phone"), [2u8; 6]).unwrap();
        fs::write(d.join("paired-iphones"), "id1 ab\n").unwrap();
        let r = forget_files(ds, &[2; 6]).unwrap();
        assert!(r.starts_with("pairing removed, list entry removed, last phone cleared; 1 phone(s) left"), "{r}");
        assert_eq!(fs::read(d.join("bt-keys")).unwrap(), k(1));
        assert_eq!(fs::read_to_string(d.join("phones")).unwrap(), "01:01:01:01:01:01\t4\t-\tOne\n");
        assert!(!d.join("last-phone").exists());
        assert_eq!(fs::read_to_string(d.join("paired-iphones")).unwrap(), "id1 ab\n", "the AirPlay side stays, as wcpd's own Forget");
        // again: nothing there any more, nothing written
        assert!(forget_files(ds, &[2; 6]).unwrap().starts_with("pairing not there, list entry not there"));
        // bt-keys unreadable (a folder in its place): nothing changed at all
        fs::remove_file(d.join("bt-keys")).unwrap();
        fs::create_dir(d.join("bt-keys")).unwrap();
        assert!(forget_files(ds, &[1; 6]).unwrap_err().starts_with("cannot read bt-keys"));
        assert_eq!(fs::read_to_string(d.join("phones")).unwrap(), "01:01:01:01:01:01\t4\t-\tOne\n");
        let _ = fs::remove_dir_all(&d);
    }
    #[test]
    fn load_command_header() {
        let c = load_keys_command(0, &[0; KEY_SIZE]);
        assert_eq!(&c[..2], &[0x0d, 0]);
        assert_eq!(u16::from_le_bytes([c[4], c[5]]) as usize, 3 + KEY_SIZE);
        assert_eq!(&c[7..9], &[1, 0]);
    }
}
