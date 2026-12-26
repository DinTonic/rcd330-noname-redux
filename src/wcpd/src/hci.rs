//! Adapter bring-up without BlueZ tools: the radio has no hciconfig.
use std::fs::File;
use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd};

const AF_BLUETOOTH: i32 = 31;
const BTPROTO_HCI: i32 = 1;
const HCIDEVUP: u32 = 0x400448c9; // _IOW('H', 201, int)
const HCIDEVDOWN: u32 = 0x400448ca; // _IOW('H', 202, int)
const HCIGETDEVINFO: u32 = 0x800448d3; // _IOR('H', 211, int)
/// Audio/Video hands-free: the class a CarPlay accessory presents.
const CLASS_OF_DEVICE: u32 = 0x200408;

#[repr(C)]
struct SockaddrHci { family: u16, dev: u16, channel: u16 }

fn socket() -> io::Result<File> {
    let fd = unsafe { libc::socket(AF_BLUETOOTH, libc::SOCK_RAW, BTPROTO_HCI) };
    if fd < 0 { return Err(io::Error::last_os_error()); }
    Ok(unsafe { File::from_raw_fd(fd) })
}

/// Send one HCI command on the raw channel.
fn command(index: u16, opcode: u16, params: &[u8]) -> io::Result<()> {
    let mut s = socket()?;
    let a = SockaddrHci { family: AF_BLUETOOTH as u16, dev: index, channel: 0 };
    let r = unsafe { libc::bind(s.as_raw_fd(), &a as *const _ as *const libc::sockaddr, std::mem::size_of::<SockaddrHci>() as u32) };
    if r < 0 { return Err(io::Error::last_os_error()); }
    s.write_all(&frame(opcode, params))?;
    std::thread::sleep(std::time::Duration::from_millis(100));
    Ok(())
}

pub fn frame(opcode: u16, params: &[u8]) -> Vec<u8> {
    let mut p = vec![0x01, opcode as u8, (opcode >> 8) as u8, params.len() as u8];
    p.extend_from_slice(params);
    p
}

/// Down, then up: after a firmware download the kernel has to configure the adapter again.
/// HCIDEVUP interrupted (EINTR) is tried again quietly (`UP_EINTR_WAITS`), with one short note: on the radio,
/// every start: the first try right after the firmware load came back EINTR with no signal pending, the next try fine.
/// Still interrupted after those (or any other error): returned, and main.rs's loud retry takes over as before.
pub fn up(index: u16) -> io::Result<()> {
    let stop = || crate::sigdiag::LAST_STOP_SIGNO.load(std::sync::atomic::Ordering::SeqCst) != 0;
    let (r, n) = retry_interrupted(|| up_once(index), &UP_EINTR_WAITS, stop);
    if n > 0 {
        println!("[wcpd] Bluetooth bring-up: HCIDEVUP interrupted (EINTR) {n}x, tried again quietly: {}", match &r {
            Ok(()) => "up".to_string(),
            Err(e) => format!("still {e}"),
        });
    }
    r
}

/// Waits before each quiet retry of an interrupted HCIDEVUP: the first at once; ~150 ms in all (the radio's try 2,
/// which always worked, came ~120 ms after the interrupted one).
pub const UP_EINTR_WAITS: [std::time::Duration; 3] =
    [std::time::Duration::ZERO, std::time::Duration::from_millis(50), std::time::Duration::from_millis(100)];

/// `f` again while it is interrupted (EINTR), after each wait in `waits`, unless `stop()`: its last result, and how
/// many times it was interrupted and tried again.
pub fn retry_interrupted(mut f: impl FnMut() -> io::Result<()>, waits: &[std::time::Duration], stop: impl Fn() -> bool) -> (io::Result<()>, u32) {
    let mut n = 0usize;
    loop {
        match f() {
            Err(e) if e.kind() == io::ErrorKind::Interrupted && n < waits.len() && !stop() => {
                std::thread::sleep(waits[n]);
                n += 1;
            }
            r => return (r, n as u32),
        }
    }
}

fn up_once(index: u16) -> io::Result<()> {
    let s = socket()?;
    unsafe { libc::ioctl(s.as_raw_fd(), HCIDEVDOWN as _, index as libc::c_int) };
    let r = unsafe { libc::ioctl(s.as_raw_fd(), HCIDEVUP as _, index as libc::c_int) };
    let e = io::Error::last_os_error();
    if r < 0 && e.raw_os_error() != Some(libc::EALREADY) { return Err(e); }
    Ok(())
}

/// Switch the adapter off (no scans, no links) until the next `up`.
pub fn down(index: u16) -> io::Result<()> {
    let s = socket()?;
    let r = unsafe { libc::ioctl(s.as_raw_fd(), HCIDEVDOWN as _, index as libc::c_int) };
    if r < 0 { return Err(io::Error::last_os_error()); }
    Ok(())
}

/// Page scan always (known phones can connect), inquiry scan only while pairing.
pub fn scan(index: u16, discoverable: bool) -> io::Result<()> {
    scan_mode(index, if discoverable { 3 } else { 2 })
}

/// Write Scan Enable as it is: 0 no scans, 2 page scan only, 3 page and inquiry scan.
pub fn scan_mode(index: u16, mode: u8) -> io::Result<()> {
    command(index, 0x0c1a, &[mode])
}

/// The scans the adapter has now, as the kernel noted them from the controller's answer to Write Scan Enable
/// (struct hci_dev_info: flags at byte 16, HCI_PSCAN bit 3, HCI_ISCAN bit 4), in Write Scan Enable's numbers:
/// 0 none, 1 inquiry only, 2 page only, 3 both.
pub fn scan_flags(index: u16) -> io::Result<u8> {
    let s = socket()?;
    let mut di = [0u8; 128]; // struct hci_dev_info is 92 bytes on 32-bit ARM
    di[..2].copy_from_slice(&index.to_ne_bytes());
    // SAFETY: the kernel writes at most sizeof(struct hci_dev_info) bytes into di
    let r = unsafe { libc::ioctl(s.as_raw_fd(), HCIGETDEVINFO as _, di.as_mut_ptr()) };
    if r < 0 { return Err(io::Error::last_os_error()); }
    Ok(scan_bits(u32::from_ne_bytes([di[16], di[17], di[18], di[19]])))
}

pub fn scan_bits(flags: u32) -> u8 {
    (if flags & (1 << 3) != 0 { 2 } else { 0 }) | (if flags & (1 << 4) != 0 { 1 } else { 0 })
}

/// Name, class of device and the inquiry response with the two UUIDs an iPhone looks for.
pub fn advertise(index: u16, name: &str, eir: &[u8]) -> io::Result<()> {
    let mut n = [0u8; 248];
    let len = name.len().min(247);
    n[..len].copy_from_slice(&name.as_bytes()[..len]);
    command(index, 0x0c13, &n)?;
    command(index, 0x0c24, &CLASS_OF_DEVICE.to_le_bytes()[..3])?;
    let mut e = [0u8; 241]; // FEC byte, then 240 bytes of data
    let len = eir.len().min(240);
    e[1..1 + len].copy_from_slice(&eir[..len]);
    command(index, 0x0c52, &e)
}

/// A rename while running: Write Local Name and Write Extended Inquiry Response only (no class, no scan mode,
/// nothing that touches a link or the pairing keys; allowed with a connection up). The name is cut on a whole UTF-8
/// character (carname.rs keeps it at 40 bytes anyway).
pub fn set_name(index: u16, name: &str, eir: &[u8]) -> io::Result<()> {
    let mut n = [0u8; 248];
    let mut len = name.len().min(247);
    while !name.is_char_boundary(len) { len -= 1; }
    n[..len].copy_from_slice(&name.as_bytes()[..len]);
    command(index, 0x0c13, &n)?;
    let mut e = [0u8; 241]; // FEC byte, then 240 bytes of data
    let len = eir.len().min(240);
    e[1..1 + len].copy_from_slice(&eir[..len]);
    command(index, 0x0c52, &e)
}

/// The phone's Bluetooth name: an HCI Remote Name Request on our own raw socket, the answer (Remote Name
/// Request Complete) read from it, at most `wait`. On the radio `hcitool name` returned nothing (not known why); this is
/// the same request without the tool. Not tried on the real radio yet.
pub fn remote_name(index: u16, addr: &[u8; 6], wait: std::time::Duration) -> io::Result<String> {
    use std::io::Read;
    let mut s = socket()?;
    let a = SockaddrHci { family: AF_BLUETOOTH as u16, dev: index, channel: 0 };
    let r = unsafe { libc::bind(s.as_raw_fd(), &a as *const _ as *const libc::sockaddr, std::mem::size_of::<SockaddrHci>() as u32) };
    if r < 0 { return Err(io::Error::last_os_error()); }
    // only HCI events: Remote Name Request Complete (0x07) and Command Status (0x0f)
    #[repr(C)]
    struct Filter { type_mask: u32, event_mask: [u32; 2], opcode: u16 }
    let f = Filter { type_mask: 1 << 4, event_mask: [(1 << 0x07) | (1 << 0x0f), 0], opcode: 0 };
    const SOL_HCI: i32 = 0;
    const HCI_FILTER: i32 = 2;
    let r = unsafe { libc::setsockopt(s.as_raw_fd(), SOL_HCI, HCI_FILTER, &f as *const _ as *const libc::c_void, std::mem::size_of::<Filter>() as u32) };
    if r < 0 { return Err(io::Error::last_os_error()); }
    let tv = libc::timeval { tv_sec: 1, tv_usec: 0 };
    unsafe { libc::setsockopt(s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_RCVTIMEO, &tv as *const _ as *const libc::c_void, std::mem::size_of::<libc::timeval>() as u32) };
    s.write_all(&remote_name_command(addr))?;
    let t = std::time::Instant::now();
    let mut b = [0u8; 300];
    while t.elapsed() < wait {
        let n = match s.read(&mut b) {
            Ok(n) => n,
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted) => continue,
            Err(e) => return Err(e),
        };
        match parse_remote_name(&b[..n], addr) {
            Some(Ok(name)) => return Ok(name),
            Some(Err(st)) => return Err(io::Error::other(format!("HCI status 0x{st:02x}"))),
            None => {}
        }
    }
    Err(io::Error::new(io::ErrorKind::TimedOut, "no answer"))
}

/// HCI_Remote_Name_Request (0x0419): the address (bdaddr order), page scan repetition mode R2, reserved, no clock offset.
pub fn remote_name_command(addr: &[u8; 6]) -> Vec<u8> {
    let mut p = addr.to_vec();
    p.extend_from_slice(&[0x02, 0x00, 0x00, 0x00]);
    frame(0x0419, &p)
}

/// One event packet from the raw socket: the name for `addr` (Remote Name Request Complete), a refusal of our
/// request (Command Status with an error, or the complete event with one), or None (something else).
pub fn parse_remote_name(p: &[u8], addr: &[u8; 6]) -> Option<Result<String, u8>> {
    if p.len() < 3 || p[0] != 0x04 { return None; }
    let (ev, body) = (p[1], &p[3..]);
    match ev {
        0x0f if body.len() >= 4 && u16::from_le_bytes([body[2], body[3]]) == 0x0419 && body[0] != 0 => Some(Err(body[0])),
        0x07 if body.len() >= 7 && &body[1..7] == addr => {
            if body[0] != 0 { return Some(Err(body[0])); }
            let n = &body[7..];
            let end = n.iter().position(|&c| c == 0).unwrap_or(n.len());
            Some(Ok(String::from_utf8_lossy(&n[..end]).into_owned()))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scan_bits_for_each_state() {
        assert_eq!(scan_bits(0), 0);
        assert_eq!(scan_bits(1 | 1 << 2 | 1 << 3), 2);
        assert_eq!(scan_bits(1 << 3 | 1 << 4), 3);
        assert_eq!(scan_bits(1 << 4), 1);
    }
    use std::time::Duration;

    fn eintr() -> io::Error {
        io::Error::from_raw_os_error(libc::EINTR)
    }

    /// EINTR is tried again quietly, at most once per wait; other errors and a stop end it at once.
    #[test]
    fn interrupted_bring_up_is_tried_again() {
        let waits = [Duration::ZERO; 3];
        let mut calls = 0;
        let (r, n) = retry_interrupted(|| { calls += 1; if calls == 1 { Err(eintr()) } else { Ok(()) } }, &waits, || false);
        assert!(r.is_ok());
        assert_eq!((n, calls), (1, 2), "the car's case: once interrupted, then up");
        let mut calls = 0;
        let (r, n) = retry_interrupted(|| { calls += 1; Err(eintr()) }, &waits, || false);
        assert_eq!(r.unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!((n, calls), (3, 4), "then the loud retry in main.rs takes over");
        let mut calls = 0;
        let (r, n) = retry_interrupted(|| { calls += 1; Err(io::Error::from_raw_os_error(libc::ENODEV)) }, &waits, || false);
        assert_eq!(r.unwrap_err().raw_os_error(), Some(libc::ENODEV));
        assert_eq!((n, calls), (0, 1), "a real failure is not retried here");
        let mut calls = 0;
        let (r, n) = retry_interrupted(|| { calls += 1; Err(eintr()) }, &waits, || true);
        assert!(r.is_err());
        assert_eq!((n, calls), (0, 1), "not while wcpd is stopping");
        assert_eq!(UP_EINTR_WAITS.iter().sum::<Duration>(), Duration::from_millis(150));
        assert_eq!(UP_EINTR_WAITS[0], Duration::ZERO);
    }

    #[test]
    fn remote_name_packets() {
        let a = [1, 2, 3, 4, 5, 6];
        assert_eq!(remote_name_command(&a), vec![0x01, 0x19, 0x04, 10, 1, 2, 3, 4, 5, 6, 2, 0, 0, 0]);
        let mut ev = vec![0x04, 0x07, 255, 0x00, 1, 2, 3, 4, 5, 6];
        ev.extend_from_slice("Test\u{2019}s Iphone".as_bytes());
        ev.resize(3 + 255, 0);
        assert_eq!(parse_remote_name(&ev, &a), Some(Ok("Test\u{2019}s Iphone".to_string())));
        assert_eq!(parse_remote_name(&ev, &[9; 6]), None, "another phone's answer");
        assert_eq!(parse_remote_name(&[0x04, 0x0f, 4, 0x0c, 1, 0x19, 0x04], &a), Some(Err(0x0c)));
        assert_eq!(parse_remote_name(&[0x04, 0x0f, 4, 0x00, 1, 0x19, 0x04], &a), None, "accepted: wait for the answer");
        assert_eq!(parse_remote_name(&[0x04, 0x07, 7, 0x04, 1, 2, 3, 4, 5, 6], &a), Some(Err(0x04)), "page timeout");
    }
}
