//! A TLS 1.3 client (RFC 8446) for one peer: the video proxy on the iPhone. The two share a key, so there are no
//! certificates here, and this must never be used for a web site: it proves only that the peer has the key.
//! One cipher suite, TLS_AES_256_GCM_SHA384: the proxy accepts the key only with SHA-384 (found by the Desay mod).
use aes::cipher::{BlockEncrypt, KeyInit, StreamCipher};
use hkdf::Hkdf;
use sha2::{Digest, Sha384};
use std::io::{Error, ErrorKind, Read, Result, Write};

const HASH: usize = 48;
const SUITE: [u8; 2] = [0x13, 0x02];
const MAX_PLAIN: usize = 16384;
/// Handshake messages with a shared key are small.
const MAX_HANDSHAKE: usize = 16384;
/// Records without any data in a row (a peer that only sends those would keep us busy for ever).
const MAX_EMPTY: u32 = 64;

const ALERT: u8 = 21;
const HANDSHAKE: u8 = 22;
const DATA: u8 = 23;

fn bad(m: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidData, m.into())
}

// ---------- AES-256-GCM (NIST SP 800-38D) ----------

struct Gcm {
    key: aes::Aes256,
    /// n * H for every 4-bit n
    table: [u128; 16],
    iv: [u8; 12],
    seq: u64,
}

/// What the four bits shifted out of a GHASH product add back at its top.
const REDUCE: [u16; 16] = [0x0000, 0x1c20, 0x3840, 0x2460, 0x7080, 0x6ca0, 0x48c0, 0x54e0, 0xe100, 0xfd20, 0xd940, 0xc560, 0x9180, 0x8da0, 0xa9c0, 0xb5e0];

impl Gcm {
    fn new(key: &[u8; 32], iv: [u8; 12]) -> Gcm {
        let key = aes::Aes256::new(key.into());
        let mut h = aes::Block::default();
        key.encrypt_block(&mut h);
        let mut table = [0u128; 16];
        let mut v = u128::from_be_bytes(h.into());
        for i in [8, 4, 2, 1] {
            table[i] = v;
            v = (v >> 1) ^ if v & 1 == 1 { 0xe1 << 120 } else { 0 };
        }
        for i in 1..16usize {
            table[i] = (0..4).map(|b| 1 << b).filter(|b| i & b != 0).fold(0, |a, b| a ^ table[b]);
        }
        Gcm { key, table, iv, seq: 0 }
    }

    fn mul(&self, x: u128) -> u128 {
        let mut z = 0u128;
        for i in 0..32 {
            z = (z >> 4) ^ ((REDUCE[(z & 15) as usize] as u128) << 112) ^ self.table[((x >> (4 * i)) & 15) as usize];
        }
        z
    }

    fn tag(&self, nonce: &[u8; 12], aad: &[u8], ct: &[u8]) -> [u8; 16] {
        let mut y = 0u128;
        for part in [aad, ct] {
            for c in part.chunks(16) {
                let mut b = [0u8; 16];
                b[..c.len()].copy_from_slice(c);
                y = self.mul(y ^ u128::from_be_bytes(b));
            }
        }
        y = self.mul(y ^ (((aad.len() as u128 * 8) << 64) | (ct.len() as u128 * 8)));
        let mut j0 = aes::Block::default();
        j0[..12].copy_from_slice(nonce);
        j0[15] = 1;
        self.key.encrypt_block(&mut j0);
        (y ^ u128::from_be_bytes(j0.into())).to_be_bytes()
    }

    fn ctr(&self, nonce: &[u8; 12], b: &mut [u8]) {
        use aes::cipher::InnerIvInit;
        let mut iv = [0u8; 16];
        iv[..12].copy_from_slice(nonce);
        iv[15] = 2;
        let core = ctr::CtrCore::<&aes::Aes256, ctr::flavors::Ctr32BE>::inner_iv_init(&self.key, &iv.into());
        aes::cipher::StreamCipherCoreWrapper::from_core(core).apply_keystream(b);
    }

    fn nonce(&mut self) -> Result<[u8; 12]> {
        let mut n = self.iv;
        for (a, b) in n[4..].iter_mut().zip(self.seq.to_be_bytes()) {
            *a ^= b;
        }
        self.seq = self.seq.checked_add(1).ok_or_else(|| bad("TLS: too many records"))?;
        Ok(n)
    }

    /// `b` encrypted in place, the tag appended.
    fn seal(&mut self, aad: &[u8], b: &mut Vec<u8>) -> Result<()> {
        let n = self.nonce()?;
        self.ctr(&n, b);
        let t = self.tag(&n, aad, b);
        b.extend_from_slice(&t);
        Ok(())
    }

    /// `b` (ciphertext, tag) decrypted in place, the tag taken off. Nothing is decrypted unless the tag is right.
    fn open(&mut self, aad: &[u8], b: &mut Vec<u8>) -> Result<()> {
        let n = self.nonce()?;
        let len = b.len().checked_sub(16).ok_or_else(|| bad("TLS: record too short"))?;
        let t = self.tag(&n, aad, &b[..len]);
        if !same(&t, &b[len..]) {
            return Err(bad("TLS: a record does not authenticate"));
        }
        b.truncate(len);
        self.ctr(&n, b);
        Ok(())
    }
}

/// Equal, in a time that does not depend on where they differ.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && std::hint::black_box(a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y))) == 0
}

// ---------- key schedule ----------

type Secret = [u8; HASH];

fn expand(secret: &Secret, label: &str, context: &[u8], out: &mut [u8]) {
    let mut info = (out.len() as u16).to_be_bytes().to_vec();
    info.push(6 + label.len() as u8);
    info.extend_from_slice(b"tls13 ");
    info.extend_from_slice(label.as_bytes());
    info.push(context.len() as u8);
    info.extend_from_slice(context);
    Hkdf::<Sha384>::from_prk(secret).expect("a hash long").expand(&info, out).expect("short output");
}
fn derive(secret: &Secret, label: &str, context: &[u8]) -> Secret {
    let mut o = [0; HASH];
    expand(secret, label, context, &mut o);
    o
}
fn extract(salt: &Secret, ikm: &[u8]) -> Secret {
    Hkdf::<Sha384>::extract(Some(salt), ikm).0.into()
}
fn hash(b: &[u8]) -> Secret {
    Sha384::digest(b).into()
}
/// HMAC with the "finished" key of `secret` over a transcript hash (Finished messages, and the binder).
fn finished(secret: &Secret, transcript: &Secret) -> Secret {
    // HKDF-Extract(salt, x) is HMAC(salt, x)
    extract(&derive(secret, "finished", &[]), transcript)
}
fn traffic(secret: &Secret) -> Gcm {
    let (mut k, mut iv) = ([0; 32], [0; 12]);
    expand(secret, "key", &[], &mut k);
    expand(secret, "iv", &[], &mut iv);
    Gcm::new(&k, iv)
}

// ---------- the connection ----------

pub struct Tls<S: Read + Write> {
    s: S,
    rx: Option<Gcm>,
    tx: Option<Gcm>,
    rx_secret: Secret,
    tx_secret: Secret,
    /// decrypted data not read yet
    plain: Vec<u8>,
    at: usize,
    /// handshake bytes not yet a whole message
    hs: Vec<u8>,
    closed: bool,
}

/// A length-prefixed vector with `n` length bytes.
fn vec_n(n: usize, b: &[u8]) -> Vec<u8> {
    [&(b.len() as u32).to_be_bytes()[4 - n..], b].concat()
}
fn ext(ty: u16, b: &[u8]) -> Vec<u8> {
    [&ty.to_be_bytes()[..], &vec_n(2, b)].concat()
}

/// Splits `n` bytes off the front.
fn cut<'a>(b: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    if b.len() < n {
        return Err(bad("TLS: a message is cut short"));
    }
    let (a, r) = b.split_at(n);
    *b = r;
    Ok(a)
}
fn cut_vec<'a>(b: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    let l = cut(b, n)?.iter().fold(0usize, |a, x| (a << 8) | *x as usize);
    cut(b, l)
}

impl<S: Read + Write> Tls<S> {
    /// The handshake. `random`: 96 fresh random bytes. The caller's socket bounds the time.
    pub fn connect(s: S, psk: &[u8], identity: &[u8], random: &[u8; 96]) -> Result<Tls<S>> {
        if psk.is_empty() || identity.is_empty() || identity.len() > 1024 {
            return Err(bad("TLS: no usable key"));
        }
        let secret: [u8; 32] = random[64..].try_into().unwrap();
        let ours = x25519_dalek::StaticSecret::from(secret);
        let early = extract(&[0; HASH], psk);
        let hello = client_hello(&early, identity, &random[..32], &random[32..64], x25519_dalek::PublicKey::from(&ours).as_bytes());
        let mut t = Tls { s, rx: None, tx: None, rx_secret: [0; HASH], tx_secret: [0; HASH], plain: vec![], at: 0, hs: vec![], closed: false };
        t.send(HANDSHAKE, &hello)?;
        let mut log = hello;

        let m = t.message()?;
        let share = server_hello(&m, &random[32..64])?;
        log.extend_from_slice(&m);
        if !t.hs.is_empty() {
            return Err(bad("TLS: data after the ServerHello in its record"));
        }
        let ecdhe = match share {
            Some(p) => {
                let x = ours.diffie_hellman(&x25519_dalek::PublicKey::from(p));
                if !x.was_contributory() {
                    return Err(bad("TLS: a worthless key share"));
                }
                x.to_bytes().to_vec()
            }
            None => vec![0; HASH],
        };
        let shake = extract(&derive(&early, "derived", &hash(&[])), &ecdhe);
        let th = hash(&log);
        let (cs, ss) = (derive(&shake, "c hs traffic", &th), derive(&shake, "s hs traffic", &th));
        t.rx = Some(traffic(&ss));

        let m = t.message()?;
        if m[0] != 8 {
            return Err(bad(format!("TLS: message {} instead of the extensions", m[0])));
        }
        log.extend_from_slice(&m);
        let m = t.message()?;
        // with a shared key nothing may come in between (no certificate, no request for one)
        if m[0] != 20 || !same(&m[4..], &finished(&ss, &hash(&log))) {
            return Err(bad("TLS: the proxy's Finished is not right"));
        }
        if !t.hs.is_empty() {
            return Err(bad("TLS: data after Finished in its record"));
        }
        log.extend_from_slice(&m);
        let th = hash(&log);
        // the change-of-cipher record middle boxes expect; it means nothing
        t.s.write_all(&[20, 3, 3, 0, 1, 1])?;
        t.tx = Some(traffic(&cs));
        let fin = [&[20, 0, 0, HASH as u8][..], &finished(&cs, &th)].concat();
        t.send(HANDSHAKE, &fin)?;
        let master = extract(&derive(&shake, "derived", &hash(&[])), &[0; HASH]);
        t.tx_secret = derive(&master, "c ap traffic", &th);
        t.rx_secret = derive(&master, "s ap traffic", &th);
        t.tx = Some(traffic(&t.tx_secret));
        t.rx = Some(traffic(&t.rx_secret));
        Ok(t)
    }

    pub fn get_mut(&mut self) -> &mut S {
        &mut self.s
    }

    fn send(&mut self, ty: u8, b: &[u8]) -> Result<()> {
        for c in b.chunks(MAX_PLAIN) {
            let rec = match self.tx.as_mut() {
                None => [&[ty, 3, 1][..], &vec_n(2, c)].concat(),
                Some(k) => {
                    let mut p = c.to_vec();
                    p.push(ty);
                    let head = [&[DATA, 3, 3][..], &((p.len() + 16) as u16).to_be_bytes()].concat();
                    k.seal(&head, &mut p)?;
                    [head, p].concat()
                }
            };
            self.s.write_all(&rec)?;
        }
        Ok(())
    }

    /// One record: its type and contents. Alerts end here (close_notify: `closed`, with nothing).
    fn record(&mut self) -> Result<(u8, Vec<u8>)> {
        loop {
            let mut h = [0u8; 5];
            self.s.read_exact(&mut h)?;
            let len = u16::from_be_bytes([h[3], h[4]]) as usize;
            if h[1] != 3 || len > MAX_PLAIN + 256 {
                return Err(bad("TLS: not a TLS record"));
            }
            let mut b = vec![0; len];
            self.s.read_exact(&mut b)?;
            let mut ty = h[0];
            if ty == 20 && b == [1] {
                continue;
            }
            if let Some(k) = self.rx.as_mut().filter(|_| ty == DATA) {
                k.open(&h, &mut b)?;
                // the type is the last byte that is not padding
                while b.last() == Some(&0) {
                    b.pop();
                }
                ty = b.pop().ok_or_else(|| bad("TLS: a record without a type"))?;
                if b.len() > MAX_PLAIN {
                    return Err(bad("TLS: record too long"));
                }
            } else if self.rx.is_some() && ty != ALERT {
                return Err(bad("TLS: a record that is not encrypted"));
            }
            if ty == ALERT {
                return match b[..] {
                    [_, 0] if self.rx.is_some() => {
                        self.closed = true;
                        Ok((ALERT, vec![]))
                    }
                    [_, code] => Err(bad(format!("TLS: the proxy ended it with alert {code}"))),
                    _ => Err(bad("TLS: a bad alert")),
                };
            }
            return Ok((ty, b));
        }
    }

    /// One whole handshake message with its 4-byte header.
    fn message(&mut self) -> Result<Vec<u8>> {
        loop {
            if let Some(m) = self.take_message()? {
                return Ok(m);
            }
            match self.record()? {
                (HANDSHAKE, b) if !b.is_empty() => self.hs.extend_from_slice(&b),
                (ty, _) => return Err(bad(format!("TLS: record type {ty} in the handshake"))),
            }
        }
    }
    fn take_message(&mut self) -> Result<Option<Vec<u8>>> {
        if self.hs.len() < 4 {
            return Ok(None);
        }
        let n = 4 + u32::from_be_bytes([0, self.hs[1], self.hs[2], self.hs[3]]) as usize;
        if n > MAX_HANDSHAKE {
            return Err(bad("TLS: handshake message too long"));
        }
        Ok((self.hs.len() >= n).then(|| self.hs.drain(..n).collect()))
    }

    /// After the handshake: session tickets are ignored, a key update is followed.
    fn later(&mut self, b: &[u8]) -> Result<()> {
        self.hs.extend_from_slice(b);
        while let Some(m) = self.take_message()? {
            match (m[0], &m[4..]) {
                (4, _) => {}
                (24, [ask @ (0 | 1)]) => {
                    self.rx_secret = derive(&self.rx_secret, "traffic upd", &[]);
                    self.rx = Some(traffic(&self.rx_secret));
                    if *ask == 1 {
                        self.send(HANDSHAKE, &[24, 0, 0, 1, 0])?;
                        self.tx_secret = derive(&self.tx_secret, "traffic upd", &[]);
                        self.tx = Some(traffic(&self.tx_secret));
                    }
                }
                (t, _) => return Err(bad(format!("TLS: message {t} after the handshake"))),
            }
        }
        Ok(())
    }
}

impl<S: Read + Write> Read for Tls<S> {
    fn read(&mut self, out: &mut [u8]) -> Result<usize> {
        let mut empty = 0;
        while self.at == self.plain.len() {
            if self.closed || out.is_empty() {
                return Ok(0);
            }
            match self.record()? {
                (DATA, b) if !b.is_empty() => (self.plain, self.at) = (b, 0),
                (HANDSHAKE, b) => self.later(&b)?,
                (DATA | ALERT, _) => {}
                (ty, _) => return Err(bad(format!("TLS: record type {ty}"))),
            }
            empty += 1;
            if empty > MAX_EMPTY {
                return Err(bad("TLS: too many records without data"));
            }
        }
        let n = out.len().min(self.plain.len() - self.at);
        out[..n].copy_from_slice(&self.plain[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

impl<S: Read + Write> Write for Tls<S> {
    fn write(&mut self, b: &[u8]) -> Result<usize> {
        self.send(DATA, b)?;
        Ok(b.len())
    }
    fn flush(&mut self) -> Result<()> {
        self.s.flush()
    }
}

fn client_hello(early: &Secret, identity: &[u8], random: &[u8], session: &[u8], share: &[u8; 32]) -> Vec<u8> {
    let exts = [
        ext(43, &vec_n(1, &[3, 4])),                                        // TLS 1.3 only
        ext(10, &vec_n(2, &[0, 0x1d])),                                     // x25519
        ext(51, &vec_n(2, &[&[0, 0x1d][..], &vec_n(2, share)].concat())),   // our key share
        ext(45, &vec_n(1, &[1, 0])),                                        // the key with x25519, or alone
    ]
    .concat();
    let ids = vec_n(2, &[&vec_n(2, identity)[..], &[0; 4]].concat());
    // the binder's place: its length bytes and itself, filled in below
    let binders = 2 + 1 + HASH;
    let psk = [&41u16.to_be_bytes()[..], &((ids.len() + binders) as u16).to_be_bytes(), &ids].concat();
    let all = exts.len() + psk.len() + binders;
    let body = [&[3, 3][..], random, &vec_n(1, session), &vec_n(2, &SUITE), &[1, 0], &(all as u16).to_be_bytes(), &exts, &psk].concat();
    let mut m = [&[1][..], &((body.len() + binders) as u32).to_be_bytes()[1..], &body].concat();
    let binder = finished(&derive(early, "ext binder", &hash(&[])), &hash(&m));
    m.extend(vec_n(2, &vec_n(1, &binder)));
    m
}

/// Checks the ServerHello against what we offered; returns the server's key share (None: the key alone).
fn server_hello(m: &[u8], session: &[u8]) -> Result<Option<[u8; 32]>> {
    // SHA-256("HelloRetryRequest")
    const RETRY: [u8; 8] = [0xcf, 0x21, 0xad, 0x74, 0xe5, 0x9a, 0x61, 0x11];
    let mut b = m;
    if cut(&mut b, 4)?[0] != 2 {
        return Err(bad("TLS: no ServerHello"));
    }
    cut(&mut b, 2)?;
    if cut(&mut b, 32)?.starts_with(&RETRY) {
        return Err(bad("TLS: the proxy wants another key exchange than x25519"));
    }
    if cut_vec(&mut b, 1)? != session || cut(&mut b, 2)? != SUITE || cut(&mut b, 1)? != [0] {
        return Err(bad("TLS: the ServerHello does not match our offer"));
    }
    let mut e = cut_vec(&mut b, 2)?;
    let (mut version, mut chosen, mut share) = (false, false, None);
    while !e.is_empty() {
        let ty = cut(&mut e, 2)?;
        let v = cut_vec(&mut e, 2)?;
        match (ty, v) {
            ([0, 43], [3, 4]) => version = true,
            ([0, 41], [0, 0]) => chosen = true,
            ([0, 51], [0, 0x1d, 0, 32, k @ ..]) if k.len() == 32 => share = Some(k.try_into().unwrap()),
            _ => return Err(bad("TLS: an answer we did not ask for")),
        }
    }
    if !version || !chosen {
        return Err(bad("TLS: the proxy did not take the shared key"));
    }
    Ok(share)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    /// The GCM specification's test case 16 (AES-256, additional data, a last block that is not whole).
    #[test]
    fn gcm_known_answer() {
        let key: [u8; 32] = h("feffe9928665731c6d6a8f9467308308feffe9928665731c6d6a8f9467308308").try_into().unwrap();
        let iv = h("cafebabefacedbaddecaf888").try_into().unwrap();
        let aad = h("feedfacedeadbeeffeedfacedeadbeefabaddad2");
        let plain = h("d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a721c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b39");
        let sealed = h("522dc1f099567d07f47f37a32a84427d643a8cdcbfe5c0c97598a2bd2555d1aa8cb08e48590dbb3da7b08b1056828838c5f61e6393ba7a0abcc9f66276fc6ece0f4e1768cddf8853bb2d551b");
        let mut b = plain.clone();
        Gcm::new(&key, iv).seal(&aad, &mut b).unwrap();
        assert_eq!(b, sealed);
        Gcm::new(&key, iv).open(&aad, &mut b).unwrap();
        assert_eq!(b, plain);
        let mut b = sealed;
        b[3] ^= 1;
        assert!(Gcm::new(&key, iv).open(&aad, &mut b).is_err());
    }

    /// A stream that answers with fixed bytes.
    struct Fixed(std::io::Cursor<Vec<u8>>);
    impl Read for Fixed {
        fn read(&mut self, b: &mut [u8]) -> Result<usize> {
            self.0.read(b)
        }
    }
    impl Write for Fixed {
        fn write(&mut self, b: &[u8]) -> Result<usize> {
            Ok(b.len())
        }
        fn flush(&mut self) -> Result<()> {
            Ok(())
        }
    }

    #[test]
    fn hostile_answers_are_errors() {
        let hello = |exts: &[u8]| {
            let b = [&[3, 3][..], &[7; 32], &vec_n(1, &[2; 32]), &SUITE, &[0], &vec_n(2, exts)].concat();
            [&[2][..], &vec_n(3, &b)].concat()
        };
        let good = [ext(43, &[3, 4]), ext(41, &[0, 0]), ext(51, &[&[0, 0x1d, 0, 32][..], &[9; 32]].concat())].concat();
        assert_eq!(server_hello(&hello(&good), &[2; 32]).unwrap(), Some([9; 32]));
        assert!(server_hello(&hello(&good), &[3; 32]).is_err());
        assert!(server_hello(&hello(&good[..6]), &[2; 32]).is_err(), "no key chosen");
        let m = hello(&good);
        for n in 0..m.len() {
            assert!(server_hello(&m[..n], &[2; 32]).is_err());
        }
        for answer in [vec![], vec![22, 3, 3, 0xff, 0xff], vec![21, 3, 3, 0, 2, 2, 51], vec![22, 3, 3, 0, 4, 2, 0xff, 0xff, 0xff], vec![23, 3, 3, 0, 1, 0], [vec![22, 3, 3, 0, m.len() as u8], m].concat()] {
            assert!(Tls::connect(Fixed(std::io::Cursor::new(answer)), &[1; 32], &[2; 16], &[2; 96]).is_err());
        }
    }
}
