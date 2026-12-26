//! The screen re-wrap's ciphers in OpenSSL's ARMv7 assembly: ChaCha20 (NEON), Poly1305 (NEON) and
//! AES-128-CTR (bit-sliced NEON, `bsaes`), built by build.rs from asm/openssl. On the radio the portable RustCrypto
//! code took about 3.6 ms per video frame, about a fifth of the radio's single Cortex-A9 at 55 fps.
//!
//! Used only when the kernel reports NEON (HWCAP) and `WCP_CRYPTO` is not `portable`; otherwise, and on every other
//! machine (the build machine's tests), the RustCrypto code in keys.rs runs. Both give the same bytes
//! (tests below: RFC 8439 and NIST SP 800-38A vectors, and the two paths against each other on random frames).

#[cfg(wcp_arm_asm)]
mod ffi {
    use std::os::raw::{c_int, c_uint, c_void};
    extern "C" {
        pub fn ChaCha20_ctr32(out: *mut u8, inp: *const u8, len: usize, key: *const c_uint, counter: *const c_uint);
        pub fn poly1305_init(ctx: *mut c_void, key: *const u8, func: *mut usize) -> c_int;
        pub fn poly1305_blocks(ctx: *mut c_void, inp: *const u8, len: usize, padbit: c_uint);
        pub fn poly1305_emit(ctx: *mut c_void, mac: *mut u8, nonce: *const c_uint);
        pub fn AES_set_encrypt_key(key: *const u8, bits: c_int, k: *mut super::AesKey) -> c_int;
        pub fn AES_encrypt(inp: *const u8, out: *mut u8, k: *const super::AesKey);
        pub fn ossl_bsaes_ctr32_encrypt_blocks(inp: *const u8, out: *mut u8, blocks: usize, k: *const super::AesKey, ivec: *const u8);
        pub fn wcp_armcap_set(v: c_uint);
    }
}

#[allow(dead_code)]
/// OpenSSL's `AES_KEY`: 60 round-key words, then the number of rounds (at byte 240, where bsaes reads it).
#[repr(C, align(16))]
pub struct AesKey {
    rd_key: [u32; 60],
    rounds: i32,
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    NotBuilt,
    Neon,
    Off,
    SelfTestFailed,
}

/// Decided once: built in, NEON in the kernel's HWCAP, WCP_CRYPTO not `portable`, and the known-answer check passed.
fn state() -> State {
    static S: std::sync::OnceLock<State> = std::sync::OnceLock::new();
    *S.get_or_init(|| {
        #[cfg(wcp_arm_asm)]
        {
            const HWCAP_NEON: libc::c_ulong = 1 << 12;
            let hw = unsafe { libc::getauxval(libc::AT_HWCAP) };
            let off = std::env::var("WCP_CRYPTO").map_or(false, |v| v == "portable");
            if hw & HWCAP_NEON == 0 || off {
                return State::Off;
            }
            unsafe { ffi::wcp_armcap_set(1) };
            if self_test() {
                return State::Neon;
            }
            unsafe { ffi::wcp_armcap_set(0) };
            super::log("screen crypto: the assembly gave other bytes than the portable code on this processor: portable code used");
            State::SelfTestFailed
        }
        #[cfg(not(wcp_arm_asm))]
        State::NotBuilt
    })
}

/// Whether the assembly is in use.
pub fn neon() -> bool {
    state() == State::Neon
}

/// One line for the logs: which code does the screen re-wrap.
pub fn describe() -> &'static str {
    match state() {
        State::Neon => "OpenSSL 3.5.10 ARMv7 assembly (ChaCha20 + Poly1305 NEON, AES-128-CTR bit-sliced NEON)",
        State::Off => "portable RustCrypto (no NEON reported, or WCP_CRYPTO=portable)",
        State::SelfTestFailed => "portable RustCrypto (the assembly failed its check on this processor)",
        State::NotBuilt => "portable RustCrypto",
    }
}

/// Known answers before the assembly is trusted (a wrong byte would make every screen frame fail): the same input
/// through both codes, sizes that take the NEON paths (ChaCha20 above 192 bytes, bsaes from 8 blocks) and the short
/// ones, AES-CTR over two calls.
#[cfg(wcp_arm_asm)]
fn self_test() -> bool {
    use aes::cipher::{KeyIvInit, StreamCipher};
    use chacha20poly1305::aead::{AeadInPlace, KeyInit};
    let data: Vec<u8> = (0..1000u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
    let (key, iv) = ([0x5au8; 16], [0xa5u8; 16]);
    let (mut a, mut b) = (data.clone(), data.clone());
    let mut fast = AesCtr::new(&key, &iv);
    fast.apply(&mut a[..333]);
    fast.apply(&mut a[333..]);
    super::keys::Aes128Ctr::new(&key.into(), &iv.into()).apply_keystream(&mut b);
    if a != b {
        return false;
    }
    let k32 = [0x3cu8; 32];
    let aead = chacha20poly1305::ChaCha20Poly1305::new_from_slice(&k32).unwrap();
    for (n, counter) in [(1000usize, 7u64), (100, 1 << 40), (0, 3)] {
        let mut nonce = [0u8; 12];
        nonce[4..].copy_from_slice(&counter.to_le_bytes());
        let mut want = data[..n].to_vec();
        let Ok(tag) = aead.encrypt_in_place_detached((&nonce).into(), &data[..128], &mut want) else { return false };
        want.extend_from_slice(&tag);
        if seal(&k32, counter, &data[..128], &data[..n]) != want {
            return false;
        }
        let mut body = want.clone();
        if open_in_place(&k32, counter, &data[..128], &mut body) != Some(n) || body[..n] != data[..n] {
            return false;
        }
    }
    true
}

#[cfg(wcp_arm_asm)]
fn key_words(key: &[u8; 32]) -> [u32; 8] {
    let mut w = [0u32; 8];
    for (i, c) in key.chunks_exact(4).enumerate() {
        w[i] = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
    }
    w
}

#[cfg(wcp_arm_asm)]
#[repr(C, align(16))]
struct PolyCtx([u64; 32]);

/// Poly1305 over the AEAD layout: aad | pad16 | ct | pad16 | le64(aad) | le64(ct); `otk` = the one-time key.
#[cfg(wcp_arm_asm)]
fn aead_tag(otk: &[u8], aad: &[u8], ct: &[u8]) -> [u8; 16] {
    use std::os::raw::c_void;
    type Blocks = unsafe extern "C" fn(*mut c_void, *const u8, usize, u32);
    type Emit = unsafe extern "C" fn(*mut c_void, *mut u8, *const u32);
    let mut ctx = PolyCtx([0; 32]);
    let c = ctx.0.as_mut_ptr() as *mut c_void;
    let mut func = [0usize; 2];
    let (blocks, emit): (Blocks, Emit) = unsafe {
        if ffi::poly1305_init(c, otk.as_ptr(), func.as_mut_ptr()) != 0 && func[0] != 0 && func[1] != 0 {
            (std::mem::transmute::<usize, Blocks>(func[0]), std::mem::transmute::<usize, Emit>(func[1]))
        } else {
            (ffi::poly1305_blocks, ffi::poly1305_emit)
        }
    };
    let feed = |d: &[u8]| unsafe {
        let full = d.len() & !15;
        if full > 0 {
            blocks(c, d.as_ptr(), full, 1);
        }
        if full < d.len() {
            let mut b = [0u8; 16];
            b[..d.len() - full].copy_from_slice(&d[full..]);
            blocks(c, b.as_ptr(), 16, 1);
        }
    };
    feed(aad);
    feed(ct);
    let mut lens = [0u8; 16];
    lens[..8].copy_from_slice(&(aad.len() as u64).to_le_bytes());
    lens[8..].copy_from_slice(&(ct.len() as u64).to_le_bytes());
    feed(&lens);
    let mut s = [0u32; 4];
    for (i, w) in otk[16..32].chunks_exact(4).enumerate() {
        s[i] = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
    }
    let mut mac = [0u8; 16];
    unsafe { emit(c, mac.as_mut_ptr(), s.as_ptr()) };
    mac
}

/// The ChaCha20 state words 12..15 for AirPlay's nonce (4 zero bytes + 64-bit LE counter) at block `block`.
#[cfg(wcp_arm_asm)]
fn ctr_words(block: u32, nonce_counter: u64) -> [u32; 4] {
    [block, 0, nonce_counter as u32, (nonce_counter >> 32) as u32]
}

#[cfg(wcp_arm_asm)]
fn one_time_key(kw: &[u32; 8], nonce_counter: u64) -> [u8; 64] {
    let mut b = [0u8; 64];
    let c = ctr_words(0, nonce_counter);
    unsafe { ffi::ChaCha20_ctr32(b.as_mut_ptr(), b.as_ptr(), 64, kw.as_ptr(), c.as_ptr()) };
    b
}

/// ChaCha20-Poly1305 open in place: `body` = ciphertext | tag; Some(plain length) or None (nothing changed).
#[cfg(wcp_arm_asm)]
pub fn open_in_place(key: &[u8; 32], nonce_counter: u64, aad: &[u8], body: &mut [u8]) -> Option<usize> {
    let n = body.len().checked_sub(16)?;
    let kw = key_words(key);
    let otk = one_time_key(&kw, nonce_counter);
    let mac = aead_tag(&otk[..32], aad, &body[..n]);
    let diff = mac.iter().zip(&body[n..]).fold(0u8, |a, (x, y)| a | (x ^ y));
    if diff != 0 {
        return None;
    }
    let c = ctr_words(1, nonce_counter);
    unsafe { ffi::ChaCha20_ctr32(body.as_mut_ptr(), body.as_ptr(), n, kw.as_ptr(), c.as_ptr()) };
    Some(n)
}

/// ChaCha20-Poly1305 seal (tests and the bench): plain -> ciphertext | tag.
#[cfg(wcp_arm_asm)]
pub fn seal(key: &[u8; 32], nonce_counter: u64, aad: &[u8], plain: &[u8]) -> Vec<u8> {
    let kw = key_words(key);
    let mut out = plain.to_vec();
    let c = ctr_words(1, nonce_counter);
    unsafe { ffi::ChaCha20_ctr32(out.as_mut_ptr(), out.as_ptr(), out.len(), kw.as_ptr(), c.as_ptr()) };
    let otk = one_time_key(&kw, nonce_counter);
    let mac = aead_tag(&otk[..32], aad, &out);
    out.extend_from_slice(&mac);
    out
}

#[allow(dead_code)]
/// AES-128-CTR with a 128-bit big-endian counter and one keystream across calls (as `ctr::Ctr128BE<Aes128>`).
pub struct AesCtr {
    key: Box<AesKey>,
    ctr: [u8; 16],
    ks: [u8; 16],
    used: usize,
}

#[cfg(wcp_arm_asm)]
impl AesCtr {
    pub fn new(key: &[u8; 16], iv: &[u8; 16]) -> AesCtr {
        let mut k = Box::new(AesKey { rd_key: [0; 60], rounds: 0 });
        unsafe { ffi::AES_set_encrypt_key(key.as_ptr(), 128, &mut *k) };
        AesCtr { key: k, ctr: *iv, ks: [0; 16], used: 16 }
    }

    fn add(&mut self, n: u128) {
        self.ctr = u128::from_be_bytes(self.ctr).wrapping_add(n).to_be_bytes();
    }

    pub fn apply(&mut self, buf: &mut [u8]) {
        let mut i = 0;
        while self.used < 16 && i < buf.len() {
            buf[i] ^= self.ks[self.used];
            self.used += 1;
            i += 1;
        }
        let mut blocks = (buf.len() - i) / 16;
        while blocks > 0 {
            // bsaes counts in the low 32 bits only: split where they would wrap, carry here
            let low = u32::from_be_bytes([self.ctr[12], self.ctr[13], self.ctr[14], self.ctr[15]]) as u64;
            let m = (blocks as u64).min((1u64 << 32) - low) as usize;
            let iv = self.ctr;
            let p = buf[i..].as_mut_ptr();
            unsafe { ffi::ossl_bsaes_ctr32_encrypt_blocks(p, p, m, &*self.key, iv.as_ptr()) };
            self.add(m as u128);
            i += m * 16;
            blocks -= m;
        }
        if i < buf.len() {
            unsafe { ffi::AES_encrypt(self.ctr.as_ptr(), self.ks.as_mut_ptr(), &*self.key) };
            self.add(1);
            self.used = 0;
            while i < buf.len() {
                buf[i] ^= self.ks[self.used];
                self.used += 1;
                i += 1;
            }
        }
    }
}

#[cfg(all(test, wcp_arm_asm))]
mod tests {
    use super::*;
    use crate::translate::keys::Aes128Ctr;
    use aes::cipher::{KeyIvInit, StreamCipher};
    use chacha20poly1305::aead::{AeadInPlace, KeyInit};
    use chacha20poly1305::ChaCha20Poly1305;

    fn hex(s: &str) -> Vec<u8> {
        let s: String = s.split_whitespace().collect();
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn bytes(&mut self, n: usize) -> Vec<u8> {
            (0..n).map(|_| self.next() as u8).collect()
        }
    }

    #[test]
    fn neon_is_used_here() {
        assert!(neon(), "the ARM test machine (qemu) reports NEON");
        assert!(self_test());
        assert!(describe().contains("NEON"));
    }

    /// RFC 8439 §2.8.2 (nonce 07000000 40414243 44454647: the 4 + 8 layout with a counter of 0x4746454443424140).
    #[test]
    fn rfc8439_aead() {
        let key: [u8; 32] = hex("808182838485868788898a8b8c8d8e8f909192939495969798999a9b9c9d9e9f").try_into().unwrap();
        let aad = hex("50515253c0c1c2c3c4c5c6c7");
        let pt = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
        let ct = hex("d31a8d34648e60db7b86afbc53ef7ec2a4aded51296e08fea9e2b5a736ee62d63dbea45e8ca9671282fafb69da92728b1a71de0a9e060b2905d6a5b67ecd3b3692ddbd7f2d778b8c9803aee328091b58fab324e4fad675945585808b4831d7bc3ff4def08e4b7a9de576d26586cec64b6116");
        let tag = hex("1ae10b594f09e26a7e902ecbd0600691");
        // the nonce's first 4 bytes are 07 00 00 00 here, not 0: this vector goes through a nonce-word variant
        let kw = key_words(&key);
        let nonce = [0x07u32, 0x43424140, 0x47464544];
        let mut out = pt.to_vec();
        let c = [1u32, nonce[0], nonce[1], nonce[2]];
        unsafe { ffi::ChaCha20_ctr32(out.as_mut_ptr(), out.as_ptr(), out.len(), kw.as_ptr(), c.as_ptr()) };
        assert_eq!(out, ct);
        let mut otk = [0u8; 64];
        let c0 = [0u32, nonce[0], nonce[1], nonce[2]];
        unsafe { ffi::ChaCha20_ctr32(otk.as_mut_ptr(), otk.as_ptr(), 64, kw.as_ptr(), c0.as_ptr()) };
        assert_eq!(aead_tag(&otk[..32], &aad, &ct).to_vec(), tag);
    }

    /// RFC 8439 §2.4.2.
    #[test]
    fn rfc8439_chacha20_encryption() {
        // §2.4.2 ChaCha20 encryption, counter 1, nonce 000000000000004a00000000 (114 bytes: NEON path above 64)
        let key: [u8; 32] = hex("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f").try_into().unwrap();
        let pt = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
        let ct = hex("6e2e359a2568f98041ba0728dd0d6981e97e7aec1d4360c20a27afccfd9fae0bf91b65c5524733ab8f593dabcd62b3571639d624e65152ab8f530c359f0861d807ca0dbf500d6a6156a38e088a22b65e52bc514d16ccf806818ce91ab77937365af90bbf74a35be6b40b8eedf2785e42874d");
        let mut out = pt.to_vec();
        let c = [1u32, 0, 0x4a000000, 0];
        unsafe { ffi::ChaCha20_ctr32(out.as_mut_ptr(), out.as_ptr(), out.len(), key_words(&key).as_ptr(), c.as_ptr()) };
        assert_eq!(out, ct);
    }

    /// NIST SP 800-38A F.5.1 CTR-AES128.Encrypt, also split into odd pieces (one keystream across calls).
    #[test]
    fn nist_sp800_38a_ctr() {
        let key: [u8; 16] = hex("2b7e151628aed2a6abf7158809cf4f3c").try_into().unwrap();
        let iv: [u8; 16] = hex("f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff").try_into().unwrap();
        let pt = hex("6bc1bee22e409f96e93d7e117393172a ae2d8a571e03ac9c9eb76fac45af8e51 30c81c46a35ce411e5fbc1191a0a52ef f69f2445df4f9b17ad2b417be66c3710");
        let ct = hex("874d6191b620e3261bef6864990db6ce 9806f66b7970fdff8617187bb9fffdff 5ae4df3edbd5d35e5b4f09020db03eab 1e031dda2fbe03d1792170a0f3009cee");
        let mut a = pt.clone();
        AesCtr::new(&key, &iv).apply(&mut a);
        assert_eq!(a, ct);
        for cut in [1usize, 15, 16, 17, 33, 63] {
            let mut b = pt.clone();
            let mut c = AesCtr::new(&key, &iv);
            let (x, y) = b.split_at_mut(cut);
            c.apply(x);
            c.apply(y);
            assert_eq!(b, ct, "cut at {cut}");
        }
    }

    /// Random frames: the assembly and RustCrypto give the same bytes (AES keystream across frames, the 32-bit
    /// counter wrapping inside a frame, ChaCha20-Poly1305 open of RustCrypto's seal, bad tags refused).
    #[test]
    fn same_bytes_as_rustcrypto() {
        let mut r = Rng(0x9e3779b97f4a7c15);
        for &(iv_low, frames) in &[(0u32, 40usize), (0xffff_fff0, 40), (0xffff_ffff, 5)] {
            let key: [u8; 16] = r.bytes(16).try_into().unwrap();
            let mut iv: [u8; 16] = r.bytes(16).try_into().unwrap();
            iv[12..].copy_from_slice(&iv_low.to_be_bytes());
            if iv_low == 0xffff_ffff {
                iv[8..12].copy_from_slice(&[0xff; 4]); // carry through the 64-bit half too
            }
            let (mut fast, mut slow) = (AesCtr::new(&key, &iv), Aes128Ctr::new(&key.into(), &iv.into()));
            for _ in 0..frames {
                let n = (r.next() % 20000) as usize;
                let data = r.bytes(n);
                let (mut a, mut b) = (data.clone(), data);
                fast.apply(&mut a);
                slow.apply_keystream(&mut b);
                assert_eq!(a, b);
            }
        }
        let key: [u8; 32] = r.bytes(32).try_into().unwrap();
        let aead = ChaCha20Poly1305::new_from_slice(&key).unwrap();
        for i in 0..60u64 {
            let counter = if i == 59 { u64::MAX - 1 } else { i * 0x1_0000_0001 };
            let mut nonce = [0u8; 12];
            nonce[4..].copy_from_slice(&counter.to_le_bytes());
            let n = match i { 0 => 0, 1 => 1, 2 => 15, 3 => 16, 4 => 63, 5 => 64, 6 => 65, 7 => 191, 8 => 192, 9 => 193, _ => (r.next() % 40000) as usize };
            let aad = r.bytes(if i % 7 == 0 { 13 } else { 128 });
            let plain = r.bytes(n);
            let mut sealed = plain.clone();
            let tag = aead.encrypt_in_place_detached((&nonce).into(), &aad, &mut sealed).unwrap();
            sealed.extend_from_slice(&tag);
            assert_eq!(seal(&key, counter, &aad, &plain), sealed, "seal, {n} bytes");
            let mut body = sealed.clone();
            assert_eq!(open_in_place(&key, counter, &aad, &mut body), Some(n));
            assert_eq!(&body[..n], &plain[..]);
            let mut bad = sealed.clone();
            let k = (r.next() as usize) % bad.len();
            bad[k] ^= 0x40;
            let keep = bad.clone();
            assert_eq!(open_in_place(&key, counter, &aad, &mut bad), None);
            assert_eq!(bad, keep, "a refused frame stays as it was");
            assert_eq!(open_in_place(&key, counter + 1, &aad, &mut sealed.clone()), None, "wrong counter");
        }
    }
}
