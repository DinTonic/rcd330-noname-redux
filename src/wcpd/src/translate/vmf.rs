//! `WCP_RADIO_HOOK=vmf`: gets the radio ready for a wireless session the way the radio itself does it for a cable
//! iPhone, with messages on its internal message bus VMF. The recipe was tested by hand in the emulator with `p3`
//! (docs/airplay-server.md–§15).
//!
//! Begin (an iPhone is paired over Wi-Fi and needs the radio):
//! 1. write the dual-mode device plug-in's flag file (src/plugin/wcpdev.c: `/tmp/wcp/wireless-session`, pid/if/up),
//!    refreshed while we wait, so the plug-in reports "network ready" for this one start;
//! 2. 200:1 `[0,0,1,0x18,0]`: a device was added, type 0 (so `media` does not mount an iPod), USB device mode 1,
//!    apps CarPlay + the always-set bit;
//! 3. wait for connect_mgr's own 201:3 and 201:4 (its answers to the HMI's name and serial requests, all zeros /
//!    empty without a device), at most `WCP_VMF_SERIAL_WAIT_MS` (2 s) for both: ours must come after them;
//! 3b. the HMI alone gets the iOS-typed add 200:1 `[0,1,1,0x18,0]` (`send_hmi_only`: straight into the HMI's own VMF
//!    socket, past the VMF router, so `media` never sees it and mounts no iPod). The HMI then counts the device as an
//!    iPhone, as with a cable, and its App key takes the cable iPhone's way back to CarPlay (129:14 + 129:1, no
//!    "Welcome to App-Connect" page). It asks connect_mgr for name and serial again: wait for that second pair too.
//!    On unless `WCP_VMF_IOS=0`. The risk, and the repair (`repair_start`): the HMI's own CarPlay start (its App
//!    key, the cable way) waits 20 s for carplay_App's RES_START; if none comes, the HMI sets the phone's CarPlay mark
//!    in its phone list to 0 (so does its Disconnect button), and from then on it neither asks nor starts CarPlay for
//!    that serial. No stock message deletes the entry or resets the mark (none found in the emulator). So every start reads
//!    our entry's mark (`plist_mark`, read only); 0 -> the same serial, the iOS add as always, and after step 5 we
//!    send the HMI's start pair ourselves (5b); the HMI writes the mark back to 1 the first time its App key returns
//!    to CarPlay (or on the user's tap of the "Apple CarPlay" tile). A phone that an earlier version moved to a new
//!    serial (`-1`, `-2`) after a lost mark keeps that serial. Normally the mark is never lost: the
//!    add-on in the HMI (wcpui) refuses the HMI's writes of 0 for our serials and heals a 0 at the next 201:4;
//!    the repair here is the backstop for a start without the add-on (off, or tripped).
//!    A mark 0 can also be the user's answer (Cancel on the radio's new-device question, the radio's own Disconnect):
//!    the next start still starts CarPlay; the user's way to say no for good is Wireless > off.
//!    Whether a cable iPhone meets the same timer was not tried (the emulator has no real cable iPhone).
//!    Not delivered (off, no single `hmi` process or
//!    socket): the type-0 flow, and the App key is answered by `app_tick`. Delivered: the marker file
//!    `ios-hmi` next to the plug-in flag until the iOS remove went out; a marker left by a run that ended without its
//!    remove is cleared at the next start with an HMI-only remove (never with a cable device present);
//! 3a. 201:3 the iPhone's name (UTF-8, zero-terminated, `name_payload`), only when wcpd knows it (the phones list
//!    from Bluetooth, or `WCP_PHONE_NAME`): with device type 0 the HMI shows this text in the App-Connect tile.
//!    No name known: no 201:3 of ours (the tile stays empty). Same order as a cable device: name, serial;
//! 4. 201:4 our serial, `WCP-` + the iPhone's Bluetooth address (12 hex digits) + a zero byte, or the same + `-1`/`-2`
//!    for a phone an earlier version moved (kept for good; `serial_gen`, `identity`, 3b). Fixed per phone, never random or per session: the HMI keeps the 9
//!    most recently connected phones keyed on this text (emulator): one per iPhone;
//! 5. 201:8 `[2,1]` (authenticated), 201:8 `[5,1]` (identified). A known phone: the HMI shows page 113 and sends
//!    129:14 + 129:20 itself. A new phone: page 115, and the HMI waits for the user's Connect;
//! 5b. a known phone without its CarPlay mark: no 129:20 from the HMI within REPAIR_WAIT -> ours (`repair_start`);
//! 6. wait for 129:20 (or TCP 5000 starting to listen), then for carplayd's AirPlay server on TCP 5000.
//!    Nothing within `WCP_VMF_START_SECS`: logged, undone, and not tried again for this phone for
//!    `WCP_VMF_RETRY_SECS` (no loop; 15 s). While the radio shows
//!    page 115 ("New device detected", Connect) for this start (the screen add-on reports it, `ui::page115_up`), there
//!    is no time limit but `WCP_VMF_NEWDEV_SECS` (600 s): we wait for the user's Connect as long as the page is up and
//!    the iPhone is here (ui-state `pressconnect=1`, the screen says "Press Connect on the radio ..."); the page gone
//!    without a start (Cancel) ends it after `WCP_VMF_NEWDEV_GRACE_MS`. Without the add-on: a phone the HMI's list does
//!    not have yet waits up to NEWDEV_NOSIG. An early start's failure (`begin_early`) sets no pause: the iPhone's own
//!    session begins again at once.
//!
//! During the session (`tick`, every 0.5 s from the translator's guard): another 201:3 (connect_mgr answers the HMI
//! only after a 200:1 add) replaces our name in the tile, so ours is sent again, at most once per 2 s and 5 times a
//! session. Never with a cable device present or after the session yielded to a wired iPhone.
//!
//! End: 201:8 `[3,0]`, then the iOS-typed remove 200:1 `[1,1,0,0x18,0]` (clears the HMI's authenticated and
//! "connecting page shown" flags; harmless for `media` (emulator)). **Not sent while a cable device is present**
//! (an Apple USB device or `usb0` in use in sysfs, or connect_mgr's own 200:1 add with type 1 or 2): connect_mgr has just
//! told the HMI and `media` about the real device, so step 3 could clear the real phone's authenticated flag, the
//! typed remove would reach `media` for the real phone, and any 200:1 overwrites the HMI's stored USB mode.
//! connect_mgr's own remove for that device clears the flags later. Every send re-checks this first.
//!
//! VMF access: `libvmf_client.so` is a glibc library and `wcpd` is static musl, so a small C helper (`wcp-vmf`,
//! src/wcp-vmf/) links it and speaks lines on stdin/stdout:
//! - to it: `send <grp> <sub> <byte> ...` (decimal);
//! - from it: `ready ...`, `msg <grp> <sub> <len> <hex> ...` for the groups it spies, `sent <grp> <sub> <len> <rc>`,
//!   `err ...`.
use super::radio::{Guard, RadioControl};
use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Groups the helper spies on: connect_mgr's device events and link steps (200, 201), HMI -> carplay_App (129),
/// carplay_App -> HMI (195), HMI -> connect_mgr (130, logged only), and the HMI's key report to diagnostics (113:11
/// `[key, 1 pressed / 0 released, 0, 0]`, sent for every faceplate key; App = 10, Radio = 1; emulator):
/// the only sign of the App key on VMF.
pub const SPY_GROUPS: [u8; 6] = [200, 201, 129, 195, 130, 113];
/// 113:11 key code of the App key (Radio is 1).
pub const KEY_APP: u8 = 10;
/// The HMI's own answer to the App key while CarPlay runs in the background with a cable iPhone (emulator reference):
/// 129:14 `[1,0,0,0]`, then 129:1 `[0,0,0,0]` (REQ_START_CARPLAY: carplay_App asks carplayd for the
/// iPhone's screen, AirPlay `requestUI`). With our type-0 device the HMI shows the App-Connect page instead and sends
/// nothing, because only an iOS-typed device (200:1 type 1) takes that path; so the translator sends the two itself.
const APP_RETURN_GAP: Duration = Duration::from_secs(3);
/// With the HMI-only iOS add delivered, the HMI answers the App key itself; ours (`app_tick`) only when its 129:1 has
/// not come within this time after the press.
const APP_HMI_WAIT: Duration = Duration::from_millis(1500);
/// A known phone whose CarPlay mark is 0: how long after step 5 the HMI may still start CarPlay itself (a
/// known phone's 129:20 follows step 5 within about a second) before we send its start pair ourselves.
const REPAIR_WAIT: Duration = Duration::from_millis(2000);
/// The HMI's own CarPlay start (its 129:1) gives up after 20 s without carplay_App's RES_START (195:4) and then
/// takes the phone's CarPlay mark (emulator). After this long without it: a warning in the log (the next
/// start repairs the mark, `repair_start`).
/// a CarPlay start in a session (the HMI's own after the App key, or ours) with no RES_START for this long has
/// failed (the HMI's own timer gives up at 20 s; with the screen add-on's guard it shows no pop-up and keeps the
/// phone's mark): the screen says so ("CarPlay could not start on the radio", retry=) and we ask again after
/// RADIO_RETRY_GAP (129:14 [1] + 129:1, as for the App key), at most RADIO_RETRIES times per App press.
const START_FAIL_AFTER: Duration = Duration::from_millis(20_500);
const RADIO_RETRY_GAP: Duration = Duration::from_secs(3);
const RADIO_RETRIES: u32 = 2;
// (the screen's shared failure state; not touched by this file's tests, which run beside ui.rs's own)
#[cfg(not(test))]
fn ui_radio_failed(until: Instant) { crate::ui::radio_failed(until) }
#[cfg(not(test))]
fn ui_radio_ok() { crate::ui::radio_ok() }
#[cfg(not(test))]
fn ui_take_radio_retry() -> bool { crate::ui::take_radio_retry() }
#[cfg(test)]
fn ui_radio_failed(_until: Instant) {}
#[cfg(test)]
fn ui_radio_ok() {}
#[cfg(test)]
fn ui_take_radio_retry() -> bool { false }
#[cfg(not(test))]
fn ui_press_connect(on: bool) { crate::ui::press_connect(on) }
#[cfg(test)]
fn ui_press_connect(_on: bool) {}
/// the HMI counts this session's device as an iPhone (the iOS add): its App-Connect page then draws only the
/// CarPlay tile, no phone name: the screen add-on writes the name itself (ui-state iosadd=1)
#[cfg(not(test))]
fn ui_ios_add(on: bool) { crate::ui::ios_add(on) }
#[cfg(test)]
fn ui_ios_add(_on: bool) {}
/// (stock routes) our 42:2 iPod name reached the HMI: its own App-Connect tile shows the name, so the screen add-on
/// writes none of its own (ui-state hminame=1)
#[cfg(not(test))]
fn ui_hmi_name(on: bool) { crate::ui::hmi_name(on) }
#[cfg(test)]
fn ui_hmi_name(_on: bool) {}
/// Without the screen add-on (no word about page 115): a phone the HMI's list does not have yet (its page 115
/// is to be expected) waits this long for the user's Connect, at most `newdev_max`.
const NEWDEV_NOSIG: Duration = Duration::from_secs(180);

/// 200:1 type 1 (iOS), sent to the HMI alone (`send_hmi_only`).
pub const DEVICE_TYPE_IOS: u8 = 1;
/// A press counts as a short App press only when its release follows within this time (the HMI acts on the short
/// release; a long press is left alone).
const APP_SHORT: Duration = Duration::from_millis(1500);
/// 200:1 apps byte: bit 4 = CarPlay offered (the HMI's `CM_CARPLAY`), bit 3 = always set by connect_mgr (§15).
pub const APPS_CARPLAY: u8 = 0x18;
/// 201:4 is read from byte 0, at most 50 bytes, zero-terminated (§15).
pub const SERIAL_MAX: usize = 49;
/// 201:3 (device name): connect_mgr always sends 20 bytes (its stored USB product name, zero-padded). Ours is
/// padded to the same 20 bytes and at most NAME_PAYLOAD_MAX long, the zero byte included (docs/translator.md
/// "Device name in the App-Connect tile": the HMI reads the text up to the first zero byte; its screen draws it as
/// UTF-8, seen in the emulator).
pub const NAME_PAYLOAD_MIN: usize = 20;
pub const NAME_PAYLOAD_MAX: usize = 32;
/// (stock routes) 42:2 (`Msg::ipod_name`): the HMI's media part takes at most this many bytes of the name.
pub const NAME42_MAX: usize = 127;
/// 42:2 byte 0: the media part's entry for a device name; byte 1: its type 3 (the iPod name the App-Connect tile reads).
pub const IPOD_NAME_ENTRY: u8 = 36;
pub const IPOD_NAME_TYPE: u8 = 3;
/// Re-sending our name after a foreign 201:3: not more often than this, and at most NAME_RESENDS per session.
const NAME_RESEND_GAP: Duration = Duration::from_secs(2);
const NAME_RESENDS: u32 = 5;
const HEARTBEAT: (u8, u8) = (129, 19);

// ---------- the VMF log (for car runs: on the SD card, size-capped, synced often) ----------

/// Everything the radio side sends and hears on VMF, with the uptime: every send, every spied message (heartbeats
/// included), cable detection, the serial, timeouts, errors and the helper's stderr. Written straight to the file
/// (no buffer) and synced at least every 2 s and after every send or error, so it survives the ignition going
/// off. At `max` bytes the file moves to `<file>.1` (one old file kept, so at most twice `max` on the card).
struct VmfLog {
    path: PathBuf,
    f: File,
    size: u64,
    max: u64,
    synced: Instant,
}

impl VmfLog {
    fn open(path: &Path, max: u64) -> std::io::Result<VmfLog> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        let f = OpenOptions::new().create(true).append(true).open(path)?;
        let size = f.metadata().map(|m| m.len()).unwrap_or(0);
        Ok(VmfLog { path: path.to_path_buf(), f, size, max: max.max(4096), synced: Instant::now() })
    }

    fn write(&mut self, line: &str, important: bool) {
        if self.size + line.len() as u64 > self.max {
            let old = PathBuf::from(format!("{}.1", self.path.display()));
            let _ = self.f.sync_all();
            let _ = std::fs::rename(&self.path, &old);
            match OpenOptions::new().create(true).write(true).truncate(true).open(&self.path) {
                Ok(f) => {
                    self.f = f;
                    self.size = 0;
                }
                Err(_) => return,
            }
        }
        if self.f.write_all(line.as_bytes()).is_ok() {
            self.size += line.len() as u64;
        }
        if important || self.synced.elapsed() >= Duration::from_secs(2) {
            let _ = self.f.sync_data();
            self.synced = Instant::now();
        }
    }
}

static VLOG: Mutex<Option<VmfLog>> = Mutex::new(None);

/// Open the VMF log at `want` (the card), else at `fallback` (/tmp). Returns where it went.
fn open_log(want: &Path, fallback: &Path, max: u64) -> Option<PathBuf> {
    let mut g = VLOG.lock().unwrap_or_else(|e| e.into_inner());
    if g.as_ref().is_some_and(|l| l.path == want) {
        return Some(want.to_path_buf());
    }
    for p in [want, fallback] {
        if let Ok(l) = VmfLog::open(p, max) {
            *g = Some(l);
            return Some(p.to_path_buf());
        }
    }
    None
}

fn vmf_file(m: &str, important: bool) {
    let up = std::fs::read_to_string("/proc/uptime").unwrap_or_default();
    let up = up.split_whitespace().next().unwrap_or("?").to_string();
    if let Some(l) = VLOG.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        l.write(&format!("[{up}] {m}\n"), important);
    }
}

/// To the translator's log and the VMF log (synced at once).
fn say(m: &str) {
    super::log(m);
    vmf_file(m, true);
}

// ---------- messages ----------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Msg {
    pub grp: u8,
    pub sub: u8,
    pub data: Vec<u8>,
}

impl Msg {
    pub fn new(grp: u8, sub: u8, data: &[u8]) -> Msg {
        Msg { grp, sub, data: data.to_vec() }
    }

    /// 200:1 `[0, 0, 1, apps, 0]`: device added, type 0 (not iOS: `media` ignores it), USB device mode 1 (CarPlay).
    pub fn device_added(apps: u8) -> Msg {
        Msg::new(200, 1, &[0, 0, 1, apps, 0])
    }

    /// 200:1 `[0, 1, 1, apps, 0]`: an iOS device added (as connect_mgr sends it for a cable CarPlay iPhone). Only ever
    /// sent to the HMI alone (`send_hmi_only`): through the router `media` would mount it as an iPod.
    pub fn device_added_ios(apps: u8) -> Msg {
        Msg::new(200, 1, &[0, DEVICE_TYPE_IOS, 1, apps, 0])
    }

    /// 200:1 `[1, 1, 0, apps, 0]`: iOS device removed, as connect_mgr sends it for a cable iPhone. The only remove
    /// that clears the HMI's "connecting page already shown" flag (emulator).
    pub fn device_removed_ios(apps: u8) -> Msg {
        Msg::new(200, 1, &[1, 1, 0, apps, 0])
    }

    /// 201:4: the phone's serial text and a zero byte. Only plain characters (the HMI compares it as a C string,
    /// and it is the key of the HMI's phone list).
    pub fn serial(text: &str) -> Result<Msg, String> {
        if text.is_empty() || text.len() > SERIAL_MAX {
            return Err(format!("serial {text:?}: must be 1..={SERIAL_MAX} characters"));
        }
        if !text.bytes().all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b)) {
            return Err(format!("serial {text:?}: only letters, digits and . _ : -"));
        }
        let mut d = text.as_bytes().to_vec();
        d.push(0);
        Ok(Msg::new(201, 4, &d))
    }

    /// 201:3: the phone's name for the App-Connect tile (`name_payload`); None when nothing printable is left.
    pub fn device_name(name: &str) -> Option<Msg> {
        name_payload(name).map(|d| Msg::new(201, 3, &d))
    }

    /// The text of a 201:3 (UTF-8, up to its zero byte).
    pub fn name_text(&self) -> String {
        let end = self.data.iter().position(|b| *b == 0).unwrap_or(self.data.len());
        String::from_utf8_lossy(&self.data[..end]).into_owned()
    }

    /// (stock routes) 42:2 `[36, 3, len (2 bytes, high first), 0, name..., 0]`: the media program's "iPod name" message,
    /// as the HMI reads it (its media part): entry 36, type 3, a length of at most NAME42_MAX bytes, the text from byte 5
    /// into a zeroed buffer, then read as a C string through the HMI's C-string codec, which is UTF-8 (set at its start).
    /// With the iOS add the HMI's App-Connect tile and its page 113 show this name (not the 201:3 one). Only ever sent
    /// to the HMI alone (`send_hmi_only`): `media` never sees it. The same text as our 201:3 (`name_payload`: no control
    /// characters, plain apostrophes, cut before a letter that would not fit, never inside one), at most
    /// NAME_PAYLOAD_MAX - 1 bytes; the length counts the text without its zero byte. None when nothing is left.
    pub fn ipod_name(name: &str) -> Option<Msg> {
        let p = name_payload(name)?;
        let end = p.iter().position(|b| *b == 0)?;
        let text = &p[..end.min(NAME42_MAX)];
        if text.is_empty() {
            return None;
        }
        let mut d = vec![IPOD_NAME_ENTRY, IPOD_NAME_TYPE, (text.len() >> 8) as u8, text.len() as u8, 0];
        d.extend_from_slice(text);
        d.push(0);
        Some(Msg::new(42, 2, &d))
    }

    /// The text of a 42:2 iPod name (`ipod_name`), or None for any other message.
    pub fn ipod_text(&self) -> Option<String> {
        if (self.grp, self.sub) != (42, 2) || self.data.len() < 6 || self.data[0] != IPOD_NAME_ENTRY {
            return None;
        }
        let n = (usize::from(self.data[2]) << 8 | usize::from(self.data[3])).min(NAME42_MAX);
        let t = &self.data[5..(5 + n).min(self.data.len())];
        let end = t.iter().position(|b| *b == 0).unwrap_or(t.len());
        Some(String::from_utf8_lossy(&t[..end]).into_owned())
    }

    /// 201:8 `[step, avail]`: iOS link step (2 authenticated, 3 authentication failed, 5 identified).
    pub fn link_step(step: u8, avail: u8) -> Msg {
        Msg::new(201, 8, &[step, avail])
    }

    /// The helper's input line.
    pub fn to_line(&self) -> String {
        let mut s = format!("send {} {}", self.grp, self.sub);
        for b in &self.data {
            s += &format!(" {b}");
        }
        s + "\n"
    }

    /// A spied message: `msg <grp> <sub> <len> <hex bytes...>` (the helper may print fewer bytes than `len`).
    pub fn parse(line: &str) -> Option<Msg> {
        let mut w = line.split_whitespace();
        if w.next()? != "msg" {
            return None;
        }
        let grp = w.next()?.parse().ok()?;
        let sub = w.next()?.parse().ok()?;
        let _len: usize = w.next()?.parse().ok()?;
        let data = w.map(|h| u8::from_str_radix(h, 16).ok()).collect::<Option<Vec<u8>>>()?;
        Some(Msg { grp, sub, data })
    }

    /// The text of a 201:4, up to its zero byte.
    pub fn serial_text(&self) -> String {
        let end = self.data.iter().position(|b| *b == 0).unwrap_or(self.data.len());
        String::from_utf8_lossy(&self.data[..end]).into_owned()
    }

    fn name(&self) -> &'static str {
        match (self.grp, self.sub) {
            (200, 1) => "device event",
            (201, 3) => "device name",
            (201, 4) => "serial",
            (201, 8) => "iOS link step",
            (113, 11) => "HMI key report (10 = App, 1 = Radio; 1 pressed, 0 released)",
            (129, 1) => "HMI: REQ_START_CARPLAY",
            (129, 2) => "HMI: REQ_RELEASE_SCREEN",
            (129, 4) => "HMI: RES_RELEASE_SCREEN",
            (129, 14) => "HMI: NOTIFY_CONNECTED",
            (129, 15) => "HMI: NOTIFY_DISCONNECTED",
            (129, 20) => "HMI: REQ_ESTABLISH_CARPLAY",
            (195, 2) => "carplay_App: NOTIFY_DISCONNECT",
            (195, 4) => "carplay_App: RES_START_CARPLAY",
            (195, 5) => "carplay_App: REQ_RELEASE_SCREEN",
            (195, 9) => "carplay_App: REQ_RELEASE_AUDIO",
            (195, 21) => "carplay_App: RES_ESTABLISH_CARPLAY",
            (130, 2) => "HMI asks connect_mgr for the name",
            (130, 3) => "HMI asks connect_mgr for the serial",
            // the HMI's USB requests (docs/how-it-works.md rows 1 and 2): a reset of the current USB
            // device, and a USB role switch (the port to device mode for an iPhone; it would cut the dongle off)
            (130, 7) => "HMI asks connect_mgr for a USB device reset (dongle trip?)",
            (130, 8) => "HMI asks connect_mgr for a USB ROLE SWITCH (dongle trip?)",
            _ => "",
        }
    }

    pub fn describe(&self) -> String {
        let body = if self.grp == 201 && self.sub == 4 {
            format!("{:?}", self.serial_text())
        } else if self.grp == 201 && self.sub == 3 {
            format!("{:?} ({} bytes)", self.name_text(), self.data.len())
        } else if let Some(t) = self.ipod_text() {
            format!("iPod name {t:?} ({} bytes)", self.data.len())
        } else {
            let shown: Vec<String> = self.data.iter().take(16).map(|b| b.to_string()).collect();
            format!("[{}{}]", shown.join(","), if self.data.len() > 16 { ",..." } else { "" })
        };
        let n = self.name();
        format!("{}:{} {body}{}{n}", self.grp, self.sub, if n.is_empty() { "" } else { " " })
    }
}

/// The serial for an iPhone: `WCP-` and its Bluetooth address as 12 upper-case hex digits, in the usual written
/// order. `addr` is in the kernel's order (last byte first), as everywhere in wcpd (phones.rs). Never change this
/// format: every new text costs one of the HMI's 10 phone-list slots.
pub fn serial_for(addr: &[u8; 6]) -> String {
    format!("WCP-{}", addr.iter().rev().map(|b| format!("{b:02X}")).collect::<String>())
}

/// Earlier versions moved a phone to a new serial (`-1`, `-2`) when the HMI's phone list lost its CarPlay mark; such a
/// phone keeps the serial it has (the identity file), nothing moves now. Those numbers are below this.
const IDS_OLD: u32 = 3;

/// Our serial number `n` for a phone: 0 = `serial_for` (every phone's first), else `serial_for` + `-n`.
pub fn serial_gen(addr: &[u8; 6], n: u32) -> String {
    if n == 0 { serial_for(addr) } else { format!("{}-{n}", serial_for(addr)) }
}

/// The identity file (`/pss2/wcp/radio-ids`, written by earlier versions only): one line per phone, `<serial_for> <n>`.
fn ids_read(path: &Path, addr: &[u8; 6]) -> u32 {
    let key = serial_for(addr);
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| t.lines().find_map(|l| l.strip_prefix(&key)?.strip_prefix(' ')?.trim().parse().ok()))
        .map_or(0, |n: u32| n % IDS_OLD)
}

/// The iPhone's name as the HMI shows a 201:3: UTF-8, a zero byte, zero-padded to NAME_PAYLOAD_MIN, at most
/// NAME_PAYLOAD_MAX in all (cut between characters). The radio's HMI passes the bytes through to a UTF-8 text renderer
/// (native emulator: "J\xc3\xbcrgen" showed as Jürgen, a Latin-1 0xFC as a box; Polish, Czech, Cyrillic
/// and Chinese letters drew; an emoji drew as two boxes; a tab as a box). So: control characters are dropped, the
/// curly apostrophes iOS puts in "Anna\u{2019}s iPhone" become ' (by choice; they would draw too), characters
/// outside the Basic Multilingual Plane (emoji) become ?, everything else is kept; spaces at either end are trimmed.
/// None if nothing but spaces and ? is left (a tile full of question marks says less than an empty one).
pub fn name_payload(name: &str) -> Option<Vec<u8>> {
    let blank = |c: char| c == ' ' || c == '\u{a0}';
    let chars: Vec<char> = name
        .chars()
        .filter(|c| !c.is_control())
        .map(|c| match c {
            '\u{2018}' | '\u{2019}' => '\'',
            c if (c as u32) > 0xffff => '?',
            c => c,
        })
        .collect();
    let text: String = chars.into_iter().collect::<String>().trim_matches(blank).to_string();
    let mut b = Vec::new();
    for c in text.chars() {
        let mut buf = [0u8; 4];
        let e = c.encode_utf8(&mut buf).as_bytes();
        if b.len() + e.len() > NAME_PAYLOAD_MAX - 1 {
            break;
        }
        b.extend_from_slice(e);
    }
    let mut t = String::from_utf8(b).ok()?.trim_end_matches(blank).to_string();
    if t.chars().all(|c| blank(c) || c == '?') {
        return None;
    }
    t.push('\0');
    let mut b = t.into_bytes();
    b.resize(b.len().max(NAME_PAYLOAD_MIN), 0);
    Some(b)
}

// ---------- which iPhone ----------

/// When the HMI last sent 129:15 NOTIFY_DISCONNECTED (not our own message coming back): the translator names the
/// radio as the one that ended a session whose AirPlay connection carplayd closed shortly after it (seen on a real radio:
/// otherwise the end text says "the iPhone closed" for an end the radio's own Disconnect path started).
static HMI_DISCONNECT: Mutex<Option<Instant>> = Mutex::new(None);
/// True if the HMI sent 129:15 after `since` and at most `within` ago.
pub fn hmi_disconnected(since: Instant, within: Duration) -> bool {
    hmi_disconnect_between(*HMI_DISCONNECT.lock().unwrap_or_else(|e| e.into_inner()), since, Instant::now(), within)
}
/// The test of `hmi_disconnected` (pure).
pub fn hmi_disconnect_between(at: Option<Instant>, since: Instant, now: Instant, within: Duration) -> bool {
    at.is_some_and(|t| t >= since && now.saturating_duration_since(t) <= within)
}

/// (log only) The HMI asks carplay_App for the screen in a wireless session (129:1 REQ_START_CARPLAY, 129:2
/// REQ_RELEASE_SCREEN; also our own 129:1 for the App key, `app_return`): carplayd should then send the iPhone a changeModes or requestUI on the event channel. The
/// emulator shows carplayd dropping 129:2 silently in ~30-40 % of runs after RADIO (then APP does not bring CarPlay
/// back): a loud WARNING with the times when nothing went to the iPhone within SCREEN_ASK_WAIT. No recovery.
pub const SCREEN_ASK_WAIT: Duration = Duration::from_millis(1000);
/// An answer this long before the ask counts for it.
pub const SCREEN_ASK_EARLY: Duration = Duration::from_millis(300);

fn screen_ask_name(sub: u8) -> &'static str {
    match sub {
        1 => "129:1 REQ_START_CARPLAY",
        2 => "129:2 REQ_RELEASE_SCREEN",
        _ => "129:?",
    }
}

/// The open ask (pure; the tests drive it with their own times).
#[derive(Default)]
pub struct ScreenAsk {
    /// when, which (129:sub), the uptime text, its number
    asked: Option<(Instant, u8, String, u64)>,
    n: u64,
    /// an answer with no ask open: the App key's requestUI goes out before the HMI's 129:1 comes in
    early: Option<Instant>,
}

impl ScreenAsk {
    /// The HMI asked: returns the ask's number (for `check`). A newer ask replaces an open one (said).
    pub fn ask(&mut self, t: Instant, sub: u8, up: &str) -> (u64, Option<String>) {
        self.n += 1;
        if let Some(d) = self.early.take().map(|e| t.saturating_duration_since(e)).filter(|d| *d <= SCREEN_ASK_EARLY) {
            self.asked = None;
            return (self.n, Some(format!("vmf: screen ask: the HMI's {} at up={up}: carplayd's answer went {} ms before it", screen_ask_name(sub), d.as_millis())));
        }
        let before = self.asked.take().map(|(t0, s0, u0, _)| format!(
            "vmf: screen ask: the HMI's {} at up={u0} still had no changeModes/requestUI to the iPhone when its {} came ({} ms later)",
            screen_ask_name(s0), screen_ask_name(sub), t.saturating_duration_since(t0).as_millis()));
        self.asked = Some((t, sub, up.to_string(), self.n));
        (self.n, before)
    }

    /// carplayd's `what` (changeModes, requestUI) went to the iPhone: the open ask is answered (a line to log), if any.
    pub fn answered(&mut self, t: Instant, what: &str, up: &str) -> Option<String> {
        let Some((t0, sub, up0, _)) = self.asked.take() else {
            self.early = Some(t);
            return None;
        };
        let d = t.saturating_duration_since(t0);
        Some(if d > SCREEN_ASK_WAIT {
            format!("vmf: screen ask: carplayd's {what} to the iPhone came LATE: up={up}, {} ms after the HMI's {} at up={up0}", d.as_millis(), screen_ask_name(sub))
        } else {
            format!("vmf: screen ask: the HMI's {} at up={up0} -> carplayd's {what} to the iPhone {} ms later", screen_ask_name(sub), d.as_millis())
        })
    }

    /// Ask number `n` still open SCREEN_ASK_WAIT after it came: the WARNING (once; it stays open for a late answer).
    pub fn check(&self, n: u64, now: Instant, up: &str) -> Option<String> {
        match &self.asked {
            Some((t0, sub, up0, k)) if *k == n && now.saturating_duration_since(*t0) >= SCREEN_ASK_WAIT => Some(format!(
                "vmf: WARNING screen ask NOT answered: the HMI sent {} at up={up0} during the wireless session, and carplayd sent the iPhone no changeModes/requestUI within {} ms (now up={up}): carplayd dropped it (the screen will not change; APP may not bring CarPlay back)",
                screen_ask_name(*sub), now.saturating_duration_since(*t0).as_millis())),
            _ => None,
        }
    }
}

static SCREEN_ASK: Mutex<ScreenAsk> = Mutex::new(ScreenAsk { asked: None, n: 0, early: None });

/// events.rs: carplayd sent the iPhone a changeModes or requestUI.
pub fn screen_answered(what: &str) {
    let l = SCREEN_ASK.lock().unwrap_or_else(|e| e.into_inner()).answered(Instant::now(), what, &crate::sigdiag::uptime());
    if let Some(l) = l {
        say(&l);
    }
}

fn screen_asked(sub: u8) {
    let (n, before) = SCREEN_ASK.lock().unwrap_or_else(|e| e.into_inner()).ask(Instant::now(), sub, &crate::sigdiag::uptime());
    if let Some(b) = before {
        say(&b);
    }
    crate::thr::spawn("screen-ask", move || {
        std::thread::sleep(SCREEN_ASK_WAIT + Duration::from_millis(100));
        let w = SCREEN_ASK.lock().unwrap_or_else(|e| e.into_inner()).check(n, Instant::now(), &crate::sigdiag::uptime());
        if let Some(w) = w {
            say(&w);
        }
    });
}

static BT_PHONE: Mutex<Option<[u8; 6]>> = Mutex::new(None);
static BT_NAMES: Mutex<Vec<([u8; 6], String)>> = Mutex::new(Vec::new());

/// The phones list (ui.rs) learnt a phone's Bluetooth name: kept for its next wireless start.
pub fn note_bt_name(addr: [u8; 6], name: &str) {
    if name.trim().is_empty() {
        return;
    }
    let mut v = BT_NAMES.lock().unwrap_or_else(|e| e.into_inner());
    v.retain(|(a, _)| *a != addr);
    v.push((addr, name.to_string()));
    let n = v.len();
    if n > 16 {
        v.drain(..n - 16);
    }
}

/// The Bluetooth flow calls this when a phone opens iAP2 with the car: that phone gets the Wi-Fi details (0x4301)
/// and is the one that comes to the translator.
pub fn note_bt_phone(addr: [u8; 6]) {
    *BT_PHONE.lock().unwrap_or_else(|e| e.into_inner()) = Some(addr);
}

// ---------- settings ----------

#[derive(Clone, Debug)]
pub struct Settings {
    /// WCP_VMF_HELPER: the helper program (src/wcp-vmf/wcp-vmf.c).
    pub helper: String,
    /// WCP_WIRELESS_FLAG: the dual-mode device plug-in's flag file.
    pub flag: PathBuf,
    /// WCP_PHONE_BT: the iPhone's Bluetooth address, for `--translate` without Bluetooth (tests, emulator only).
    pub phone: Option<[u8; 6]>,
    /// WCP_PHONE_NAME: the iPhone's name, for `--translate` without Bluetooth (tests, emulator only). Otherwise the
    /// name comes from the Bluetooth flow (`note_bt_name`) or the phones list file.
    pub name: Option<String>,
    /// WCP_PHONES_FILE: the phones list (phones.rs), read for the name when the Bluetooth flow gave none.
    pub phones_file: PathBuf,
    /// WCP_VMF_SERIAL_WAIT_MS: longest wait for connect_mgr's own serial after our "device added".
    pub serial_wait: Duration,
    /// WCP_VMF_STEP_MS: gap between serial, step 2 and step 5 (1 s, as the tested `p3` kit).
    pub step_gap: Duration,
    /// WCP_VMF_START_SECS: longest wait for the HMI to start CarPlay (a new phone needs the user's Connect).
    pub start_wait: Duration,
    /// WCP_VMF_PORT_SECS: longest wait for TCP 5000 after 129:20.
    pub port_wait: Duration,
    /// WCP_VMF_RETRY_SECS: after a start that failed, no new try for the same phone for this long (15 s; the
    /// iPhone that left sets none).
    pub retry_after: Duration,
    /// (off by default) WCP_CONNECTWAIT=1 (card wcp-connectwait): page 115's Connect is waited for
    /// as long as the page is up (newdev_*), the pause after a failure is 15 s, an early start's failure sets none
    /// unless it was Cancel. Off: a 45 s wait and a 120 s pause.
    pub connectwait: bool,
    /// WCP_VMF_NEWDEV_SECS: the longest wait while the radio's page 115 waits for the user's Connect.
    pub newdev_max: Duration,
    /// WCP_VMF_NEWDEV_GRACE_MS: page 115 gone (Connect or Cancel): how long the start may still take.
    pub newdev_grace: Duration,
    /// while page 115 waits: the iPhone counts as gone after this long without its link or its station (10 s).
    pub newdev_away: Duration,
    /// (tests only) a folder standing in for the screen add-on: `addon` (its heartbeat), `p115` (page 115 up),
    /// `gone` (the iPhone left). None: the real ones (ui.rs).
    pub ui_test: Option<PathBuf>,
    /// WCP_VMF_CLOSE_WAIT_MS: at the end of a session, longest wait for carplay_App's 195:2 (it has closed and
    /// told the HMI) before step 3 and the remove; the tested kit waited 3 s after the session.
    pub close_wait: Duration,
    /// WCP_VMF_CABLE_TYPES: 200:1 device types from connect_mgr that mean "a real USB device is in" (1 iOS, 2 Android).
    pub cable_types: Vec<u8>,
    /// The VMF log: WCP_VMF_LOG, else `<WCP_CARD_DIR>/wcp-vmf.txt` when that folder exists (the SD card), else
    /// /tmp/run/wcp/vmf.log. If the card cannot be written, /tmp/run/wcp/vmf.log.
    pub log: PathBuf,
    /// WCP_VMF_LOG_MAX: bytes per VMF log file before it moves to `.1` (default 1 MiB, so at most 2 MiB).
    pub log_max: u64,
    /// WCP_VMF_IOS: the HMI-only iOS add (`send_hmi_only`): unset, empty or `1` = on (the default), with `/proc` and
    /// `/tmp` of the radio; `0` = off (type-0 flow and the translator's App key only); a folder = its `proc/` and
    /// `tmp/` (tests).
    pub ios_root: Option<PathBuf>,
    /// (stock routes) WCP_NAME42: after the HMI-only iOS add, the phone's name as the media program's iPod name (42:2,
    /// `Msg::ipod_name`) to the HMI alone, so the radio's own App-Connect tile and page 113 show it. On unless `0`
    /// (card wcp-noname42); needs the iOS add.
    pub name42: bool,
    /// WCP_VMF_PLIST: the HMI's phone list (App-Connect), read only: our entry's CarPlay mark at every start.
    pub plist: PathBuf,
    /// WCP_VMF_IDS: which of our serials (`serial_gen`) each phone uses now; default `radio-ids` next to the phones file.
    pub ids_file: PathBuf,
    /// WCP_BTSPY: the radio's own Bluetooth program's groups, spied (read only) by a second helper (`BtHelper`).
    /// Unset, empty, `1` or `on` = BT_GROUPS; `0` or `off` = none (only the helper's main groups); a list of
    /// group numbers = those (any of SPY_GROUPS left out: already spied).
    pub bt_groups: Vec<u8>,
    /// WCP_BTSPY_HELPER: the second helper's program (tests); default the same program as WCP_VMF_HELPER.
    pub bt_helper: String,
}

/// WCP_BTSPY's value as a group list (Settings::bt_groups).
pub fn bt_groups_from(v: Option<&str>) -> Vec<u8> {
    match v.map(str::trim) {
        None | Some("") | Some("1") | Some("on") => BT_GROUPS.to_vec(),
        Some("0") | Some("off") => Vec::new(),
        Some(l) => {
            let mut g: Vec<u8> = Vec::new();
            for x in l.split(|c: char| c == ',' || c.is_whitespace()).filter_map(|t| t.parse::<u8>().ok()) {
                if !SPY_GROUPS.contains(&x) && !g.contains(&x) {
                    g.push(x);
                }
            }
            g
        }
    }
}

pub const TMP_LOG: &str = "/tmp/run/wcp/vmf.log";
/// The HMI's App-Connect phone list (written by the HMI only; wcpd only reads it).
pub const PLIST: &str = "/pss1/HMI_SYSTEM_APP_CONNECTION_PLIST_PSS_BLK.pss";

/// Our phone's CarPlay mark in the HMI's phone list: the byte 50 after the start of its serial text (seen in the
/// emulator: name, serial, then 1 = CarPlay allowed after the user's Connect, 0 after a CarPlay start the HMI gave up
/// on (no RES_START from carplay_App within its 20 s), when the next start gets no Connect question and no CarPlay).
/// None: no list, or the serial is not in it.
pub fn plist_mark(list: &[u8], serial: &str) -> Option<u8> {
    let mut key = serial.as_bytes().to_vec();
    key.push(0);
    let at = list.windows(key.len()).position(|w| w == &key[..])?;
    list.get(at + 50).copied()
}

impl Settings {
    pub fn from_lookup(get: &dyn Fn(&str) -> Option<String>) -> Settings {
        let ms = |k: &str, d: u64| Duration::from_millis(get(k).and_then(|v| v.trim().parse().ok()).unwrap_or(d));
        let secs = |k: &str, d: u64| Duration::from_secs(get(k).and_then(|v| v.trim().parse().ok()).unwrap_or(d));
        Settings {
            helper: get("WCP_VMF_HELPER").unwrap_or_else(|| "/opt/wcp/wcp-vmf".into()),
            flag: PathBuf::from(get("WCP_WIRELESS_FLAG").unwrap_or_else(|| "/tmp/wcp/wireless-session".into())),
            phone: get("WCP_PHONE_BT").and_then(|v| crate::phones::parse_addr(&v)),
            name: get("WCP_PHONE_NAME").filter(|v| !v.trim().is_empty()),
            phones_file: PathBuf::from(get("WCP_PHONES_FILE").unwrap_or_else(|| crate::phones::PHONES.into())),
            ids_file: get("WCP_VMF_IDS").map(PathBuf::from).unwrap_or_else(|| {
                PathBuf::from(get("WCP_PHONES_FILE").unwrap_or_else(|| crate::phones::PHONES.into())).with_file_name("radio-ids")
            }),
            serial_wait: ms("WCP_VMF_SERIAL_WAIT_MS", 2000),
            // 300 ms (1000 ms cost 2 s of the ~3 s from the radio being told to the CarPlay picture)
            step_gap: ms("WCP_VMF_STEP_MS", 300),
            start_wait: secs("WCP_VMF_START_SECS", 45),
            port_wait: secs("WCP_VMF_PORT_SECS", 15),
            connectwait: get("WCP_CONNECTWAIT").is_some_and(|v| v.trim() == "1"),
            retry_after: secs("WCP_VMF_RETRY_SECS", if get("WCP_CONNECTWAIT").is_some_and(|v| v.trim() == "1") { 15 } else { 120 }),
            newdev_max: secs("WCP_VMF_NEWDEV_SECS", 600),
            newdev_grace: ms("WCP_VMF_NEWDEV_GRACE_MS", 10_000),
            newdev_away: Duration::from_secs(10),
            ui_test: None,
            close_wait: ms("WCP_VMF_CLOSE_WAIT_MS", 2000),
            cable_types: get("WCP_VMF_CABLE_TYPES")
                .map(|v| v.split(|c: char| c == ',' || c.is_whitespace()).filter_map(|t| t.parse().ok()).collect())
                .unwrap_or_else(|| vec![1, 2]),
            log: get("WCP_VMF_LOG").map(PathBuf::from).unwrap_or_else(|| match get("WCP_CARD_DIR").map(PathBuf::from) {
                Some(d) if d.is_dir() => d.join("wcp-vmf.txt"),
                _ => PathBuf::from(TMP_LOG),
            }),
            log_max: get("WCP_VMF_LOG_MAX").and_then(|v| v.trim().parse().ok()).unwrap_or(1 << 20),
            ios_root: match get("WCP_VMF_IOS").map(|v| v.trim().to_string()).as_deref() {
                Some("0") | Some("off") => None,
                None | Some("") | Some("1") | Some("on") => Some(PathBuf::from("/")),
                Some(d) => Some(PathBuf::from(d)),
            },
            plist: PathBuf::from(get("WCP_VMF_PLIST").unwrap_or_else(|| PLIST.into())),
            name42: !matches!(get("WCP_NAME42").map(|v| v.trim().to_string()).as_deref(), Some("0") | Some("off")),
            bt_groups: bt_groups_from(get("WCP_BTSPY").as_deref()),
            bt_helper: get("WCP_BTSPY_HELPER").or_else(|| get("WCP_VMF_HELPER")).unwrap_or_else(|| "/opt/wcp/wcp-vmf".into()),
        }
    }
}

// ---------- group 113 besides the keys ----------

/// Group 113 other than the key reports (113:11): the HMI -> diagnostics, meaning unknown. Seen on a real radio
/// (two sessions): 113:12 goes `[0,0,0,0]`, then `[1,0,0,0]` ~0.4 s later, every ~15-18 s, in step with the radio's own Bluetooth
/// processor bursts and the audio crackle. Every message still goes to the VMF log; each
/// change of value (and the first one seen) also to the translator's log, with how long the old value lasted; a
/// summary per sub (changes, and per value how often, how far apart and how long it lasted) every G113_EVERY, at each
/// session end and when wcpd stops.
#[derive(Default)]
struct G113 {
    /// every message, the newest G113_KEEP (113:12 at its measured rate: ~8 hours)
    seen: VecDeque<G113Msg>,
    /// per sub: its value and when it began
    now: std::collections::BTreeMap<u8, (Vec<u8>, Duration)>,
    /// per sub and value: when it last began
    began: std::collections::BTreeMap<(u8, Vec<u8>), Duration>,
    summary_at: Duration,
    /// change lines given to the translator's log per sub (at most G113_LINES; the VMF log keeps every message)
    lines: std::collections::BTreeMap<u8, u32>,
}
struct G113Msg {
    t: Duration,
    sub: u8,
    data: Vec<u8>,
    /// a new value (or the first one seen: `first`)
    change: bool,
    first: bool,
}
const G113_KEEP: usize = 4000;
/// per sub, so that a fast-changing unknown one cannot flood the translator's log (as 129:12 can)
const G113_LINES: u32 = 300;
const G113_EVERY: Duration = Duration::from_secs(120);

fn secs(d: Duration) -> String {
    format!("{:.1} s", d.as_secs_f64())
}

fn bytes(v: &[u8]) -> String {
    format!("[{}]", v.iter().map(|b| b.to_string()).collect::<Vec<_>>().join(","))
}

fn median(v: &mut [Duration]) -> Option<Duration> {
    v.sort();
    v.get(v.len() / 2).copied()
}

impl G113 {
    /// One message 113:`sub` (not 113:11) at `t`: the line for the translator's log when its value changed.
    fn note(&mut self, sub: u8, data: &[u8], t: Duration) -> Option<String> {
        let old = self.now.get(&sub).cloned();
        let change = old.as_ref().map_or(true, |(v, _)| v.as_slice() != data);
        self.seen.push_back(G113Msg { t, sub, data: data.to_vec(), change, first: old.is_none() });
        while self.seen.len() > G113_KEEP {
            self.seen.pop_front();
        }
        if !change {
            return None;
        }
        let last_same = self.began.insert((sub, data.to_vec()), t);
        self.now.insert(sub, (data.to_vec(), t));
        let was = match old {
            None => "first seen".to_string(),
            Some((v, at)) => format!("{} lasted {}", bytes(&v), secs(t.saturating_sub(at))),
        };
        let again = last_same.map(|a| format!("; it last began {} before", secs(t.saturating_sub(a)))).unwrap_or_default();
        let n = self.lines.entry(sub).or_insert(0);
        *n += 1;
        match *n {
            n if n < G113_LINES => Some(format!("vmf <- {} (113 change: {was}{again})", Msg::new(113, sub, data).describe())),
            n if n == G113_LINES => Some(format!("vmf <- {} (113 change: {was}{again}); 113:{sub} changed {G113_LINES} times: from now on its changes only in the VMF log and the summaries", Msg::new(113, sub, data).describe())),
            _ => None,
        }
    }

    /// The summary line every G113_EVERY (from the start), when one is due at `t`.
    fn due(&mut self, t: Duration) -> Option<String> {
        if t.saturating_sub(self.summary_at) < G113_EVERY {
            return None;
        }
        self.summary_at = t;
        self.summary(Duration::ZERO, "since wcpd started")
    }

    /// The messages at `from` or later, per sub: "113:12 toggles N (M messages): [0,0,0,0] Kx, every median X s,
    /// lasting median Y s; ...". Toggles = changes from an earlier value; "every" = from one start of that value to
    /// the next; "lasting" = until the next change. None without any message.
    fn summary(&self, from: Duration, what: &str) -> Option<String> {
        let w: Vec<&G113Msg> = self.seen.iter().filter(|e| e.t >= from).collect();
        if w.is_empty() {
            return None;
        }
        let mut subs: Vec<u8> = w.iter().map(|e| e.sub).collect();
        subs.sort();
        subs.dedup();
        let mut parts = Vec::new();
        for sub in subs {
            let msgs = w.iter().filter(|e| e.sub == sub).count();
            // the starts of a value of this sub, oldest first
            let ch: Vec<&&G113Msg> = w.iter().filter(|e| e.sub == sub && e.change).collect();
            let toggles = ch.iter().filter(|e| !e.first).count();
            let mut values: Vec<&Vec<u8>> = Vec::new();
            for e in &ch {
                if !values.contains(&&e.data) {
                    values.push(&e.data);
                }
            }
            let mut per = Vec::new();
            for v in values {
                let at: Vec<(usize, Duration)> = ch.iter().enumerate().filter(|(_, e)| &e.data == v).map(|(i, e)| (i, e.t)).collect();
                let mut every: Vec<Duration> = at.windows(2).map(|p| p[1].1.saturating_sub(p[0].1)).collect();
                let mut lasting: Vec<Duration> = at.iter().filter_map(|(i, t)| ch.get(i + 1).map(|n| n.t.saturating_sub(*t))).collect();
                per.push(format!("{} {}x{}{}", bytes(v), at.len(),
                    median(&mut every).map(|d| format!(", every median {}", secs(d))).unwrap_or_default(),
                    median(&mut lasting).map(|d| format!(", lasting median {}", secs(d))).unwrap_or_default()));
            }
            let same = if ch.is_empty() { format!(" (value unchanged{})", self.now.get(&sub).map(|(v, _)| format!(": {}", bytes(v))).unwrap_or_default()) } else { String::new() };
            parts.push(format!("113:{sub} toggles {toggles} ({msgs} messages){same}{}{}", if per.is_empty() { "" } else { ": " }, per.join("; ")));
        }
        Some(format!("vmf: group 113 (HMI -> diagnostics, keys not counted) {what}: {}", parts.join(" | ")))
    }
}

// ---------- the radio's own Bluetooth program on VMF ----------

/// Groups of the radio's own Bluetooth program (`bt`) the helper also spies on, to see what `bt` does when it
/// takes 15-25 % of the processor every ~15 s (seen on a real radio, only after a normal key-off: CPU at 100 %, CarPlay audio
/// crackles, 113:12 toggling at the same time). Spying is read only: VMF hands a copy of every message of a group to
/// each client that registered it, so `bt`, the HMI and `media` still get all of theirs (the same as for group 113,
/// one of `bt`'s own, spied as well). 31 = bt -> HMI, 55 = bt -> media (Bluetooth serial link state and data, the
/// radio's address, phone details); `bt` listens on 30, 33, 34 (HMI -> bt), 35, 36 (media -> bt), 68, 74, 161, 204
/// (and 113, already spied; and 12, the power state, which the standby watcher logs). Nothing is ever sent to these.
/// (the radio's Bluetooth start loop) also 32 = bt -> HMI notifications (32:23 "BT init" after the name step
/// 31:67, or 32:21/32:22/32:131 off/reset) and 11 (bt's 11:2 answers to pwr_agent's 33:217, 11:4 module errors).
pub const BT_GROUPS: [u8; 13] = [31, 55, 30, 33, 34, 35, 36, 68, 74, 161, 204, 32, 11];
/// Busy ids of those groups (seen on a real radio: 11:2 ~1550 times in ~200 s, often several at once): the helper prints
/// their first 10 as usual, then only counts them and prints one `cnt` line at most every 5 s (src/wcp-vmf/wcp-vmf.c),
/// so wcpd is not woken for each one. The counts still go into the summaries.
pub const BT_QUIET: [(u8, u8); 1] = [(11, 2)];
/// The first this many messages of each group:id are logged, after that only a new value.
const BT_FIRST: u32 = 5;
/// At most this many lines a minute, and this many a minute for one group:id (so that one chatty id, e.g. one that
/// comes every second, cannot take every line); the rest is counted ("N more not logged") and in the summaries.
const BT_LINES_PER_MIN: u32 = 30;
const BT_ID_LINES_PER_MIN: u32 = 10;
/// Payload bytes shown in a line (an address or a name may sit past the 16 bytes of `Msg::describe`).
const BT_SHOW: usize = 64;
/// Messages of group 55 (bt -> media) and 36 (media -> bt) of an unknown id longer than this are taken as data from or
/// to a phone: only their length is logged, never the bytes, and they are not compared.
const BT_DATA_LEN: usize = 64;
const BT_EVERY: Duration = Duration::from_secs(120);
/// Gaps between messages of one group:id kept for "every median" in the summaries.
const BT_GAPS: usize = 32;

/// A Bluetooth serial-link data message (a phone's bytes): 55:134 (from a phone), 36:2 sub 0x32 (to a phone), and
/// anything longer than BT_DATA_LEN in groups 55 and 36 except the ids known to carry no such data (BT_NOT_DATA: the
/// link state, the addresses, the phone's connection details, ...; shown as they are).
fn bt_data(grp: u8, sub: u8, first: Option<u8>, len: usize) -> bool {
    matches!((grp, sub, first), (55, 134, _) | (36, 2, Some(0x32)))
        || (matches!(grp, 55 | 36) && len > BT_DATA_LEN && !BT_NOT_DATA.contains(&(grp, sub)))
}
const BT_NOT_DATA: [(u8, u8); 6] = [(55, 127), (55, 128), (55, 137), (55, 140), (55, 147), (55, 67)];

/// What a group:id of `bt` means, where known (plain words; most are not known).
fn bt_label(grp: u8, sub: u8, first: Option<u8>) -> &'static str {
    match (grp, sub) {
        (55, 137) => "bt -> media: phone serial link state (last byte 1 up, 0 down)",
        (55, 134) => "bt -> media: serial link data from a phone",
        (55, 127) => "bt -> media: the radio's own Bluetooth address",
        (55, 128) => "bt -> media: one-byte info",
        (55, 147) => "bt -> media: phone connection details",
        (55, 140) => "bt -> media: serial link send confirmation",
        (55, 67) => "bt -> media (also sent to the HMI)",
        (36, 2) => match first {
            Some(0x32) => "media -> bt: serial link data to a phone",
            Some(0x33) => "media -> bt: iPod authentication result",
            Some(0x17) => "media -> bt: iPod removed",
            _ => "media -> bt",
        },
        (34, 137) => "HMI -> bt: CarPlay connection [on, hands-free device, audio device]",
        (34, 150) => "HMI -> bt: CarPlay session on/off",
        (34, 9) => "HMI -> bt: disconnect [device, service, reason]",
        (34, 147) => "HMI -> bt: CarLife connection",
        (34, 148) => "HMI -> bt: Android Auto connection",
        (68, 4) => "-> bt: project info (region)",
        (31, _) => "bt -> HMI",
        (55, _) => "bt -> media",
        (34, _) => "HMI -> bt",
        (36, _) => "media -> bt",
        _ => "-> bt",
    }
}

/// Runs of 4 or more printable ASCII characters in `d` (a name, a version), at most 2, each cut at 32.
fn bt_texts(d: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    for run in d.split(|b| !(0x20..0x7f).contains(b)) {
        if run.len() >= 4 && out.len() < 2 {
            out.push(String::from_utf8_lossy(&run[..run.len().min(32)]).into_owned());
        }
    }
    out
}

#[derive(Default)]
struct BtId {
    n: u64,
    /// payload bytes (the helper's length), all messages
    bytes: u64,
    /// lines it was given (BT_FIRST), new values seen
    shown: u32,
    changes: u64,
    /// its last payload (not kept for data messages)
    last: Option<Vec<u8>>,
    last_t: Option<Duration>,
    gaps: VecDeque<Duration>,
    /// count at the last periodic summary
    n_prev: u64,
    /// of `n`, counted by the helper (`cnt` lines), not seen one by one
    counted: u64,
    /// lines in the minute that began at `min_at`
    min_at: Duration,
    min_lines: u32,
}

/// Counts per group:id of `bt`'s groups, and the few lines worth logging (BT_FIRST, new values, the caps).
#[derive(Default)]
pub(crate) struct BtSpy {
    ids: std::collections::BTreeMap<(u8, u8), BtId>,
    /// the current minute (from the bus clock), lines in it and lines left out of it
    minute: Duration,
    lines: u32,
    dropped: u32,
    summary_at: Duration,
}

/// Counts per group:id at some moment (the start of a session): (messages, bytes).
pub(crate) type BtCounts = std::collections::BTreeMap<(u8, u8), (u64, u64)>;

impl BtSpy {
    /// One message: `len` from the helper, `payload` as printed (empty for data messages: never parsed), `first` its
    /// first byte. Returns the lines for the VMF log (none, the message's, and before it "N more not logged" when a
    /// minute with left-out lines has ended).
    fn note(&mut self, grp: u8, sub: u8, len: usize, first: Option<u8>, payload: &[u8], t: Duration) -> Vec<String> {
        let mut out = Vec::new();
        if t.saturating_sub(self.minute) >= Duration::from_secs(60) {
            if let Some(l) = self.flush() {
                out.push(l);
            }
            self.minute = t;
            self.lines = 0;
        }
        let data = bt_data(grp, sub, first, len);
        let minute = self.minute;
        let e = self.ids.entry((grp, sub)).or_default();
        e.n += 1;
        e.bytes += len as u64;
        let gap = e.last_t.map(|p| t.saturating_sub(p));
        if let Some(g) = gap {
            e.gaps.push_back(g);
            if e.gaps.len() > BT_GAPS {
                e.gaps.pop_front();
            }
        }
        e.last_t = Some(t);
        let new_value = !data && e.last.as_deref() != Some(payload);
        if new_value {
            if e.last.is_some() {
                e.changes += 1;
            }
            e.last = Some(payload.to_vec());
        }
        let first_ones = e.shown < BT_FIRST;
        if !first_ones && !new_value {
            return out;
        }
        let why = if first_ones { "first ones" } else { "new value" };
        if e.min_at != minute {
            e.min_at = minute;
            e.min_lines = 0;
        }
        if self.lines >= BT_LINES_PER_MIN || e.min_lines >= BT_ID_LINES_PER_MIN {
            self.dropped += 1;
            return out;
        }
        self.lines += 1;
        e.min_lines += 1;
        if first_ones {
            e.shown += 1;
        }
        let body = if data {
            match (grp, sub, first) {
                (36, 2, Some(f)) => format!("sub {f}, {len} bytes (data, not shown)"),
                _ => format!("{len} bytes (data, not shown)"),
            }
        } else {
            let shown: Vec<String> = payload.iter().take(BT_SHOW).map(|b| b.to_string()).collect();
            let more = if len > shown.len() { format!(",... {len} bytes") } else { String::new() };
            let texts: String = bt_texts(&payload[..payload.len().min(BT_SHOW)]).iter().map(|x| format!(" text {x:?}")).collect();
            format!("[{}{more}]{texts}", shown.join(","))
        };
        let after = gap.map(|g| format!(", {} after the one before", secs(g))).unwrap_or_default();
        out.push(format!("vmf bt <- {grp}:{sub} {body} {} (no. {}, {why}{after})", bt_label(grp, sub, first), e.n));
        out
    }

    /// The "N more not logged" line for the minute that ends now, if lines were left out.
    fn flush(&mut self) -> Option<String> {
        let n = std::mem::take(&mut self.dropped);
        (n > 0).then(|| format!("vmf bt: {n} more line(s) not logged in the minute from {} (at most {BT_LINES_PER_MIN} a minute, {BT_ID_LINES_PER_MIN} per group:id; all counted in the summaries)", secs(self.minute)))
    }

    /// The periodic summary when one is due at `t` (every BT_EVERY), with the counts since the last one.
    fn due(&mut self, t: Duration) -> Option<String> {
        if t.saturating_sub(self.summary_at) < BT_EVERY {
            return None;
        }
        let since = t.saturating_sub(self.summary_at);
        self.summary_at = t;
        let l = self.summary(None, &format!("since wcpd started (+N: the last {:.0} s)", since.as_secs_f64()), true);
        for e in self.ids.values_mut() {
            e.n_prev = e.n;
        }
        l
    }

    /// A `cnt` line of the helper: `n` messages of a busy id it only counted since its last one, `bytes`
    /// their payload bytes, `new` how many differed from the one before, `last` the last one's payload.
    fn note_count(&mut self, grp: u8, sub: u8, n: u64, bytes: u64, new: u64, last: Vec<u8>, t: Duration) {
        let e = self.ids.entry((grp, sub)).or_default();
        e.n += n;
        e.bytes += bytes;
        e.counted += n;
        if !bt_data(grp, sub, last.first().copied(), last.len()) {
            if e.last.is_some() {
                e.changes += new;
            }
            e.last = Some(last);
        }
        e.last_t = Some(t);
    }

    fn counts(&self) -> BtCounts {
        self.ids.iter().map(|(k, e)| (*k, (e.n, e.bytes))).collect()
    }

    /// "vmf bt: summary <what>: N messages; 31:9 12x (+3) 2 new values, every median 15.0 s; 55:134 4x 812 bytes; ..."
    /// Counts since `from` (a session start) or since wcpd started; None without any message.
    fn summary(&self, from: Option<&BtCounts>, what: &str, recent: bool) -> Option<String> {
        let mut parts = Vec::new();
        let mut total = 0;
        for ((g, s), e) in &self.ids {
            let (n0, b0) = from.and_then(|f| f.get(&(*g, *s)).copied()).unwrap_or((0, 0));
            let n = e.n - n0;
            if n == 0 {
                continue;
            }
            total += n;
            let mut p = format!("{g}:{s} {n}x");
            if recent {
                p += &format!(" (+{})", e.n - e.n_prev);
            }
            if e.last.is_none() {
                p += &format!(" {} bytes", e.bytes - b0);
            } else if e.changes > 0 && from.is_none() {
                p += &format!(" {} new values", e.changes);
            }
            if e.counted > 0 && from.is_none() {
                p += &format!(" ({} counted by the helper)", e.counted);
            }
            let mut gaps: Vec<Duration> = e.gaps.iter().copied().collect();
            if gaps.len() >= 2 {
                p += &format!(", every median {}", secs(median(&mut gaps).unwrap_or_default()));
            }
            parts.push(p);
        }
        (total > 0).then(|| format!("vmf bt: summary {what}: {total} messages; {}", parts.join("; ")))
    }
}

/// The second helper: `wcp-vmf` started with the Bluetooth program's groups only (its own VMF connections and
/// registration), read by its own thread into a BtSpy. Nothing of it reaches the main helper's bus (`Bus`: the start
/// sequence's messages, its wake-ups, the cable check), and nothing is ever sent through it. Whatever goes wrong with
/// it (cannot start, `register=` not 0, it ends, it stays silent, it reports errors) gives a "bt spy: ..." line and at
/// most switches it off; it is never restarted. Stopped with the translator (`stop`).
pub(crate) struct BtHelper {
    spy: Mutex<BtSpy>,
    t0: Instant,
    child: Mutex<Option<Child>>,
    /// its stdin, kept open (the helper ends when it closes)
    input: Mutex<Option<std::process::ChildStdin>>,
    alive: AtomicBool,
    stopped: AtomicBool,
    /// when the last message came (bus clock), for the "no message" note
    last: Mutex<Option<Duration>>,
    /// other lines from it (errors) given to the VMF log, at most BT_OTHER_LINES
    other: std::sync::atomic::AtomicU32,
}

static BT_HELPER: OnceLock<Arc<BtHelper>> = OnceLock::new();
const BT_OTHER_LINES: u32 = 20;

impl BtHelper {
    fn new() -> BtHelper {
        BtHelper {
            spy: Mutex::new(BtSpy::default()),
            t0: Instant::now(),
            child: Mutex::new(None),
            input: Mutex::new(None),
            alive: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
            last: Mutex::new(None),
            other: std::sync::atomic::AtomicU32::new(0),
        }
    }

    fn clock(&self) -> Duration {
        self.t0.elapsed()
    }

    /// Start `program` with `groups`, its reader and its summary timer. A failure is a log line ("off").
    fn start(program: &str, groups: &[u8]) -> Arc<BtHelper> {
        let me = Arc::new(BtHelper::new());
        let spawned = Command::new(program)
            .args(groups.iter().map(|g| g.to_string()))
            .args(BT_QUIET.iter().filter(|(g, _)| groups.contains(g)).map(|(g, s)| format!("q{g}:{s}")))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn();
        let mut c = match spawned {
            Ok(c) => c,
            Err(e) => {
                say(&format!("bt spy: cannot start the second helper {program}: {e}; bt spy off"));
                return me;
            }
        };
        let (Some(stdin), Some(stdout), Some(stderr)) = (c.stdin.take(), c.stdout.take(), c.stderr.take()) else {
            let _ = c.kill();
            let _ = c.wait();
            say("bt spy: the second helper has no pipes; bt spy off");
            return me;
        };
        say(&format!("bt spy: second helper {program} started (pid {}), spying read only on the radio's Bluetooth program's groups {groups:?}: counts per group:id, a few lines in the VMF log (wcp-nobtspy / WCP_BTSPY=0: off)", c.id()));
        *me.input.lock().unwrap_or_else(|e| e.into_inner()) = Some(stdin);
        *me.child.lock().unwrap_or_else(|e| e.into_inner()) = Some(c);
        me.alive.store(true, Ordering::SeqCst);
        let m = me.clone();
        crate::thr::spawn("vmf-err", move || {
            for l in BufReader::new(stderr).lines().map_while(Result::ok) {
                m.other_line(&format!("bt spy: helper stderr: {l}"));
            }
        });
        let m = me.clone();
        crate::thr::spawn("vmf-out", move || {
            for l in BufReader::new(stdout).lines().map_while(Result::ok) {
                m.line(&l);
            }
            m.ended();
        });
        let m = me.clone();
        crate::thr::spawn("vmf-timer", move || m.timer());
        me
    }

    /// One line from the second helper.
    fn line(&self, line: &str) {
        let line = line.trim_end();
        if line.starts_with("ready") {
            say(&format!("bt spy: helper {line}"));
            let reg = line.split_whitespace().find_map(|w| w.strip_prefix("register=")).and_then(|v| v.parse::<i64>().ok());
            if reg != Some(0) {
                say(&format!("bt spy: the second helper's VMF registration answered {}; bt spy off", reg.map_or("nothing".to_string(), |r| r.to_string())));
                self.off();
            }
        } else if let Some((g, s, len, hex)) = bt_head(line) {
            self.message(g, s, len, hex);
        } else if let Some((g, s, n, bytes, new, last)) = bt_count(line) {
            let t = self.clock();
            *self.last.lock().unwrap_or_else(|e| e.into_inner()) = Some(t);
            self.spy.lock().unwrap_or_else(|e| e.into_inner()).note_count(g, s, n, bytes, new, last, t);
        } else if !line.is_empty() {
            self.other_line(&format!("bt spy: helper: {line}"));
        }
    }

    /// A line that is not a message (errors such as a failed receive): to the VMF log, the first BT_OTHER_LINES only.
    fn other_line(&self, l: &str) {
        let n = self.other.fetch_add(1, Ordering::Relaxed) + 1;
        if n < BT_OTHER_LINES {
            vmf_file(l, true);
        } else if n == BT_OTHER_LINES {
            vmf_file(&format!("{l} (the second helper's other lines are not logged from now on)"), true);
        }
    }

    /// One message (`msg <grp> <sub> <len> <hex>...` already split): a counter, and a line in the VMF log only when
    /// BtSpy says so. The bytes of a data message are not even parsed.
    fn message(&self, grp: u8, sub: u8, len: usize, hex: &str) {
        let mut w = hex.split_whitespace();
        let first = w.next().and_then(|h| u8::from_str_radix(h, 16).ok());
        let payload: Vec<u8> = if bt_data(grp, sub, first, len) {
            Vec::new()
        } else {
            first.into_iter().chain(w.filter_map(|h| u8::from_str_radix(h, 16).ok())).collect()
        };
        let t = self.clock();
        *self.last.lock().unwrap_or_else(|e| e.into_inner()) = Some(t);
        let lines = self.spy.lock().unwrap_or_else(|e| e.into_inner()).note(grp, sub, len, first, &payload, t);
        for l in lines {
            vmf_file(&l, false);
        }
    }

    /// Every BT_EVERY while it runs: the summary, or a note that nothing came (quiet, or its receive is stuck).
    fn timer(&self) {
        let mut next = BT_EVERY;
        while self.alive.load(Ordering::SeqCst) && !self.stopped.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(500));
            let t = self.clock();
            if t < next {
                continue;
            }
            next = t + BT_EVERY;
            self.tick(t);
        }
    }

    fn tick(&self, t: Duration) {
        let quiet = self.last.lock().unwrap_or_else(|e| e.into_inner()).map_or(true, |l| t.saturating_sub(l) >= BT_EVERY);
        let l = self.spy.lock().unwrap_or_else(|e| e.into_inner()).due(t);
        if let Some(l) = l {
            say(&l);
        }
        if quiet {
            vmf_file(&format!("bt spy: no message from the second helper in the last {} s (the groups are quiet, or its receive is stuck)", BT_EVERY.as_secs()), false);
        }
    }

    /// Its stdout ended: it has stopped (by itself, or by `stop`/`off`).
    fn ended(&self) {
        self.alive.store(false, Ordering::SeqCst);
        *self.input.lock().unwrap_or_else(|e| e.into_inner()) = None;
        if let Some(mut c) = self.child.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let st = c.wait().map(|s| s.to_string()).unwrap_or_default();
            if !self.stopped.load(Ordering::SeqCst) {
                say(&format!("bt spy: the second helper ended ({st}); bt spy off (the main helper is not affected)"));
            }
        }
    }

    /// Switch it off now (kill: nothing of ours is in flight through it).
    fn off(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        *self.input.lock().unwrap_or_else(|e| e.into_inner()) = None;
        if let Some(c) = self.child.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            let _ = c.kill();
        }
    }

    /// The counts now (a session's start).
    fn counts(&self) -> BtCounts {
        self.spy.lock().unwrap_or_else(|e| e.into_inner()).counts()
    }

    /// The summary since `from` (None: since wcpd started), after any left-out lines' count.
    fn summary(&self, from: Option<&BtCounts>, what: &str) -> Vec<String> {
        let mut b = self.spy.lock().unwrap_or_else(|e| e.into_inner());
        b.flush().into_iter().chain(b.summary(from, what, false)).collect()
    }

    /// The translator stops: the summary, then `quit` (its stdin closes too), at most 1 s, then killed.
    fn stop(&self) {
        for l in self.summary(None, "since wcpd started (wcpd stops)") {
            say(&l);
        }
        let running = self.alive.load(Ordering::SeqCst);
        self.stopped.store(true, Ordering::SeqCst);
        if let Some(mut w) = self.input.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = w.write_all(b"quit\n").and_then(|_| w.flush());
        }
        let t = Instant::now();
        while self.alive.load(Ordering::SeqCst) && t.elapsed() < Duration::from_secs(1) {
            std::thread::sleep(Duration::from_millis(50));
        }
        if self.alive.load(Ordering::SeqCst) {
            if let Some(c) = self.child.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                let _ = c.kill();
            }
        }
        if running {
            say(&format!("bt spy: stopping: second helper {}", if self.alive.load(Ordering::SeqCst) { "killed" } else { "ended" }));
        }
    }
}

// ---------- the helper and what it hears ----------

struct Seen {
    next: u64,
    /// (sequence number, message, our own message coming back)
    log: VecDeque<(u64, Msg, bool)>,
}

pub struct Bus {
    out: Mutex<Option<Box<dyn Write + Send>>>,
    child: Mutex<Option<Child>>,
    seen: Mutex<Seen>,
    cv: Condvar,
    cable: Mutex<Option<String>>,
    /// Our sends of the last few seconds: a VMF client may get its own messages back (unknown); those must not
    /// count as connect_mgr's.
    own: Mutex<VecDeque<(Instant, Msg)>>,
    alive: AtomicBool,
    ready: AtomicBool,
    echo_noted: AtomicBool,
    gen: std::sync::atomic::AtomicU64,
    cable_types: Vec<u8>,
    /// Messages handed to the current helper, and its `sent` answers (it prints one after each send to VMF):
    /// at a stop, wcpd exits only once both match (`finish`).
    handed: std::sync::atomic::AtomicU64,
    acked: std::sync::atomic::AtomicU64,
    /// group 113 besides the keys, and the clock it is timed by
    g113: Mutex<G113>,
    t0: Instant,
}

static BUS: OnceLock<Arc<Bus>> = OnceLock::new();

/// `msg <grp> <sub> <len> <hex>...` split without reading the bytes: (group, id, length, the hex part).
/// `cnt G S N BYTES NEW HH ...` (the helper's counted busy ids)
fn bt_count(line: &str) -> Option<(u8, u8, u64, u64, u64, Vec<u8>)> {
    let mut it = line.strip_prefix("cnt ")?.split_whitespace();
    let g = it.next()?.parse().ok()?;
    let s = it.next()?.parse().ok()?;
    let n = it.next()?.parse().ok()?;
    let bytes = it.next()?.parse().ok()?;
    let new = it.next()?.parse().ok()?;
    let last: Option<Vec<u8>> = it.map(|h| u8::from_str_radix(h, 16).ok()).collect();
    Some((g, s, n, bytes, new, last?))
}

fn bt_head(line: &str) -> Option<(u8, u8, usize, &str)> {
    let r = line.strip_prefix("msg ")?;
    let mut it = r.splitn(4, ' ');
    let g = it.next()?.parse().ok()?;
    let s = it.next()?.parse().ok()?;
    let len = it.next()?.trim_end().parse().ok()?;
    Some((g, s, len, it.next().unwrap_or("")))
}

/// connect_mgr reports a real USB device (Guard::check, every 0.5 s). Only with WCP_RADIO_HOOK=vmf.
pub fn cable_now() -> Option<String> {
    BUS.get()?.cable()
}

impl Bus {
    pub fn new(cable_types: Vec<u8>) -> Bus {
        Bus {
            out: Mutex::new(None),
            child: Mutex::new(None),
            seen: Mutex::new(Seen { next: 1, log: VecDeque::new() }),
            cv: Condvar::new(),
            cable: Mutex::new(None),
            own: Mutex::new(VecDeque::new()),
            alive: AtomicBool::new(false),
            ready: AtomicBool::new(false),
            echo_noted: AtomicBool::new(false),
            gen: std::sync::atomic::AtomicU64::new(0),
            cable_types,
            handed: std::sync::atomic::AtomicU64::new(0),
            acked: std::sync::atomic::AtomicU64::new(0),
            g113: Mutex::new(G113::default()),
            t0: Instant::now(),
        }
    }


    /// The bus clock (group 113 times).
    fn clock(&self) -> Duration {
        self.t0.elapsed()
    }

    /// Group 113's summary from `from` (bus clock) on, if there was anything.
    fn g113_summary(&self, from: Duration, what: &str) -> Option<String> {
        self.g113.lock().unwrap_or_else(|e| e.into_inner()).summary(from, what)
    }

    /// Start (or restart) the helper with the spy groups; its lines go to `feed` on a thread.
    pub fn spawn(self: &Arc<Self>, program: &str) -> Result<(), String> {
        if let Some(mut c) = self.child.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        // Its own process group: a TERM or Ctrl-C meant for wcpd's group must not end the helper before wcpd's
        // clean stop has sent the end messages through it (it ends with `quit` or when wcpd's pipe closes).
        let mut c = Command::new(program)
            .args(SPY_GROUPS.iter().map(|g| g.to_string()))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .map_err(|e| format!("VMF helper {program}: {e}"))?;
        let (Some(stdin), Some(stdout), Some(stderr)) = (c.stdin.take(), c.stdout.take(), c.stderr.take()) else { return Err("VMF helper: no pipes".into()) };
        crate::thr::spawn("vmf2-err", move || {
            for l in BufReader::new(stderr).lines().map_while(Result::ok) {
                say(&format!("vmf: helper stderr: {l}"));
            }
        });
        // What connect_mgr said before this helper ran is unknown: a cable is judged again from here (sysfs still counts).
        if let Some(w) = self.cable.lock().unwrap_or_else(|e| e.into_inner()).take() {
            say(&format!("vmf: forgetting the old cable state ({w}) with the new helper"));
        }
        *self.out.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(stdin));
        *self.child.lock().unwrap_or_else(|e| e.into_inner()) = Some(c);
        self.ready.store(false, Ordering::SeqCst);
        self.alive.store(true, Ordering::SeqCst);
        self.handed.store(0, Ordering::SeqCst);
        self.acked.store(0, Ordering::SeqCst);
        let gen = self.gen.fetch_add(1, Ordering::SeqCst) + 1;
        say(&format!("vmf: helper {program} started, spying on groups {SPY_GROUPS:?}"));
        let me = self.clone();
        crate::thr::spawn("vmf2-out", move || {
            for l in BufReader::new(stdout).lines() {
                match l {
                    Ok(l) if me.gen.load(Ordering::SeqCst) == gen => me.feed(&l),
                    Ok(_) => {} // an older helper's last words after a restart
                    Err(_) => break,
                }
            }
            if me.gen.load(Ordering::SeqCst) != gen {
                return; // replaced by a newer helper: its state is not ours to clear
            }
            me.alive.store(false, Ordering::SeqCst);
            me.ready.store(false, Ordering::SeqCst);
            *me.out.lock().unwrap_or_else(|e| e.into_inner()) = None;
            if let Some(mut c) = me.child.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let st = c.wait().map(|s| s.to_string()).unwrap_or_default();
                say(&format!("vmf: helper ended ({st}); no radio messages until the next wireless start restarts it"));
            }
            me.cv.notify_all();
        });
        Ok(())
    }

    /// One line from the helper.
    pub fn feed(&self, line: &str) {
        let line = line.trim_end();
        if line.starts_with("ready") {
            self.ready.store(true, Ordering::SeqCst);
            self.alive.store(true, Ordering::SeqCst);
            say(&format!("vmf: helper {line}"));
        } else if let Some(m) = Msg::parse(line) {
            let echo = self.take_own(&m);
            if echo && !self.echo_noted.swap(true, Ordering::Relaxed) {
                say("vmf: note: VMF hands our own messages back to us (ignored for the cable check)");
            }
            if !echo {
                self.track_cable(&m);
                if (m.grp, m.sub) == (129, 15) {
                    *HMI_DISCONNECT.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
                }
                // the HMI's screen asks in a wireless session: carplayd must tell the iPhone (log only)
                if m.grp == 129 && (m.sub == 1 || m.sub == 2) && super::active_session().is_some() {
                    screen_asked(m.sub);
                }
            }
            // group 113 carries more than keys (HMI -> diagnostics): its key reports go to the translator's log, its
            // other messages when their value changes (G113)
            // 129:12 comes with every touch on the screen (seen on a real radio: 3169 lines in one session, the most frequent line
            // in the translator's log): the VMF log only
            let g113 = if m.grp == 113 && m.sub != 11 && !echo {
                let t = self.clock();
                let mut g = self.g113.lock().unwrap_or_else(|e| e.into_inner());
                Some((g.note(m.sub, &m.data, t), g.due(t)))
            } else {
                None
            };
            // the radio asks for the screen again: the media sound goes further ahead for a few seconds
            if (m.grp, m.sub) == (129, 1) && !echo {
                super::media::screen_restart("the radio asked for the screen: 129:1 REQ_START_CARPLAY");
            }
            if let Some((change, due)) = g113 {
                match change {
                    // one line in each log (the VMF log's own line carries the change)
                    Some(l) => {
                        super::log(&l);
                        vmf_file(&l, false);
                    }
                    None => vmf_file(&format!("vmf <- {}", m.describe()), false),
                }
                if let Some(l) = due {
                    say(&l);
                }
            } else if (m.grp, m.sub) != HEARTBEAT && (m.grp, m.sub) != (129, 12) && !echo && (m.grp != 113 || m.sub == 11) {
                say(&format!("vmf <- {}", m.describe()));
            } else {
                // heartbeats and our own messages coming back: the VMF log only
                vmf_file(&format!("vmf <- {}{}", m.describe(), if echo { " (our own, back)" } else { "" }), false);
            }
            let mut s = self.seen.lock().unwrap_or_else(|e| e.into_inner());
            let n = s.next;
            s.next += 1;
            s.log.push_back((n, m, echo));
            while s.log.len() > 512 {
                s.log.pop_front();
            }
        } else if let Some(r) = line.strip_prefix("sent ") {
            self.acked.fetch_add(1, Ordering::SeqCst);
            vmf_file(&format!("vmf: helper: {line}"), false);
            if r.split_whitespace().nth(3).and_then(|v| v.parse::<i64>().ok()).is_some_and(|rc| rc < 0) {
                say(&format!("vmf: the helper's send failed: {line}"));
            }
        } else if !line.is_empty() {
            say(&format!("vmf: helper: {line}"));
        }
        self.cv.notify_all();
    }

    fn take_own(&self, m: &Msg) -> bool {
        let mut own = self.own.lock().unwrap_or_else(|e| e.into_inner());
        own.retain(|(t, _)| t.elapsed() < Duration::from_secs(3));
        match own.iter().position(|(_, o)| o == m) {
            Some(i) => {
                own.remove(i);
                true
            }
            None => false,
        }
    }

    /// connect_mgr's 200:1 `[event, type, usb_mode, apps, x]`: an add of an iOS (1) or Android (2) device means a real
    /// USB device (a cable). Its remove of that type clears it. Our own adds are type 0.
    fn track_cable(&self, m: &Msg) {
        if (m.grp, m.sub) != (200, 1) || m.data.len() < 2 || !self.cable_types.contains(&m.data[1]) {
            return;
        }
        let kind = match m.data[1] {
            1 => "iOS",
            2 => "Android",
            _ => "other",
        };
        let mut c = self.cable.lock().unwrap_or_else(|e| e.into_inner());
        match m.data[0] {
            0 => {
                say(&format!("vmf: connect_mgr reports a USB {kind} device ({}): treated as a cable, wireless yields", m.describe()));
                *c = Some(format!("connect_mgr reports a USB {kind} device (VMF 200:1 {:?})", m.data));
            }
            1 if c.is_some() => {
                say(&format!("vmf: connect_mgr reports the USB {kind} device removed: no cable from VMF's point of view"));
                *c = None;
            }
            _ => {}
        }
    }

    pub fn cable(&self) -> Option<String> {
        self.cable.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    pub fn seq(&self) -> u64 {
        self.seen.lock().unwrap_or_else(|e| e.into_inner()).next - 1
    }

    /// The first message after `after` (not our own coming back) that `pred` accepts.
    pub fn find_since(&self, after: u64, pred: impl Fn(&Msg) -> bool) -> Option<Msg> {
        self.find_between(after, u64::MAX, pred)
    }

    /// The same, among the messages numbered `after + 1 ..= upto`.
    pub fn find_between(&self, after: u64, upto: u64, pred: impl Fn(&Msg) -> bool) -> Option<Msg> {
        let s = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        s.log.iter().find(|(n, m, echo)| *n > after && *n <= upto && !*echo && pred(m)).map(|(_, m, _)| m.clone())
    }

    /// The messages numbered `after + 1 ..= upto` (not our own coming back), oldest first.
    pub fn between(&self, after: u64, upto: u64) -> Vec<Msg> {
        let s = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        s.log.iter().filter(|(n, _, echo)| *n > after && *n <= upto && !*echo).map(|(_, m, _)| m.clone()).collect()
    }

    /// Sleep until something is heard or `d` passes.
    fn nap(&self, d: Duration) {
        let g = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        let _ = self.cv.wait_timeout(g, d);
    }

    pub fn send(&self, m: &Msg) -> Result<(), String> {
        let mut o = self.out.lock().unwrap_or_else(|e| e.into_inner());
        let w = o.as_mut().ok_or("the VMF helper is not running")?;
        self.own.lock().unwrap_or_else(|e| e.into_inner()).push_back((Instant::now(), m.clone()));
        w.write_all(m.to_line().as_bytes()).and_then(|_| w.flush()).map_err(|e| format!("VMF helper: {e}"))?;
        self.handed.fetch_add(1, Ordering::SeqCst);
        say(&format!("vmf -> {}", m.describe()));
        Ok(())
    }

    /// wcpd is stopping: wait (at most `max`) until the helper has answered `sent` for everything handed to it,
    /// then ask it to disconnect and end (`quit`) and wait for that too.
    pub fn finish(&self, max: Duration) {
        if let Some(l) = self.g113_summary(Duration::ZERO, "since wcpd started") {
            say(&l);
        }
        let t = Instant::now();
        let all = |b: &Bus| b.acked.load(Ordering::SeqCst) >= b.handed.load(Ordering::SeqCst);
        while self.alive() && !all(self) && t.elapsed() < max {
            self.nap(Duration::from_millis(50));
        }
        if !self.alive() {
            return;
        }
        let (h, a) = (self.handed.load(Ordering::SeqCst), self.acked.load(Ordering::SeqCst));
        if a < h {
            say(&format!("vmf: stopping: the helper answered {a} of {h} sends within {} ms", max.as_millis()));
        }
        if let Some(w) = self.out.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            let _ = w.write_all(b"quit\n").and_then(|_| w.flush());
        }
        let t = Instant::now();
        while self.alive() && t.elapsed() < Duration::from_secs(2) {
            self.nap(Duration::from_millis(50));
        }
        say(&format!("vmf: stopping: helper {}", if self.alive() { "still running (its pipe closes when wcpd exits)" } else { "ended" }));
    }
}

/// carplayd's AirPlay server listens: a LISTEN row (state 0A) with local port `port` in proc/net/tcp or tcp6 under
/// `root`. Read only; never probe-connect (carplayd has its own second-client policy).
pub fn listening(root: &Path, port: u16) -> bool {
    ["proc/net/tcp", "proc/net/tcp6"].iter().any(|t| {
        std::fs::read_to_string(root.join(t)).unwrap_or_default().lines().skip(1).any(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            f.len() > 3 && f[3] == "0A" && f[1].rsplit(':').next().and_then(|p| u16::from_str_radix(p, 16).ok()) == Some(port)
        })
    })
}

// ---------- the radio control ----------

/// At wcpd start: a flag left by an earlier wcpd (crash, kill) must not make the plug-in report a Wi-Fi network for a
/// cable start (the plug-in also checks pid= and the age, docs/dual-mode-plugin.md).
fn clear_stale_flag(p: &Path) {
    if std::fs::remove_file(p).is_ok() {
        say(&format!("vmf: removed a stale plug-in flag {} from an earlier run", p.display()));
    }
    let _ = std::fs::remove_file(p.with_extension("tmp"));
}

/// The HMI's VMF receive socket under `root` (`send_hmi_only`): the one process whose `comm` is `hmi`, and its only
/// socket `tmp/127.<pid / 256>.<pid % 256>.1` (a second one, `.2`, would mean the layout is not the one seen: refused).
/// One VMF datagram straight into the HMI's socket (`hmi_socket`), with the header the router passes on unchanged.
fn hmi_datagram(root: &Path, m: &Msg) -> Result<PathBuf, String> {
    let sock = hmi_socket(root)?;
    let mut pkt = vec![0u8; 0x1a + m.data.len()];
    pkt[0] = 2;
    pkt[4..8].copy_from_slice(&std::process::id().to_le_bytes());
    pkt[8] = 1;
    let up = std::fs::read_to_string("/proc/uptime").ok().and_then(|t| t.split_whitespace().next()?.parse::<f64>().ok()).unwrap_or(0.0);
    pkt[12..16].copy_from_slice(&((up * 1000.0) as u32).to_le_bytes());
    pkt[0x14] = m.grp;
    pkt[0x15] = m.sub;
    pkt[0x18..0x1a].copy_from_slice(&(m.data.len() as u16).to_le_bytes());
    pkt[0x1a..].copy_from_slice(&m.data);
    let d = std::os::unix::net::UnixDatagram::unbound().map_err(|e| format!("socket: {e}"))?;
    match d.send_to(&pkt, &sock) {
        Ok(n) if n == pkt.len() => Ok(sock),
        Ok(n) => Err(format!("{}: only {n} of {} bytes sent", sock.display(), pkt.len())),
        Err(e) => Err(format!("{}: {e}", sock.display())),
    }
}

fn hmi_socket(root: &Path) -> Result<PathBuf, String> {
    use std::os::unix::fs::FileTypeExt;
    let mut pids = Vec::new();
    for e in std::fs::read_dir(root.join("proc")).map_err(|e| format!("{}: {e}", root.join("proc").display()))?.flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        if std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| c.trim_end() == "hmi") {
            pids.push(pid);
        }
    }
    let pid = match pids[..] {
        [p] => p,
        [] => return Err("no process called hmi".into()),
        _ => return Err(format!("{} processes called hmi ({pids:?})", pids.len())),
    };
    let base = format!("127.{}.{}", pid >> 8, pid & 255);
    let sock = root.join("tmp").join(format!("{base}.1"));
    match std::fs::symlink_metadata(&sock) {
        Ok(md) if md.file_type().is_socket() => {}
        Ok(_) => return Err(format!("{} (hmi pid {pid}) is not a socket", sock.display())),
        Err(e) => return Err(format!("{} (hmi pid {pid}): {e}", sock.display())),
    }
    if std::fs::symlink_metadata(root.join("tmp").join(format!("{base}.2"))).is_ok() {
        return Err(format!("the hmi (pid {pid}) has more than one VMF socket ({base}.2): not the layout seen; not sending"));
    }
    Ok(sock)
}

enum Stop {
    /// A cable device appeared: send nothing more.
    Cable(String),
    /// Anything else: undo what was sent.
    Failed(String),
}

pub struct VmfControl {
    bus: Arc<Bus>,
    s: Settings,
    guard: Guard,
    /// Our "device added" is on the radio (sent, not yet undone): the serial.
    started: Option<String>,
    /// The sequence number when CarPlay came up (for carplay_App's 195:2 at the end).
    up_at: Option<u64>,
    /// `Block::Foreign` ended the session: the next end sends nothing.
    yielded: bool,
    failed: Option<([u8; 6], Instant)>,
    /// Our 201:3 of this session (None: name unknown), messages checked for a foreign 201:3 up to this number,
    /// the last re-send and how many there were.
    name: Option<Msg>,
    name_seq: u64,
    name_sent: Option<Instant>,
    name_resends: u32,
    name_noted: bool,
    /// The App key's way back to CarPlay (`app_tick`): messages read up to this number, the radio's HMI holds the
    /// screen (its 129:2 came, no 129:4 / 195:4 since), when the App key went down, our last 129:14 + 129:1, how often.
    app_seq: u64,
    radio_screen: bool,
    app_down: Option<Instant>,
    app_sent: Option<Instant>,
    app_returns: u32,
    /// The HMI-only iOS add reached the HMI this session (it then answers the App key itself), and an App press it
    /// should answer: when, and the message number at the press (its 129:1 is looked for after that).
    ios_hmi: bool,
    /// (stock routes) our 42:2 iPod name reached the HMI this session (the radio draws the name itself)
    name42: bool,
    app_down_seq: u64,
    app_hmi: Option<(Instant, u64)>,
    /// This start's serial is in the HMI's phone list without its CarPlay mark: the HMI will not start CarPlay
    /// for it, so we do (`repair_start`), and its own App key writes the mark back later.
    repair: bool,
    /// This start's serial is not in the HMI's phone list (a new phone for the HMI: page 115 expected).
    unlisted: bool,
    /// `begin_early` runs: a failure sets no pause (the iPhone's own session begins again).
    early: bool,
    /// This start's failure is not the radio's (the iPhone left during page 115): no pause.
    no_pause: bool,
    /// This start ended because page 115 went without a start (Cancel on the radio): the user's answer, so the
    /// pause applies even to an early start (else the iPhone's own session would show page 115 again at once).
    cancelled: bool,
    /// The HMI's own CarPlay start (its 129:1) waiting for carplay_App's RES_START: since when (START_FAIL_AFTER).
    hmi_start: Option<Instant>,
    /// a failed start in the session: when we ask again; how often we asked since the last App press
    radio_retry_at: Option<Instant>,
    radio_retries: u32,
    /// the bus clock at this session's start: group 113's summary at its end
    g113_from: Option<Duration>,
    /// the Bluetooth program's counts at this session's start: its summary at the end
    bt_from: Option<BtCounts>,
}

impl VmfControl {

    /// Start the helper now (so cable messages are heard while no session runs).
    pub fn start(cfg: &super::Config) -> VmfControl {
        match open_log(&cfg.vmf.log, Path::new(TMP_LOG), cfg.vmf.log_max) {
            Some(p) if p == cfg.vmf.log => super::log(&format!("vmf: logging every VMF message to {}", p.display())),
            Some(p) => super::log(&format!("vmf: cannot write {}; VMF log in {} instead", cfg.vmf.log.display(), p.display())),
            None => super::log("vmf: no VMF log file could be opened"),
        }
        say(&format!(
            "vmf: radio side by VMF; cable types {:?}, serial wait {} ms, step gap {} ms, start wait {} s, port wait {} s, retry after {} s",
            cfg.vmf.cable_types,
            cfg.vmf.serial_wait.as_millis(),
            cfg.vmf.step_gap.as_millis(),
            cfg.vmf.start_wait.as_secs(),
            cfg.vmf.port_wait.as_secs(),
            cfg.vmf.retry_after.as_secs()
        ));
        clear_stale_flag(&cfg.vmf.flag);
        let bus = BUS.get_or_init(|| Arc::new(Bus::new(cfg.vmf.cable_types.clone()))).clone();
        if let Err(e) = bus.spawn(&cfg.vmf.helper) {
            say(&format!("vmf: {e}; tried again at the next wireless start"));
        }
        // the radio's Bluetooth program's groups: a second helper of their own (BtHelper), never this bus's
        if cfg.vmf.bt_groups.is_empty() {
            say("bt spy: off (WCP_BTSPY=0, wcp-nobtspy): no second helper");
        } else {
            let (h, g) = (cfg.vmf.bt_helper.clone(), cfg.vmf.bt_groups.clone());
            BT_HELPER.get_or_init(|| BtHelper::start(&h, &g));
        }
        let c = VmfControl::with_bus(bus, cfg.vmf.clone(), cfg.guard());
        // a marker left by a wcpd that ended without its remove (killed, crashed): cleared now, not at the next start
        c.clear_stale_ios();
        c.install_panic_remove();
        c
    }

    fn with_bus(bus: Arc<Bus>, s: Settings, guard: Guard) -> VmfControl {
        VmfControl {
            bus,
            s,
            guard,
            started: None,
            up_at: None,
            yielded: false,
            failed: None,
            name: None,
            name_seq: 0,
            name_sent: None,
            name_resends: 0,
            name_noted: false,
            app_seq: 0,
            radio_screen: false,
            app_down: None,
            app_sent: None,
            app_returns: 0,
            ios_hmi: false,
            name42: false,
            app_down_seq: 0,
            app_hmi: None,
            repair: false,
            unlisted: false,
            early: false,
            no_pause: false,
            cancelled: false,
            hmi_start: None,
            radio_retry_at: None,
            radio_retries: 0,
            g113_from: None,
            bt_from: None,
        }
    }

    fn phone(&self) -> Option<[u8; 6]> {
        self.s.phone.or(*BT_PHONE.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// The iPhone's name and where it came from: the test setting, the Bluetooth flow, the phones list file.
    fn phone_name(&self, addr: &[u8; 6]) -> Option<(String, &'static str)> {
        if let Some(n) = &self.s.name {
            return Some((n.clone(), "WCP_PHONE_NAME, test setting"));
        }
        let bt = BT_NAMES.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(a, _)| a == addr).map(|(_, n)| n.clone());
        if let Some(n) = bt {
            return Some((n, "Bluetooth"));
        }
        let path = self.s.phones_file.to_string_lossy().into_owned();
        crate::phones::Registry::load_from(&path).get(addr).map(|p| p.name.clone()).filter(|n| !n.is_empty()).map(|n| (n, "phones list"))
    }

    /// A cable device right now: sysfs (Apple USB device, usb0 in use) or connect_mgr's own add.
    fn cable(&self) -> Option<String> {
        self.guard.wired().or_else(|| self.bus.cable())
    }

    fn port_up(&self) -> bool {
        listening(&self.guard.root, self.guard.airplay_port)
    }

    /// The plug-in's flag (src/plugin/wcpdev.c `wireless_ok`): pid, Wi-Fi interface, uptime when written; then the lines that
    /// ask for its hooks (skipenc=1, touchfast=/tfnonce=, bjlocal=1).
    fn flag(&self, on: bool) -> bool {
        let p = &self.s.flag;
        if !on {
            let _ = std::fs::remove_file(p);
            return true;
        }
        let up = std::fs::read_to_string("/proc/uptime").unwrap_or_default();
        let up = up.split_whitespace().next().unwrap_or("0");
        let text = format!("pid={}\nif={}\nup={up}\n", std::process::id(), self.guard.iface);
        // asks the plug-in for its skipenc hook (skipenc.rs); an older plug-in ignores the line
        let text = if super::skipenc::enabled() { format!("{text}skipenc=1\n") } else { text };
        // the touch shortcut's mode and nonce (touchfast.rs); an older plug-in ignores the lines
        let text = format!("{text}{}", super::touchfast::flag_lines());
        // asks the plug-in to register carplayd's own _airplay record LocalOnly (bonjour.rs); an older plug-in
        // ignores the line
        let text = format!("{text}{}", super::bonjour::flag_line());
        let tmp = p.with_extension("tmp");
        let r = p.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&tmp, text)).and_then(|_| std::fs::rename(&tmp, p));
        if let Err(e) = &r {
            say(&format!("vmf: cannot write the plug-in flag {}: {e}", p.display()));
        }
        r.is_ok()
    }

    fn ensure_helper(&self) -> Result<(), String> {
        if !self.bus.alive() {
            self.bus.spawn(&self.s.helper)?;
        }
        let t = Instant::now();
        while !self.bus.ready.load(Ordering::SeqCst) {
            if !self.bus.alive() || t.elapsed() > Duration::from_secs(12) {
                return Err("vmf: the helper did not connect to VMF".into());
            }
            self.bus.nap(Duration::from_millis(100));
        }
        Ok(())
    }

    /// Wait up to `d` for `done`, checking every 100 ms (or at each message) that no cable came, the dongle is
    /// still in and the helper still runs.
    fn wait(&self, d: Duration, mut done: impl FnMut(&Self) -> bool) -> Result<bool, Stop> {
        self.wait_on(d, |me| done(me).then_some(true))
    }

    /// `wait`, with an answer either way from `f`: Some(true) done, Some(false) given up, None wait on.
    fn wait_on(&self, d: Duration, mut f: impl FnMut(&Self) -> Option<bool>) -> Result<bool, Stop> {
        let t = Instant::now();
        loop {
            if let Some(w) = self.cable() {
                return Err(Stop::Cable(w));
            }
            if let Some(b) = self.guard.dongle() {
                return Err(Stop::Failed(format!("{b}")));
            }
            if !self.bus.alive() {
                return Err(Stop::Failed("the VMF helper ended".into()));
            }
            if super::STOPPING.load(Ordering::SeqCst) {
                return Err(Stop::Failed("wcpd is stopping".into()));
            }
            if super::STANDBY.load(Ordering::SeqCst) {
                return Err(Stop::Failed("the radio went to standby".into()));
            }
            if let Some(b) = f(self) {
                return Ok(b);
            }
            if t.elapsed() >= d {
                return Ok(false);
            }
            self.bus.nap(Duration::from_millis(100).min(d.saturating_sub(t.elapsed())).max(Duration::from_millis(1)));
        }
    }

    fn pause(&self, d: Duration) -> Result<(), Stop> {
        self.wait(d, |_| false).map(|_| ())
    }

    /// The radio's page 115 is up for our start (the screen add-on's word; tests: `ui_test`/p115).
    fn p115(&self) -> bool {
        match &self.s.ui_test { Some(d) => d.join("p115").exists(), None => crate::ui::page115_up() }
    }
    /// The screen add-on answers (so its word about page 115 counts).
    fn addon(&self) -> bool {
        match &self.s.ui_test { Some(d) => d.join("addon").exists(), None => crate::ui::addon_alive() }
    }
    /// The iPhone is still here (its link, its session, or a station on our access point).
    fn phone_here(&self) -> bool {
        match &self.s.ui_test { Some(d) => !d.join("gone").exists(), None => crate::ui::phone_here() }
    }

    fn send(&self, m: &Msg) -> Result<(), Stop> {
        if let Some(w) = self.cable() {
            return Err(Stop::Cable(w));
        }
        self.bus.send(m).map_err(Stop::Failed)
    }

    /// `m` to the HMI alone: one datagram straight into the HMI's VMF receive socket, past the VMF router, so no other
    /// process (`media`, audio_proc, ...) gets it. Same cable rule as `send`. Seen in the emulator: every
    /// VMF client receives on a unix datagram socket `/tmp/127.<pid / 256>.<pid % 256>.<n>`, `n` counting its
    /// connections (the HMI has exactly one); the router hands the sender's packet on unchanged (26-byte header: [0] 2 =
    /// basic, [4..8] the sender's pid, [8] 1, [12..16] a millisecond count, [0x14] group, [0x15] id, [0x18..0x1a]
    /// payload length; payload from 0x1a), and the HMI handles a datagram sent there exactly like a routed one.
    /// Refuses (nothing sent) unless exactly one process is called `hmi` and it has exactly one such socket.
    fn send_hmi_only(&self, m: &Msg) -> Result<(), Stop> {
        let Some(root) = self.s.ios_root.clone() else { return Err(Stop::Failed("off (WCP_VMF_IOS is not 1)".into())) };
        self.send_hmi_only_at(&root, m)
    }

    /// The marker of a delivered HMI-only iOS add, next to the plug-in flag (RAM: a radio restart clears both).
    fn ios_mark(&self) -> PathBuf {
        self.s.flag.with_file_name("ios-hmi")
    }

    /// A marker from an earlier run that ended without its remove (crash, kill): the HMI may still count an iPhone
    /// and send its App key to carplay_App with no session. Its own remove, to the HMI alone (media never saw the add),
    /// never with a cable device present (then connect_mgr's messages are the truth and the marker just goes).
    fn clear_stale_ios(&self) {
        let mark = self.ios_mark();
        if !mark.exists() {
            return;
        }
        let root = self.s.ios_root.clone().unwrap_or_else(|| PathBuf::from("/"));
        match self.send_hmi_only_at(&root, &Msg::device_removed_ios(APPS_CARPLAY)) {
            Ok(()) => say("vmf: an earlier run ended without removing its HMI-only iOS add: removed it for the HMI"),
            Err(Stop::Cable(w)) => say(&format!("vmf: stale HMI-only iOS add from an earlier run: {w}: left to connect_mgr")),
            Err(Stop::Failed(e)) => say(&format!("vmf: stale HMI-only iOS add from an earlier run, remove not delivered: {e}")),
        }
        let _ = std::fs::remove_file(&mark);
    }

    fn send_hmi_only_at(&self, root: &Path, m: &Msg) -> Result<(), Stop> {
        if let Some(w) = self.cable() {
            return Err(Stop::Cable(w));
        }
        let sock = hmi_datagram(root, m).map_err(Stop::Failed)?;
        say(&format!("vmf -> HMI only ({}): {}", sock.display(), m.describe()));
        Ok(())
    }

    /// wcpd is built with panic = abort: a panic would end it without `undo`, leaving the HMI's iPhone mark (its App key
    /// would then start a CarPlay that never comes, and after 20 s the HMI takes the phone's CarPlay mark from its list).
    /// So a panic first sends the iOS remove to the HMI alone, when our marker is there and no cable device is.
    fn install_panic_remove(&self) {
        static ONCE: std::sync::Once = std::sync::Once::new();
        let Some(root) = self.s.ios_root.clone() else { return };
        let (mark, bus) = (self.ios_mark(), self.bus.clone());
        let g = Guard { root: self.guard.root.clone(), iface: self.guard.iface.clone(), airplay_port: self.guard.airplay_port };
        ONCE.call_once(move || {
            let prev = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                if mark.exists() && g.wired().is_none() && bus.cable().is_none() {
                    let r = hmi_datagram(&root, &Msg::device_removed_ios(APPS_CARPLAY));
                    say(&format!("vmf: panic: iOS remove to the HMI alone: {}", r.map(|p| p.display().to_string()).unwrap_or_else(|e| e)));
                    let _ = std::fs::remove_file(&mark);
                }
                prev(info);
            }));
        });
    }

    fn sequence(&mut self, serial: &str, name: Option<Msg>, seq0: u64, before: bool) -> Result<(), Stop> {
        self.send(&Msg::device_added(APPS_CARPLAY))?;
        self.started = Some(serial.to_string());
        // connect_mgr answers the HMI's name and serial requests with its own 201:3 and 201:4 (zeros / empty with no
        // device). Ours must come after them, or the HMI shows and keys the phone on connect_mgr's texts.
        let (mut cm, mut cm_name) = (None, None);
        self.wait(self.s.serial_wait, |me| {
            cm = me.bus.find_since(seq0, |m| (m.grp, m.sub) == (201, 4));
            cm_name = me.bus.find_since(seq0, |m| (m.grp, m.sub) == (201, 3));
            cm.is_some() && cm_name.is_some()
        })?;
        match &cm_name {
            Some(m) if m.name_text().is_empty() => say(&format!("vmf: connect_mgr's own (empty) name came first ({} bytes)", m.data.len())),
            Some(m) => say(&format!("vmf: connect_mgr sent a name of its own ({:?}) with no cable seen; ours follows", m.name_text())),
            None => say(&format!("vmf: no name (201:3) from connect_mgr within {} ms", self.s.serial_wait.as_millis())),
        }
        match &cm {
            Some(m) if m.serial_text().is_empty() => say("vmf: connect_mgr's own (empty) serial came first, as in the emulator"),
            Some(m) => say(&format!("vmf: connect_mgr sent a serial of its own ({:?}) with no cable seen; ours follows and replaces it", m.serial_text())),
            None => say(&format!("vmf: no serial from connect_mgr within {} ms; sending ours", self.s.serial_wait.as_millis())),
        }
        if cm.is_some() || cm_name.is_some() {
            self.pause(Duration::from_millis(300))?;
        }
        self.ios_to_hmi()?;
        let ours = Msg::serial(serial).map_err(Stop::Failed)?;
        if let Some(n) = &name {
            self.send(n)?;
        }
        self.name_seq = self.bus.seq();
        self.send(&ours)?;
        let seq_ours = self.bus.seq();
        self.pause(self.s.step_gap)?;
        self.send(&Msg::link_step(2, 1))?;
        self.pause(self.s.step_gap)?;
        self.send(&Msg::link_step(5, 1))?;
        let ourselves = if self.repair { self.repair_start(seq0)? } else { None };
        say(&format!(
            "vmf: waiting up to {} s for the radio to start CarPlay (a known phone: page 113 \"Connecting through Apple CarPlay\" and the HMI starts it; a new phone: page 115, press Connect on the radio)",
            self.s.start_wait.as_secs()
        ));
        let mut refreshed = Instant::now();
        let mut late_noted = false;
        // page 115: seen up (since), gone (since), the fallback without the add-on said, the iPhone away (since)
        let t0 = Instant::now();
        let (mut up_since, mut gone_at, mut nosig_said, mut away, mut looked): (Option<Instant>, Option<Instant>, bool, Option<Instant>, Option<Instant>) =
            (None, None, false, None, None);
        let mut why_not: Option<String> = None;
        let longest = if self.s.connectwait { self.s.newdev_max.max(self.s.start_wait) } else { self.s.start_wait };
        let r = self.wait_on(longest, |me| {
            if refreshed.elapsed() > Duration::from_secs(5) {
                let _ = me.flag(true); // the plug-in takes the flag only if it is under 60 s old
                refreshed = Instant::now();
            }
            if !late_noted && me.bus.find_since(seq_ours, |m| (m.grp, m.sub) == (201, 4) && *m != ours).is_some() {
                say("vmf: WARNING: another serial (201:4) came after ours; the HMI may not know this phone");
                late_noted = true;
            }
            if me.bus.find_since(seq0, |m| (m.grp, m.sub) == (129, 20)).is_some()
                || ourselves.is_some_and(|n| me.bus.find_since(n, |m| (m.grp, m.sub) == (195, 21)).is_some())
                || (!before && me.port_up())
            {
                return Some(true);
            }
            let el = t0.elapsed();
            let up = me.s.connectwait && me.p115();
            if up {
                if up_since.is_none() || gone_at.is_some() {
                    say(&format!(
                        "vmf: the radio shows page 115 \"New device detected\" for {serial} after {:.1} s: waiting for its Connect as long as the page is up and the iPhone is here (no lockout; at most {} s)",
                        el.as_secs_f64(), longest.as_secs()
                    ));
                    ui_press_connect(true);
                }
                if up_since.is_none() {
                    up_since = Some(Instant::now());
                }
                gone_at = None;
            } else if up_since.is_some() && gone_at.is_none() {
                gone_at = Some(Instant::now());
                ui_press_connect(false);
                say(&format!(
                    "vmf: page 115 is gone after {:.1} s (Connect or Cancel): the start may take {} ms more",
                    el.as_secs_f64(), me.s.newdev_grace.as_millis()
                ));
            }
            // the iPhone left while the page waited (looked at every 2 s, only past the ordinary wait)
            let waiting_new = up || (nosig_said && el < NEWDEV_NOSIG.min(longest));
            if waiting_new && el >= me.s.start_wait && looked.map_or(true, |l| l.elapsed() >= Duration::from_secs(2)) {
                looked = Some(Instant::now());
                if me.phone_here() {
                    away = None;
                } else if away.get_or_insert(Instant::now()).elapsed() >= me.s.newdev_away {
                    why_not = Some(format!("the iPhone left while page 115 waited for Connect (no link, no station for {} s)", me.s.newdev_away.as_secs()));
                    return Some(false);
                }
            }
            if up {
                return None;
            }
            if let Some(g) = gone_at {
                if g.elapsed() < me.s.newdev_grace || el < me.s.start_wait {
                    return None;
                }
                why_not = Some(format!("page 115 went {:.1} s ago without a start (Cancel on the radio?)", g.elapsed().as_secs_f64()));
                return Some(false);
            }
            if el < me.s.start_wait {
                return None;
            }
            // without the screen add-on nothing says whether page 115 is up: a phone the HMI's list does not have yet
            // (its page 115 is to be expected) gets the longer wait
            if me.s.connectwait && !nosig_said && me.unlisted && !me.addon() && NEWDEV_NOSIG.min(longest) > el {
                nosig_said = true;
                say(&format!(
                    "vmf: no start after {} s for {serial}, a phone the radio's list does not have (page 115 expected) and no word from the screen add-on: waiting up to {} s in all for Connect",
                    el.as_secs(), NEWDEV_NOSIG.min(longest).as_secs()
                ));
            }
            if nosig_said && el < NEWDEV_NOSIG.min(longest) {
                return None;
            }
            Some(false)
        });
        if up_since.is_some() && gone_at.is_none() {
            ui_press_connect(false);
        }
        let started = r?;
        if !started {
            if let Some(w) = &why_not {
                if w.starts_with("the iPhone left") {
                    self.no_pause = true;
                } else if w.starts_with("page 115 went") {
                    self.cancelled = true;
                }
            }
            return Err(Stop::Failed(match (why_not, up_since) {
                (Some(w), _) => format!("CarPlay did not start for {serial}: {w}"),
                (None, Some(_)) => format!("CarPlay did not start for {serial}: page 115 was still up after {} s", longest.as_secs()),
                (None, None) => format!(
                    "CarPlay did not start within {} s for {serial} (no 129:20 from the HMI, TCP {} not listening). A new phone needs Connect on the radio's screen; or CarPlay is off in the App-Connect settings; or carplay_App was busy",
                    t0.elapsed().as_secs(),
                    self.guard.airplay_port
                ),
            }));
        }
        let hmi = self.bus.find_since(seq0, |m| (m.grp, m.sub) == (129, 20)).is_some();
        say(&format!(
            "vmf: {}",
            if hmi {
                "the HMI asked carplay_App to start CarPlay (129:20)"
            } else if ourselves.is_some_and(|n| self.bus.find_since(n, |m| (m.grp, m.sub) == (195, 21)).is_some()) {
                "carplay_App took our own start pair (195:21)"
            } else {
                "TCP 5000 started listening"
            }
        ));
        if before {
            say("vmf: TCP 5000 was already listening before this start; giving carplayd 1 s");
            self.pause(Duration::from_secs(1))?;
        }
        if !self.wait(self.s.port_wait, |me| me.port_up())? {
            return Err(Stop::Failed(format!(
                "carplayd's AirPlay server did not listen on TCP {} within {} s after 129:20 (is the dual-mode device plug-in in place? see /tmp/wcp/devplugin.log)",
                self.guard.airplay_port,
                self.s.port_wait.as_secs()
            )));
        }
        say(&format!("vmf: carplayd listens on TCP {}: connecting", self.guard.airplay_port));
        Ok(())
    }

    /// Step 5b, only when our entry in the HMI's phone list lost its CarPlay mark (`repair`): the HMI found the
    /// phone but will neither ask (that is only for new phones) nor start CarPlay. Unless its 129:20 comes within
    /// REPAIR_WAIT anyway, we send its start pair ourselves, as it does for a known phone (129:14 `[1,0,0,0]`, 129:20
    /// `[0,0,0,0]`): carplay_App starts CarPlay and the HMI shows it. The mark itself is the HMI's: its App key writes it
    /// back (to 1) the first time it returns to CarPlay in a session (CarPlay is its current app then and the device an
    /// iPhone: the HMI-only iOS add), and the user's tap on the "Apple CarPlay" tile does the same. Some(n): we sent it,
    /// after bus message n (carplay_App's answer, 195:21 RES_ESTABLISH, comes after that: emulator).
    fn repair_start(&mut self, seq0: u64) -> Result<Option<u64>, Stop> {
        if self.wait(REPAIR_WAIT, |me| me.bus.find_since(seq0, |m| (m.grp, m.sub) == (129, 20)).is_some())? {
            say("vmf: the HMI started CarPlay itself although its phone list had no CarPlay mark for this phone");
            return Ok(None);
        }
        let seq = self.bus.seq();
        say(&format!(
            "vmf: REPAIR: the radio's phone list keeps this phone without its CarPlay mark (the HMI gave up a CarPlay start, or Disconnect), so the HMI does not start CarPlay for it: we send its start (129:14, 129:20) ourselves; the HMI puts the mark back the first time its App key returns to CarPlay{}",
            if self.ios_hmi { "" } else { " (not this session: no HMI-only iOS add)" }
        ));
        self.send(&Msg::new(129, 14, &[1, 0, 0, 0]))?;
        self.pause(self.s.step_gap)?;
        self.send(&Msg::new(129, 20, &[0, 0, 0, 0]))?;
        Ok(Some(seq))
    }

    /// Step 3b: the iOS-typed add to the HMI alone, then connect_mgr's second answers (the HMI asks for name and serial
    /// on every add). Not delivered: logged, the type-0 flow goes on (the App key is then answered by `app_tick`).
    fn ios_to_hmi(&mut self) -> Result<(), Stop> {
        let seq1 = self.bus.seq();
        match self.send_hmi_only(&Msg::device_added_ios(APPS_CARPLAY)) {
            Ok(()) => {
                self.ios_hmi = true;
                ui_ios_add(true);
                let mark = self.ios_mark();
                if let Err(e) = mark.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&mark, format!("pid={}\n", std::process::id()))) {
                    say(&format!("vmf: cannot write the marker {}: {e}", mark.display()));
                }
            }
            Err(Stop::Cable(w)) => return Err(Stop::Cable(w)),
            Err(Stop::Failed(e)) => {
                say(&format!("vmf: no iOS add for the HMI ({e}): device type 0 as before; the App key is answered by the translator"));
                return Ok(());
            }
        }
        let mut both = false;
        self.wait(self.s.serial_wait, |me| {
            both = me.bus.find_since(seq1, |m| (m.grp, m.sub) == (201, 4)).is_some() && me.bus.find_since(seq1, |m| (m.grp, m.sub) == (201, 3)).is_some();
            both
        })?;
        if both {
            say("vmf: the HMI counts the device as an iPhone (its App key now returns to CarPlay itself); connect_mgr answered its name and serial requests again");
            self.pause(Duration::from_millis(300))?;
        } else {
            say(&format!("vmf: the HMI counts the device as an iPhone; connect_mgr's second name/serial did not come within {} ms; ours follow", self.s.serial_wait.as_millis()));
        }
        self.name_to_hmi("after the iOS add")
    }

    /// (stock routes) The phone's name as the media program's iPod name (42:2, `Msg::ipod_name`), to the HMI alone,
    /// after every iOS add of ours (the HMI clears that name on an add) and again whenever our 201:3 had to be sent
    /// again (a foreign add came). Only with the iOS add delivered, a name known and WCP_NAME42 on; never with a cable
    /// device present (`send_hmi_only_at` refuses, and the session then yields anyway).
    fn name_to_hmi(&mut self, when: &str) -> Result<(), Stop> {
        if !self.ios_hmi || !self.s.name42 {
            return Ok(());
        }
        let Some(m) = self.name.as_ref().and_then(|n| Msg::ipod_name(&n.name_text())) else {
            say(&format!("vmf: no iPod name (42:2) for the HMI {when}: the name is not known; the screen add-on's own text stays"));
            return Ok(());
        };
        match self.send_hmi_only(&m) {
            Ok(()) => {
                self.name42 = true;
                ui_hmi_name(true);
                Ok(())
            }
            Err(Stop::Cable(w)) => Err(Stop::Cable(w)),
            Err(Stop::Failed(e)) => {
                say(&format!("vmf: the iPod name (42:2) did not reach the HMI {when} ({e}): the screen add-on's own text stays"));
                Ok(())
            }
        }
    }

    /// Our serial for this phone, for good: `serial_for`, or the `-1`/`-2` serial an earlier version moved it to (the
    /// identity file). A lost CarPlay mark does not move a phone (each new serial costs one of the HMI's 10 slots and
    /// asks "New device" again): the add-on in the HMI keeps the mark (wcpui), and `repair_start` is the backstop.
    fn identity(&self, addr: &[u8; 6]) -> String {
        serial_gen(addr, ids_read(&self.s.ids_file, addr))
    }

    /// The phone list's CarPlay mark for `serial`, logged; `Some(false)` only when the entry is there with mark 0.
    fn plist_check(&self, serial: &str, when: &str) -> Option<bool> {
        match std::fs::read(&self.s.plist) {
            Err(e) => {
                say(&format!("vmf: phone list ({when}): {} not readable ({e})", self.s.plist.display()));
                None
            }
            Ok(list) => match plist_mark(&list, serial) {
                None => {
                    say(&format!("vmf: phone list ({when}): {serial} not in it (a new phone for the HMI)"));
                    None
                }
                Some(1) => {
                    say(&format!("vmf: phone list ({when}): {serial} has its CarPlay mark (1)"));
                    Some(true)
                }
                Some(b) => {
                    say(&format!(
                        "vmf: WARNING phone list ({when}): {serial} has LOST its CarPlay mark ({b}): the HMI gave up a CarPlay start for it, or Disconnect; the next start sends the HMI's start itself (REPAIR), same serial"
                    ));
                    Some(false)
                }
            },
        }
    }

    fn undo(&mut self, why: &str) {
        let _ = self.flag(false);
        if let Some(serial) = &self.started {
            let serial = serial.clone();
            self.plist_check(&serial, "session end; the HMI may write it a little later");
        }
        let ios = std::mem::take(&mut self.ios_hmi);
        ui_ios_add(false);
        self.name42 = false;
        ui_hmi_name(false);
        // every way out of here ends with the HMI's iPhone mark gone or no longer ours (cable, wired): no marker left
        // behind, except when a delivered iOS add could not be removed (then the next start tries again)
        let mark = self.ios_mark();
        let unmark = || {
            let _ = std::fs::remove_file(&mark);
        };
        self.app_hmi = None;
        self.name = None;
        let up_at = self.up_at.take();
        let yielded = std::mem::take(&mut self.yielded);
        let Some(serial) = self.started.take() else { return };
        if yielded {
            say(&format!("vmf: {why}; another client holds carplayd's session (wired): sending nothing on VMF"));
            unmark();
            return;
        }
        // After a real session: let carplay_App close and tell the HMI (195:2) first, as the tested kit did
        // (it waited 3 s), so the next start does not find carplay_App still busy. Cable checks go on meanwhile.
        if let (Some(seq), true) = (up_at, self.bus.alive()) {
            let t = Instant::now();
            while t.elapsed() < self.s.close_wait && self.cable().is_none() && self.bus.alive() {
                if self.bus.find_since(seq, |m| (m.grp, m.sub) == (195, 2)).is_some() {
                    break;
                }
                self.bus.nap(Duration::from_millis(100));
            }
            match self.bus.find_since(seq, |m| (m.grp, m.sub) == (195, 2)) {
                Some(_) => say(&format!("vmf: carplay_App closed (195:2) after {} ms", t.elapsed().as_millis())),
                None if self.cable().is_some() => say("vmf: cable present: not waiting for carplay_App's 195:2"),
                None => say(&format!("vmf: no 195:2 from carplay_App within {} ms; going on", self.s.close_wait.as_millis())),
            }
        }
        if let Some(w) = self.cable() {
            say(&format!(
                "vmf: {why}; {w}: sending nothing on VMF (connect_mgr's own messages about the cable device take over; step 3 or a typed remove now would hit the real phone)"
            ));
            unmark();
            return;
        }
        if !self.bus.alive() {
            if ios {
                // the HMI-only path needs no helper: at least the HMI's iPhone mark goes (its App key stays with the HMI)
                match self.send_hmi_only(&Msg::device_removed_ios(APPS_CARPLAY)) {
                    Ok(()) => {
                        say(&format!("vmf: {why}; the helper is not running: the iOS remove went to the HMI alone"));
                        unmark();
                    }
                    Err(Stop::Cable(w)) => {
                        say(&format!("vmf: {why}; {w}: sending nothing"));
                        unmark();
                    }
                    Err(Stop::Failed(e)) => say(&format!("vmf: {why}; the helper is not running and the HMI-only remove failed ({e}): the next start tries again")),
                }
                return;
            }
            say(&format!("vmf: {why}; the helper is not running, so {serial} stays \"authenticated\" in the HMI until the next remove"));
            return;
        }
        say(&format!("vmf: {why}; telling the HMI that {serial} has gone"));
        // A plain sleep, not `pause`: a missing dongle (the usual reason to be here) must not stop the undo; a cable
        // still does (send checks it).
        let r = self.send(&Msg::link_step(3, 0)).and_then(|_| {
            std::thread::sleep(Duration::from_millis(300));
            self.send(&Msg::device_removed_ios(APPS_CARPLAY))
        });
        match r {
            Ok(()) => unmark(),
            Err(Stop::Cable(w)) => {
                say(&format!("vmf: {w}: stopped undoing, sending nothing more"));
                unmark();
            }
            Err(Stop::Failed(e)) => {
                say(&format!("vmf: undo incomplete: {e}"));
                if ios && self.send_hmi_only(&Msg::device_removed_ios(APPS_CARPLAY)).is_ok() {
                    say("vmf: the iOS remove went to the HMI alone instead");
                    unmark();
                }
            }
        }
    }
}

impl RadioControl for VmfControl {
    fn name(&self) -> String {
        format!("vmf (helper {})", self.s.helper)
    }

    /// The early start (translate `prestart`): as `begin`, but its failure sets no pause.
    fn begin_early(&mut self) -> Result<(), String> {
        self.early = true;
        let r = self.begin();
        self.early = false;
        r
    }

    fn begin(&mut self) -> Result<(), String> {
        if self.started.is_some() {
            self.undo("an older start was never ended");
        }
        let addr = self.phone().ok_or(
            "vmf: no Bluetooth address for this iPhone, so no fixed serial for the radio's phone list; not starting (no made-up serials)",
        )?;
        let serial = self.identity(&addr);
        // "Try again" on the screen: the last failure's retry block goes
        if crate::ui::take_radio_retry() && self.failed.take().is_some() {
            say("vmf: \"Try again\" on the screen: the last failed start's wait is dropped; trying now");
        }
        if let Some((a, t)) = self.failed {
            if a == addr && t.elapsed() < self.s.retry_after {
                return Err(format!(
                    "vmf: the last start for {serial} failed {} s ago; not trying again for {} s",
                    t.elapsed().as_secs(),
                    (self.s.retry_after - t.elapsed()).as_secs()
                ));
            }
        }
        if let Some(w) = self.cable() {
            // the plug-in would refuse too: it never reports Wi-Fi while usb0 is in use (link up) or an Apple (05ac) USB device exists
            say(&format!("vmf: not starting: {w}; no flag, nothing sent on VMF"));
            return Err(format!("vmf: {w}; sending nothing"));
        }
        if let Some(b) = self.guard.dongle() {
            return Err(format!("vmf: {b}"));
        }
        self.ensure_helper()?;
        self.clear_stale_ios();
        self.repair = self.plist_check(&serial, "start") == Some(false);
        // not in the HMI's list at all (the list read): a new phone for the HMI, page 115 expected
        self.unlisted = std::fs::read(&self.s.plist).is_ok_and(|l| plist_mark(&l, &serial).is_none());
        self.no_pause = false;
        self.cancelled = false;
        let before = self.port_up();
        let seq0 = self.bus.seq();
        self.g113_from = Some(self.bus.clock());
        self.bt_from = BT_HELPER.get().map(|b| b.counts());
        say(&format!("vmf: starting CarPlay on the radio for {serial}{}", if self.s.phone.is_some() { " (from WCP_PHONE_BT, test setting)" } else { "" }));
        let name = match self.phone_name(&addr) {
            Some((n, from)) => match Msg::device_name(&n) {
                Some(m) => {
                    say(&format!("vmf: name for the App-Connect tile: {:?} ({from}) -> {:?}", n, m.name_text()));
                    Some(m)
                }
                None => {
                    say(&format!("vmf: the name {n:?} ({from}) has nothing the radio can show; no name (201:3) of ours"));
                    None
                }
            },
            None => {
                say("vmf: this iPhone's name is not known yet; no name (201:3) of ours, the App-Connect tile stays empty");
                None
            }
        };
        self.name = name.clone();
        self.name_sent = None;
        self.name_resends = 0;
        self.name_noted = false;
        self.app_seq = seq0;
        self.radio_screen = false;
        self.app_down = None;
        self.app_sent = None;
        self.app_returns = 0;
        self.ios_hmi = false;
        ui_ios_add(false);
        self.name42 = false;
        ui_hmi_name(false);
        self.app_hmi = None;
        self.hmi_start = None;
        self.radio_retry_at = None;
        self.radio_retries = 0;
        // Before anything on VMF (a known phone's 129:20 follows step 5 within a second): without the flag the
        // plug-in stays stock and carplayd never listens, so a failed write ends the start here.
        if !self.flag(true) {
            return Err("vmf: cannot write the dual-mode plug-in's flag; not starting".into());
        }
        say(&format!("vmf: plug-in flag {} written (pid {}, if {})", self.s.flag.display(), std::process::id(), self.guard.iface));
        match self.sequence(&serial, name, seq0, before) {
            Ok(()) => {
                self.failed = None;
                crate::ui::radio_ok();
                self.up_at = Some(seq0);
                Ok(())
            }
            Err(Stop::Cable(w)) => {
                let _ = self.flag(false);
                self.started = None;
                say(&format!("vmf: {w}: wireless start abandoned, sending nothing more"));
                Err(format!("vmf: {w}"))
            }
            Err(Stop::Failed(e)) => {
                say(&format!("vmf: start failed: {e}"));
                // Standby is not the phone's or the radio's fault: the phone may try again as soon as the radio wakes.
                // Nor an early start's failure: the iPhone's own session begins again at once (the early
                // start must never lock the real session out); nor the iPhone leaving while page 115 waited.
                if self.early && self.s.connectwait && !self.cancelled {
                    say("vmf: (early start) no pause after it: the iPhone's own session starts the radio side again at once");
                } else if self.no_pause && self.s.connectwait {
                    say("vmf: no pause after it (not the radio's failure): the next try may come at once");
                } else if !super::STANDBY.load(Ordering::SeqCst) {
                    self.failed = Some((addr, Instant::now()));
                    say(&format!("vmf: no new start for this phone for {} s (\"Try again\" on the screen: at once)", self.s.retry_after.as_secs()));
                    // the screen says so (state=failed, seconds to the next try), not "connecting"
                    crate::ui::radio_failed(Instant::now() + self.s.retry_after);
                }
                self.undo("start failed");
                Err(format!("vmf: {e}"))
            }
        }
    }

    fn end(&mut self) {
        if let Some(l) = self.g113_from.take().and_then(|f| self.bus.g113_summary(f, "this session")) {
            say(&l);
        }
        if let (Some(f), Some(b)) = (self.bt_from.take(), BT_HELPER.get()) {
            for l in b.summary(Some(&f), "this session") {
                say(&l);
            }
        }
        self.undo("wireless session over");
    }

    fn finish(&mut self) {
        if let Some(b) = BT_HELPER.get() {
            b.stop();
        }
        self.bus.finish(Duration::from_secs(2));
    }

    fn yield_to_wired(&mut self) {
        self.yielded = true;
    }

    /// During the session: a foreign 201:3 (connect_mgr's answer to the HMI after another 200:1 add) replaced our
    /// name in the tile: send ours again. Not with a cable device present (then connect_mgr's name is the right one
    /// and the translator yields), not after a yield, not more than NAME_RESENDS times, at most every 2 s.
    fn tick(&mut self) {
        self.app_tick();
        self.name_tick();
    }
}

impl VmfControl {
    /// The App key after the radio took the screen (FM, Media, ...): a cable iPhone's way back to CarPlay, done by us.
    /// The HMI reports every key on VMF (113:11); it decides between CarPlay and its App-Connect page by the device
    /// type of the last 200:1 add (iOS = 1), and ours is 0 (so `media` never mounts an iPod), so on the App key it shows
    /// its "Welcome to App-Connect" page and tells carplay_App nothing. Here: a short App press while the radio's HMI
    /// holds the screen (its 129:2 REQ_RELEASE_SCREEN came, and no 129:4 / 195:4 since) and our session runs ->
    /// 129:14 `[1,0,0,0]` and 129:1 `[0,0,0,0]`, exactly what the HMI sends for a cable iPhone; carplay_App then asks
    /// the iPhone for the screen (requestUI) and the HMI shows the CarPlay page when the iPhone takes it. Never with a
    /// cable device present or after a yield (`send` checks the cable), at most once per APP_RETURN_GAP.
    /// Since the HMI-only iOS add (step 3b) the HMI takes that way itself on the App key, like for a cable iPhone, with
    /// no Welcome page: then this is only the fallback, when no 129:1 from the HMI follows a press within APP_HMI_WAIT.
    fn app_tick(&mut self) {
        if self.started.is_none() || self.up_at.is_none() || !self.bus.alive() {
            return;
        }
        let upto = self.bus.seq();
        let from = self.app_seq;
        let msgs = self.bus.between(from, upto);
        self.app_seq = upto;
        for m in msgs {
            match (m.grp, m.sub) {
                (129, 2) => self.radio_screen = true,
                (129, 4) | (195, 4) => {
                    self.radio_screen = false;
                    self.hmi_start = None;
                    if self.radio_retry_at.take().is_some() || self.radio_retries > 0 {
                        say(&format!("vmf: CarPlay started after {} start(s) of ours", self.radio_retries));
                        ui_radio_ok();
                    }
                    self.radio_retries = 0;
                }
                (129, 1) => self.hmi_start = Some(Instant::now()),
                (113, 11) if m.data.len() >= 2 && m.data[0] == KEY_APP && m.data[1] == 1 => {
                    self.radio_retries = 0;
                    self.app_down = Some(Instant::now());
                    self.app_down_seq = from; // (the HMI's 129:1 is looked for from here: it follows the press)
                }
                (113, 11) if m.data.len() >= 2 && m.data[0] == KEY_APP && m.data[1] == 0 => {
                    let short = self.app_down.take().is_some_and(|t| t.elapsed() <= APP_SHORT);
                    self.app_key(short);
                }
                _ => {}
            }
        }
        if self.hmi_start.is_some_and(|t| t.elapsed() >= START_FAIL_AFTER) {
            self.hmi_start = None;
            if self.radio_retries < RADIO_RETRIES && !self.yielded && self.cable().is_none() {
                say(&format!(
                    "vmf: WARNING the CarPlay start had no RES_START (195:4) in {} ms: the screen says so, we ask again in {} s ({} of {})",
                    START_FAIL_AFTER.as_millis(), RADIO_RETRY_GAP.as_secs(), self.radio_retries + 1, RADIO_RETRIES
                ));
                self.radio_retry_at = Some(Instant::now() + RADIO_RETRY_GAP);
                ui_radio_failed(Instant::now() + RADIO_RETRY_GAP);
            } else {
                say(&format!("vmf: WARNING the CarPlay start had no RES_START (195:4) after {} start(s) of ours: no more; the App key tries again", self.radio_retries));
                ui_radio_ok();
            }
        }
        // "Try again" on the screen while the failure shows: at once
        if self.radio_retry_at.is_some() && ui_take_radio_retry() {
            self.radio_retry_at = Some(Instant::now());
        }
        if self.radio_retry_at.is_some_and(|t| Instant::now() >= t) {
            self.radio_retry_at = None;
            self.radio_retries += 1;
            ui_radio_ok();
            self.app_sent = None; // (not the App key's 5 s gap)
            self.app_return();
            self.hmi_start = Some(Instant::now()); // our start is watched the same way
        }
        // The HMI-only iOS add is in: the HMI should have answered the App press itself (its 129:1 since the press).
        if let Some((t, seq)) = self.app_hmi {
            if self.bus.find_since(seq, |m| (m.grp, m.sub) == (129, 1)).is_some() {
                self.app_hmi = None;
                say("vmf: App key: the HMI asked carplay_App for CarPlay itself (129:1), as for a cable iPhone; nothing sent");
            } else if t.elapsed() >= APP_HMI_WAIT {
                self.app_hmi = None;
                say(&format!("vmf: App key: no 129:1 from the HMI within {} ms although it counts the device as an iPhone; answering it ourselves", APP_HMI_WAIT.as_millis()));
                self.app_return();
            }
        }
    }

    fn app_key(&mut self, short: bool) {
        let why = if !short {
            Some("not a short press".to_string())
        } else if !self.radio_screen {
            Some("CarPlay has the screen (or the radio never took it): the HMI handles the key".to_string())
        } else if self.yielded {
            Some("the session yielded to a wired iPhone".to_string())
        } else if let Some(w) = self.cable() {
            Some(w)
        } else if self.app_sent.is_some_and(|t| t.elapsed() < APP_RETURN_GAP) {
            Some(format!("we asked less than {} s ago", APP_RETURN_GAP.as_secs()))
        } else {
            None
        };
        if let Some(w) = why {
            say(&format!("vmf: App key: nothing sent ({w})"));
            return;
        }
        if self.ios_hmi {
            // the HMI's own way (it counts the device as an iPhone): check for its 129:1 in `app_tick`
            self.app_hmi = Some((Instant::now(), self.app_down_seq));
            return;
        }
        self.app_return();
    }

    /// 129:14 `[1]` + 129:1 from us: the HMI's answer to the App key for a cable iPhone.
    fn app_return(&mut self) {
        if self.yielded || !self.bus.alive() {
            return;
        }
        if let Some(w) = self.cable() {
            say(&format!("vmf: App key: nothing sent ({w})"));
            return;
        }
        say("vmf: App key while the radio holds the screen: asking carplay_App for CarPlay as the HMI does for a cable iPhone (129:14 [1], 129:1)");
        let r = self.send(&Msg::new(129, 14, &[1, 0, 0, 0])).and_then(|_| self.send(&Msg::new(129, 1, &[0, 0, 0, 0])));
        self.app_sent = Some(Instant::now());
        match r {
            Ok(()) => {
                // (log only) our own 129:1 is a screen ask too (its echo is skipped in `feed`)
                if super::active_session().is_some() {
                    screen_asked(1);
                }
                self.app_returns += 1;
                say(&format!("vmf: App key: sent ({} this session); the CarPlay page follows when the iPhone takes the screen", self.app_returns));
            }
            Err(Stop::Cable(w)) => say(&format!("vmf: {w}: App key not answered")),
            Err(Stop::Failed(e)) => say(&format!("vmf: App key: send failed: {e}")),
        }
    }

    fn name_tick(&mut self) {
        let Some(ours) = self.name.clone() else { return };
        if self.started.is_none() || self.up_at.is_none() || self.yielded || !self.bus.alive() {
            return;
        }
        if self.name_sent.is_some_and(|t| t.elapsed() < NAME_RESEND_GAP) {
            return;
        }
        let upto = self.bus.seq();
        let text = ours.name_text();
        let foreign = self.bus.find_between(self.name_seq, upto, |m| (m.grp, m.sub) == (201, 3) && m.name_text() != text);
        self.name_seq = upto;
        let Some(f) = foreign else { return };
        if let Some(w) = self.cable() {
            say(&format!("vmf: another name {:?} came during the session, with {w}: not sending ours", f.name_text()));
            return;
        }
        if self.name_resends >= NAME_RESENDS {
            if !self.name_noted {
                say(&format!("vmf: another name {:?} came; ours was sent again {NAME_RESENDS} times already: leaving it", f.name_text()));
                self.name_noted = true;
            }
            return;
        }
        say(&format!("vmf: another name {:?} replaced ours in the App-Connect tile: sending ours again", f.name_text()));
        match self.send(&ours) {
            Ok(()) => {
                self.name_resends += 1;
                self.name_sent = Some(Instant::now());
                self.name_seq = self.bus.seq();
                // (stock routes) a foreign 201:3 follows a foreign add, which also clears the HMI's iPod name
                if self.name42 {
                    if let Err(Stop::Cable(w)) = self.name_to_hmi("again (a foreign add came)") {
                        say(&format!("vmf: {w}: not sending the iPod name"));
                    }
                }
            }
            Err(Stop::Cable(w)) => say(&format!("vmf: {w}: not sending our name")),
            Err(Stop::Failed(e)) => say(&format!("vmf: our name could not be sent again: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn screen_ask_detector() {
        let t = Instant::now();
        let ms = |n: u64| t + Duration::from_millis(n);
        let mut a = ScreenAsk::default();
        // answered in time: one line, nothing to warn about afterwards
        let (n, prev) = a.ask(t, 2, "100.00");
        assert!(prev.is_none());
        let l = a.answered(ms(300), "changeModes", "100.30").unwrap();
        assert!(l.contains("129:2 REQ_RELEASE_SCREEN") && l.contains("changeModes") && l.contains("300 ms later"), "{l}");
        assert!(a.check(n, ms(1100), "101.10").is_none());
        // dropped (the emulator's case): not before 1 s, then the WARNING with both times; a late answer is said too
        let (n, _) = a.ask(ms(5000), 2, "105.00");
        assert!(a.check(n, ms(5900), "105.90").is_none());
        let w = a.check(n, ms(6100), "106.10").unwrap();
        assert!(w.contains("WARNING") && w.contains("up=105.00") && w.contains("up=106.10") && w.contains("1100 ms"), "{w}");
        let l = a.answered(ms(9000), "requestUI", "109.00").unwrap();
        assert!(l.contains("LATE") && l.contains("4000 ms"), "{l}");
        // an answer with no ask open: nothing; a newer ask replaces an older open one (said), the old check is void
        assert!(a.answered(ms(9500), "changeModes", "109.50").is_none());
        let (n1, _) = a.ask(ms(10_000), 1, "110.00");
        let (n2, prev) = a.ask(ms(10_500), 2, "110.50");
        assert!(prev.unwrap().contains("129:1 REQ_START_CARPLAY"));
        assert!(a.check(n1, ms(12_000), "112.00").is_none());
        assert!(a.check(n2, ms(12_000), "112.00").unwrap().contains("129:2"));
        // the App key (car): requestUI out 10 ms before the HMI's 129:1: answered, no WARNING
        a.answered(ms(13_000), "changeModes", "113.00");
        assert!(a.answered(ms(20_000), "requestUI", "120.00").is_none());
        let (n, l) = a.ask(ms(20_010), 1, "120.01");
        assert!(l.unwrap().contains("10 ms before"));
        assert!(a.check(n, ms(21_200), "121.20").is_none());
    }

    #[test]
    fn hmi_disconnect_names_the_radio() {
        let t = Instant::now();
        let s = |n: u64| Duration::from_millis(n);
        let w = Duration::from_secs(5);
        // from a real radio log: the session's connection at 60.10, 129:15 at 125.25, carplayd's close seen at 125.67
        assert!(hmi_disconnect_between(Some(t + s(65_150)), t, t + s(65_570), w));
        // none at all, or one from before this connection (an earlier session's end), or too long ago: not named
        assert!(!hmi_disconnect_between(None, t, t + s(1000), w));
        assert!(!hmi_disconnect_between(Some(t), t + s(10), t + s(1000), w));
        assert!(!hmi_disconnect_between(Some(t + s(1000)), t, t + s(7000), w));
    }

    #[test]
    fn message_bytes() {
        assert_eq!(Msg::device_added(APPS_CARPLAY), Msg { grp: 200, sub: 1, data: vec![0, 0, 1, 0x18, 0] });
        assert_eq!(Msg::device_removed_ios(APPS_CARPLAY), Msg { grp: 200, sub: 1, data: vec![1, 1, 0, 0x18, 0] });
        assert_eq!(Msg::link_step(2, 1), Msg { grp: 201, sub: 8, data: vec![2, 1] });
        assert_eq!(Msg::link_step(5, 1).data, vec![5, 1]);
        assert_eq!(Msg::link_step(3, 0).data, vec![3, 0]);
        assert_eq!(Msg::device_added(APPS_CARPLAY).to_line(), "send 200 1 0 0 1 24 0\n");
        assert_eq!(Msg::device_removed_ios(APPS_CARPLAY).to_line(), "send 200 1 1 1 0 24 0\n");
        assert_eq!(Msg::link_step(3, 0).to_line(), "send 201 8 3 0\n");
    }

    #[test]
    fn serial_from_bluetooth_address() {
        // kernel order (last byte first) in, written order out
        assert_eq!(serial_for(&[1, 2, 3, 4, 5, 6]), "WCP-060504030201");
        let a = crate::phones::parse_addr("AA:BB:CC:0D:0E:0F").unwrap();
        assert_eq!(serial_for(&a), "WCP-AABBCC0D0E0F");
        assert_eq!(serial_for(&a), serial_for(&a.clone()), "same phone, same serial");
        let m = Msg::serial(&serial_for(&a)).unwrap();
        assert_eq!((m.grp, m.sub), (201, 4));
        assert_eq!(m.data, b"WCP-AABBCC0D0E0F\0".to_vec());
        assert_eq!(m.data.len(), 17);
        assert_eq!(m.to_line(), "send 201 4 87 67 80 45 65 65 66 66 67 67 48 68 48 69 48 70 0\n");
    }

    #[test]
    fn serial_limits() {
        assert_eq!(Msg::serial(&"A".repeat(49)).unwrap().data.len(), 50);
        assert!(Msg::serial(&"A".repeat(50)).is_err());
        assert!(Msg::serial("").is_err());
        assert!(Msg::serial("WCP 1").is_err());
        assert!(Msg::serial("WCP-\u{e9}").is_err());
        assert!(Msg::serial("a.b_c:d-1").is_ok());
    }

    #[test]
    fn spied_lines() {
        assert_eq!(Msg::parse("msg 200 1 5 00 01 01 18 01"), Some(Msg::new(200, 1, &[0, 1, 1, 0x18, 1])));
        assert_eq!(Msg::parse("msg 129 20 0"), Some(Msg::new(129, 20, &[])));
        assert_eq!(Msg::parse("msg 201 4 1 00").unwrap().serial_text(), "");
        assert_eq!(Msg::parse("msg 201 4 4 41 42 00 43").unwrap().serial_text(), "AB");
        assert_eq!(Msg::parse("msg 300 1 0"), None);
        assert_eq!(Msg::parse("msg 200 1 1 zz"), None);
        assert_eq!(Msg::parse("sent 200 1 5 0"), None);
    }

    /// Group 113 besides the keys: a line per change of value (how long the old one lasted, how long since this
    /// one last began), nothing for a repeat, and the summary per sub and value (made-up times in the rhythm seen on a real radio).
    #[test]
    fn group_113_changes_and_summary() {
        let ms = Duration::from_millis;
        let (on, off) = ([1u8, 0, 0, 0], [0u8, 0, 0, 0]);
        let mut g = G113::default();
        assert_eq!(g.note(12, &on, ms(10_000)).unwrap(), "vmf <- 113:12 [1,0,0,0] (113 change: first seen)");
        assert_eq!(g.note(12, &off, ms(25_000)).unwrap(), "vmf <- 113:12 [0,0,0,0] (113 change: [1,0,0,0] lasted 15.0 s)");
        assert_eq!(g.note(12, &on, ms(25_400)).unwrap(), "vmf <- 113:12 [1,0,0,0] (113 change: [0,0,0,0] lasted 0.4 s; it last began 15.4 s before)");
        assert_eq!(g.note(10, &on, ms(30_000)).unwrap(), "vmf <- 113:10 [1,0,0,0] (113 change: first seen)");
        assert_eq!(g.note(10, &on, ms(31_000)), None, "a repeat is no change");
        assert!(g.note(12, &off, ms(42_000)).unwrap().ends_with("change: [1,0,0,0] lasted 16.6 s; it last began 17.0 s before)"));
        assert!(g.note(12, &on, ms(42_400)).is_some());
        assert!(g.note(12, &off, ms(59_000)).is_some());
        assert!(g.note(12, &on, ms(59_500)).unwrap().ends_with("change: [0,0,0,0] lasted 0.5 s; it last began 17.1 s before)"));
        assert_eq!(g.note(12, &on, ms(60_000)), None);
        assert_eq!(g.summary(Duration::ZERO, "since wcpd started").unwrap(),
            "vmf: group 113 (HMI -> diagnostics, keys not counted) since wcpd started: 113:10 toggles 0 (2 messages): [1,0,0,0] 1x | \
             113:12 toggles 6 (8 messages): [1,0,0,0] 4x, every median 17.0 s, lasting median 16.6 s; [0,0,0,0] 3x, every median 17.0 s, lasting median 0.4 s");
        // a session from 40 s on: only what came since
        assert_eq!(g.summary(ms(40_000), "this session").unwrap(),
            "vmf: group 113 (HMI -> diagnostics, keys not counted) this session: 113:12 toggles 4 (5 messages): \
             [0,0,0,0] 2x, every median 17.0 s, lasting median 0.5 s; [1,0,0,0] 2x, every median 17.1 s, lasting median 16.6 s");
        assert_eq!(g.summary(ms(59_900), "this session").unwrap(),
            "vmf: group 113 (HMI -> diagnostics, keys not counted) this session: 113:12 toggles 0 (1 messages) (value unchanged: [1,0,0,0])");
        assert_eq!(g.summary(ms(61_000), "this session"), None);
        // the regular summary: every 2 minutes
        assert_eq!(g.due(ms(100_000)), None);
        assert!(g.due(ms(120_000)).unwrap().contains("since wcpd started: 113:10"));
        assert_eq!(g.due(ms(200_000)), None);
        assert!(g.due(ms(240_000)).is_some());
    }

    /// A fast-changing 113:x stops reaching the translator's log after G113_LINES change lines (counted on).
    #[test]
    fn group_113_change_lines_are_capped() {
        let mut g = G113::default();
        let lines: Vec<Option<String>> = (0..G113_LINES as u64 + 5).map(|i| g.note(14, &[(i % 2) as u8], Duration::from_millis(i * 100))).collect();
        assert!(lines[..G113_LINES as usize - 1].iter().all(|l| l.is_some()));
        assert!(lines[G113_LINES as usize - 1].as_ref().unwrap().contains("changed 300 times: from now on its changes only in the VMF log"));
        assert!(lines[G113_LINES as usize..].iter().all(|l| l.is_none()));
        assert!(g.summary(Duration::ZERO, "x").unwrap().contains(&format!("113:14 toggles {} ", G113_LINES + 4)));
        assert!(g.note(15, &[1], Duration::from_secs(99)).is_some(), "per sub");
    }

    /// The bus tracks 113:x but not the key reports (113:11) nor other groups.
    #[test]
    fn group_113_on_the_bus() {
        let b = Bus::new(vec![1, 2]);
        b.feed("msg 113 12 4 00 00 00 00");
        b.feed("msg 113 11 4 0a 01 00 00");
        b.feed("msg 113 12 4 01 00 00 00");
        b.feed("msg 113 12 4 01 00 00 00");
        b.feed("msg 129 12 4 01 00 00 00");
        let s = b.g113_summary(Duration::ZERO, "x").unwrap();
        assert!(s.ends_with(" x: 113:12 toggles 1 (3 messages): [0,0,0,0] 1x, lasting median 0.0 s; [1,0,0,0] 1x"), "{s}");
        assert_eq!(b.g113_summary(b.clock() + Duration::from_secs(1), "x"), None);
        assert_eq!(b.between(0, u64::MAX).len(), 5, "every message still kept for the start sequence");
    }

    /// The Bluetooth program spy: the first BT_FIRST of each group:id, then only new values; a repeat is a count.
    #[test]
    fn bt_spy_first_ones_then_new_values() {
        let ms = Duration::from_millis;
        let mut b = BtSpy::default();
        let l = b.note(34, 9, 4, Some(1), &[1, 0, 2, 0], ms(1000));
        assert_eq!(l, vec!["vmf bt <- 34:9 [1,0,2,0] HMI -> bt: disconnect [device, service, reason] (no. 1, first ones)".to_string()]);
        for i in 2..=5u64 {
            let l = b.note(34, 9, 4, Some(1), &[1, 0, 2, 0], ms(1000 * i));
            assert!(l[0].ends_with(&format!("(no. {i}, first ones, 1.0 s after the one before)")), "{l:?}");
        }
        assert!(b.note(34, 9, 4, Some(1), &[1, 0, 2, 0], ms(6000)).is_empty(), "the same again: counted only");
        let l = b.note(34, 9, 4, Some(2), &[2, 0, 2, 0], ms(21_000));
        assert_eq!(l, vec!["vmf bt <- 34:9 [2,0,2,0] HMI -> bt: disconnect [device, service, reason] (no. 7, new value, 15.0 s after the one before)".to_string()]);
        // an address and a name are shown as they are (past the 16 bytes of `describe`), with the text
        let mut d = vec![0u8; 20];
        d.extend_from_slice(&[0xAA, 0xBB, 0xCC, 0x0D, 0x0E, 0x0F]);
        d.extend_from_slice(b"Anna's iPhone\0");
        let l = b.note(31, 40, d.len(), Some(0), &d, ms(22_000));
        assert!(l[0].starts_with("vmf bt <- 31:40 [0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,170,187,204,13,14,15,65,"), "{l:?}");
        assert!(l[0].contains("] text \"Anna's iPhone\" bt -> HMI (no. 1, first ones)"), "{l:?}");
        // a payload the helper cut (or longer than BT_SHOW): its length is said
        let long: Vec<u8> = (0..70).collect();
        assert!(b.note(31, 41, 70, Some(0), &long, ms(23_000))[0].contains(",63,... 70 bytes]"));
        let sum = b.summary(None, "x", false).unwrap();
        assert_eq!(sum, "vmf bt: summary x: 9 messages; 31:40 1x; 31:41 1x; 34:9 7x 1 new values, every median 1.0 s");
    }

    /// Data from or to a phone (55:134, 36:2 sub 0x32, anything long in 55/36): length only, never the bytes.
    #[test]
    fn bt_spy_never_logs_phone_data() {
        let mut sp = BtSpy::default();
        let l = sp.note(55, 134, 300, Some(0x86), &[], Duration::from_secs(1));
        assert_eq!(l, vec!["vmf bt <- 55:134 300 bytes (data, not shown) bt -> media: serial link data from a phone (no. 1, first ones)".to_string()]);
        let l = sp.note(36, 2, 40, Some(0x32), &[], Duration::from_secs(2));
        assert_eq!(l[0], "vmf bt <- 36:2 sub 50, 40 bytes (data, not shown) media -> bt: serial link data to a phone (no. 1, first ones)");
        for i in 0..10 {
            sp.note(55, 134, 100 + i, Some(0x86), &[], Duration::from_secs(3 + i as u64));
        }
        assert_eq!(sp.ids[&(55, 134)].shown, BT_FIRST, "data: first ones only, never 'new value'");
        assert!(sp.ids[&(55, 134)].last.is_none(), "data bytes are never kept");
        assert!(sp.summary(None, "x", false).unwrap().contains("55:134 11x 1345 bytes"));
        // the hex of a data message is not even parsed, and nothing of it is kept
        assert_eq!(bt_head("msg 55 134 5 86 00 02 de ad"), Some((55, 134, 5, "86 00 02 de ad")));
        assert_eq!(bt_head("msg 55 134 0"), Some((55, 134, 0, "")));
        assert!(!bt_data(55, 147, Some(0x93), 65) && !bt_data(55, 67, Some(0x43), 130), "known non-data ids are shown");
        assert!(bt_data(55, 99, None, 65) && !bt_data(55, 99, None, 64) && bt_data(36, 7, None, 65) && !bt_data(31, 9, None, 500));
        let h = BtHelper::new();
        h.line("msg 55 134 5 86 00 02 de ad");
        assert!(h.spy.lock().unwrap().ids[&(55, 134)].last.is_none());
    }

    /// At most BT_LINES_PER_MIN lines a minute and BT_ID_LINES_PER_MIN per group:id; the rest is counted and
    /// said in one line when the minute is over.
    #[test]
    fn bt_spy_line_caps() {
        let ms = Duration::from_millis;
        let mut b = BtSpy::default();
        // one chatty id, a new value every second: its first 10 lines, then nothing in this minute
        let n: usize = (0..30u64).map(|i| b.note(33, 217, 1, Some(i as u8), &[i as u8], ms(i * 1000)).len()).sum();
        assert_eq!(n, BT_ID_LINES_PER_MIN as usize);
        // another id still gets its lines in the same minute; then the global cap
        let n: usize = (0..40u8).map(|i| b.note(30, i, 1, Some(0), &[0], ms(30_000 + i as u64)).len()).sum();
        assert_eq!(n, (BT_LINES_PER_MIN - BT_ID_LINES_PER_MIN) as usize);
        // the next minute: first the left-out count, then the line
        let l = b.note(34, 150, 1, Some(1), &[1], ms(61_000));
        assert_eq!(l.len(), 2, "{l:?}");
        assert_eq!(l[0], "vmf bt: 40 more line(s) not logged in the minute from 0.0 s (at most 30 a minute, 10 per group:id; all counted in the summaries)");
        assert!(l[1].starts_with("vmf bt <- 34:150 [1] HMI -> bt: CarPlay session on/off (no. 1"));
        let sum = b.summary(None, "x", false).unwrap();
        assert!(sum.starts_with("vmf bt: summary x: 71 messages; 30:0 1x; "), "{sum}");
        assert!(sum.contains("33:217 30x 29 new values, every median 1.0 s"), "{sum}");
    }

    /// The periodic summary every BT_EVERY, with "+N" since the one before.
    #[test]
    fn bt_spy_periodic_summary() {
        let s = Duration::from_secs;
        let mut b = BtSpy::default();
        b.note(31, 9, 1, Some(1), &[1], s(10));
        b.note(31, 9, 1, Some(1), &[1], s(20));
        assert_eq!(b.due(s(100)), None);
        assert_eq!(b.due(s(120)).unwrap(), "vmf bt: summary since wcpd started (+N: the last 120 s): 2 messages; 31:9 2x (+2)");
        b.note(31, 9, 1, Some(1), &[1], s(130));
        assert_eq!(b.due(s(200)), None);
        assert_eq!(b.due(s(240)).unwrap(), "vmf bt: summary since wcpd started (+N: the last 120 s): 3 messages; 31:9 3x (+1), every median 110.0 s");
        assert_eq!(b.due(s(360)).unwrap(), "vmf bt: summary since wcpd started (+N: the last 120 s): 3 messages; 31:9 3x (+0), every median 110.0 s");
    }

    /// The second helper's lines: counted apart (the main bus never sees them), summaries per session and
    /// since the start; a registration that is not 0 switches it off; other lines never become messages.
    #[test]
    fn bt_helper_lines() {
        let main = Bus::new(vec![1, 2]);
        let b = BtHelper::new();
        b.line("ready rx=1 tx=1 groups=11 register=0");
        assert!(!b.stopped.load(Ordering::SeqCst));
        b.line("msg 31 9 2 01 02");
        b.line("msg 204 1 0");
        b.line("msg 33 217 1 00");
        let at = b.counts();
        b.line("msg 33 217 1 01");
        b.line("msg 55 134 3 86 00 00");
        b.line("err receive -3");
        b.line("msg 200 1 5 00 01 01 18 00");
        assert_eq!(main.seq(), 0, "nothing of it reaches the main bus");
        assert!(main.cable().is_none(), "nor its cable check");
        assert_eq!(b.summary(Some(&at), "this session"), vec!["vmf bt: summary this session: 3 messages; 33:217 1x; 55:134 1x 3 bytes; 200:1 1x".to_string()]);
        assert_eq!(b.summary(None, "since wcpd started"),
            vec!["vmf bt: summary since wcpd started: 6 messages; 31:9 1x; 33:217 2x 1 new values; 55:134 1x 3 bytes; 200:1 1x; 204:1 1x".to_string()]);
        assert!(b.spy.lock().unwrap().ids[&(55, 134)].last.is_none(), "data bytes never kept");
        let bad = BtHelper::new();
        bad.line("ready rx=1 tx=1 groups=11 register=-1");
        assert!(bad.stopped.load(Ordering::SeqCst), "register not 0: off");
        let bad = BtHelper::new();
        bad.line("ready rx=1 tx=1 groups=11");
        assert!(bad.stopped.load(Ordering::SeqCst), "no register answer: off");
    }

    /// The helper's `cnt` lines (busy ids it only counted) go into the counts and the summaries.
    #[test]
    fn bt_helper_count_lines() {
        let b = BtHelper::new();
        b.line("ready rx=1 tx=1 groups=13 register=0");
        b.line("msg 11 2 4 8e 01 00 00");
        b.line("msg 11 2 4 8c 01 00 00");
        b.line("cnt 11 2 120 480 119 a7 01 00 00");
        b.line("cnt 11 2 x");
        assert_eq!(b.summary(None, "since wcpd started"),
            vec!["vmf bt: summary since wcpd started: 122 messages; 11:2 122x 120 new values (120 counted by the helper)".to_string()]);
        assert_eq!(b.spy.lock().unwrap().ids[&(11, 2)].last.as_deref(), Some(&[0xa7, 1, 0, 0][..]));
        assert_eq!(bt_count("cnt 11 2 3 12 0"), Some((11, 2, 3, 12, 0, vec![])));
        assert_eq!(bt_count("cnt 11 2 3 12 0 zz"), None);
    }

    /// A second helper that cannot start: a log line, nothing else; its stop is harmless.
    #[test]
    fn bt_helper_that_cannot_start() {
        let b = BtHelper::start("/no/such/wcp-vmf", &BT_GROUPS);
        assert!(!b.alive.load(Ordering::SeqCst));
        assert!(b.counts().is_empty());
        b.stop();
    }

    /// WCP_BTSPY: default on with BT_GROUPS; 0/off none; a list (without the groups spied anyway).
    #[test]
    fn bt_spy_switch() {
        assert_eq!(bt_groups_from(None), BT_GROUPS.to_vec());
        assert_eq!(bt_groups_from(Some("1")), BT_GROUPS.to_vec());
        assert_eq!(bt_groups_from(Some(" on ")), BT_GROUPS.to_vec());
        assert!(bt_groups_from(Some("0")).is_empty() && bt_groups_from(Some("off")).is_empty());
        assert_eq!(bt_groups_from(Some("31,34 55 113 200 31 x 300")), vec![31, 34, 55]);
        assert_eq!(Settings::from_lookup(&|_| None).bt_groups, BT_GROUPS.to_vec());
        assert!(Settings::from_lookup(&|k| (k == "WCP_BTSPY").then(|| "0".to_string())).bt_groups.is_empty());
        assert_eq!(Settings::from_lookup(&|_| None).bt_helper, "/opt/wcp/wcp-vmf");
        assert_eq!(Settings::from_lookup(&|k| (k == "WCP_VMF_HELPER").then(|| "/x".to_string())).bt_helper, "/x", "the same program by default");
        assert!(BT_GROUPS.iter().all(|g| !SPY_GROUPS.contains(g) && *g != 12), "113 and the power group 12 are not in it");
    }

    #[test]
    fn settings_defaults_and_overrides() {
        let s = Settings::from_lookup(&|_| None);
        assert_eq!(s.helper, "/opt/wcp/wcp-vmf");
        assert_eq!(s.flag, PathBuf::from("/tmp/wcp/wireless-session"));
        assert_eq!((s.serial_wait, s.step_gap), (Duration::from_secs(2), Duration::from_millis(300)));
        assert_eq!((s.start_wait.as_secs(), s.port_wait.as_secs(), s.retry_after.as_secs(), s.connectwait), (45, 15, 120, false));
        let on = Settings::from_lookup(&|k| (k == "WCP_CONNECTWAIT").then(|| "1".into()));
        assert_eq!((on.retry_after.as_secs(), on.connectwait), (15, true));
        assert_eq!((s.newdev_max.as_secs(), s.newdev_grace.as_millis(), s.ui_test.is_none()), (600, 10_000, true));
        assert_eq!(s.cable_types, vec![1, 2]);
        assert_eq!(s.phone, None);
        assert_eq!((s.log.clone(), s.log_max), (PathBuf::from(TMP_LOG), 1 << 20));
        let card = std::env::temp_dir();
        let s2 = Settings::from_lookup(&|k| (k == "WCP_CARD_DIR").then(|| card.display().to_string()));
        assert_eq!(s2.log, card.join("wcp-vmf.txt"));
        let s2 = Settings::from_lookup(&|k| (k == "WCP_CARD_DIR").then(|| "/no/such/card".to_string()));
        assert_eq!(s2.log, PathBuf::from(TMP_LOG), "no card: /tmp only");
        let s = Settings::from_lookup(&|k| match k {
            "WCP_VMF_CABLE_TYPES" => Some("1".into()),
            "WCP_PHONE_BT" => Some("06:05:04:03:02:01".into()),
            "WCP_VMF_STEP_MS" => Some("50".into()),
            _ => None,
        });
        assert_eq!((s.cable_types, s.phone, s.step_gap), (vec![1], Some([1, 2, 3, 4, 5, 6]), Duration::from_millis(50)));
    }

    #[test]
    fn cable_from_connect_mgr() {
        let b = Bus::new(vec![1, 2]);
        b.feed("msg 200 1 5 01 01 00 ff 00"); // boot-time removes
        b.feed("msg 200 1 5 01 02 00 ff 00");
        assert_eq!(b.cable(), None);
        b.feed("msg 200 1 5 00 00 01 18 00"); // a type-0 add (ours, or anyone's): not a cable
        assert_eq!(b.cable(), None);
        b.feed("msg 200 1 5 00 01 01 18 00"); // connect_mgr: iOS added
        assert!(b.cable().unwrap().contains("iOS"));
        b.feed("msg 200 1 5 01 01 00 18 00");
        assert_eq!(b.cable(), None);
        b.feed("msg 200 1 5 00 02 00 00 00"); // Android added
        assert!(b.cable().unwrap().contains("Android"));
        b.feed("msg 200 1 5 01 02 00 00 00");
        assert_eq!(b.cable(), None);
        let only_ios = Bus::new(vec![1]);
        only_ios.feed("msg 200 1 5 00 02 00 00 00");
        assert_eq!(only_ios.cable(), None, "WCP_VMF_CABLE_TYPES=1 ignores Android adds");
    }

    #[derive(Clone, Default)]
    struct Sink(Arc<Mutex<Vec<u8>>>);
    impl Write for Sink {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn own_messages_coming_back_are_not_connect_mgrs() {
        let b = Bus::new(vec![1, 2]);
        let sink = Sink::default();
        *b.out.lock().unwrap() = Some(Box::new(sink.clone()));
        b.alive.store(true, Ordering::SeqCst);
        b.send(&Msg::device_removed_ios(APPS_CARPLAY)).unwrap();
        assert_eq!(String::from_utf8(sink.0.lock().unwrap().clone()).unwrap(), "send 200 1 1 1 0 24 0\n");
        *b.cable.lock().unwrap() = Some("test".into());
        b.feed("msg 200 1 5 01 01 00 18 00"); // the echo of our own remove does not clear a real cable
        assert_eq!(b.cable().as_deref(), Some("test"));
        let s = b.seq();
        b.send(&Msg::serial("WCP-X").unwrap()).unwrap();
        b.feed("msg 201 4 6 57 43 50 2d 58 00");
        assert_eq!(b.find_since(s, |m| (m.grp, m.sub) == (201, 4)), None, "our own serial coming back is not connect_mgr's");
        b.feed("msg 201 4 1 00");
        assert_eq!(b.find_since(s, |m| (m.grp, m.sub) == (201, 4)).unwrap().serial_text(), "");
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("wcpd-vmf-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("sys/bus/usb/devices")).unwrap();
        fs::create_dir_all(d.join("sys/class/net/wlan0")).unwrap();
        fs::create_dir_all(d.join("proc/net")).unwrap();
        fs::write(d.join("proc/net/tcp"), HEAD).unwrap();
        d
    }
    const HEAD: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n";
    const LISTEN_5000: &str = "   0: 00000000:1388 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 3\n";

    #[test]
    fn log_file_is_capped_and_rotated() {
        let d = scratch("log");
        let p = d.join("card/wcp-vmf.txt");
        let mut l = VmfLog::open(&p, 4096).unwrap();
        for i in 0..200 {
            l.write(&format!("[1.00] line {i:04} {}\n", "x".repeat(40)), i % 10 == 0);
        }
        let now = fs::metadata(&p).unwrap().len();
        let old = fs::metadata(d.join("card/wcp-vmf.txt.1")).unwrap().len();
        assert!(now <= 4096 && old <= 4096 && now > 0, "{now} {old}");
        assert!(fs::read_to_string(&p).unwrap().ends_with("line 0199 xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\n"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn port_listening_from_proc() {
        let d = scratch("listen");
        assert!(!listening(&d, 5000));
        fs::write(d.join("proc/net/tcp"), format!("{HEAD}   0: 0100007F:1388 0100007F:9C40 01 00000000:00000000 00:00000000 00000000 0 0 1\n")).unwrap();
        assert!(!listening(&d, 5000), "an established connection is not a listener");
        fs::write(d.join("proc/net/tcp6"), format!("{HEAD}   0: 00000000000000000000000000000000:1388 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000 0 0 2\n")).unwrap();
        assert!(listening(&d, 5000));
        assert!(!listening(&d, 5001));
        let _ = fs::remove_dir_all(&d);
    }

    /// A stand-in HMI behind the helper's pipe: answers our sends the way the emulator's radio did (emulator).
    struct Hmi {
        bus: std::sync::Weak<Bus>,
        root: PathBuf,
        lines: Arc<Mutex<Vec<String>>>,
        known: bool,
        cable_after_auth: bool,
    }
    impl Write for Hmi {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            let line = String::from_utf8_lossy(b).trim().to_string();
            self.lines.lock().unwrap().push(line.clone());
            let bus = self.bus.upgrade().unwrap();
            match line.as_str() {
                "send 200 1 0 0 1 24 0" => {
                    // connect_mgr answers the HMI's 130:2 and 130:3: 20 zero bytes of name, then an empty serial
                    bus.feed(&format!("msg 201 3 20{}", " 00".repeat(20)));
                    bus.feed("msg 201 4 1 00");
                }
                "send 201 8 2 1" if self.cable_after_auth => bus.feed("msg 200 1 5 00 01 01 18 00"),
                "send 201 8 5 1" if self.known => {
                    bus.feed("msg 129 14 0");
                    bus.feed("msg 129 20 0");
                    fs::write(self.root.join("proc/net/tcp"), format!("{HEAD}{LISTEN_5000}")).unwrap();
                }
                // our own start pair (a known phone without its CarPlay mark): carplay_App starts carplayd,
                // unless the test says it will not ("no-carplayd")
                "send 129 20 0 0 0 0" if !self.root.join("no-carplayd").exists() => {
                    fs::write(self.root.join("proc/net/tcp"), format!("{HEAD}{LISTEN_5000}")).unwrap();
                }
                _ => {}
            }
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn control(name: &str, known: bool, cable_after_auth: bool) -> (VmfControl, Arc<Mutex<Vec<String>>>, PathBuf) {
        let root = scratch(name);
        let bus = Arc::new(Bus::new(vec![1, 2]));
        let lines = Arc::new(Mutex::new(Vec::new()));
        *bus.out.lock().unwrap() = Some(Box::new(Hmi { bus: Arc::downgrade(&bus), root: root.clone(), lines: lines.clone(), known, cable_after_auth }));
        bus.alive.store(true, Ordering::SeqCst);
        bus.ready.store(true, Ordering::SeqCst);
        let mut s = Settings::from_lookup(&|_| None);
        s.phone = Some([1, 2, 3, 4, 5, 6]);
        s.name = Some("Test\u{2019}s iPhone".into());
        s.phones_file = root.join("pss2/wcp/phones");
        s.flag = root.join("tmp/wcp/wireless-session");
        s.step_gap = Duration::from_millis(20);
        s.start_wait = Duration::from_millis(600);
        s.port_wait = Duration::from_millis(300);
        s.close_wait = Duration::from_millis(200);
        s.ios_root = None; // the HMI-only iOS add: its own tests below
        s.plist = root.join("pss1/plist.pss");
        s.ids_file = root.join("pss2/wcp/radio-ids");
        let guard = Guard { root: root.clone(), iface: "wlan0".into(), airplay_port: 5000 };
        (VmfControl::with_bus(bus, s, guard), lines, root)
    }

    #[test]
    fn ios_setting() {
        assert_eq!(Settings::from_lookup(&|_| None).ios_root, Some(PathBuf::from("/")), "on by default");
        assert_eq!(Settings::from_lookup(&|_| None).ids_file, PathBuf::from("/pss2/wcp/radio-ids"));
        assert_eq!(Settings::from_lookup(&|k| (k == "WCP_VMF_IOS").then(|| "0".into())).ios_root, None);
        assert_eq!(Settings::from_lookup(&|k| (k == "WCP_VMF_IOS").then(|| "1".into())).ios_root, Some(PathBuf::from("/")));
        assert_eq!(Settings::from_lookup(&|k| (k == "WCP_VMF_IOS").then(|| "/x".into())).ios_root, Some(PathBuf::from("/x")));
    }

    #[test]
    fn hmi_socket_only_with_one_hmi_and_one_socket() {
        use std::os::unix::net::UnixDatagram;
        let root = scratch("hmisock");
        fs::create_dir_all(root.join("tmp")).unwrap();
        fs::create_dir_all(root.join("proc/1")).unwrap();
        fs::write(root.join("proc/1/comm"), "init\n").unwrap();
        assert!(hmi_socket(&root).unwrap_err().contains("no process called hmi"));
        fs::create_dir_all(root.join("proc/912")).unwrap();
        fs::write(root.join("proc/912/comm"), "hmi\n").unwrap();
        assert!(hmi_socket(&root).is_err(), "no socket yet");
        fs::write(root.join("tmp/127.3.144.1"), "").unwrap();
        assert!(hmi_socket(&root).unwrap_err().contains("not a socket"));
        fs::remove_file(root.join("tmp/127.3.144.1")).unwrap();
        let _s1 = UnixDatagram::bind(root.join("tmp/127.3.144.1")).unwrap();
        assert_eq!(hmi_socket(&root).unwrap(), root.join("tmp/127.3.144.1"), "car's hmi pid 912 -> 127.3.144.1");
        let _s2 = UnixDatagram::bind(root.join("tmp/127.3.144.2")).unwrap();
        assert!(hmi_socket(&root).unwrap_err().contains("more than one"));
        fs::remove_file(root.join("tmp/127.3.144.2")).unwrap();
        fs::create_dir_all(root.join("proc/913")).unwrap();
        fs::write(root.join("proc/913/comm"), "hmi\n").unwrap();
        assert!(hmi_socket(&root).unwrap_err().contains("2 processes"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn ios_add_to_the_hmi_only_and_its_own_app_key() {
        use std::os::unix::net::UnixDatagram;
        let (mut c, lines, root) = control("iosadd", true, false);
        fs::create_dir_all(root.join("tmp")).unwrap();
        fs::create_dir_all(root.join("proc/4321")).unwrap();
        fs::write(root.join("proc/4321/comm"), "hmi\n").unwrap();
        let sock = UnixDatagram::bind(root.join("tmp/127.16.225.1")).unwrap();
        c.s.ios_root = Some(root.clone());
        // the "HMI": takes the datagram and, like the real one, asks connect_mgr again (its empty answers)
        let bus = c.bus.clone();
        let hmi = std::thread::spawn(move || {
            let mut b = [0u8; 256];
            let n = sock.recv(&mut b).unwrap();
            bus.feed(&format!("msg 201 3 20{}", " 00".repeat(20)));
            bus.feed("msg 201 4 1 00");
            let first = b[..n].to_vec();
            // (stock routes) then the iPod name (42:2), to the HMI alone too
            let n = sock.recv(&mut b).unwrap();
            (first, b[..n].to_vec(), sock)
        });
        c.begin().unwrap();
        let (pkt, name, sock) = hmi.join().unwrap();
        assert_eq!(pkt.len(), 0x1a + 5);
        assert_eq!((pkt[0], pkt[3], pkt[8], pkt[0x14], pkt[0x15]), (2, 0, 1, 200, 1));
        assert_eq!(u32::from_le_bytes(pkt[4..8].try_into().unwrap()), std::process::id());
        assert_eq!(&pkt[0x18..], &[5, 0, 0, 1, 1, 0x18, 0]);
        // (stock routes) 42:2 [36, 3, 0, 13, 0, "Test's iPhone", 0]: the HMI's media part's iPod name
        assert_eq!((name[0x14], name[0x15]), (42, 2));
        assert_eq!(&name[0x18..0x1a], &[19, 0], "payload length");
        assert_eq!(&name[0x1a..], b"\x24\x03\x00\x0d\x00Test's iPhone\x00");
        assert!(c.name42);
        assert!(c.ios_hmi);
        assert!(c.ios_mark().exists(), "marker until the remove");
        // the routed messages are the same as before; the iOS add and the iPod name never went through the helper (the
        // router), so `media` (and with it the cable path) never sees either
        assert_eq!(
            lines.lock().unwrap()[..],
            [
                "send 200 1 0 0 1 24 0",
                "send 201 3 84 101 115 116 39 115 32 105 80 104 111 110 101 0 0 0 0 0 0 0",
                "send 201 4 87 67 80 45 48 54 48 53 48 52 48 51 48 50 48 49 0",
                "send 201 8 2 1",
                "send 201 8 5 1",
            ]
        );
        let start = lines.lock().unwrap().len();
        let app = |c: &mut VmfControl| {
            c.bus.feed("msg 113 11 4 0a 01 00 00");
            c.bus.feed("msg 113 11 4 0a 00 00 00");
            c.tick();
        };
        // FM, App: the HMI answers itself (its 129:1 after the press): nothing from us
        c.bus.feed("msg 129 2 4 00 00 00 00");
        app(&mut c);
        assert!(c.app_hmi.is_some());
        c.bus.feed("msg 129 14 4 01 00 00 00");
        c.bus.feed("msg 129 1 4 00 00 00 00");
        c.tick();
        assert!(c.app_hmi.is_none());
        assert_eq!(lines.lock().unwrap().len(), start, "the HMI's own way: nothing sent");
        // its 129:1 in the same batch as the press still counts
        c.bus.feed("msg 113 11 4 0a 01 00 00");
        c.bus.feed("msg 113 11 4 0a 00 00 00");
        c.bus.feed("msg 129 1 4 00 00 00 00");
        c.tick();
        c.tick();
        assert!(c.app_hmi.is_none());
        assert_eq!(lines.lock().unwrap().len(), start);
        // no 129:1 from the HMI in time: ours, once
        app(&mut c);
        c.tick();
        assert_eq!(lines.lock().unwrap().len(), start, "not before APP_HMI_WAIT");
        let (_, seq) = c.app_hmi.unwrap();
        c.app_hmi = Some((Instant::now() - APP_HMI_WAIT, seq));
        c.tick();
        assert_eq!(lines.lock().unwrap()[start..], ["send 129 14 1 0 0 0", "send 129 1 0 0 0 0"]);
        assert!(c.app_hmi.is_none());
        // the end: step 3 and the routed iOS remove (the HMI's iPhone mark goes with it), as before
        c.end();
        assert!(!c.ios_hmi);
        assert!(!c.ios_mark().exists());
        assert_eq!(lines.lock().unwrap()[start + 2..], ["send 201 8 3 0", "send 200 1 1 1 0 24 0"]);
        assert!(!c.name42);
        assert!(!lines.lock().unwrap().iter().any(|l| l.starts_with("send 42 ")), "no 42:x ever through the router");
        sock.set_nonblocking(true).unwrap();
        let mut b = [0u8; 256];
        assert!(sock.recv(&mut b).is_err(), "nothing more to the HMI: no clearing name at the end");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn ipod_name_encoder() {
        let m = Msg::ipod_name("Anna\u{2019}s iPhone").unwrap();
        assert_eq!((m.grp, m.sub), (42, 2));
        assert_eq!(m.data, b"\x24\x03\x00\x0d\x00Anna's iPhone\x00");
        assert_eq!(m.ipod_text().as_deref(), Some("Anna's iPhone"));
        assert_eq!(m.describe(), "42:2 iPod name \"Anna's iPhone\" (19 bytes)");
        // the HMI takes the message only when it is longer than length + 4 (and at least 6 bytes): ours is length + 6
        for n in ["A", "Zoë", "Test's iPhone", &"x".repeat(200)] {
            let m = Msg::ipod_name(n).unwrap();
            let len = usize::from(m.data[2]) << 8 | usize::from(m.data[3]);
            assert!(m.data.len() > len + 4 && m.data.len() >= 6, "{n}");
            assert_eq!(m.data.len(), len + 6);
            assert!(len <= NAME42_MAX && len < NAME_PAYLOAD_MAX, "never past the HMI's cap");
            assert_eq!(*m.data.last().unwrap(), 0);
            assert!(std::str::from_utf8(&m.data[5..5 + len]).is_ok(), "whole UTF-8 letters only");
        }
        // both apostrophes: the iPhone's own U+2019 and a plain one end as plain ' (the radio's fonts have both glyphs)
        assert_eq!(Msg::ipod_name("Test\u{2019}s 'Q' iPhone").unwrap().ipod_text().as_deref(), Some("Test's 'Q' iPhone"));
        // UTF-8 as is (the HMI reads C strings as UTF-8): "Zoë" = 4 bytes
        assert_eq!(Msg::ipod_name("Zoë").unwrap().data, b"\x24\x03\x00\x04\x00Zo\xc3\xab\x00");
        // long: cut like the 201:3 name, before a letter that would not fit, never inside it
        let long = Msg::ipod_name(&format!("{}\u{fc}", "a".repeat(NAME_PAYLOAD_MAX - 2))).unwrap();
        assert_eq!(long.ipod_text().unwrap(), "a".repeat(NAME_PAYLOAD_MAX - 2));
        let fits = Msg::ipod_name(&format!("{}\u{fc}", "a".repeat(NAME_PAYLOAD_MAX - 3))).unwrap();
        assert_eq!(fits.ipod_text().unwrap(), format!("{}\u{fc}", "a".repeat(NAME_PAYLOAD_MAX - 3)));
        // control characters out, blanks trimmed; nothing printable: no message
        assert_eq!(Msg::ipod_name(" \tTest\n ").unwrap().ipod_text().as_deref(), Some("Test"));
        assert!(Msg::ipod_name("").is_none());
        assert!(Msg::ipod_name("  \u{a0} ").is_none());
        assert!(Msg::ipod_name("\u{1F600}").is_none(), "only an emoji (outside the HMI's fonts): no name");
        // other messages are not iPod names
        assert!(Msg::new(42, 2, &[35, 3, 0, 1, 0, 65, 0]).ipod_text().is_none());
        assert!(Msg::device_name("Anna").unwrap().ipod_text().is_none());
    }

    #[test]
    fn name42_setting() {
        assert!(Settings::from_lookup(&|_| None).name42, "on by default");
        assert!(!Settings::from_lookup(&|k| (k == "WCP_NAME42").then(|| "0".into())).name42, "card wcp-noname42");
        assert!(Settings::from_lookup(&|k| (k == "WCP_NAME42").then(|| "1".into())).name42);
    }

    /// (stock routes) wcp-noname42: the iOS add as before, no iPod name; a cable device: no HMI-only message at all
    #[test]
    fn ipod_name_off_and_never_with_a_cable() {
        use std::os::unix::net::UnixDatagram;
        let (mut c, lines, root) = control("noname42", true, false);
        fs::create_dir_all(root.join("tmp")).unwrap();
        fs::create_dir_all(root.join("proc/4321")).unwrap();
        fs::write(root.join("proc/4321/comm"), "hmi\n").unwrap();
        let sock = UnixDatagram::bind(root.join("tmp/127.16.225.1")).unwrap();
        c.s.ios_root = Some(root.clone());
        c.s.name42 = false;
        let bus = c.bus.clone();
        let hmi = std::thread::spawn(move || {
            let mut b = [0u8; 256];
            let n = sock.recv(&mut b).unwrap();
            bus.feed(&format!("msg 201 3 20{}", " 00".repeat(20)));
            bus.feed("msg 201 4 1 00");
            (b[..n].to_vec(), sock)
        });
        c.begin().unwrap();
        let (pkt, sock) = hmi.join().unwrap();
        assert_eq!((pkt[0x14], pkt[0x15]), (200, 1));
        assert!(c.ios_hmi && !c.name42);
        sock.set_nonblocking(true).unwrap();
        let mut b = [0u8; 256];
        assert!(sock.recv(&mut b).is_err(), "no 42:2 with wcp-noname42");
        // a cable device now (connect_mgr's own iOS add): the iPod name is refused, nothing reaches the HMI
        c.s.name42 = true;
        c.bus.feed("msg 200 1 5 00 01 01 18 00");
        assert!(c.cable().is_some());
        assert!(matches!(c.name_to_hmi("test"), Err(Stop::Cable(_))));
        assert!(matches!(c.send_hmi_only(&Msg::ipod_name("Anna").unwrap()), Err(Stop::Cable(_))));
        assert!(sock.recv(&mut b).is_err(), "nothing to the HMI with a cable device");
        assert!(!lines.lock().unwrap().iter().any(|l| l.starts_with("send 42 ")));
        let _ = fs::remove_dir_all(&root);
    }

    fn plist_with(serial: &str, mark: u8) -> Vec<u8> {
        // as seen in the emulator: 8-byte head, name (14), serial (zero-terminated), CarPlay mark 50 after the serial
        let mut v = vec![0u8; 2298];
        v[8..18].copy_from_slice(b"Test's iPh");
        v[22..22 + serial.len()].copy_from_slice(serial.as_bytes());
        v[72] = mark;
        v
    }

    #[test]
    fn plist_mark_found_by_serial() {
        assert_eq!(plist_mark(&plist_with("WCP-AABBCCDDEE01", 1), "WCP-AABBCCDDEE01"), Some(1));
        assert_eq!(plist_mark(&plist_with("WCP-AABBCCDDEE01", 0), "WCP-AABBCCDDEE01"), Some(0));
        assert_eq!(plist_mark(&plist_with("WCP-AABBCCDDEE01", 1), "WCP-AABBCCDDEE0"), None, "whole text only");
        assert_eq!(plist_mark(&[], "WCP-AABBCCDDEE01"), None);
    }

    #[test]
    fn serials_and_old_identities() {
        let a = [1, 2, 3, 4, 5, 6];
        assert_eq!(serial_gen(&a, 0), "WCP-060504030201");
        assert_eq!(serial_gen(&a, 2), "WCP-060504030201-2");
        let root = scratch("ids");
        let f = root.join("radio-ids");
        assert_eq!(ids_read(&f, &a), 0, "no file: the first serial");
        fs::create_dir_all(&root).unwrap();
        fs::write(&f, "WCP-0A0B0C0D0E0F 1\nWCP-060504030201 2\n").unwrap();
        assert_eq!(ids_read(&f, &a), 2, "a phone an older build moved keeps its serial");
        let _ = fs::remove_dir_all(&root);
    }

    const SERIAL0_LINE: &str = "send 201 4 87 67 80 45 48 54 48 53 48 52 48 51 48 50 48 49 0";

    #[test]
    fn a_lost_mark_keeps_the_serial_and_we_start_carplay_ourselves() {
        // the HMI knows the phone but without its CarPlay mark: it starts nothing; we send its start pair
        let (mut c, lines, root) = control("iosrepair", false, false);
        fs::create_dir_all(root.join("pss1")).unwrap();
        fs::write(&c.s.plist, plist_with("WCP-060504030201", 0)).unwrap();
        c.begin().unwrap();
        assert!(c.repair);
        let l = lines.lock().unwrap().clone();
        assert!(l.iter().any(|x| x == SERIAL0_LINE), "the same serial: {l:?}");
        assert!(!l.iter().any(|x| x.starts_with("send 201 4 ") && x != SERIAL0_LINE), "no other serial");
        assert_eq!(l[l.len() - 2..], ["send 129 14 1 0 0 0", "send 129 20 0 0 0 0"], "after step 5");
        assert!(!c.s.ids_file.exists(), "no new identity written");
        c.end();
        // mark back (the HMI's App key did it): the HMI's own start again, nothing of ours
        let (mut k, klines, kroot) = control("iosrepairknown", true, false);
        fs::create_dir_all(kroot.join("pss1")).unwrap();
        fs::write(&k.s.plist, plist_with("WCP-060504030201", 1)).unwrap();
        k.begin().unwrap();
        assert!(!k.repair);
        assert!(!klines.lock().unwrap().iter().any(|x| x.starts_with("send 129 ")), "known with mark 1: the HMI starts");
        k.end();
        // mark 0 but the HMI starts anyway: nothing of ours either
        let (mut h, hlines, hroot) = control("iosrepairhmi", true, false);
        fs::create_dir_all(hroot.join("pss1")).unwrap();
        fs::write(&h.s.plist, plist_with("WCP-060504030201", 0)).unwrap();
        h.begin().unwrap();
        assert!(h.repair);
        assert!(!hlines.lock().unwrap().iter().any(|x| x.starts_with("send 129 ")));
        h.end();
        for r in [root, kroot, hroot] {
            let _ = fs::remove_dir_all(&r);
        }
    }

    #[test]
    fn a_serial_moved_by_an_older_build_is_kept() {
        // a radio where an earlier version moved the phone to -2: that one stays, mark 0 or not
        let (mut c, lines, root) = control("iosmoved", false, false);
        fs::create_dir_all(root.join("pss1")).unwrap();
        fs::create_dir_all(root.join("pss2/wcp")).unwrap();
        fs::write(&c.s.ids_file, "WCP-060504030201 2\n").unwrap();
        fs::write(&c.s.plist, plist_with("WCP-060504030201-2", 0)).unwrap();
        c.begin().unwrap();
        assert!(c.repair);
        assert!(lines.lock().unwrap().iter().any(|l| l.ends_with(" 45 50 0") && l.starts_with("send 201 4 ")), "-2");
        assert_eq!(fs::read_to_string(&c.s.ids_file).unwrap(), "WCP-060504030201 2\n");
        // the HMI's own start in a session without RES_START: noted for the warning, cleared by RES_START
        c.bus.feed("msg 129 1 4 00 00 00 00");
        c.tick();
        assert!(c.hmi_start.is_some());
        c.bus.feed("msg 195 4 4 00 00 00 00");
        c.tick();
        assert!(c.hmi_start.is_none());
        // a start without RES_START for 20.5 s: we ask again after 3 s, twice per App press, then no more
        let sends = |l: &Arc<Mutex<Vec<String>>>| l.lock().unwrap().iter().filter(|x| *x == "send 129 1 0 0 0 0").count();
        let n0 = sends(&lines);
        c.radio_screen = true;
        for k in 1..=2u32 {
            c.hmi_start = Some(Instant::now() - START_FAIL_AFTER);
            c.tick();
            assert!(c.radio_retry_at.is_some(), "failure {k} noted");
            c.radio_retry_at = Some(Instant::now());
            c.tick();
            assert_eq!(sends(&lines), n0 + k as usize, "our start no. {k}");
            assert_eq!(c.radio_retries, k);
            assert!(c.hmi_start.is_some(), "ours watched too");
        }
        c.hmi_start = Some(Instant::now() - START_FAIL_AFTER);
        c.tick();
        assert!(c.radio_retry_at.is_none(), "no third");
        assert_eq!(c.radio_retries, 2);
        c.end();
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn stale_ios_add_removed_for_the_hmi_at_the_next_start_and_without_the_helper() {
        use std::os::unix::net::UnixDatagram;
        let (mut c, lines, root) = control("iosstale", true, false);
        fs::create_dir_all(root.join("tmp/wcp")).unwrap();
        fs::create_dir_all(root.join("proc/4321")).unwrap();
        fs::write(root.join("proc/4321/comm"), "hmi\n").unwrap();
        let sock = UnixDatagram::bind(root.join("tmp/127.16.225.1")).unwrap();
        sock.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
        c.s.ios_root = Some(root.clone());
        // an earlier run died after its iOS add: the next start removes it for the HMI first
        fs::write(c.ios_mark(), "pid=1\n").unwrap();
        c.clear_stale_ios();
        let mut b = [0u8; 64];
        let n = sock.recv(&mut b).unwrap();
        assert_eq!(&b[0x14..0x16], &[200, 1]);
        assert_eq!(&b[0x1a..n], &[1, 1, 0, 0x18, 0]);
        assert!(!c.ios_mark().exists());
        assert!(lines.lock().unwrap().is_empty(), "nothing through the router");
        // nothing stale: nothing sent
        c.clear_stale_ios();
        assert!(sock.recv(&mut b).is_err());
        // a session whose helper died: the iOS remove still reaches the HMI, alone
        c.started = Some("WCP-010203040506".into());
        c.ios_hmi = true;
        fs::write(c.ios_mark(), "pid=1\n").unwrap();
        c.bus.alive.store(false, Ordering::SeqCst);
        c.end();
        let n = sock.recv(&mut b).unwrap();
        assert_eq!(&b[0x1a..n], &[1, 1, 0, 0x18, 0]);
        assert!(!c.ios_mark().exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn no_ios_add_without_the_hmi_socket() {
        let (mut c, lines, root) = control("iosnone", true, false);
        c.s.ios_root = Some(root.clone()); // no proc/<pid>/comm "hmi": nothing sent there, type-0 flow as before
        c.begin().unwrap();
        assert!(!c.ios_hmi);
        assert_eq!(lines.lock().unwrap().len(), 5);
        let start = 5;
        c.bus.feed("msg 129 2 4 00 00 00 00");
        c.bus.feed("msg 113 11 4 0a 01 00 00");
        c.bus.feed("msg 113 11 4 0a 00 00 00");
        c.tick();
        assert_eq!(lines.lock().unwrap()[start..], ["send 129 14 1 0 0 0", "send 129 1 0 0 0 0"], "fallback at once");
        c.end();
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn known_phone_full_sequence_then_end() {
        let (mut c, lines, root) = control("known", true, false);
        c.begin().unwrap();
        // docs/dual-mode-plugin.md: exactly pid=, if=, up= (first field of /proc/uptime), renamed into place
        let flag = fs::read_to_string(root.join("tmp/wcp/wireless-session")).unwrap();
        let l: Vec<&str> = flag.lines().collect();
        assert_eq!(l.len(), 3, "{flag}");
        assert_eq!(l[0], format!("pid={}", std::process::id()));
        assert_eq!(l[1], "if=wlan0");
        let up = l[2].strip_prefix("up=").unwrap();
        assert!(up.split('.').all(|x| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit())), "{up}");
        assert!(!root.join("tmp/wcp/wireless-session.tmp").exists(), "written under a temporary name, then renamed");
        c.end();
        assert!(!root.join("tmp/wcp/wireless-session").exists());
        assert_eq!(
            *lines.lock().unwrap(),
            [
                "send 200 1 0 0 1 24 0",
                "send 201 3 84 101 115 116 39 115 32 105 80 104 111 110 101 0 0 0 0 0 0 0",
                "send 201 4 87 67 80 45 48 54 48 53 48 52 48 51 48 50 48 49 0",
                "send 201 8 2 1",
                "send 201 8 5 1",
                "send 201 8 3 0",
                "send 200 1 1 1 0 24 0"
            ]
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn nothing_starts_is_undone_once_and_not_retried() {
        let (mut c, lines, root) = control("new", false, false);
        let e = c.begin().unwrap_err();
        assert!(e.contains("did not start"), "{e}");
        assert_eq!(lines.lock().unwrap()[5..], ["send 201 8 3 0", "send 200 1 1 1 0 24 0"]);
        let e = c.begin().unwrap_err();
        assert!(e.contains("not trying again"), "{e}");
        assert_eq!(lines.lock().unwrap().len(), 7, "no second try");
        c.end();
        assert_eq!(lines.lock().unwrap().len(), 7, "nothing left to undo");
        let _ = fs::remove_dir_all(&root);
    }

    /// A new phone, the radio's page 115 up: no lockout while it is up; Connect pressed after the ordinary wait
    /// (here 0.6 s) still starts CarPlay.
    #[test]
    fn page115_waits_for_a_late_connect() {
        let (mut c, lines, root) = control("p115late", false, false);
        c.s.connectwait = true;
        c.s.retry_after = Duration::from_secs(15);
        let ui = root.join("ui");
        fs::create_dir_all(&ui).unwrap();
        fs::write(ui.join("addon"), "").unwrap();
        fs::write(ui.join("p115"), "").unwrap();
        c.s.ui_test = Some(ui.clone());
        c.s.newdev_grace = Duration::from_millis(400);
        let (bus, r2, u2) = (c.bus.clone(), root.clone(), ui.clone());
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1500));
            fs::remove_file(u2.join("p115")).unwrap(); // Connect: the page goes, then the HMI starts CarPlay
            std::thread::sleep(Duration::from_millis(150));
            bus.feed("msg 129 14 0");
            bus.feed("msg 129 20 0");
            fs::write(r2.join("proc/net/tcp"), format!("{HEAD}{LISTEN_5000}")).unwrap();
        });
        let t0 = Instant::now();
        c.begin().unwrap();
        assert!(t0.elapsed() >= Duration::from_millis(1500), "{:?}", t0.elapsed());
        t.join().unwrap();
        assert!(c.failed.is_none());
        c.end();
        assert_eq!(lines.lock().unwrap().last().unwrap(), "send 200 1 1 1 0 24 0");
        let _ = fs::remove_dir_all(&root);
    }

    /// Page 115 up, then gone without a start (Cancel): given up after the grace, with the short pause (15 s by
    /// default) that "Try again" clears; the iPhone leaving while the page waits: given up with no pause.
    #[test]
    fn page115_cancel_pauses_iphone_gone_does_not() {
        let (mut c, _lines, root) = control("p115cancel", false, false);
        c.s.connectwait = true;
        c.s.retry_after = Duration::from_secs(15);
        let ui = root.join("ui");
        fs::create_dir_all(&ui).unwrap();
        fs::write(ui.join("addon"), "").unwrap();
        fs::write(ui.join("p115"), "").unwrap();
        c.s.ui_test = Some(ui.clone());
        c.s.newdev_grace = Duration::from_millis(300);
        let u2 = ui.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1000));
            fs::remove_file(u2.join("p115")).unwrap();
        });
        let t0 = Instant::now();
        let e = c.begin().unwrap_err();
        t.join().unwrap();
        assert!(e.contains("page 115 went") && e.contains("Cancel"), "{e}");
        assert!(t0.elapsed() >= Duration::from_millis(1300), "{:?}", t0.elapsed());
        assert_eq!(c.s.retry_after, Duration::from_secs(15));
        assert!(c.begin().unwrap_err().contains("not trying again"));
        // the iPhone gone while the page waits: no pause
        c.failed = None;
        fs::write(ui.join("p115"), "").unwrap();
        fs::write(ui.join("gone"), "").unwrap();
        c.s.newdev_away = Duration::from_millis(500);
        let e = c.begin().unwrap_err();
        assert!(e.contains("the iPhone left"), "{e}");
        assert!(c.failed.is_none(), "no pause after the iPhone left");
        let _ = fs::remove_dir_all(&root);
    }

    /// Off (the default): page 115 is not waited for past the ordinary wait, an early start's failure pauses
    /// as with any other failed start (120 s).
    #[test]
    fn connectwait_off_is_the_ordinary_wait() {
        let (mut c, _lines, root) = control("cw-off", false, false);
        let ui = root.join("ui");
        fs::create_dir_all(&ui).unwrap();
        fs::write(ui.join("addon"), "").unwrap();
        fs::write(ui.join("p115"), "").unwrap();
        c.s.ui_test = Some(ui);
        c.s.newdev_max = Duration::from_secs(30);
        let t0 = Instant::now();
        let e = c.begin_early().unwrap_err();
        assert!(t0.elapsed() < Duration::from_secs(20), "no page-115 wait when off: {:?}", t0.elapsed());
        assert!(!e.contains("page 115"), "{e}");
        assert!(c.failed.is_some(), "an early start's failure pauses as any failed start");
        let _ = fs::remove_dir_all(&root);
    }

    /// Cancel on page 115 during an EARLY start still pauses (it is the user's answer): else the iPhone's own
    /// session would bring page 115 back at once (seen in the emulator's cancel-retry run before this fix).
    #[test]
    fn cancel_during_early_start_pauses() {
        let (mut c, _lines, root) = control("early-cancel", false, false);
        c.s.connectwait = true;
        c.s.retry_after = Duration::from_secs(15);
        let ui = root.join("ui");
        fs::create_dir_all(&ui).unwrap();
        fs::write(ui.join("addon"), "").unwrap();
        fs::write(ui.join("p115"), "").unwrap();
        c.s.ui_test = Some(ui.clone());
        c.s.newdev_grace = Duration::from_millis(300);
        let u2 = ui.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(800));
            fs::remove_file(u2.join("p115")).unwrap();
        });
        let e = c.begin_early().unwrap_err();
        t.join().unwrap();
        assert!(e.contains("page 115 went"), "{e}");
        assert!(c.failed.is_some(), "Cancel pauses even an early start");
        assert!(c.begin().unwrap_err().contains("not trying again"));
        let _ = fs::remove_dir_all(&root);
    }

    /// The early start's failure sets no pause: the iPhone's own session begins again at once (it is not
    /// refused for 120 s). A failure of that session's own start then pauses as usual.
    #[test]
    fn early_start_failure_sets_no_pause() {
        let (mut c, lines, root) = control("early-nopause", false, false);
        c.s.connectwait = true;
        c.s.retry_after = Duration::from_secs(15);
        let e = c.begin_early().unwrap_err();
        assert!(e.contains("did not start"), "{e}");
        assert!(c.failed.is_none());
        let n = lines.lock().unwrap().len();
        let e = c.begin().unwrap_err();
        assert!(e.contains("did not start"), "the session's own start ran: {e}");
        assert!(lines.lock().unwrap().len() > n);
        assert!(c.begin().unwrap_err().contains("not trying again"));
        let _ = fs::remove_dir_all(&root);
    }

    /// Without the screen add-on: a phone the HMI's list does not have waits longer than the ordinary wait for
    /// Connect (NEWDEV_NOSIG, at most newdev_max); a listed phone does not.
    #[test]
    fn unlisted_phone_waits_longer_without_the_addon() {
        let (mut c, _lines, root) = control("nosig", false, false);
        c.s.connectwait = true;
        c.s.retry_after = Duration::from_secs(15);
        fs::create_dir_all(root.join("pss1")).unwrap();
        fs::write(root.join("pss1/plist.pss"), vec![0u8; 200]).unwrap();
        let ui = root.join("ui");
        fs::create_dir_all(&ui).unwrap();
        c.s.ui_test = Some(ui);
        c.s.newdev_max = Duration::from_millis(1500);
        let t0 = Instant::now();
        let e = c.begin().unwrap_err();
        assert!(e.contains("did not start"), "{e}");
        assert!(t0.elapsed() >= Duration::from_millis(1400), "{:?}", t0.elapsed());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cable_during_start_stops_all_sends() {
        let (mut c, lines, root) = control("cable", true, false);
        // connect_mgr reports an iPhone right after our step 2
        let (mut c2, lines2, root2) = control("cable2", true, true);
        let e = c2.begin().unwrap_err();
        assert!(e.contains("iOS"), "{e}");
        assert_eq!(lines2.lock().unwrap().last().unwrap(), "send 201 8 2 1", "nothing after the cable add");
        c2.end();
        assert_eq!(lines2.lock().unwrap().len(), 4);
        // an Apple device in sysfs before the start: nothing at all
        fs::create_dir_all(root.join("sys/bus/usb/devices/1-1")).unwrap();
        fs::write(root.join("sys/bus/usb/devices/1-1/idVendor"), "05ac\n").unwrap();
        assert!(c.begin().is_err());
        assert!(lines.lock().unwrap().is_empty());
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&root2);
    }

    #[test]
    fn flag_removed_on_every_exit_and_stale_one_cleared() {
        let f = |r: &PathBuf| r.join("tmp/wcp/wireless-session");
        // start failed
        let (mut c, _, root) = control("flagfail", false, false);
        assert!(c.begin().is_err());
        assert!(!f(&root).exists());
        // cable during the start
        let (mut c, _, root2) = control("flagcable", true, true);
        assert!(c.begin().is_err());
        assert!(!f(&root2).exists());
        // left over from an earlier wcpd
        fs::create_dir_all(f(&root).parent().unwrap()).unwrap();
        fs::write(f(&root), "pid=1\nif=wlan0\nup=1.00\n").unwrap();
        clear_stale_flag(&f(&root));
        assert!(!f(&root).exists());
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&root2);
    }

    #[test]
    fn foreign_session_at_end_sends_nothing() {
        let (mut c, lines, root) = control("foreign", true, false);
        c.begin().unwrap();
        c.yield_to_wired();
        c.end();
        assert_eq!(lines.lock().unwrap().len(), 5, "no step 3, no remove while a wired iPhone may own carplayd");
        c.begin().unwrap();
        c.end();
        assert_eq!(lines.lock().unwrap().len(), 5 + 7, "the yield was for that one end only");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn end_waits_for_carplay_app_to_close() {
        let (mut c, lines, root) = control("close", true, false);
        c.s.close_wait = Duration::from_secs(5);
        c.begin().unwrap();
        let bus = c.bus.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            bus.feed("msg 195 2 1 00");
        });
        let t = Instant::now();
        c.end();
        let e = t.elapsed();
        assert!(e >= Duration::from_millis(250) && e < Duration::from_secs(2), "{e:?}");
        assert_eq!(lines.lock().unwrap()[5..], ["send 201 8 3 0", "send 200 1 1 1 0 24 0"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn dongle_gone_at_session_end_still_undoes() {
        let (mut c, lines, root) = control("enddongle", true, false);
        c.begin().unwrap();
        fs::remove_dir_all(root.join("sys/class/net/wlan0")).unwrap();
        c.end();
        assert_eq!(lines.lock().unwrap()[5..], ["send 201 8 3 0", "send 200 1 1 1 0 24 0"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cable_at_session_end_sends_nothing() {
        let (mut c, lines, root) = control("endcable", true, false);
        c.begin().unwrap();
        c.bus.feed("msg 200 1 5 00 01 01 18 00");
        c.end();
        assert_eq!(lines.lock().unwrap().len(), 5, "no step 3, no typed remove with a cable device present");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn no_bluetooth_address_no_start() {
        let (mut c, lines, root) = control("nophone", true, false);
        c.s.phone = None;
        if BT_PHONE.lock().unwrap().is_none() {
            assert!(c.begin().unwrap_err().contains("no Bluetooth address"));
            assert!(lines.lock().unwrap().is_empty());
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn name_to_utf8() {
        let text = |n: &str| name_payload(n).map(|d| Msg::new(201, 3, &d).name_text());
        assert_eq!(text("Anna\u{2019}s iPhone").as_deref(), Some("Anna's iPhone"));
        assert_eq!(text("\u{2018}Q\u{2019}").as_deref(), Some("'Q'"));
        assert_eq!(text("J\u{fc}rgen\u{e9}\u{df}").as_deref(), Some("J\u{fc}rgen\u{e9}\u{df}"));
        assert_eq!(name_payload("J\u{fc}").unwrap()[..4], [b'J', 0xc3, 0xbc, 0], "UTF-8, as the HMI draws it");
        assert_eq!(text("Ma\u{142}gorzata \u{10c}ech \u{416} \u{4e2d}").as_deref(), Some("Ma\u{142}gorzata \u{10c}ech \u{416} \u{4e2d}"), "drawn in the emulator: kept");
        assert_eq!(text("Anna\u{1f600}").as_deref(), Some("Anna?"), "emoji (outside the BMP): ?");
        assert_eq!(text("a\tb\nc\u{0}d\u{85}e\u{7f}").as_deref(), Some("abcde"), "control characters (C0, C1, DEL) dropped");
        assert_eq!(text("  Sam \u{a0}").as_deref(), Some("Sam"), "spaces at either end trimmed");
        assert_eq!(text(""), None);
        assert_eq!(text(" \t "), None);
        assert_eq!(text("\u{1f600}\u{1f600} \u{1f600}"), None, "nothing but ? and spaces: no name at all");
    }

    #[test]
    fn name_payload_size() {
        let d = name_payload("Anna\u{2019}s iPhone").unwrap();
        assert_eq!(d.len(), NAME_PAYLOAD_MIN, "padded to connect_mgr's 20 bytes");
        assert_eq!(&d[..14], b"Anna's iPhone\0");
        assert!(d[13..].iter().all(|b| *b == 0));
        let long = name_payload(&"x".repeat(100)).unwrap();
        assert_eq!(long.len(), NAME_PAYLOAD_MAX);
        assert_eq!((long[NAME_PAYLOAD_MAX - 2], long[NAME_PAYLOAD_MAX - 1]), (b'x', 0), "cut, then the zero byte");
        let exact = name_payload(&"y".repeat(NAME_PAYLOAD_MAX - 1)).unwrap();
        assert_eq!(exact.len(), NAME_PAYLOAD_MAX);
        let cut_at_space = name_payload(&format!("{} {}", "a".repeat(NAME_PAYLOAD_MAX - 2), "b")).unwrap();
        assert_eq!(cut_at_space.iter().position(|b| *b == 0), Some(NAME_PAYLOAD_MAX - 2), "no space left before the cut");
        // 30 bytes of text, then a two-byte letter that would not fit with the zero byte: cut before it, never inside
        let wide = name_payload(&format!("{}\u{fc}", "a".repeat(NAME_PAYLOAD_MAX - 2))).unwrap();
        assert_eq!(wide.iter().position(|b| *b == 0), Some(NAME_PAYLOAD_MAX - 2));
        assert!(std::str::from_utf8(&wide[..NAME_PAYLOAD_MAX - 2]).is_ok());
        let fits = name_payload(&format!("{}\u{fc}", "a".repeat(NAME_PAYLOAD_MAX - 3))).unwrap();
        assert_eq!(&fits[NAME_PAYLOAD_MAX - 3..], &[0xc3, 0xbc, 0]);
        let m = Msg::device_name("Sam").unwrap();
        assert_eq!((m.grp, m.sub), (201, 3));
        assert_eq!(m.to_line(), "send 201 3 83 97 109 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0\n");
        assert_eq!(m.describe(), "201:3 \"Sam\" (20 bytes) device name");
        assert_eq!(Msg::parse("msg 201 3 20 69 50 68 6f 6e 65 00 00 00 00 00 00 00 00 00 00 00 00 00 00").unwrap().name_text(), "iPhone");
    }

    #[test]
    fn name_from_bluetooth_or_phones_list_or_none() {
        let (mut c, lines, root) = control("namesrc", true, false);
        c.s.name = None;
        c.s.phone = Some([9, 8, 7, 6, 5, 4]);
        // nothing known: no 201:3 at all
        c.begin().unwrap();
        c.end();
        assert!(!lines.lock().unwrap().iter().any(|l| l.starts_with("send 201 3")), "{:?}", lines.lock().unwrap());
        assert_eq!(lines.lock().unwrap().len(), 6);
        // the phones list file
        fs::create_dir_all(root.join("pss2/wcp")).unwrap();
        fs::write(root.join("pss2/wcp/phones"), "04:05:06:07:08:09\t3\t-\tListed\u{2019}s iPhone\n").unwrap();
        lines.lock().unwrap().clear();
        c.begin().unwrap();
        c.end();
        assert_eq!(lines.lock().unwrap()[1], "send 201 3 76 105 115 116 101 100 39 115 32 105 80 104 111 110 101 0 0 0 0 0");
        // the Bluetooth flow wins over the file
        note_bt_name([9, 8, 7, 6, 5, 4], "Blue");
        lines.lock().unwrap().clear();
        c.begin().unwrap();
        c.end();
        assert_eq!(lines.lock().unwrap()[1], "send 201 3 66 108 117 101 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0");
        assert!(lines.lock().unwrap()[2].starts_with("send 201 4 "), "name, then serial");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn foreign_name_mid_session_is_replaced_once() {
        let (mut c, lines, root) = control("resend", true, false);
        c.begin().unwrap();
        let ours = lines.lock().unwrap()[1].clone();
        c.tick();
        assert_eq!(lines.lock().unwrap().len(), 5, "nothing foreign: nothing sent");
        c.bus.feed(&format!("msg 201 3 20 69 50 68 6f 6e 65{}", " 00".repeat(14))); // a foreign "iPhone", no cable
        c.tick();
        assert_eq!(lines.lock().unwrap().len(), 6);
        assert_eq!(lines.lock().unwrap()[5], ours, "our name again");
        c.tick();
        assert_eq!(lines.lock().unwrap().len(), 6, "once per foreign name");
        c.bus.feed(&format!("msg 201 3 20{}", " 00".repeat(20)));
        c.tick();
        assert_eq!(lines.lock().unwrap().len(), 6, "not again within 2 s");
        c.name_sent = Some(Instant::now() - Duration::from_secs(3));
        c.tick();
        assert_eq!(lines.lock().unwrap().len(), 7, "after 2 s: the later foreign name is answered");
        c.end();
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn app_key_after_the_radio_took_the_screen() {
        let (mut c, lines, root) = control("appkey", true, false);
        c.begin().unwrap();
        let start = lines.lock().unwrap().len();
        let app = |c: &mut VmfControl| {
            c.bus.feed("msg 113 11 4 0a 01 00 00");
            c.bus.feed("msg 113 11 4 0a 00 00 00");
            c.tick();
        };
        // CarPlay has the screen: the HMI's own business
        app(&mut c);
        assert_eq!(lines.lock().unwrap().len(), start, "App while CarPlay shows: nothing");
        // FM: the HMI takes the screen (129:2); App -> 129:14 [1], 129:1, as the HMI does for a cable iPhone
        c.bus.feed("msg 129 2 4 00 00 00 00");
        c.bus.feed("msg 113 11 4 01 01 00 00"); // the Radio key itself: nothing
        c.bus.feed("msg 113 11 4 01 00 00 00");
        c.tick();
        assert_eq!(lines.lock().unwrap().len(), start);
        app(&mut c);
        assert_eq!(lines.lock().unwrap()[start..], ["send 129 14 1 0 0 0", "send 129 1 0 0 0 0"]);
        // again within 3 s: nothing; after: again (the iPhone did not take the screen yet)
        app(&mut c);
        assert_eq!(lines.lock().unwrap().len(), start + 2);
        c.app_sent = Some(Instant::now() - APP_RETURN_GAP);
        app(&mut c);
        assert_eq!(lines.lock().unwrap().len(), start + 4);
        // CarPlay took the screen back (129:4): App is the HMI's again
        c.bus.feed("msg 129 4 4 00 00 00 00");
        c.app_sent = None;
        app(&mut c);
        assert_eq!(lines.lock().unwrap().len(), start + 4);
        // a long press (release after more than 1.5 s): nothing
        c.bus.feed("msg 129 2 4 00 00 00 00");
        c.bus.feed("msg 113 11 4 0a 01 00 00");
        c.tick();
        c.app_down = Some(Instant::now() - APP_SHORT - Duration::from_millis(100));
        c.bus.feed("msg 113 11 4 0a 00 00 00");
        c.tick();
        assert_eq!(lines.lock().unwrap().len(), start + 4, "long press");
        // a cable device: nothing
        c.bus.feed("msg 200 1 5 00 01 01 18 00");
        app(&mut c);
        assert_eq!(lines.lock().unwrap().len(), start + 4, "cable");
        c.end();
        // yielded or after the end: nothing
        let (mut c, lines, root2) = control("appkeyyield", true, false);
        c.begin().unwrap();
        let n = lines.lock().unwrap().len();
        c.bus.feed("msg 129 2 4 00 00 00 00");
        c.yield_to_wired();
        app(&mut c);
        assert_eq!(lines.lock().unwrap().len(), n, "yielded");
        c.end();
        c.bus.feed("msg 129 2 4 00 00 00 00");
        app(&mut c);
        assert_eq!(lines.lock().unwrap().len(), n, "after the end");
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&root2);
    }

    #[test]
    fn no_name_after_cable_or_yield() {
        // cable add, then connect_mgr's name of the cable iPhone: nothing
        let (mut c, lines, root) = control("namecable", true, false);
        c.begin().unwrap();
        c.bus.feed("msg 200 1 5 00 01 01 18 00");
        c.bus.feed(&format!("msg 201 3 20 69 50 68 6f 6e 65{}", " 00".repeat(14)));
        c.tick();
        c.end();
        assert_eq!(lines.lock().unwrap().len(), 5, "start only: no name, no end messages {:?}", lines.lock().unwrap());
        // yielded to a wired session: nothing
        let (mut c, lines, root2) = control("nameyield", true, false);
        c.begin().unwrap();
        c.yield_to_wired();
        c.bus.feed(&format!("msg 201 3 20 69 50 68 6f 6e 65{}", " 00".repeat(14)));
        c.tick();
        c.end();
        assert_eq!(lines.lock().unwrap().len(), 5);
        // after the end: nothing
        let n = lines.lock().unwrap().len();
        c.bus.feed(&format!("msg 201 3 20 69 50 68 6f 6e 65{}", " 00".repeat(14)));
        c.tick();
        assert_eq!(lines.lock().unwrap().len(), n);
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&root2);
    }
}
