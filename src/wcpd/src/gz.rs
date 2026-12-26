//! `wcpd --gzip`: standard input to a .gz on standard output, for run.sh's log history (the older parts of the
//! logs kept compressed in our RAM disk, and the last drive's logs on /pss2/wcp/lastdrive). The radio's busybox and
//! ours have no gzip; a full deflate library would cost flash, so this is a small one: LZ77 (32 KiB window, hash
//! chains) with deflate's fixed Huffman codes. Logs shrink to about a fifth; any gunzip reads it. run.sh runs it at
//! nice 19, never in the audio path.
use std::io::{self, Read, Write};

/// At most this much input (run.sh hands over at most a few MiB).
pub const MAX_IN: usize = 16 << 20;

pub fn main() -> i32 {
    let mut input = Vec::new();
    if let Err(e) = io::stdin().lock().take(MAX_IN as u64 + 1).read_to_end(&mut input) {
        eprintln!("gzip: {e}");
        return 1;
    }
    if input.len() > MAX_IN {
        eprintln!("gzip: more than {MAX_IN} bytes");
        return 1;
    }
    let out = gzip(&input);
    match io::stdout().lock().write_all(&out) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("gzip: {e}");
            1
        }
    }
}

fn crc32(data: &[u8]) -> u32 {
    let mut t = [0u32; 256];
    for (i, v) in t.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
        }
        *v = c;
    }
    let mut c = !0u32;
    for &b in data {
        c = t[((c ^ b as u32) & 0xff) as usize] ^ (c >> 8);
    }
    !c
}

struct Bits {
    out: Vec<u8>,
    acc: u64,
    n: u32,
}

impl Bits {
    /// `n` bits of `v`, least significant first (deflate's order for everything but Huffman codes)
    fn put(&mut self, v: u32, n: u32) {
        self.acc |= (v as u64) << self.n;
        self.n += n;
        while self.n >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.n -= 8;
        }
    }
    /// a Huffman code: most significant bit first
    fn code(&mut self, code: u32, len: u32) {
        let mut r = 0;
        for i in 0..len {
            r |= ((code >> i) & 1) << (len - 1 - i);
        }
        self.put(r, len);
    }
    fn flush(&mut self) {
        if self.n > 0 {
            self.out.push(self.acc as u8);
        }
        self.acc = 0;
        self.n = 0;
    }
}

fn lit(b: &mut Bits, s: u32) {
    match s {
        0..=143 => b.code(0x30 + s, 8),
        144..=255 => b.code(0x190 + s - 144, 9),
        256..=279 => b.code(s - 256, 7),
        _ => b.code(0xc0 + s - 280, 8),
    }
}

const LBASE: [u16; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LEXT: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DBASE: [u16; 30] = [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577];
const DEXT: [u8; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];

fn put_match(b: &mut Bits, len: usize, dist: usize) {
    let li = LBASE.iter().rposition(|&x| x as usize <= len).unwrap();
    lit(b, 257 + li as u32);
    b.put((len - LBASE[li] as usize) as u32, LEXT[li] as u32);
    let di = DBASE.iter().rposition(|&x| x as usize <= dist).unwrap();
    b.code(di as u32, 5);
    b.put((dist - DBASE[di] as usize) as u32, DEXT[di] as u32);
}

const WIN: usize = 32768;
const HBITS: u32 = 15;
const CHAIN: usize = 48;
const MAXLEN: usize = 258;

/// Raw deflate, fixed Huffman codes, one block.
pub fn deflate(d: &[u8]) -> Vec<u8> {
    let mut b = Bits { out: Vec::with_capacity(d.len() / 3 + 64), acc: 0, n: 0 };
    b.put(1, 1); // the last block
    b.put(1, 2); // fixed Huffman codes
    let hash = |i: usize| -> usize {
        let v = (d[i] as u32) << 16 | (d[i + 1] as u32) << 8 | d[i + 2] as u32;
        (v.wrapping_mul(2_654_435_761) >> (32 - HBITS)) as usize
    };
    let none = u32::MAX;
    let mut head = vec![none; 1 << HBITS];
    let mut prev = vec![none; WIN];
    let insert = |head: &mut Vec<u32>, prev: &mut Vec<u32>, i: usize| {
        if i + 3 <= d.len() {
            let h = hash(i);
            prev[i % WIN] = head[h];
            head[h] = i as u32;
        }
    };
    let mut i = 0;
    while i < d.len() {
        let (mut best, mut bdist) = (0usize, 0usize);
        if i + 3 <= d.len() {
            let mut c = head[hash(i)];
            let mut k = 0;
            let lim = (d.len() - i).min(MAXLEN);
            while c != none && k < CHAIN {
                let j = c as usize;
                if i - j > WIN - 1 {
                    break;
                }
                if d[j + best.min(lim - 1)] == d[i + best.min(lim - 1)] {
                    let mut l = 0;
                    while l < lim && d[j + l] == d[i + l] {
                        l += 1;
                    }
                    if l > best {
                        best = l;
                        bdist = i - j;
                        if l == lim {
                            break;
                        }
                    }
                }
                let p = prev[j % WIN];
                if p == none || p as usize >= j {
                    break;
                }
                c = p;
                k += 1;
            }
        }
        if best >= 3 {
            put_match(&mut b, best, bdist);
            for x in i..i + best {
                insert(&mut head, &mut prev, x);
            }
            i += best;
        } else {
            lit(&mut b, d[i] as u32);
            insert(&mut head, &mut prev, i);
            i += 1;
        }
    }
    lit(&mut b, 256);
    b.flush();
    b.out
}

/// A whole .gz file (one member, no name, OS "Unix").
pub fn gzip(d: &[u8]) -> Vec<u8> {
    let mut o = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 3];
    o.extend_from_slice(&deflate(d));
    o.extend_from_slice(&crc32(d).to_le_bytes());
    o.extend_from_slice(&(d.len() as u32).to_le_bytes());
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gunzip(gz: &[u8]) -> Option<Vec<u8>> {
        let mut c = std::process::Command::new("gzip").arg("-dc").stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped()).spawn().ok()?;
        let mut si = c.stdin.take()?;
        let data = gz.to_vec();
        let t = std::thread::spawn(move || { let _ = si.write_all(&data); });
        let o = c.wait_with_output().ok()?;
        t.join().ok()?;
        o.status.success().then_some(o.stdout)
    }

    #[test]
    fn crc_of_known_text() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn round_trips_through_gzip_and_shrinks_logs() {
        let mut log = Vec::new();
        for i in 0..20000u32 {
            log.extend_from_slice(format!("[{}.{:02}] [translate] stat t={} fps_in={}.{} mbit=2.{} hid=0 wifi=60%/VHT1SS_MCS{}\n", i / 10, i % 100, i, 50 + i % 11, i % 10, i % 7, i % 3 + 7).as_bytes());
        }
        let mut rnd = Vec::new();
        let mut x = 0x1234_5678u32;
        for _ in 0..70000 {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            rnd.push(x as u8);
        }
        let cases: Vec<Vec<u8>> = vec![Vec::new(), b"a".to_vec(), b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_vec(),
            "Test’s Iphone\n".repeat(3000).into_bytes(), log.clone(), rnd];
        let Some(_) = gunzip(&gzip(b"x")) else {
            eprintln!("no gzip on this machine: round trip not checked");
            return;
        };
        for c in &cases {
            let z = gzip(c);
            assert_eq!(gunzip(&z).as_deref(), Some(&c[..]), "length {}", c.len());
        }
        let z = gzip(&log);
        assert!(z.len() * 4 < log.len(), "a log shrinks to under a quarter: {} -> {}", log.len(), z.len());
    }
}
