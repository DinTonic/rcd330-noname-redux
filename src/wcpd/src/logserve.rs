//! The log page on the car's Wi-Fi: `wcpd --logserve <mark> <source>...`. NOT RUN ON THE
//! REAL RADIO YET. Test sheet: docs/carplay.md "Logs over Wi-Fi".
//!
//! While the iPhone is on the radio's access point (the one wireless CarPlay uses), Safari at http://192.168.43.1/
//! shows a small page (what the logs cover, their sizes, the build) and one button that downloads a `.tar` of them, so
//! a short car visit needs no card swap.
//!
//! Its own process (run.sh starts it once the access point is up and stops it with the access point: standby, dongle
//! gone, end of the test; a card file `wcp-nologpage` keeps it off), so a fault here cannot touch the translator.
//! Cheap on purpose: nice 10, one client at a time on one thread, its packets marked "background" (IP TOS 0x20, CS1,
//! the lowest Wi-Fi queue), at most 2 MB/s, nothing written anywhere but one log line per download on stdout.
//!
//! Safe on purpose:
//! - it listens on 192.168.43.1 only (the access point's address; never `usb0`, `lo` or 0.0.0.0), port 80 (8080 if
//!   80 is taken). A test may move it with `WCP_LOGSERVE_TEST_ADDR`, to a 127.x.x.x address only;
//! - fixed routes (`GET /`, `GET /logs.tar`; the smaller pieces `/now.tar`, `/radio.tar`, `/card.tar`), nothing
//!   from the client chooses a file; any other path is 404, any other method 405; the request (at most 4 KiB) must
//!   come within 3 s;
//! - only files of the sources run.sh names, each by a fixed rule (never a walk through folders): `run=` the current
//!   start's `*.log` and `*.log.1` straight in our RAM disk (not `hostapd.conf`, `run/ap.env`: they hold the Wi-Fi
//!   password); `old=` the older parts of this start's logs, compressed (`*.gz` in that folder); `prev=` the
//!   previous drive's logs kept on the radio (`/pss2/wcp/lastdrive`: `*.gz`, `*.txt`);
//!   `radio=` `*.txt` straight in `/pss2/wcp/log` (never `/pss2/wcp` itself: `ap-password`, `ssh/`);
//!   `status=`/`history=` one named file each; `native=` the native screen's own records in `/pss2/wcpui`, by name
//!   only (`hmi-history`, `hmi-state`, `hmi-bad`, `hmi-restore`, `nativeui`, `nativeui-off`, `rescued`; never the undo
//!   copies or the patch); `cards=` the first SD card in that mounts file: its 4 highest-numbered
//!   `wcp-logs/NNN` folders (run.sh's own "newest"), only `wcp-*.txt`, `wcp-*.txt.1`, `radio-*.txt` in them, never `wcp-wifi-password.txt`;
//! - names only of letters, digits, `.`, `_`, `-` (no `/`, no leading `.`) and none with `password`, `key`, `host_`,
//!   `authorized`, `.env`, `.conf`, `.pub` in them, whatever the source; symlinks are never followed (checked with
//!   `lstat`, opened with `O_NOFOLLOW`, then `fstat`: a regular file or nothing);
//! - at most 20 MiB and 400 files per download, the current start first, then the radio's, then the card's newest;
//!   what does not fit is named in the archive's `index.txt`.
//!
//! The archive: plain ustar, written here, streamed with no copy in RAM or on flash. Every file's size is taken when
//! the download starts and exactly that many bytes are sent (a log that grows meanwhile is cut there, one that run.sh
//! trimmed meanwhile is padded with zero bytes), so the length is known in advance (`Content-Length`: Safari shows
//! progress).
//!
//! (Seen on the radio: 2 of 3 downloads broke off after 2-5 s with "Broken pipe" when the iPhone's Wi-Fi went off and on,
//! the one received was cut at its end) Each archive ends with `zz-end.txt`: the number of bytes before it and their
//! SHA-256, so a cut download is obvious (no such file at the end) and a whole one can be checked. A download that
//! broke off can be resumed: the answer names the archive (`ETag`) and accepts `Range: bytes=N-`; the same archive
//! (the same files, the sizes taken at its first download) is sent again from byte N for 15 minutes after it was
//! planned (`If-Range` with another archive's name, or later: the whole new archive, 200). The ETag is the
//! archive's name, its total length, the process id and a counter per planned archive: two archives planned in the
//! same second differ, so a resume never joins the bytes of two archives; a `Range` without `If-Range` gets the whole
//! new archive (200) unless it is the only archive ever planned for that piece (then nothing else can be joined; browsers are expected to send `If-Range` when they resume: Safari's on the iPhone not yet seen in the
//! car, the log says when a resume came without it). Logs only grow, so the
//! bytes are the same; one that run.sh trimmed in between differs, and `zz-end.txt` shows it (the hash does not match).
//! The pieces: `/now.tar` this start only, `/radio.tar` the earlier starts and the previous drive kept on the radio,
//! `/card.tar` the SD card's newest folders: smaller, so a break costs less.
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpListener, TcpStream};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const ADDR: Ipv4Addr = Ipv4Addr::new(192, 168, 43, 1);
pub const PORT: u16 = 80;
pub const PORT_ALT: u16 = 8080;
const REQ_MAX: usize = 4096;
const REQ_SECS: u64 = 3;
const RATE: u64 = 2 * 1000 * 1000; // bytes per second
const CAP: u64 = 20 * 1024 * 1024;
const MAX_FILES: usize = 400;
const CARD_STARTS: usize = 4;
const CHUNK: usize = 16 * 1024;
const DL_SECS: u64 = 300;
const ERR_LINES: u32 = 30;
/// How long a planned archive can be resumed with a Range request
const RESUME_SECS: u64 = 15 * 60;
/// The end file's name inside the archive's folder
pub const END_NAME: &str = "zz-end.txt";

fn log(m: &str) {
    println!("[logpage] {m}");
}

/// What run.sh hands over (all optional but the mark).
#[derive(Clone, Debug, Default)]
pub struct Config {
    pub mark: String,
    pub run: Option<PathBuf>,
    pub radio: Option<PathBuf>,
    /// The older parts of this start's logs, compressed; the previous drive's logs
    pub old: Option<PathBuf>,
    pub prev: Option<PathBuf>,
    pub status: Option<PathBuf>,
    pub history: Option<PathBuf>,
    /// The native screen's records (/pss2/wcpui): only the names in NATIVE_NAMES
    pub native: Option<PathBuf>,
    pub mounts: Option<PathBuf>,
    pub cardroot: String,
    pub cap: u64,
    pub rate: u64,
}

impl Config {
    /// `<mark> key=value...`; unknown keys refuse the start (a typo must not serve something else).
    pub fn parse(a: &[String]) -> Result<Config, String> {
        let mut c = Config { cap: CAP, rate: RATE, ..Default::default() };
        let mut it = a.iter();
        c.mark = it.next().ok_or("no build mark given")?.chars().filter(|x| x.is_ascii_graphic()).take(40).collect();
        for kv in it {
            let (k, v) = kv.split_once('=').ok_or_else(|| format!("not key=value: {kv}"))?;
            let p = || (!v.is_empty()).then(|| PathBuf::from(v));
            match k {
                "run" => c.run = p(),
                "radio" => c.radio = p(),
                "old" => c.old = p(),
                "prev" => c.prev = p(),
                "status" => c.status = p(),
                "history" => c.history = p(),
                "native" => c.native = p(),
                "cards" => c.mounts = p(),
                "cardroot" => c.cardroot = v.to_string(),
                // (tests) a smaller cap in KiB, a slower rate in KiB/s; never more than the defaults
                "capk" => c.cap = v.parse::<u64>().ok().filter(|n| (1..=CAP / 1024).contains(n)).ok_or("capk: 1 to 20480")? * 1024,
                "ratek" => c.rate = v.parse::<u64>().ok().filter(|n| (16..=RATE / 1024).contains(n)).ok_or("ratek: 16 to 1953")? * 1024,
                _ => return Err(format!("unknown source {k}")),
            }
        }
        Ok(c)
    }

    /// The part after the last `-` of the mark (`5624-T20` -> `T20`; a plain `5624` stays whole), letters and digits only.
    pub fn short_mark(&self) -> String {
        let s = self.mark.rsplit('-').next().unwrap_or("");
        let s: String = s.chars().filter(|c| c.is_ascii_alphanumeric()).take(12).collect();
        if s.is_empty() { "build".into() } else { s }
    }
}

/// Letters, digits, `.`, `_`, `-`; 1 to 64 characters; no leading `.`; nothing that names a secret.
pub fn name_ok(n: &str) -> bool {
    if n.is_empty() || n.len() > 64 || n.starts_with('.') {
        return false;
    }
    if !n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-') {
        return false;
    }
    let l = n.to_ascii_lowercase();
    !["password", "key", "host_", "authorized", ".env", ".conf", ".pub"].iter().any(|d| l.contains(d))
}

/// `run=`: the current start's logs straight in our RAM disk.
pub fn run_name_ok(n: &str) -> bool {
    name_ok(n) && (n.ends_with(".log") || n.ends_with(".log.1"))
}

/// `native=`: these files of /pss2/wcpui only (each a line or a short list of events), sent as `radio/native-<name>.txt`.
pub const NATIVE_NAMES: [&str; 7] = ["hmi-history", "hmi-state", "hmi-bad", "hmi-restore", "nativeui", "nativeui-off", "rescued"];

/// `radio=`: the radio's own short logs (/pss2/wcp/log).
pub fn radio_name_ok(n: &str) -> bool {
    name_ok(n) && n.ends_with(".txt")
}

/// A card folder's files (run.sh's copies, `radio-*.txt` copies of /pss2/wcp/log; compressed older parts
/// `wcp-*.txt.gz`, the previous drive's `prev-*`).
pub fn card_name_ok(n: &str) -> bool {
    name_ok(n) && (n.starts_with("wcp-") || n.starts_with("radio-") || n.starts_with("prev-"))
        && (n.ends_with(".txt") || n.ends_with(".txt.1") || n.ends_with(".gz"))
}

/// `old=`: compressed older parts of this start's logs.
pub fn old_name_ok(n: &str) -> bool {
    name_ok(n) && n.ends_with(".gz")
}

/// `prev=`: the previous drive's logs on the radio.
pub fn prev_name_ok(n: &str) -> bool {
    name_ok(n) && (n.ends_with(".gz") || n.ends_with(".txt"))
}

/// `NNN`, three digits.
pub fn card_dir_ok(n: &str) -> bool {
    n.len() == 3 && n.bytes().all(|b| b.is_ascii_digit())
}

/// One file of the archive.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
    pub mtime: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub top: String,
    pub entries: Vec<Entry>,
    /// per section: (title, files, bytes)
    pub sections: Vec<(String, usize, u64)>,
    pub skipped: Vec<String>,
    pub card: String,
    pub index: Vec<u8>,
    /// This archive's number in this process, given when it is frozen for resuming (`freeze`), 0 before
    pub serial: u64,
    /// The first archive ever planned for its piece in this process: a `Range` without `If-Range` can only mean
    /// this one, so it may be resumed without the ETag (no other archive of this piece exists to be joined with)
    pub sole: bool,
}

/// Which part of the logs one download holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    /// everything
    All,
    /// this start: the RAM disk's logs, the status file, the older parts
    Now,
    /// the earlier starts and the previous drive kept on the radio
    Radio,
    /// the SD card's newest folders
    Card,
}

impl Part {
    pub fn path(self) -> &'static str {
        match self { Part::All => "/logs.tar", Part::Now => "/now.tar", Part::Radio => "/radio.tar", Part::Card => "/card.tar" }
    }
    fn suffix(self) -> &'static str {
        match self { Part::All => "", Part::Now => "-now", Part::Radio => "-radio", Part::Card => "-card" }
    }
    /// sections 0 this start, 1 earlier starts, 2 previous drive, 3 card
    fn has(self, sec: usize) -> bool {
        match self { Part::All => true, Part::Now => sec == 0, Part::Radio => sec == 1 || sec == 2, Part::Card => sec == 3 }
    }
}

/// A regular file, not a symlink: (size, mtime).
fn plain_file(p: &Path) -> Option<(u64, u64)> {
    let m = fs::symlink_metadata(p).ok()?;
    m.file_type().is_file().then(|| (m.len(), m.mtime().max(0) as u64))
}

fn plain_dir(p: &Path) -> bool {
    fs::symlink_metadata(p).map(|m| m.file_type().is_dir()).unwrap_or(false)
}

/// The names in `dir` that `ok` accepts, regular files only, sorted.
fn files_in(dir: &Path, ok: fn(&str) -> bool) -> Vec<(String, u64, u64)> {
    let mut v = Vec::new();
    if !plain_dir(dir) {
        return v;
    }
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten().take(1000) {
            let Ok(n) = e.file_name().into_string() else { continue };
            if !ok(&n) {
                continue;
            }
            if let Some((s, t)) = plain_file(&dir.join(&n)) {
                v.push((n, s, t));
            }
        }
    }
    v.sort();
    v
}

/// The first SD card's mount point in a mounts file (`/dev/mmcblk*`), octal escapes undone.
pub fn card_mount(mounts: &str) -> Option<String> {
    for l in mounts.lines() {
        let mut f = l.split_whitespace();
        let (Some(dev), Some(mp)) = (f.next(), f.next()) else { continue };
        if dev.starts_with("/dev/mmcblk") {
            return Some(unescape(mp));
        }
    }
    None
}

fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut o = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 3 < b.len() && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c)) {
            o.push((b[i + 1] - b'0') * 64 + (b[i + 2] - b'0') * 8 + (b[i + 3] - b'0'));
            i += 4;
        } else {
            o.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&o).into_owned()
}

fn uptime() -> u64 {
    fs::read_to_string("/proc/uptime").ok().and_then(|s| s.split('.').next().and_then(|x| x.trim().parse().ok())).unwrap_or(0)
}

pub fn kib(n: u64) -> String {
    if n >= 1024 * 1024 { format!("{:.1} MB", n as f64 / 1048576.0) } else { format!("{} KB", n.div_ceil(1024)) }
}

/// What a download holds now (sizes as they are at this moment).
pub fn plan(c: &Config, up: u64) -> Plan {
    plan_part(c, up, Part::All)
}

/// One part of the logs (Part::All: everything, as `plan`).
pub fn plan_part(c: &Config, up: u64, part: Part) -> Plan {
    let mut p = Plan { top: format!("wcp-logs-{}-{}{}", c.short_mark(), up, part.suffix()), ..Default::default() };
    let mut total = 0u64;
    let add = |p: &mut Plan, total: &mut u64, sec: usize, rel: String, path: PathBuf, size: u64, mtime: u64| {
        let name = format!("{}/{}", p.top, rel);
        if !part.has(sec) {
            // another piece's file: not in this one, not named in its index either
        } else if name.len() > 99 {
            p.skipped.push(format!("{rel}: name too long"));
        } else if p.entries.len() >= MAX_FILES {
            p.skipped.push(format!("{rel}: more than {MAX_FILES} files"));
        } else if *total + size > c.cap {
            p.skipped.push(format!("{rel} ({size} bytes): over the {} cap", kib(c.cap)));
        } else {
            *total += size;
            p.sections[sec].1 += 1;
            p.sections[sec].2 += size;
            p.entries.push(Entry { name, path, size, mtime });
        }
    };
    // this start: RAM disk logs, then the status file
    p.sections.push(("This start (radio RAM)".into(), 0, 0));
    if let Some(d) = &c.run {
        for (n, s, t) in files_in(d, run_name_ok) {
            add(&mut p, &mut total, 0, format!("this-start/{n}"), d.join(&n), s, t);
        }
    }
    if let Some(f) = &c.status {
        if let Some(n) = f.file_name().and_then(|n| n.to_str()).filter(|n| name_ok(n)) {
            if let Some((s, t)) = plain_file(f) {
                add(&mut p, &mut total, 0, format!("this-start/{n}"), f.clone(), s, t);
            }
        }
    }
    // Its older parts, compressed (newest first: the cap leaves out the oldest)
    if let Some(d) = &c.old {
        let mut v = files_in(d, old_name_ok);
        v.reverse();
        for (n, s, t) in v {
            add(&mut p, &mut total, 0, format!("this-start/older/{n}"), d.join(&n), s, t);
        }
    }
    // earlier starts kept on the radio
    p.sections.push(("Earlier starts (kept on the radio)".into(), 0, 0));
    if let Some(f) = &c.history {
        if let Some(n) = f.file_name().and_then(|n| n.to_str()).filter(|n| name_ok(n)) {
            if let Some((s, t)) = plain_file(f) {
                add(&mut p, &mut total, 1, format!("radio/{n}"), f.clone(), s, t);
            }
        }
    }
    if let Some(d) = &c.radio {
        for (n, s, t) in files_in(d, radio_name_ok) {
            add(&mut p, &mut total, 1, format!("radio/{n}"), d.join(&n), s, t);
        }
    }
    if let Some(d) = &c.native {
        for n in NATIVE_NAMES {
            if let Some((s, t)) = plain_file(&d.join(n)) {
                add(&mut p, &mut total, 1, format!("radio/native-{n}.txt"), d.join(n), s, t);
            }
        }
    }
    // The previous drive (compressed at its standby)
    p.sections.push(("Previous drive (kept on the radio)".into(), 0, 0));
    if let Some(d) = &c.prev {
        for (n, s, t) in files_in(d, prev_name_ok) {
            add(&mut p, &mut total, 2, format!("previous-drive/{n}"), d.join(&n), s, t);
        }
    }
    // the card: newest folders first
    p.sections.push((format!("SD card (newest {CARD_STARTS} starts)"), 0, 0));
    p.card = "no SD card".into();
    if let Some(mf) = &c.mounts {
        if let Some(mp) = fs::read_to_string(mf).ok().as_deref().and_then(card_mount) {
            let w = PathBuf::from(format!("{}{}", c.cardroot, mp)).join("wcp-logs");
            // newest = highest number, as run.sh counts them (logdirs, nmcap); never the folder's date: the radio's
            // clock is not known to be right
            let mut dirs: Vec<String> = Vec::new();
            if plain_dir(&w) {
                if let Ok(rd) = fs::read_dir(&w) {
                    for e in rd.flatten().take(2000) {
                        let Ok(n) = e.file_name().into_string() else { continue };
                        if !card_dir_ok(&n) {
                            continue;
                        }
                        if plain_dir(&w.join(&n)) {
                            dirs.push(n);
                        }
                    }
                }
            }
            dirs.sort_by(|a, b| b.cmp(a));
            let all = dirs.len();
            dirs.truncate(CARD_STARTS);
            p.card = if all == 0 {
                "SD card in, no wcp-logs folders".into()
            } else {
                format!("SD card in: {} of {all} wcp-logs folders ({})", dirs.len(), dirs.join(", "))
            };
            for d in dirs {
                for (n, s, t) in files_in(&w.join(&d), card_name_ok) {
                    add(&mut p, &mut total, 3, format!("card/{d}/{n}"), w.join(&d).join(&n), s, t);
                }
            }
        }
    }
    // index.txt first in the archive
    let mut ix = String::new();
    ix.push_str(&format!("wcp log download, build {}, radio up {} s\n{}\n\n", c.mark, up, p.card));
    for (t, n, b) in &p.sections {
        ix.push_str(&format!("{t}: {n} files, {b} bytes\n"));
    }
    ix.push_str("\nfiles (sizes when the download started):\n");
    for e in &p.entries {
        ix.push_str(&format!("  {} {}\n", e.name.split_once('/').map(|x| x.1).unwrap_or(&e.name), e.size));
    }
    if !p.skipped.is_empty() {
        ix.push_str("\nnot included:\n");
        for s in &p.skipped {
            ix.push_str(&format!("  {s}\n"));
        }
    }
    p.index = ix.into_bytes();
    p
}

// ---- the tar writer (POSIX ustar)

fn octal(field: &mut [u8], v: u64) {
    let w = field.len() - 1;
    let s = format!("{:0w$o}", v, w = w);
    let s = s.as_bytes();
    let s = &s[s.len().saturating_sub(w)..];
    field[..w].copy_from_slice(s);
    field[w] = 0;
}

/// One 512-byte ustar header for a regular file (mode 0644, owner 0). `name` at most 99 bytes.
pub fn header(name: &str, size: u64, mtime: u64) -> [u8; 512] {
    let mut h = [0u8; 512];
    let n = name.as_bytes();
    let n = &n[..n.len().min(99)];
    h[..n.len()].copy_from_slice(n);
    octal(&mut h[100..108], 0o644);
    octal(&mut h[108..116], 0);
    octal(&mut h[116..124], 0);
    octal(&mut h[124..136], size);
    octal(&mut h[136..148], mtime);
    h[156] = b'0';
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    h[265..269].copy_from_slice(b"root");
    h[297..301].copy_from_slice(b"root");
    h[148..156].copy_from_slice(b"        ");
    let sum: u32 = h.iter().map(|&b| b as u32).sum();
    let s = format!("{:06o}\0 ", sum);
    h[148..156].copy_from_slice(s.as_bytes());
    h
}

fn pad(n: u64) -> u64 {
    (512 - n % 512) % 512
}

/// The archive's length: headers, data padded to 512, the end file, two zero blocks at the end.
pub fn tar_len(sizes: impl Iterator<Item = u64>) -> u64 {
    let e = end_len() as u64;
    sizes.map(|s| 512 + s + pad(s)).sum::<u64>() + 512 + e + pad(e) + 1024
}

/// The end file's text: always end_len() bytes.
pub fn end_text(before: u64, sha: &[u8]) -> String {
    let hex: String = sha.iter().map(|b| format!("{b:02x}")).collect();
    format!("complete download: {before:>14} bytes before this file\nsha256 of them: {hex}\nA download cut short has no such file at its end.\n")
}
/// The end file's length (the same for every archive: the count is padded to 14 digits).
pub fn end_len() -> usize {
    end_text(0, &[0u8; 32]).len()
}

/// Hashes every byte written (for the end file) and passes on only those from byte `skip` (a resumed
/// download), counting what it passed on.
struct Tee<'a, W: Write> {
    w: &'a mut W,
    h: Sha256,
    at: u64,
    skip: u64,
}

impl<W: Write> Write for Tee<'_, W> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let end = self.at + b.len() as u64;
        if end > self.skip {
            let from = self.skip.saturating_sub(self.at) as usize;
            self.w.write_all(&b[from..])?;
        }
        self.h.update(b);
        self.at = end;
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.w.flush()
    }
}

/// Exactly `size` bytes from `r` (fewer there: zero bytes), then the block padding.
pub fn entry_data<R: Read, W: Write>(w: &mut W, r: &mut R, size: u64, buf: &mut [u8]) -> io::Result<()> {
    let mut left = size;
    let mut eof = false;
    while left > 0 {
        let want = (buf.len() as u64).min(left) as usize;
        let got = if eof { 0 } else { r.read(&mut buf[..want])? };
        if got == 0 {
            eof = true;
            buf[..want].fill(0);
            w.write_all(&buf[..want])?;
            left -= want as u64;
        } else {
            w.write_all(&buf[..got])?;
            left -= got as u64;
        }
    }
    let z = [0u8; 512];
    w.write_all(&z[..pad(size) as usize])
}

/// The whole archive: index.txt, then the plan's files (an unreadable one: zero bytes of its size), then the
/// end file with the byte count and SHA-256 of everything before it. Only the bytes from `skip` on are written (a
/// resumed download).
pub fn write_tar<W: Write>(out: &mut W, p: &Plan, opened: &mut usize, skip: u64) -> io::Result<()> {
    let mut t = Tee { w: out, h: Sha256::new(), at: 0, skip };
    let w = &mut t;
    let mut buf = vec![0u8; CHUNK];
    w.write_all(&header(&format!("{}/index.txt", p.top), p.index.len() as u64, 0))?;
    entry_data(w, &mut &p.index[..], p.index.len() as u64, &mut buf)?;
    for e in &p.entries {
        w.write_all(&header(&e.name, e.size, e.mtime))?;
        match open_plain(&e.path) {
            Some(mut f) => {
                *opened += 1;
                entry_data(w, &mut f, e.size, &mut buf)?
            }
            None => entry_data(w, &mut io::empty(), e.size, &mut buf)?,
        }
    }
    let end = end_text(w.at, &w.h.clone().finalize());
    debug_assert_eq!(end.len(), end_len());
    w.write_all(&header(&format!("{}/{END_NAME}", p.top), end.len() as u64, 0))?;
    entry_data(w, &mut end.as_bytes(), end.len() as u64, &mut buf)?;
    w.write_all(&[0u8; 1024])?;
    w.flush()
}

/// Opened without following a symlink (`O_NOFOLLOW`, `O_NONBLOCK` so a FIFO cannot hang it), then a regular file only.
pub fn open_plain(p: &Path) -> Option<File> {
    let f = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(p).ok()?;
    f.metadata().ok().filter(|m| m.file_type().is_file()).map(|_| f)
}

/// At most `rate` bytes per second, and never past `deadline`.
struct Paced<W: Write> {
    w: W,
    rate: u64,
    t0: Instant,
    sent: u64,
    deadline: Instant,
}

impl<W: Write> Write for Paced<W> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        if Instant::now() > self.deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "download took too long"));
        }
        let n = self.w.write(&b[..b.len().min(CHUNK)])?;
        self.sent += n as u64;
        let due = Duration::from_micros(self.sent.saturating_mul(1_000_000) / self.rate.max(1));
        let el = self.t0.elapsed();
        if due > el {
            std::thread::sleep(due - el);
        }
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.w.flush()
    }
}

// ---- HTTP

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Req {
    Page,
    Tar(Part),
    NotFound,
    Method,
    Bad,
}

/// The request line only: `GET / HTTP/1.x` or `GET /logs.tar HTTP/1.x`; nothing from the client picks a file.
pub fn parse_request(buf: &[u8]) -> Req {
    let Some(end) = buf.iter().position(|&b| b == b'\n') else { return Req::Bad };
    let line = &buf[..end];
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    if line.is_empty() || !line.iter().all(|&b| (0x20..0x7f).contains(&b)) {
        return Req::Bad;
    }
    let Ok(line) = std::str::from_utf8(line) else { return Req::Bad };
    let f: Vec<&str> = line.split(' ').collect();
    if f.len() != 3 || !f[2].starts_with("HTTP/1.") || f[0].is_empty() {
        return Req::Bad;
    }
    if f[0] != "GET" {
        return Req::Method;
    }
    match f[1] {
        "/" => Req::Page,
        "/logs.tar" => Req::Tar(Part::All),
        "/now.tar" => Req::Tar(Part::Now),
        "/radio.tar" => Req::Tar(Part::Radio),
        "/card.tar" => Req::Tar(Part::Card),
        _ => Req::NotFound,
    }
}

/// A header's value (name any case), the first one only.
fn header_value<'a>(req: &'a str, name: &str) -> Option<&'a str> {
    req.lines().skip(1).find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case(name).then(|| v.trim())
    })
}

/// `Range: bytes=N-` (the only form a resumed download uses), with its `If-Range` if any. Anything else:
/// None (the whole archive is sent).
pub fn parse_range(req: &[u8]) -> Option<(u64, Option<String>)> {
    let r = std::str::from_utf8(req).ok()?;
    let v = header_value(r, "Range")?;
    let n = v.strip_prefix("bytes=")?.strip_suffix('-')?;
    if n.is_empty() || n.len() > 15 || !n.bytes().all(|b| b.is_ascii_digit()) { return None; }
    Some((n.parse().ok()?, header_value(r, "If-Range").map(|x| x.to_string())))
}

/// The archive's ETag: its name, total length, the process id and its serial (with the name only, two
/// archives of one piece planned in the same second would share it).
pub fn etag(p: &Plan) -> String {
    format!("\"{}-{}-{}-{}\"", p.top, plan_len(p), std::process::id(), p.serial)
}

/// The archive's whole length in bytes (tar headers, the index, the files, `zz-end.txt`, the end blocks).
pub fn plan_len(p: &Plan) -> u64 {
    tar_len(std::iter::once(p.index.len() as u64).chain(p.entries.iter().map(|e| e.size)))
}

/// Keep `p` as `part`'s archive for resuming (replacing the one before), with the next serial; returns it.
pub fn freeze(frozen: &mut Frozen, part: Part, mut p: Plan) -> Plan {
    static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    p.serial = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    // entries are never dropped when they expire (at most one per piece), so "any before" covers the whole process
    p.sole = !frozen.iter().any(|(q, _, _)| *q == part);
    frozen.retain(|(q, _, _)| *q != part);
    frozen.push((part, p.clone(), Instant::now()));
    p
}

/// A resumed download: `part`'s frozen archive from byte N, within RESUME_SECS of its planning. Only with
/// an `If-Range` that is that very archive's ETag, or without `If-Range` when it is the only archive ever planned for
/// this piece (`sole`), and N inside it; else None (a whole new archive is sent).
pub fn resume_of(frozen: &Frozen, part: Part, range: Option<&(u64, Option<String>)>) -> Option<(Plan, u64)> {
    let (from, ifr) = range?;
    let (_, p, at) = frozen.iter().find(|(q, _, _)| *q == part)?;
    let ok = match ifr.as_deref() { Some(t) => t == etag(p), None => p.sole };
    (ok && *from < plan_len(p) && at.elapsed() < Duration::from_secs(RESUME_SECS)).then(|| (p.clone(), *from))
}

/// The request's head, at most REQ_MAX bytes within REQ_SECS (None: nothing usable came).
fn read_request(s: &mut TcpStream) -> Option<Vec<u8>> {
    let t0 = Instant::now();
    let mut buf = Vec::with_capacity(512);
    let mut b = [0u8; 512];
    loop {
        if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.windows(2).any(|w| w == b"\n\n") {
            return Some(buf);
        }
        if buf.len() >= REQ_MAX || t0.elapsed() >= Duration::from_secs(REQ_SECS) {
            return (buf.contains(&b'\n') && buf.len() < REQ_MAX).then_some(buf).or(Some(Vec::new()));
        }
        match s.read(&mut b) {
            Ok(0) => return (!buf.is_empty()).then_some(buf),
            Ok(n) => buf.extend_from_slice(&b[..n.min(REQ_MAX - buf.len())]),
            Err(_) => return (buf.contains(&b'\n')).then_some(buf),
        }
    }
}

fn head(code: &str, ctype: &str, len: u64, extra: &str) -> String {
    format!("HTTP/1.0 {code}\r\nContent-Type: {ctype}\r\nContent-Length: {len}\r\nCache-Control: no-store\r\nConnection: close\r\n{extra}\r\n")
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

pub fn tar_name(p: &Plan) -> String {
    format!("{}.tar", p.top)
}

/// The page: what the download holds, its size, the build, one button. No JavaScript.
pub fn page(c: &Config, p: &Plan, up: u64) -> String {
    let total = tar_len(std::iter::once(p.index.len() as u64).chain(p.entries.iter().map(|e| e.size)));
    let mut rows = String::new();
    for (t, n, b) in &p.sections {
        rows.push_str(&format!("<tr><td>{}</td><td>{n} files</td><td>{}</td></tr>", esc(t), kib(*b)));
    }
    let skipped = if p.skipped.is_empty() {
        String::new()
    } else {
        format!("<p>{} file(s) left out (over {} or {} files); the list is in index.txt.</p>", p.skipped.len(), kib(c.cap), MAX_FILES)
    };
    // The smaller pieces (a break costs less), and how to see a whole download
    let piece = |part: Part, what: &str| {
        let q = plan_part(c, up, part);
        let n = tar_len(std::iter::once(q.index.len() as u64).chain(q.entries.iter().map(|e| e.size)));
        format!("<a class=\"s\" href=\"{}\" download=\"{}\">{what} ({})</a>", part.path(), esc(&tar_name(&q)), kib(n))
    };
    let pieces = format!(
        "<p>Or in smaller pieces: {} {} {}</p><p><small>A whole download ends with {END_NAME} (its size and SHA-256); \
without it the download was cut: download again (Safari can resume it for 15 minutes).</small></p>",
        piece(Part::Now, "this start"),
        piece(Part::Radio, "earlier starts"),
        piece(Part::Card, "SD card")
    );
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
<title>RCD330 logs</title><style>body{{font-family:-apple-system,Helvetica,sans-serif;margin:1em;font-size:17px;line-height:1.4}}\
table{{border-collapse:collapse;width:100%}}td{{padding:.35em .3em;border-bottom:1px solid #ccc}}td+td{{text-align:right;white-space:nowrap}}\
a.s{{display:block;margin:.5em 0;padding:.6em;text-align:center;border:1px solid #0a6;color:#0a6;border-radius:.6em;text-decoration:none}}\
a.b{{display:block;margin:1.2em 0;padding:.9em;text-align:center;background:#0a6;color:#fff;border-radius:.6em;text-decoration:none;font-size:1.2em}}\
small{{color:#666}}</style></head><body><h2>RCD330 wireless CarPlay logs</h2>\
<p>Build <b>{}</b> &middot; radio up {} s<br>Address: <b>car.local/</b> (or 192.168.43.1)</p><table>{rows}</table><p>{}</p>\
<a class=\"b\" href=\"/logs.tar\" download=\"{}\">Download logs</a>\
<p>{} (.tar){skipped}</p>{pieces}<p><small>Safari saves it in Files &gt; Downloads. Send it to the Mac (AirDrop). \
Only one download at a time; the page never changes anything on the radio.</small></p></body></html>\n",
        esc(&c.mark),
        up,
        esc(&p.card),
        esc(&tar_name(p)),
        kib(total)
    )
}

fn setopt(fd: i32, level: i32, opt: i32, v: libc::c_int) {
    unsafe { libc::setsockopt(fd, level, opt, &v as *const _ as *const libc::c_void, std::mem::size_of::<libc::c_int>() as libc::socklen_t) };
}

/// The last archive planned per piece, for a resumed download: (piece, plan, when).
pub type Frozen = Vec<(Part, Plan, Instant)>;

/// One connection, start to end. Returns a line for the log (downloads and faults only).
fn serve(c: &Config, mut s: TcpStream, peer: SocketAddr, frozen: &mut Frozen) -> Option<String> {
    let fd = s.as_raw_fd();
    setopt(fd, libc::IPPROTO_IP, libc::IP_TOS, 0x20); // DSCP CS1: background
    setopt(fd, libc::SOL_SOCKET, libc::SO_SNDBUF, 32 * 1024);
    let _ = s.set_read_timeout(Some(Duration::from_secs(REQ_SECS)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(10)));
    let _ = s.set_nodelay(false);
    let req = read_request(&mut s)?;
    let r = parse_request(&req);
    let up = uptime();
    let out = match r {
        Req::Page => {
            let p = plan(c, up);
            let body = page(c, &p, up);
            let _ = s.write_all(head("200 OK", "text/html; charset=utf-8", body.len() as u64, "").as_bytes());
            let _ = s.write_all(body.as_bytes());
            None
        }
        Req::Tar(part) => {
            let t0 = Instant::now();
            // Expired archives stay listed (one per piece) so `freeze` knows a piece had one; resume_of checks the age
            // A resumed download: the same archive (files and sizes as first planned) from byte N
            let range = parse_range(&req);
            let (p, from) = match resume_of(frozen, part, range.as_ref()) {
                Some(x) => x,
                None => (freeze(frozen, part, plan_part(c, up, part)), 0),
            };
            let len = plan_len(&p);
            let name = tar_name(&p);
            let extra = format!("Content-Disposition: attachment; filename=\"{name}\"\r\nAccept-Ranges: bytes\r\nETag: {}\r\n{}", etag(&p),
                if from > 0 { format!("Content-Range: bytes {from}-{}/{len}\r\n", len - 1) } else { String::new() });
            let code = if from > 0 { "206 Partial Content" } else { "200 OK" };
            let mut w = Paced { w: &mut s, rate: c.rate, t0, sent: 0, deadline: t0 + Duration::from_secs(DL_SECS) };
            let mut opened = 0;
            let res = w
                .write_all(head(code, "application/x-tar", len - from, &extra).as_bytes())
                .and_then(|_| write_tar(&mut w, &p, &mut opened, from));
            let sent = w.sent;
            let secs = t0.elapsed().as_secs_f32();
            let what = if from > 0 { format!("{name} (resumed from byte {from})") } else { name.clone() };
            if range.is_some() && from == 0 {
                let why = if range.as_ref().map_or(false, |(_, ifr)| ifr.is_none()) { "came without If-Range" } else { "asked for an archive that is gone or another one" };
                log(&format!("a resume of {} {why}: the whole new archive is sent", part.path()));
            }
            Some(match res {
                Ok(()) => format!(
                    "download {what} to {}: {} files ({} opened), {} KiB in {secs:.1} s{}",
                    peer.ip(),
                    p.entries.len(),
                    opened,
                    (len - from) / 1024,
                    if p.skipped.is_empty() { String::new() } else { format!("; {} left out (see index.txt)", p.skipped.len()) }
                ),
                Err(e) => format!("download {what} to {} ended early after {} of {} KiB, {secs:.1} s: {e} (it can be resumed for {} min)", peer.ip(), sent / 1024, (len - from) / 1024, RESUME_SECS / 60),
            })
        }
        Req::NotFound => {
            let b = "not here: only /, /logs.tar, /now.tar, /radio.tar, /card.tar\n";
            let _ = s.write_all(head("404 Not Found", "text/plain", b.len() as u64, "").as_bytes());
            let _ = s.write_all(b.as_bytes());
            None
        }
        Req::Method => {
            let _ = s.write_all(head("405 Method Not Allowed", "text/plain", 0, "Allow: GET\r\n").as_bytes());
            None
        }
        Req::Bad => {
            let _ = s.write_all(head("400 Bad Request", "text/plain", 0, "").as_bytes());
            None
        }
    };
    let _ = s.flush();
    let _ = s.shutdown(Shutdown::Write);
    out
}

/// Where to listen: 192.168.43.1 (port 80, then 8080), or a test's 127.x.x.x:port.
pub fn test_addr(v: Option<&str>) -> Result<Option<SocketAddrV4>, String> {
    let Some(v) = v.filter(|v| !v.is_empty()) else { return Ok(None) };
    let a: SocketAddrV4 = v.parse().map_err(|_| format!("WCP_LOGSERVE_TEST_ADDR {v}: not ip:port"))?;
    if a.ip().octets()[0] != 127 {
        return Err(format!("WCP_LOGSERVE_TEST_ADDR {v}: only 127.x.x.x (tests); the radio listens on {ADDR} only"));
    }
    Ok(Some(a))
}

fn bind() -> Result<TcpListener, String> {
    let mut last = String::new();
    for i in 0..20 {
        for port in [PORT, PORT_ALT] {
            match TcpListener::bind(SocketAddrV4::new(ADDR, port)) {
                Ok(l) => return Ok(l),
                Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
                    last = format!("port {port} taken ({e})");
                    continue;
                }
                Err(e) => {
                    last = format!("{ADDR}:{port}: {e}");
                    break;
                }
            }
        }
        if i == 0 {
            log(&format!("cannot listen yet ({last}); trying again every second for 20 s"));
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    Err(last)
}

/// `wcpd --logserve <mark> <source>...`: runs until killed (TERM: the default action ends it). Exit status 2: bad
/// arguments; 1: could not listen.
pub fn main(a: &[String]) -> i32 {
    let c = match Config::parse(a) {
        Ok(c) => c,
        Err(e) => {
            log(&format!("not started: {e}"));
            return 2;
        }
    };
    let l = match test_addr(std::env::var("WCP_LOGSERVE_TEST_ADDR").ok().as_deref()) {
        Err(e) => {
            log(&format!("not started: {e}"));
            return 2;
        }
        Ok(Some(t)) => match TcpListener::bind(t) {
            Ok(l) => l,
            Err(e) => {
                log(&format!("cannot listen on {t}: {e}"));
                return 1;
            }
        },
        Ok(None) => match bind() {
            Ok(l) => l,
            Err(e) => {
                log(&format!("cannot listen: {e}; no log page in this start"));
                return 1;
            }
        },
    };
    let nice = unsafe { libc::setpriority(libc::PRIO_PROCESS as _, 0, 10) };
    let at = l.local_addr().map(|a| a.to_string()).unwrap_or_else(|_| "?".into());
    setopt(l.as_raw_fd(), libc::IPPROTO_IP, libc::IP_TOS, 0x20);
    log(&format!(
        "log page on http://{at}/ (also http://{ALIAS}/ while wcpd answers mDNS; build {}; nice {}; background traffic class; at most {} KiB/s, {} per download)",
        c.mark,
        if nice == 0 { "10" } else { "unchanged" },
        c.rate / 1024,
        kib(c.cap)
    ));
    let mut errs = 0u32;
    let mut frozen: Frozen = Vec::new();
    loop {
        match l.accept() {
            Ok((s, peer)) => {
                if let Some(line) = serve(&c, s, peer, &mut frozen) {
                    log(&line);
                }
            }
            Err(e) => {
                errs += 1;
                if errs <= ERR_LINES {
                    log(&format!("accept: {e}"));
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
}

// ---- a name to type in Safari: `car.local`

/// The log page's short name. The translator's mDNS responder (probe.rs, in the main wcpd process: the IPv6 socket on
/// wlan0 and the IPv4 queries its mDNS watch sees there) answers a query for it with the access point's IPv4 address,
/// plus an NSEC record saying it has no other address (no IPv6: this page listens on IPv4 only, so Safari must not
/// try IPv6 first). Nothing else changes in its answers; `rcd330air.local` stays as it was (A and AAAA in its
/// announcement). With wcpd itself not running (it ended by itself) the name does not resolve: 192.168.43.1 still works.
pub const ALIAS: &str = "car.local";

/// The answer to an mDNS packet if it is a query that asks for `car.local` (any type, any case); None otherwise.
pub fn alias_reply(p: &[u8], v4: Option<[u8; 4]>) -> Option<Vec<u8>> {
    let v4 = v4?;
    if p.len() < 12 || p[2] & 0x80 != 0 {
        return None; // answers (ours, others') are never answered
    }
    let (q, _) = crate::probe::names(p)?;
    if !q.iter().any(|n| n.eq_ignore_ascii_case(ALIAS)) {
        return None;
    }
    const NAME: [u8; 11] = [3, b'c', b'a', b'r', 5, b'l', b'o', b'c', b'a', b'l', 0];
    let mut o = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 1];
    let rr = |o: &mut Vec<u8>, ty: u16, data: &[u8]| {
        o.extend_from_slice(&NAME);
        o.extend_from_slice(&ty.to_be_bytes());
        o.extend_from_slice(&0x8001u16.to_be_bytes()); // IN, cache flush (the name is ours alone)
        o.extend_from_slice(&120u32.to_be_bytes());
        o.extend_from_slice(&(data.len() as u16).to_be_bytes());
        o.extend_from_slice(data);
    };
    rr(&mut o, 1, &v4);
    let mut nsec = NAME.to_vec();
    nsec.extend_from_slice(&[0, 1, 0x40]); // window 0, 1 byte: type 1 (A) only
    rr(&mut o, 47, &nsec);
    Some(o)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("wcp-logserve-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// A minimal reader of our own archives: (name, data) per member; checks every header's checksum.
    fn untar(b: &[u8]) -> Vec<(String, Vec<u8>)> {
        let mut v = Vec::new();
        let mut i = 0;
        while i + 512 <= b.len() {
            let h = &b[i..i + 512];
            if h.iter().all(|&x| x == 0) {
                break;
            }
            let mut c = h.to_vec();
            c[148..156].fill(b' ');
            let sum: u32 = c.iter().map(|&x| x as u32).sum();
            let stored = u32::from_str_radix(std::str::from_utf8(&h[148..154]).unwrap(), 8).unwrap();
            assert_eq!(sum, stored, "checksum");
            assert_eq!(&h[257..263], b"ustar\0");
            let name = String::from_utf8(h[..100].iter().take_while(|&&x| x != 0).copied().collect()).unwrap();
            let size = u64::from_str_radix(std::str::from_utf8(&h[124..135]).unwrap(), 8).unwrap() as usize;
            v.push((name, b[i + 512..i + 512 + size].to_vec()));
            i += 512 + size + pad(size as u64) as usize;
        }
        v
    }

    #[test]
    fn tar_matches_its_length_and_system_tar() {
        let d = tmp("tar");
        fs::write(d.join("a.log"), b"hello\n").unwrap();
        fs::write(d.join("b.log"), vec![b'x'; 1500]).unwrap();
        let c = Config { mark: "5624-T20".into(), run: Some(d.clone()), cap: CAP, rate: RATE, ..Default::default() };
        let p = plan(&c, 77);
        assert_eq!(p.top, "wcp-logs-T20-77");
        let mut out = Vec::new();
        let mut n = 0;
        write_tar(&mut out, &p, &mut n, 0).unwrap();
        assert_eq!(n, 2);
        assert_eq!(out.len() as u64, tar_len(std::iter::once(p.index.len() as u64).chain(p.entries.iter().map(|e| e.size))));
        assert_eq!(out.len() % 512, 0);
        let m = untar(&out);
        assert_eq!(m.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["wcp-logs-T20-77/index.txt", "wcp-logs-T20-77/this-start/a.log", "wcp-logs-T20-77/this-start/b.log", "wcp-logs-T20-77/zz-end.txt"]);
        assert_eq!(m[1].1, b"hello\n");
        assert_eq!(m[2].1.len(), 1500);
        // the system's tar reads it the same (where there is one)
        let f = d.join("out.tar");
        fs::write(&f, &out).unwrap();
        if let Ok(o) = std::process::Command::new("tar").arg("-tf").arg(&f).output() {
            if o.status.success() {
                let l = String::from_utf8_lossy(&o.stdout);
                assert_eq!(l.lines().collect::<Vec<_>>(), ["wcp-logs-T20-77/index.txt", "wcp-logs-T20-77/this-start/a.log", "wcp-logs-T20-77/this-start/b.log", "wcp-logs-T20-77/zz-end.txt"]);
                let x = std::process::Command::new("tar").arg("-xOf").arg(&f).arg("wcp-logs-T20-77/this-start/a.log").output().unwrap();
                assert_eq!(x.stdout, b"hello\n");
            }
        }
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn file_that_changes_during_the_download() {
        // shorter than announced (run.sh trimmed it): zero bytes; longer (it grew): cut at the announced size
        let mut out = Vec::new();
        let mut buf = vec![0u8; 7];
        entry_data(&mut out, &mut &b"abc"[..], 10, &mut buf).unwrap();
        assert_eq!(out.len(), 512);
        assert_eq!(&out[..10], b"abc\0\0\0\0\0\0\0");
        let mut out = Vec::new();
        entry_data(&mut out, &mut &b"abcdefghijkl"[..], 5, &mut buf).unwrap();
        assert_eq!(&out[..5], b"abcde");
        assert!(out[5..].iter().all(|&b| b == 0));
        assert_eq!(out.len(), 512);
        let mut out = Vec::new();
        entry_data(&mut out, &mut io::empty(), 0, &mut buf).unwrap();
        assert!(out.is_empty());
    }

    #[test]
    fn header_fields() {
        let h = header("x/y.log", 0o1234, 1_700_000_000);
        assert_eq!(&h[124..136], b"00000001234\0");
        assert_eq!(h[156], b'0');
        assert_eq!(&h[100..108], b"0000644\0");
        // an 8 GiB size still fits 11 octal digits
        let h = header("x", 8 * 1024 * 1024 * 1024 - 1, 0);
        assert_eq!(&h[124..136], b"77777777777\0");
    }

    #[test]
    fn names() {
        for n in ["wcpd.log", "translate.log", "vmf.log.1", "result.log", "ssh.log", "load.log"] {
            assert!(run_name_ok(n), "{n}");
        }
        for n in ["hostapd.conf", "udhcpd.conf", "ap.env", "leases", "ap-password", "../wcpd.log", "a/b.log", ".hidden.log", "x.log.2",
            "host_ed25519.log", "authorized_keys.log", "key.log", "wcp-wifi-password.log", "", "a b.log", "wcpd.log\n"] {
            assert!(!run_name_ok(n), "{n:?}");
        }
        assert!(radio_name_ok("summary.txt") && radio_name_ok("crash-1.txt") && !radio_name_ok("ap-password") && !radio_name_ok("mode"));
        for n in ["wcp-result.txt", "wcp-vmf.txt.1", "radio-summary.txt", "wcp-ssh.txt", "wcp-pairing.txt"] {
            assert!(card_name_ok(n), "{n}");
        }
        assert!(card_name_ok("wcp-translate.003.txt.gz") && card_name_ok("prev-wcpd.log.gz") && card_name_ok("prev-info.txt"));
        assert!(old_name_ok("wcpd.001.log.gz") && !old_name_ok("wcpd.log") && !old_name_ok("ap-password.gz"));
        assert!(prev_name_ok("info.txt") && prev_name_ok("vmf.log.gz") && !prev_name_ok("ap-password.gz") && !prev_name_ok("mode"));
        for n in ["wcp-wifi-password.txt", "wcp-ssh-key.pub", "wcp-normal", "wcp-test.used", "notes.txt", "wcp-x.txt.2", "wcp-wifi-password.txt.gz"] {
            assert!(!card_name_ok(n), "{n}");
        }
        assert!(card_dir_ok("007") && !card_dir_ok("07") && !card_dir_ok("0007") && !card_dir_ok("..1"));
    }

    #[test]
    fn etag_unique_and_resume_only_with_its_if_range() {
        // two archives of one piece planned in the same second (the same name), one file grown in between
        let mk = |size: u64| Plan { top: "wcp-logs-T28-100-now".into(), index: b"index\n".to_vec(),
            entries: vec![Entry { name: "this-start/wcpd.log".into(), path: PathBuf::from("/x"), size, mtime: 0 }], ..Default::default() };
        let mut frozen: Frozen = Vec::new();
        let a = freeze(&mut frozen, Part::Now, mk(5000));
        let ea = etag(&a);
        assert!(a.sole);
        // the only archive of this piece so far: a Range without If-Range resumes it
        assert_eq!(resume_of(&frozen, Part::Now, Some((100, None)).as_ref()).map(|(p, f)| (p.serial, f)), Some((a.serial, 100)));
        assert!(ea.starts_with("\"wcp-logs-T28-100-now-") && ea.ends_with('"') && !ea[1..ea.len() - 1].contains('"'), "{ea}");
        // resumed with its own If-Range: the frozen archive from byte N
        let r = |from: u64, ifr: Option<&str>| Some((from, ifr.map(String::from)));
        assert_eq!(resume_of(&frozen, Part::Now, r(100, Some(&ea)).as_ref()).map(|(p, f)| (p.serial, f)), Some((a.serial, 100)));
        // the same name and even the same length planned again: another ETag
        let b = freeze(&mut frozen, Part::Now, mk(5000));
        assert_ne!(etag(&b), ea);
        assert_eq!(frozen.len(), 1);
        assert!(!b.sole);
        // the first archive's If-Range after the second was planned: no resume (a whole new archive, 200)
        assert!(resume_of(&frozen, Part::Now, r(100, Some(&ea)).as_ref()).is_none());
        let c = freeze(&mut frozen, Part::Now, mk(9000));
        assert_ne!(etag(&c), etag(&b));
        // Range without If-Range, another piece, a start past the end, no Range: no resume
        assert!(resume_of(&frozen, Part::Now, r(100, None).as_ref()).is_none());
        assert!(resume_of(&frozen, Part::Card, r(100, Some(&etag(&c))).as_ref()).is_none());
        assert!(resume_of(&frozen, Part::Now, r(plan_len(&c), Some(&etag(&c))).as_ref()).is_none());
        assert!(resume_of(&frozen, Part::Now, None).is_none());
        assert!(resume_of(&frozen, Part::Now, r(plan_len(&c) - 1, Some(&etag(&c))).as_ref()).is_some());
    }

    #[test]
    fn requests() {
        assert_eq!(parse_request(b"GET / HTTP/1.1\r\nHost: 192.168.43.1\r\n\r\n"), Req::Page);
        assert_eq!(parse_request(b"GET /logs.tar HTTP/1.1\r\n\r\n"), Req::Tar(Part::All));
        assert_eq!(parse_request(b"GET /logs.tar HTTP/1.0\n\n"), Req::Tar(Part::All));
        assert_eq!(parse_request(b"GET /now.tar HTTP/1.1\r\n\r\n"), Req::Tar(Part::Now));
        assert_eq!(parse_request(b"GET /radio.tar HTTP/1.1\r\n\r\n"), Req::Tar(Part::Radio));
        assert_eq!(parse_request(b"GET /card.tar HTTP/1.1\r\n\r\n"), Req::Tar(Part::Card));
        // Range: only bytes=N-; If-Range kept
        assert_eq!(parse_range(b"GET /logs.tar HTTP/1.1\r\nrange: bytes=1024-\r\nIf-Range: \"x\"\r\n\r\n"), Some((1024, Some("\"x\"".into()))));
        assert_eq!(parse_range(b"GET /logs.tar HTTP/1.1\r\nRange: bytes=0-\r\n\r\n"), Some((0, None)));
        for r in [&b"GET /logs.tar HTTP/1.1\r\nRange: bytes=1-5\r\n\r\n"[..], b"GET /logs.tar HTTP/1.1\r\nRange: bytes=-5\r\n\r\n",
            b"GET /logs.tar HTTP/1.1\r\nRange: items=1-\r\n\r\n", b"GET /logs.tar HTTP/1.1\r\n\r\n", b"GET /logs.tar HTTP/1.1\r\nRange: bytes=1-,5-\r\n\r\n"] {
            assert_eq!(parse_range(r), None, "{}", String::from_utf8_lossy(r));
        }
        for r in [&b"GET /../etc/passwd HTTP/1.1\r\n\r\n"[..], b"GET /logs.tar?f=/pss2/wcp/ap-password HTTP/1.1\r\n\r\n", b"GET //logs.tar HTTP/1.1\r\n\r\n",
            b"GET /favicon.ico HTTP/1.1\r\n\r\n", b"GET /index.html HTTP/1.1\r\n\r\n", b"GET http://192.168.43.1/ HTTP/1.1\r\n\r\n"] {
            assert_eq!(parse_request(r), Req::NotFound, "{}", String::from_utf8_lossy(r));
        }
        for r in [&b"POST / HTTP/1.1\r\n\r\n"[..], b"HEAD /logs.tar HTTP/1.1\r\n\r\n", b"PUT /logs.tar HTTP/1.1\r\n\r\n", b"get / HTTP/1.1\r\n\r\n"] {
            assert_eq!(parse_request(r), Req::Method);
        }
        for r in [&b""[..], b"GET / HTTP/1.1", b"GET /  HTTP/1.1\r\n", b"GET / FTP/1.0\r\n", b"GET /\x00 HTTP/1.1\r\n", b"GET /\xc3\xa9 HTTP/1.1\r\n", b"\r\n"] {
            assert_eq!(parse_request(r), Req::Bad, "{}", String::from_utf8_lossy(r));
        }
    }

    #[test]
    fn allowlist_and_refusals() {
        let d = tmp("allow");
        let run = d.join("tmpwcp");
        fs::create_dir_all(run.join("run")).unwrap();
        fs::create_dir_all(run.join("card")).unwrap();
        fs::write(run.join("wcpd.log"), "w").unwrap();
        fs::write(run.join("vmf.log.1"), "v").unwrap();
        fs::write(run.join("hostapd.conf"), "wpa_passphrase=SECRET").unwrap();
        fs::write(run.join("run/ap.env"), "WCP_PSK=SECRET").unwrap();
        fs::write(run.join("run/nested.log"), "n").unwrap();
        fs::write(run.join("card/wcp-status.txt"), "status").unwrap();
        let secret = d.join("pss2wcp");
        fs::create_dir_all(secret.join("log")).unwrap();
        fs::create_dir_all(secret.join("ssh")).unwrap();
        fs::write(secret.join("ap-password"), "SECRET").unwrap();
        fs::write(secret.join("ssh/host_ed25519"), "SECRET").unwrap();
        fs::write(secret.join("log/summary.txt"), "s").unwrap();
        symlink(secret.join("ap-password"), run.join("evil.log")).unwrap();
        symlink(secret.join("ap-password"), secret.join("log/evil.txt")).unwrap();
        symlink(secret.join("ssh"), secret.join("log/dir.txt")).unwrap();
        // the card: 6 folders, the newest 4 taken; a symlinked folder and a password file never
        let card = d.join("media/my card");
        let w = card.join("wcp-logs");
        for (i, n) in ["001", "002", "003", "004", "005", "006"].iter().enumerate() {
            fs::create_dir_all(w.join(n)).unwrap();
            fs::write(w.join(n).join("wcp-result.txt"), format!("r{n}")).unwrap();
            fs::write(w.join(n).join("wcp-wifi-password.txt"), "SECRET").unwrap();
            let t = libc::timespec { tv_sec: 1_000_000 - i as i64 * 100, tv_nsec: 0 }; // dates backwards: the number decides
            let c = std::ffi::CString::new(w.join(n).to_str().unwrap()).unwrap();
            unsafe { libc::utimensat(libc::AT_FDCWD, c.as_ptr(), [t, t].as_ptr(), 0) };
        }
        fs::write(w.join("006/radio-summary.txt"), "rs").unwrap();
        fs::write(w.join("006/notes.txt"), "x").unwrap();
        symlink(&secret, w.join("999")).unwrap();
        fs::write(card.join("wcp-wifi-password.txt"), "SECRET").unwrap();
        let mounts = d.join("mounts");
        fs::write(&mounts, format!("rootfs / rootfs rw 0 0\n/dev/sda1 /media/usb vfat rw 0 0\n/dev/mmcblk0p1 {} vfat rw 0 0\n", card.to_str().unwrap().replace(' ', "\\040"))).unwrap();
        // Older parts and the previous drive: only .gz (and .txt in prev), never a secret's name
        fs::create_dir_all(run.join("old")).unwrap();
        fs::write(run.join("old/translate.001.log.gz"), "g1").unwrap();
        fs::write(run.join("old/translate.002.log.gz"), "g2").unwrap();
        fs::write(run.join("old/notes.txt"), "x").unwrap();
        fs::create_dir_all(secret.join("lastdrive")).unwrap();
        fs::write(secret.join("lastdrive/wcpd.log.gz"), "p").unwrap();
        fs::write(secret.join("lastdrive/info.txt"), "i").unwrap();
        fs::write(secret.join("lastdrive/ap-password.gz"), "SECRET").unwrap();
        let c = Config {
            mark: "5624-T20".into(),
            run: Some(run.clone()),
            radio: Some(secret.join("log")),
            old: Some(run.join("old")),
            prev: Some(secret.join("lastdrive")),
            status: Some(run.join("card/wcp-status.txt")),
            history: Some(d.join("history.txt")),
            native: None,
            mounts: Some(mounts.clone()),
            cardroot: String::new(),
            cap: CAP,
            rate: RATE,
        };
        fs::write(d.join("history.txt"), "h").unwrap();
        let p = plan(&c, 5);
        let names: Vec<&str> = p.entries.iter().map(|e| e.name.split_once('/').unwrap().1).collect();
        assert_eq!(names, [
            "this-start/vmf.log.1", "this-start/wcpd.log", "this-start/wcp-status.txt",
            "this-start/older/translate.002.log.gz", "this-start/older/translate.001.log.gz", "radio/history.txt", "radio/summary.txt",
            "previous-drive/info.txt", "previous-drive/wcpd.log.gz", "card/006/radio-summary.txt", "card/006/wcp-result.txt", "card/005/wcp-result.txt", "card/004/wcp-result.txt", "card/003/wcp-result.txt",
        ]);
        assert!(p.card.contains("4 of 6"), "{}", p.card);
        let mut out = Vec::new();
        write_tar(&mut out, &p, &mut 0, 0).unwrap();
        assert!(!out.windows(6).any(|x| x == b"SECRET"));
        // The exact length, the end file with the count and SHA-256 of everything before it, a resumed tail
        let len = tar_len(std::iter::once(p.index.len() as u64).chain(p.entries.iter().map(|e| e.size)));
        assert_eq!(out.len() as u64, len);
        let end_at = out.len() - 1024 - 512 - (end_len() + pad(end_len() as u64) as usize);
        let hd = &out[end_at..end_at + 512];
        assert!(hd.starts_with(format!("{}/{END_NAME}", p.top).as_bytes()));
        let body = std::str::from_utf8(&out[end_at + 512..end_at + 512 + end_len()]).unwrap();
        let want: String = Sha256::digest(&out[..end_at]).iter().map(|b| format!("{b:02x}")).collect();
        assert!(body.contains(&format!("{end_at} bytes before this file")) && body.contains(&want), "{body}");
        let mut tail = Vec::new();
        write_tar(&mut tail, &p, &mut 0, 3000).unwrap();
        assert_eq!(&tail[..], &out[3000..]);
        // The pieces: each only its sections; together the same files as the whole
        let now = plan_part(&c, 5, Part::Now);
        let radio = plan_part(&c, 5, Part::Radio);
        let card = plan_part(&c, 5, Part::Card);
        assert!(now.top.ends_with("-now") && now.entries.iter().all(|e| e.name.contains("/this-start/")));
        assert!(radio.entries.iter().all(|e| e.name.contains("/radio/") || e.name.contains("/previous-drive/")));
        assert!(card.entries.iter().all(|e| e.name.contains("/card/")));
        assert_eq!(now.entries.len() + radio.entries.len() + card.entries.len(), p.entries.len());
        // the cap: what does not fit is named in index.txt
        let small = Config { cap: 8, ..c.clone() };
        let p = plan(&small, 5);
        assert!(p.entries.len() < 14 && !p.skipped.is_empty());
        assert!(String::from_utf8_lossy(&p.index).contains("not included:"));
        assert!(p.entries.iter().map(|e| e.size).sum::<u64>() <= 8);
        // a status or history file given with a secret's name is refused too
        let bad = Config { status: Some(secret.join("ap-password")), history: Some(secret.join("ssh/host_ed25519")), ..c.clone() };
        assert!(plan(&bad, 5).entries.iter().all(|e| !e.name.contains("password") && !e.name.contains("host_")));
        // a FIFO with a log's name is not opened as a file
        let fifo = run.join("fifo.log");
        let cf = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        unsafe { libc::mkfifo(cf.as_ptr(), 0o600) };
        assert!(open_plain(&fifo).is_none());
        assert!(!plan(&c, 5).entries.iter().any(|e| e.name.ends_with("fifo.log")));
        assert!(open_plain(&run.join("evil.log")).is_none());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn mounts_and_config() {
        assert_eq!(card_mount("/dev/mmcblk0p1 /tmp/race/mount/base/0_0_x\\040y vfat rw 0 0\n").as_deref(), Some("/tmp/race/mount/base/0_0_x y"));
        assert_eq!(card_mount("/dev/sda1 /a vfat rw 0 0\nrootfs / rootfs rw 0 0\n"), None);
        let c = Config::parse(&["5624-T20".into(), "run=/tmp/wcp".into(), "cards=/proc/mounts".into(), "cardroot=".into()]).unwrap();
        assert_eq!(c.short_mark(), "T20");
        assert_eq!(c.cardroot, "");
        assert!(Config::parse(&["m".into(), "etc=/etc".into()]).is_err());
        assert!(Config::parse(&["m".into(), "ratek=99999".into()]).is_err());
        assert!(Config::parse(&[]).is_err());
        assert_eq!(Config::parse(&["?".into()]).unwrap().short_mark(), "build");
        assert_eq!(test_addr(None), Ok(None));
        assert_eq!(test_addr(Some("127.0.0.1:8099")), Ok(Some("127.0.0.1:8099".parse().unwrap())));
        assert!(test_addr(Some("0.0.0.0:80")).is_err() && test_addr(Some("192.168.43.1:80")).is_err() && test_addr(Some("x")).is_err());
    }

    #[test]
    fn native_records_by_name_only() {
        let d = tmp("native");
        fs::write(d.join("hmi-history"), "h\n").unwrap();
        fs::write(d.join("hmi-state"), "bad=0 nv=1\n").unwrap();
        fs::write(d.join("hmi.undo"), "UNDO").unwrap();
        fs::write(d.join("hmi-wait-ms"), "1500").unwrap();
        std::os::unix::fs::symlink(d.join("hmi.undo"), d.join("hmi-bad")).unwrap();
        let c = Config { mark: "5624-T20".into(), native: Some(d.clone()), cap: CAP, rate: RATE, ..Default::default() };
        let p = plan(&c, 5);
        let names: Vec<&str> = p.entries.iter().map(|e| e.name.split_once('/').unwrap().1).collect();
        assert_eq!(names, ["radio/native-hmi-history.txt", "radio/native-hmi-state.txt"]);
    }

    #[test]
    fn page_has_the_button_and_sizes() {
        let c = Config { mark: "5624-T20".into(), cap: CAP, rate: RATE, ..Default::default() };
        let p = plan(&c, 42);
        let h = page(&c, &p, 42);
        assert!(h.contains("href=\"/logs.tar\"") && h.contains("Download logs") && h.contains("5624-T20") && h.contains("wcp-logs-T20-42.tar"));
        assert!(!h.contains("<script"));
    }

    fn query(name: &str, ty: u16, flags: u8) -> Vec<u8> {
        let mut p = vec![0, 0, flags, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        for l in name.split('.') {
            p.push(l.len() as u8);
            p.extend_from_slice(l.as_bytes());
        }
        p.push(0);
        p.extend_from_slice(&ty.to_be_bytes());
        p.extend_from_slice(&[0x80, 1]); // QU
        p
    }

    #[test]
    fn car_local_answered_with_the_access_point_address() {
        let ap = Some([192, 168, 43, 1]);
        for (n, ty) in [("car.local", 1), ("CAR.Local", 1), ("car.local", 28), ("car.local", 255)] {
            let r = alias_reply(&query(n, ty, 0), ap).unwrap_or_else(|| panic!("{n} {ty}"));
            let (q, a) = crate::probe::names(&r).unwrap();
            assert!(q.is_empty());
            assert_eq!(a, ["car.local type 1", "car.local type 47"]);
            assert_eq!(&r[2..4], &[0x84, 0], "an authoritative answer");
            // the A record's data: 192.168.43.1, TTL 120, cache flush
            let at = 12 + 11;
            assert_eq!(&r[at..at + 10], &[0, 1, 0x80, 1, 0, 0, 0, 120, 0, 4]);
            assert_eq!(&r[at + 10..at + 14], &[192, 168, 43, 1]);
            // the NSEC: only A
            assert!(r.ends_with(&[3, b'c', b'a', b'r', 5, b'l', b'o', b'c', b'a', b'l', 0, 0, 1, 0x40]));
        }
        for n in ["rcd330air.local", "car.lan", "mycar.local", "car.local.example", "_airplay._tcp.local", "x.car.local"] {
            assert!(alias_reply(&query(n, 1, 0), ap).is_none(), "{n}");
        }
        assert!(alias_reply(&query("car.local", 1, 0x84), ap).is_none(), "an answer is never answered");
        assert!(alias_reply(&query("car.local", 1, 0), None).is_none(), "no address, no answer");
        assert!(alias_reply(&[0; 5], ap).is_none());
    }
}
