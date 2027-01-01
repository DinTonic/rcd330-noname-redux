//! The iPhone's video settings stream (type 130, "CarPlayVideo Settings"). It carries nothing we use, but the iPhone
//! drops the session when it is refused. The frames are the control channel's (`keys::Framed`) with this stream's own
//! keys; inside are packages with a 32-byte header: length (big-endian, all of it), 12-byte type, 4-byte command,
//! 8-byte sequence number. Every `sync` wants an empty `rply`.
use crate::translate::{keys, log, media, plain_ip};
use std::io::{Read, Write};
use std::net::{IpAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const HEAD: usize = 32;
const MAX_PACKAGE: usize = 1 << 20;
const ACCEPT_MAX: Duration = Duration::from_secs(30);

/// Listens for the stream; returns its port. `seed` is the stream SETUP's.
pub fn open(id: u64, ikm: &[u8], seed: u64, peer: IpAddr, alive: Arc<AtomicBool>) -> std::io::Result<u16> {
    let l = media::tcp_phone()?;
    let port = l.local_addr()?.port();
    l.set_nonblocking(true)?;
    let (output, input) = keys::stream_keys(ikm, seed);
    let mut chan = keys::Framed::new(&output, &input);
    crate::thr::spawn("video-set", move || {
        let t = Instant::now();
        let mut s = loop {
            match l.accept() {
                Ok((s, from)) if plain_ip(from.ip()) == peer => break s,
                Ok(_) => log(&format!("[{id}] video: a settings connection that is not the iPhone's: closed")),
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
            if !alive.load(Ordering::Relaxed) {
                return;
            }
            if t.elapsed() > ACCEPT_MAX {
                log(&format!("[{id}] video: the iPhone did not open the settings stream in {} s", ACCEPT_MAX.as_secs()));
                return;
            }
        };
        match serve(&mut s, &mut chan, &alive) {
            Ok(n) => log(&format!("[{id}] video: settings stream closed ({n} packages)")),
            Err(e) => log(&format!("[{id}] video: settings stream ended: {e}")),
        }
    });
    Ok(port)
}

fn serve(s: &mut TcpStream, chan: &mut keys::Framed, alive: &AtomicBool) -> Result<u64, String> {
    s.set_nonblocking(false).map_err(|e| e.to_string())?;
    let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(5)));
    let (mut raw, mut plain, mut n) = (Vec::new(), Vec::new(), 0);
    let mut tmp = [0u8; 8192];
    while alive.load(Ordering::Relaxed) {
        match s.read(&mut tmp) {
            Ok(0) => break,
            Ok(k) => raw.extend_from_slice(&tmp[..k]),
            Err(e) if media::is_timeout(&e) => continue,
            Err(e) => return Err(e.to_string()),
        }
        plain.extend(chan.decrypt(&mut raw).map_err(|_| "it does not decrypt with this stream's keys")?);
        while let Some((sync, len)) = package(&plain)? {
            n += 1;
            if let Some(seq) = sync {
                s.write_all(&chan.encrypt(&reply(seq))).map_err(|e| e.to_string())?;
            }
            plain.drain(..len);
        }
    }
    Ok(n)
}

/// The package at the front once it is whole: a sync's sequence number, and the length.
fn package(b: &[u8]) -> Result<Option<(Option<[u8; 8]>, usize)>, String> {
    if b.len() < HEAD {
        return Ok(None);
    }
    let len = u32::from_be_bytes(b[..4].try_into().unwrap()) as usize;
    if !(HEAD..=MAX_PACKAGE).contains(&len) {
        return Err("a package with a wrong length".into());
    }
    if b.len() < len {
        return Ok(None);
    }
    let sync = &b[4..8] == b"sync" && b[8..16] == [0; 8];
    Ok(Some((sync.then(|| b[20..28].try_into().unwrap()), len)))
}

fn reply(seq: [u8; 8]) -> [u8; HEAD] {
    let mut h = [0; HEAD];
    h[3] = HEAD as u8;
    h[4..8].copy_from_slice(b"rply");
    h[20..28].copy_from_slice(&seq);
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packages() {
        let mut p = reply([1, 2, 3, 4, 5, 6, 7, 8]).to_vec();
        p[4..8].copy_from_slice(b"sync");
        p[3] = 34;
        assert_eq!(package(&p), Ok(None));
        p.extend([0, 0, 9]);
        assert_eq!(package(&p), Ok(Some((Some([1, 2, 3, 4, 5, 6, 7, 8]), 34))));
        assert_eq!(package(&reply([0; 8])), Ok(Some((None, 32))));
        p[0] = 0xff;
        assert!(package(&p).is_err());
        assert!(package(&[0; 32]).is_err());
    }
}
