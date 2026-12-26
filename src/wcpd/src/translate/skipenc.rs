//! Skipping the second video encryption ("skipenc"; docs/translator.md).
//!
//! The radio's `carplayd` decrypts every screen video body with one AES-128-CTR keystream; without this the translator
//! opens the iPhone's ChaCha20-Poly1305 frame and encrypts it again for that (media.rs `rewrap_in_place`). The device
//! plug-in inside `carplayd` (src/plugin/wcpdev.c, "skipenc" block) can leave the translator's own stream undecrypted.
//! Both sides must agree, per stream, or the picture is garbage; so a three-step handshake through files next to the
//! plug-in's flag (`/tmp/wcp` on the radio):
//!   1. `publish` (before the screen SETUP goes to the radio): `skipenc-key` = the stream's radio key + IV and a fresh
//!      random nonce; any old acknowledgement and go file removed first;
//!   2. the plug-in, inside that SETUP, tags the stream only if key and IV match, and writes `skipenc-ack` (same key
//!      and nonce);
//!   3. `decide` (after the SETUP reply, before the first frame): only a matching acknowledgement -> `skipenc-go`
//!      (same nonce) written, then plain video; anything else -> normal re-wrap, no go file. The plug-in
//!      leaves a tagged stream plain only once it has read a matching go file at its first frame, else it decrypts.
//! Off (`WCP_SKIPENC=0`, card `wcp-noskipenc`): no key published, and the plug-in's flag does not ask for the hook,
//! so the plug-in does not even install it. Nothing here can end a session: every failure means "re-wrap".
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

static ON: AtomicBool = AtomicBool::new(false);
static DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

pub const KEY: &str = "skipenc-key";
pub const ACK: &str = "skipenc-ack";
pub const GO: &str = "skipenc-go";

/// At the translator's start: on or off, and the folder of the plug-in's flag file (the handshake files go there).
pub fn configure(on: bool, dir: &Path) {
    *DIR.lock().unwrap() = Some(dir.to_path_buf());
    ON.store(on, Ordering::Relaxed);
    if !on {
        clear(dir);
    }
}

/// Asked for: the plug-in's flag carries `skipenc=1` (vmf.rs) only then.
pub fn enabled() -> bool {
    ON.load(Ordering::Relaxed)
}

fn dir() -> Option<PathBuf> {
    DIR.lock().unwrap().clone()
}

fn clear(dir: &Path) {
    for f in [KEY, ACK, GO] {
        let _ = std::fs::remove_file(dir.join(f));
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The radio key + IV of a stream, as the plug-in sees them in AES_CTR_Init (hex, 64 characters).
pub fn key_hex(scid: u64) -> String {
    let (k, iv) = super::keys::radio_screen_key(scid, &[0; 16]);
    hex(&[k, iv].concat())
}

fn write_atomic(p: &Path, text: &str) -> std::io::Result<()> {
    let tmp = p.with_extension("new");
    std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, p))
}

fn field<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    text.lines().find_map(|l| l.strip_prefix(name).and_then(|r| r.strip_prefix('='))).map(str::trim)
}

fn nonce() -> String {
    use std::io::Read;
    let mut b = [0u8; 8];
    if std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).is_err() {
        // never the same twice in this process, even without urandom
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
        b = (t ^ N.fetch_add(1, Ordering::Relaxed).rotate_left(40) ^ (std::process::id() as u64) << 20).to_le_bytes();
    }
    hex(&b)
}

/// Step 1, before the screen SETUP goes to the radio. Returns the nonce (None: off or not written, i.e. re-wrap).
pub fn publish(scid: u64) -> Option<String> {
    publish_in(&dir()?, enabled(), scid)
}

/// Step 3, after the radio's SETUP reply, before the first video frame: (plain, why). Plain only when the plug-in's
/// acknowledgement names this stream's key and the nonce we published for it, and the go file is written.
pub fn decide(scid: u64, published: Option<&str>) -> (bool, String) {
    match dir() {
        Some(d) => decide_in(&d, enabled(), scid, published),
        None => (false, "not set up (no flag folder)".into()),
    }
}

fn publish_in(d: &Path, on: bool, scid: u64) -> Option<String> {
    clear(d);
    if !on {
        return None;
    }
    let n = nonce();
    let text = format!("key={}\nnonce={n}\npid={}\n", key_hex(scid), std::process::id());
    match std::fs::create_dir_all(d).and_then(|_| write_atomic(&d.join(KEY), &text)) {
        Ok(()) => Some(n),
        Err(e) => {
            super::log(&format!("screen: skipenc: cannot publish the stream key in {}: {e} (video re-wrapped)", d.display()));
            None
        }
    }
}

fn decide_in(d: &Path, on: bool, scid: u64, published: Option<&str>) -> (bool, String) {
    if !on {
        return (false, "switched off (wcp-noskipenc)".into());
    }
    let Some(n) = published else {
        return (false, "the stream key was not published".into());
    };
    let ack = match std::fs::read_to_string(d.join(ACK)) {
        Ok(a) => a,
        Err(_) => return (false, "the plug-in did not confirm the hook for this stream (no acknowledgement: plug-in hook not installed, or another wrapper)".into()),
    };
    let key = key_hex(scid);
    if field(&ack, "key") != Some(key.as_str()) || field(&ack, "nonce") != Some(n) {
        return (false, "the plug-in's acknowledgement is for another stream".into());
    }
    let pid = field(&ack, "pid").unwrap_or("?").to_string();
    if let Err(e) = write_atomic(&d.join(GO), &format!("key={key}\nnonce={n}\n")) {
        return (false, format!("cannot write the go file: {e}"));
    }
    (true, format!("the plug-in in carplayd (pid {pid}) confirmed the hook for this stream's key"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The whole handshake, in its own folder (the process-wide settings are not used here).
    #[test]
    fn handshake() {
        let root = std::env::temp_dir().join(format!("wcpd-skipenc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let scid = 20015998341291;
        // the radio's key for this stream (mock_radio_airplay.py, emulator f3c3...)
        assert!(key_hex(scid).starts_with("f3c38455eaa6daef6a4dbb57ae639bcd8a6f14aaba037e28f23e89434edca3fd"));
        // no plug-in: no acknowledgement -> re-wrap, no go file
        let n = publish_in(&root, true, scid).unwrap();
        let k = std::fs::read_to_string(root.join(KEY)).unwrap();
        assert!(k.contains(&format!("key={}\n", key_hex(scid))) && k.contains(&format!("nonce={n}\n")), "{k}");
        let (plain, why) = decide_in(&root, true, scid, Some(&n));
        assert!(!plain && why.contains("no acknowledgement"), "{why}");
        assert!(!root.join(GO).exists());
        // the plug-in acknowledges: plain, go file with the same nonce
        let n = publish_in(&root, true, scid).unwrap();
        std::fs::write(root.join(ACK), format!("key={}\nnonce={n}\npid=77\n", key_hex(scid))).unwrap();
        let (plain, why) = decide_in(&root, true, scid, Some(&n));
        assert!(plain && why.contains("pid 77"), "{why}");
        assert!(std::fs::read_to_string(root.join(GO)).unwrap().contains(&format!("nonce={n}\n")));
        // the next stream: old files gone at publish; a stale acknowledgement (old nonce) or another key -> re-wrap
        let n2 = publish_in(&root, true, scid).unwrap();
        assert!(!root.join(ACK).exists() && !root.join(GO).exists());
        assert_ne!(n, n2);
        std::fs::write(root.join(ACK), format!("key={}\nnonce={n}\npid=77\n", key_hex(scid))).unwrap();
        assert!(!decide_in(&root, true, scid, Some(&n2)).0);
        std::fs::write(root.join(ACK), format!("key={}\nnonce={n2}\npid=77\n", key_hex(scid + 1))).unwrap();
        assert!(!decide_in(&root, true, scid, Some(&n2)).0);
        assert!(!root.join(GO).exists());
        // off: nothing published, never plain, old files removed
        std::fs::write(root.join(ACK), format!("key={}\nnonce={n2}\npid=77\n", key_hex(scid))).unwrap();
        assert!(publish_in(&root, false, scid).is_none() && !root.join(KEY).exists() && !root.join(ACK).exists());
        let (plain, why) = decide_in(&root, false, scid, Some(&n2));
        assert!(!plain && why.contains("wcp-noskipenc"), "{why}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
