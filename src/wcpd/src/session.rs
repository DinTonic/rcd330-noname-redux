//! Transport-independent iAP2 accessory session: link framing, acknowledgement, retransmission and
//! the wireless CarPlay message flow. The same code runs over RFCOMM, the AirPlay iAP FIFOs and tests. Based on mofman's wcp (https://github.com/mofman/vw-rcd330-desay-b-version-air, GPL-3.0); modified for the RCD 330 Noname.
use crate::proto::{self, AirPlayInfo, Ap, Extra};
use crate::{calls, nowplaying, routeinfo};
use carplay_iap2_core::link::{self, Link};
use carplay_iap2_core::message::{group_one, parse_rejected_param_ids};
use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const CONTROL_SESSION: u8 = 1;
const RETRY_AFTER: Duration = Duration::from_secs(1);
const MAX_RETRIES: u32 = 20;
const HANDSHAKE_LIMIT: Duration = Duration::from_secs(120);
const MAX_WIFI_BEFORE_TRANSPORT: u32 = 5;
const MAX_WIFI_AFTER_TRANSPORT: u32 = 2;
/// Link settings inside AirPlay with guidance: no acknowledgements or resends, the connection below is reliable.
const TUNNEL_SYN: [u8; 16] = [1, 4, 0x10, 0, 0, 0, 0, 0, 0, 0, 1, 0, 2, 2, 1, 2];
/// Place of the most resends in the link settings; 0 = no acknowledgements.
const SYN_RESENDS: usize = 8;

pub trait Transport {
    /// `Ok(None)` means nothing arrived within `ms`; `Ok(Some(0))` means the peer closed.
    fn recv(&mut self, buf: &mut [u8], ms: i32) -> io::Result<Option<usize>>;
    fn send(&mut self, data: &[u8]) -> io::Result<()>;
}

pub struct FdTransport {
    pub r: File,
    pub w: File,
}

impl Transport for FdTransport {
    fn recv(&mut self, buf: &mut [u8], ms: i32) -> io::Result<Option<usize>> {
        let mut p = libc::pollfd { fd: self.r.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        let n = unsafe { libc::poll(&mut p, 1, ms) };
        if n < 0 {
            let e = io::Error::last_os_error();
            return if e.kind() == io::ErrorKind::Interrupted { Ok(None) } else { Err(e) };
        }
        if n == 0 {
            return Ok(None);
        }
        match self.r.read(buf) {
            Ok(n) => Ok(Some(n)),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(e),
        }
    }
    fn send(&mut self, data: &[u8]) -> io::Result<()> {
        self.w.write_all(data)
    }
}

pub trait Platform {
    fn certificate(&mut self) -> Result<Vec<u8>, String>;
    fn sign(&mut self, challenge: &[u8]) -> Result<Vec<u8>, String>;
    fn start_airplay(&mut self) -> Result<AirPlayInfo, String>;
}

pub struct Config {
    pub name: String,
    pub bt_mac: [u8; 6],
    pub ap: Ap,
    /// wcpd starts together with the access point (Bluetooth first, ~3 s sooner). Until this returns the
    /// access point's settings (its real channel, the addresses wlan0 has by then), the Wi-Fi details (0x5703) and
    /// the CarPlay start (0x4301) are held back; None = `ap` as it is (no waiting).
    pub ap_ready: Option<Box<dyn Fn() -> Option<Ap> + Send + Sync>>,
}

/// How long the Wi-Fi details wait for the access point before they go out as configured.
pub const AP_WAIT: Duration = Duration::from_secs(20);

/// Asking for turn directions (only with the card's test switch).
struct Ask {
    /// in the last identification sent
    offered: Extra,
    /// the most the iPhone has not refused
    allowed: Extra,
    got: bool,
    music: More,
    calls: More,
    asked: u32,
    last: Option<Instant>,
    /// the first request's packet, until the iPhone acknowledges it
    seq: Option<u8>,
}

/// Asking for what the iPhone plays, and for its calls.
#[derive(Default)]
struct More {
    got: bool,
    asked: u32,
    last: Option<Instant>,
}

impl Default for Ask {
    fn default() -> Ask {
        Ask { offered: Extra::None, allowed: Extra::Calls, got: false, music: More::default(), calls: More::default(), asked: 0, last: None, seq: None }
    }
}

/// Until the next request: 2 s for the first five, then 30 s (until the first answer).
fn ask_gap(asked: u32) -> Duration {
    Duration::from_secs(match asked { 0 => 1, 1..=4 => 2, _ => 30 })
}

struct Pending {
    seq: u8,
    pkt: Vec<u8>,
    sent: Instant,
    tries: u32,
}

pub struct Session<'a, T: Transport, P: Platform> {
    t: &'a mut T,
    p: &'a mut P,
    cfg: &'a Config,
    link: Link,
    rx: Vec<u8>,
    pending: VecDeque<Pending>,
    last_seq: Option<u8>,
    identified: bool,
    retried_id: bool,
    transport_seen: bool,
    wifi_before: u32,
    wifi_after: u32,
    tunnel: bool,
    /// None: turn directions are not asked for.
    ask: Option<Ask>,
    auth_started: bool,
    auth_ok: bool,
    /// Parameters the iPhone rejected together with the guidance ones.
    excluded: Vec<u16>,
    /// The link runs without acknowledgements.
    no_ack: bool,
    /// The access point settings in use (None until `cfg.ap_ready` says it is up).
    ap: Option<Ap>,
    /// Requests held until the access point is up (REQ_WIFI / TRANSPORT_ID / CP_AVAILABLE), and since when.
    held: Vec<u16>,
    held_since: Option<Instant>,
    /// True once CarPlayStartSession has been sent.
    pub carplay_started: bool,
    pub log: Box<dyn FnMut(&str) + 'a>,
}

/// True when `seq` is at or before `ack` in the 8-bit sequence space.
fn acked(seq: u8, ack: u8) -> bool {
    ack.wrapping_sub(seq) < 128
}

/// Take the next complete, header-valid packet out of a byte stream, resynchronising on garbage.
pub fn next_frame(rx: &mut Vec<u8>) -> Option<Vec<u8>> {
    loop {
        match rx.windows(2).position(|w| w == [link::SOP1, link::SOP2]) {
            Some(p) => {
                rx.drain(..p);
            }
            None => {
                let keep = usize::from(rx.last() == Some(&link::SOP1));
                let drop = rx.len() - keep;
                rx.drain(..drop);
                return None;
            }
        }
        if rx.len() < 9 {
            return None;
        }
        let n = usize::from(u16::from_be_bytes([rx[2], rx[3]]));
        if link::cks(&rx[..8]) != rx[8] || n < 9 {
            rx.drain(..1);
            continue;
        }
        if rx.len() < n {
            return None;
        }
        return Some(rx.drain(..n).collect());
    }
}

impl<'a, T: Transport, P: Platform> Session<'a, T, P> {
    pub fn new(t: &'a mut T, p: &'a mut P, cfg: &'a Config) -> Self {
        Session {
            t, p, cfg,
            link: Link::new(),
            rx: Vec::new(),
            pending: VecDeque::new(),
            last_seq: None,
            identified: false,
            retried_id: false,
            transport_seen: false,
            wifi_before: 0,
            wifi_after: 0,
            tunnel: false,
            ask: None,
            auth_started: false,
            auth_ok: false,
            excluded: Vec::new(),
            no_ack: false,
            ap: if cfg.ap_ready.is_none() { Some(cfg.ap.clone()) } else { None },
            held: Vec::new(),
            held_since: None,
            carplay_started: false,
            log: Box::new(|m| println!("[iap2] {m}")),
        }
    }

    /// The second iAP2 session, carried inside AirPlay. It must not start CarPlay again.
    pub fn in_airplay_tunnel(mut self) -> Self {
        self.tunnel = true;
        self
    }

    /// Asks for turn directions too (routeinfo.rs).
    pub fn with_guidance(mut self) -> Self {
        self.ask = Some(Ask::default());
        self
    }

    /// The guidance test's own link inside AirPlay (translate/iapchan.rs).
    fn channel(&self) -> bool {
        self.tunnel && self.ask.is_some()
    }

    fn note(&mut self, m: &str) {
        (self.log)(m);
    }

    fn track(&mut self, pkt: Vec<u8>) -> io::Result<()> {
        self.t.send(&pkt)?;
        if self.no_ack {
            return Ok(());
        }
        self.pending.push_back(Pending { seq: pkt[5], pkt, sent: Instant::now(), tries: 0 });
        Ok(())
    }

    fn send_msg(&mut self, id: u16, body: &[u8]) -> io::Result<()> {
        let pkt = self.link.build_msg(CONTROL_SESSION, id, body);
        self.note(&format!("tx 0x{id:04X} ({} bytes)", body.len()));
        self.track(pkt)
    }

    fn identify(&mut self, extra: Extra, exclude: &[u16]) -> io::Result<()> {
        let n = crate::carname::session_or(&self.cfg.name);
        crate::carname::sent(crate::carname::Out::Iap2, &n);
        if let Some(a) = &mut self.ask {
            a.offered = extra;
        }
        let b = proto::identification_with(extra, &n, self.cfg.bt_mac, exclude);
        self.send_msg(proto::ID_INFO, &b)
    }

    /// The identification with more in it was rejected: again without the calls, then without the music, then without
    /// the directions, and the test stops itself.
    fn extra_rejected(&mut self, rejected: Vec<u16>) -> io::Result<()> {
        if let Some(a) = self.ask.as_mut().filter(|a| a.offered > Extra::Guidance) {
            let with = a.offered;
            let less = if with == Extra::Calls { Extra::Music } else { Extra::Guidance };
            a.allowed = less;
            self.stage(&format!("identification with {with:?} rejected ({rejected:?}): again with {less:?}"));
            let ex = self.excluded.clone();
            return self.identify(less, &ex);
        }
        self.note(&format!("identification with guidance rejected ({rejected:?}): again without it"));
        routeinfo::give_up(&format!("the iPhone rejected the identification with guidance, parameters {rejected:?}"));
        self.excluded = rejected.into_iter().filter(|p| !proto::GUIDANCE_PARAMS.contains(p)).collect();
        if let Some(a) = &mut self.ask {
            a.allowed = Extra::None;
        }
        let ex = self.excluded.clone();
        self.identify(Extra::None, &ex)
    }

    /// 0x5200 when it is due: after identification and authentication, over Bluetooth also after the CarPlay start.
    fn ask_guidance(&mut self) -> io::Result<()> {
        let ready = self.identified && (self.auth_ok || self.tunnel && !self.auth_started) && (self.tunnel || self.carplay_started);
        let Some(a) = self.ask.as_mut().filter(|a| ready && a.offered >= Extra::Guidance && !a.got) else { return Ok(()) };
        if a.last.get_or_insert_with(Instant::now).elapsed() < ask_gap(a.asked) {
            return Ok(());
        }
        a.last = Some(Instant::now());
        a.asked += 1;
        // not resent like the others: a request the iPhone ignores must not end the link
        let pkt = self.link.build_msg(CONTROL_SESSION, routeinfo::START, &proto::start_guidance());
        if a.asked == 1 {
            a.seq = Some(pkt[5]);
        }
        routeinfo::note(&format!("0x5200 sent (no. {})", a.asked));
        self.t.send(&pkt)
    }

    /// 0x5000 and 0x4154, only once the directions were asked for.
    fn ask_more(&mut self) -> io::Result<()> {
        let Some(a) = self.ask.as_mut().filter(|a| a.asked > 0 || a.got) else { return Ok(()) };
        let mut due = Vec::new();
        for (from, m, id, body) in [
            (Extra::Music, &mut a.music, nowplaying::START, proto::start_playing()),
            (Extra::Calls, &mut a.calls, calls::START, proto::start_calls()),
        ] {
            if a.offered < from || m.got || m.last.get_or_insert_with(Instant::now).elapsed() < ask_gap(m.asked) {
                continue;
            }
            m.last = Some(Instant::now());
            m.asked += 1;
            due.push((id, body, m.asked));
        }
        for (id, body, n) in due {
            let pkt = self.link.build_msg(CONTROL_SESSION, id, &body);
            if n <= 5 {
                routeinfo::note(&format!("0x{id:04X} sent (no. {n})"));
            }
            self.t.send(&pkt)?;
        }
        Ok(())
    }

    /// True once the access point's settings are known; the first time, they are logged.
    fn ap_up(&mut self) -> bool {
        if self.ap.is_some() {
            return true;
        }
        match self.cfg.ap_ready.as_ref().and_then(|f| f()) {
            Some(a) => {
                self.note(&format!("access point up: channel {}, {} address(es); held requests go out now", a.channel, a.ips.len()));
                self.ap = Some(a);
                if self.identified {
                    // The early start waited for the access point (see ID_ACCEPTED)
                    crate::translate::prestart("access point up after the Bluetooth handshake");
                }
                true
            }
            None => false,
        }
    }

    /// A request that needs the access point: answered now, or held until it is up (at most AP_WAIT).
    fn needs_ap(&mut self, id: u16) -> io::Result<()> {
        if self.ap_up() {
            return self.answer(id);
        }
        if self.held.is_empty() {
            self.note(&format!("0x{id:04X} held: the access point is not up yet (waiting up to {} s)", AP_WAIT.as_secs()));
            self.held_since = Some(Instant::now());
        }
        if !self.held.contains(&id) {
            self.held.push(id);
        }
        Ok(())
    }

    fn answer(&mut self, id: u16) -> io::Result<()> {
        match id {
            proto::CP_AVAILABLE => match self.p.start_airplay() {
                Ok(info) => {
                    let ap = self.ap.clone().unwrap_or_else(|| self.cfg.ap.clone());
                    let b = proto::start_session(&ap, &info);
                    crate::carname::sent(crate::carname::Out::Ssid, &ap.ssid);
                    self.send_msg(proto::CP_START, &b)?;
                    self.carplay_started = true;
                    // The safety net's clock starts when the Wi-Fi details and the CarPlay start went out
                    if !self.tunnel {
                        crate::netwatch::details_sent();
                    }
                }
                Err(e) => self.note(&format!("cannot start AirPlay: {e}")),
            },
            _ => self.send_wifi()?,
        }
        Ok(())
    }

    /// Held requests, once the access point is up (or AP_WAIT passed: then as configured).
    fn release_held(&mut self) -> io::Result<()> {
        if self.held.is_empty() {
            return Ok(());
        }
        if !self.ap_up() {
            if self.held_since.map_or(false, |t| t.elapsed() < AP_WAIT) {
                return Ok(());
            }
            self.note(&format!("the access point is still not up after {} s: the held requests go out with the configured settings", AP_WAIT.as_secs()));
            self.ap = Some(self.cfg.ap.clone());
        }
        let ids: Vec<u16> = std::mem::take(&mut self.held);
        if let Some(t) = self.held_since.take() {
            self.note(&format!("held {} request(s) for {} ms", ids.len(), t.elapsed().as_millis()));
        }
        for id in ids {
            self.answer(id)?;
        }
        Ok(())
    }

    fn send_wifi(&mut self) -> io::Result<()> {
        let (count, max) = if self.transport_seen {
            (&mut self.wifi_after, MAX_WIFI_AFTER_TRANSPORT)
        } else {
            (&mut self.wifi_before, MAX_WIFI_BEFORE_TRANSPORT)
        };
        if *count >= max {
            self.note("Wi-Fi configuration send limit reached");
            return Ok(());
        }
        *count += 1;
        let ap = self.ap.clone().unwrap_or_else(|| self.cfg.ap.clone());
        let body = proto::wifi_config(&ap);
        crate::carname::sent(crate::carname::Out::Ssid, &ap.ssid);
        self.send_msg(proto::WIFI_CONFIG, &body)
    }

    fn handle(&mut self, id: u16, body: &[u8]) -> io::Result<bool> {
        if let (Some(a), true) = (&mut self.ask, routeinfo::is_guidance(id)) {
            if !std::mem::replace(&mut a.got, true) {
                routeinfo::note(&format!("first guidance message: 0x{id:04X}, after {} requests", a.asked));
            }
            self.identified = true; // the iPhone may go on from an earlier session without asking again
            routeinfo::message(id, body);
            return Ok(true);
        }
        if let (Some(a), nowplaying::UPDATE) = (&mut self.ask, id) {
            if !std::mem::replace(&mut a.music.got, true) {
                routeinfo::note(&format!("first 0x5001, after {} requests", a.music.asked));
            }
            self.identified = true;
            nowplaying::message(body);
            return Ok(true);
        }
        if let (Some(a), calls::UPDATE) = (&mut self.ask, id) {
            if !std::mem::replace(&mut a.calls.got, true) {
                routeinfo::note(&format!("first 0x4155, after {} requests", a.calls.asked));
            }
            calls::message(body);
            return Ok(true);
        }
        self.note(&format!("rx 0x{id:04X} ({} bytes)", body.len()));
        // The phone's wireless CarPlay status messages: on the radio, runs where 0x4300 never came
        // ("Could not connect") and the one where it did differed only in these, so keep their contents.
        if matches!(id, proto::CP_AVAILABLE | proto::WIRELESS_UPDATE | proto::TRANSPORT_ID) && !self.channel() {
            self.note(&format!("  body {}", crate::control::hex(body)));
        }
        match id {
            proto::REQ_CERT => {
                self.auth_started = true;
                match self.p.certificate() {
                    Ok(c) => self.send_msg(proto::CERT, &group_one(0, &c))?,
                    Err(e) => {
                        self.note(&format!("certificate failed: {e}"));
                        return Ok(false);
                    }
                }
            }
            proto::REQ_SIGN => {
                let challenge = proto::find_param(body, 0).unwrap_or(&[]).to_vec();
                match self.p.sign(&challenge) {
                    Ok(s) => self.send_msg(proto::SIGN, &group_one(0, &s))?,
                    Err(e) => {
                        self.note(&format!("signature failed: {e}"));
                        return Ok(false);
                    }
                }
            }
            proto::AUTH_OK => {
                self.auth_ok = true;
                self.note("authentication accepted");
                self.stage("authenticated");
            }
            proto::AUTH_FAILED => {
                self.note("authentication rejected by phone");
                return Ok(false);
            }
            proto::START_ID => {
                // A new connection: it takes a changed car name now, unless an AirPlay session still runs
                if crate::translate::active_session().is_none() { crate::carname::latch("an iPhone starts iAP2"); }
                let extra = self.ask.as_ref().map_or(Extra::None, |a| a.allowed);
                let ex = self.excluded.clone();
                self.identify(extra, &ex)?;
            }
            proto::ID_ACCEPTED => {
                self.identified = true;
                self.note("identification accepted");
                let with = self.ask.as_ref().map_or(Extra::None, |a| a.offered);
                self.stage(&format!("identified, with {with:?}"));
                if self.channel() {
                    return Ok(true); // CarPlay runs already
                }
                // The radio shows its CarPlay page from here, not only once the iPhone's AirPlay session is there;
                // only with the access point up (else from when it is, `ap_up`): carplay_App gives a start up 12 s
                // after the HMI's request, too soon for an iPhone that still waits for the access point
                if self.ap_up() {
                    crate::translate::prestart("iAP2 identification accepted");
                } else {
                    self.note("early start waits for the access point");
                }
                // Start the receiver now so its Bonjour details are ready for 0x4301.
                if !self.tunnel {
                    if let Err(e) = self.p.start_airplay() {
                        self.note(&format!("AirPlay not ready yet: {e}"));
                    }
                }
            }
            proto::ID_REJECTED if self.ask.as_ref().is_some_and(|a| a.offered > Extra::None) => self.extra_rejected(parse_rejected_param_ids(body))?,
            proto::ID_REJECTED => {
                if self.retried_id {
                    self.note("identification rejected twice");
                    return Ok(false);
                }
                self.retried_id = true;
                let mut ex = parse_rejected_param_ids(body);
                self.note(&format!("identification rejected, removing {ex:?}"));
                ex.extend(&self.excluded);
                self.identify(Extra::None, &ex)?;
            }
            proto::CP_AVAILABLE if self.tunnel => {}
            // CarPlay runs already: the access point's password stays here
            proto::REQ_WIFI | proto::TRANSPORT_ID if self.channel() => {}
            proto::CP_AVAILABLE => self.needs_ap(proto::CP_AVAILABLE)?,
            proto::REQ_WIFI => self.needs_ap(proto::REQ_WIFI)?,
            proto::TRANSPORT_ID => {
                self.transport_seen = true;
                self.needs_ap(proto::TRANSPORT_ID)?;
            }
            _ => {}
        }
        Ok(true)
    }

    fn on_frame(&mut self, f: &[u8]) -> io::Result<bool> {
        let Some(r) = self.link.parse(f) else {
            self.note("dropped packet with a bad checksum");
            return Ok(true);
        };
        if r.ctl & link::CTL_ACK != 0 {
            self.pending.retain(|p| !acked(p.seq, r.ack));
            if let Some(a) = self.ask.as_mut().filter(|a| a.seq.is_some_and(|s| acked(s, r.ack))) {
                a.seq = None;
                routeinfo::note("0x5200 acknowledged by the iPhone's link");
            }
        }
        if r.is_syn_ack() {
            self.note("link up");
            if self.ask.is_some() {
                self.no_ack = self.tunnel && r.payload.get(SYN_RESENDS) == Some(&0);
                self.stage(if self.no_ack { "link up, no acknowledgements" } else { "link up" });
            }
            let a = self.link.build_ack();
            self.t.send(&a)?;
            return Ok(true);
        }
        if r.payload.is_empty() {
            return Ok(true);
        }
        if !self.no_ack {
            let a = self.link.build_ack();
            self.t.send(&a)?;
        }
        if self.last_seq == Some(r.seq) {
            return Ok(true); // retransmission of a packet already handled
        }
        self.last_seq = Some(r.seq);
        if r.sess != CONTROL_SESSION {
            return Ok(true);
        }
        let Some(id) = link::parse_msg_id(&r.payload) else { return Ok(true) };
        // A 6-byte control payload passes parse_msg_id but has no body: [6..5] would panic
        // (panic = abort: wcpd gone mid-session)
        if r.payload.len() < 7 { return Ok(true); }
        let end = r.payload.len() - 1; // Rx.payload keeps its trailing checksum byte
        let body = r.payload[6..end].to_vec();
        self.handle(id, &body)
    }

    fn retransmit(&mut self) -> io::Result<bool> {
        let Some(p) = self.pending.front_mut() else { return Ok(true) };
        if p.sent.elapsed() < RETRY_AFTER {
            return Ok(true);
        }
        p.tries += 1;
        if p.tries > MAX_RETRIES {
            return Ok(false);
        }
        p.sent = Instant::now();
        let pkt = p.pkt.clone();
        self.t.send(&pkt)?;
        Ok(true)
    }

    /// A step of the guidance test, for its log.
    fn stage(&self, m: &str) {
        if self.ask.is_some() {
            routeinfo::note(m);
        }
    }

    pub fn run(&mut self, stop: &AtomicBool) -> io::Result<()> {
        let r = self.run_link(stop);
        if let Some(a) = &self.ask {
            routeinfo::ended(a.asked);
            nowplaying::ended();
            calls::ended();
        }
        r
    }

    fn run_link(&mut self, stop: &AtomicBool) -> io::Result<()> {
        self.t.send(&link::DETECT)?;
        if self.tunnel {
            // The stock bridge forwards each FIFO read as one AirPlay message; keep packets apart.
            std::thread::sleep(Duration::from_millis(50));
        }
        let syn = self.link.build_syn(if self.channel() { &TUNNEL_SYN } else { &link::SYN_PARAMS });
        self.track(syn)?;
        let started = Instant::now();
        let mut buf = [0u8; 8192];
        while !stop.load(Ordering::Relaxed) {
            if !self.identified && started.elapsed() > HANDSHAKE_LIMIT {
                self.note("handshake timed out");
                return Ok(());
            }
            // Every 100 ms while requests wait for the access point, so they leave sooner once it is up
            let wait = if self.held_since.is_some() { 100 } else { 250 };
            match self.t.recv(&mut buf, wait)? {
                Some(0) => {
                    self.note("peer closed");
                    return Ok(());
                }
                Some(n) => self.rx.extend_from_slice(&buf[..n]),
                None => {}
            }
            while let Some(f) = next_frame(&mut self.rx) {
                if !self.on_frame(&f)? {
                    return Ok(());
                }
            }
            if !self.retransmit()? {
                self.note("peer stopped acknowledging");
                return Ok(());
            }
            self.release_held()?;
            self.ask_guidance()?;
            self.ask_more()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::*;
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;

    struct Fake;
    impl Platform for Fake {
        fn certificate(&mut self) -> Result<Vec<u8>, String> { Ok(vec![0xCE; 900]) }
        fn sign(&mut self, c: &[u8]) -> Result<Vec<u8>, String> {
            assert_eq!(c.len(), 20);
            Ok(vec![0x51; 128])
        }
        fn start_airplay(&mut self) -> Result<AirPlayInfo, String> {
            Ok(AirPlayInfo { port: 7000, device_id: "AA:BB".into(), public_key: "ab".into(), source_version: "280.33.11".into() })
        }
    }

    fn file(s: UnixStream) -> File { File::from(OwnedFd::from(s)) }

    struct Phone { s: UnixStream, l: Link, rx: Vec<u8> }
    impl Phone {
        fn frame(&mut self) -> Vec<u8> {
            let mut b = [0u8; 4096];
            loop {
                if let Some(f) = next_frame(&mut self.rx) { return f; }
                let n = self.s.read(&mut b).unwrap();
                assert!(n > 0, "accessory closed");
                self.rx.extend_from_slice(&b[..n]);
            }
        }
        /// Next control message, skipping bare acknowledgements.
        fn msg(&mut self) -> (u16, Vec<u8>) {
            loop {
                let f = self.frame();
                let r = self.l.parse(&f).expect("valid packet");
                if r.payload.is_empty() { continue; }
                let a = self.l.build_ack();
                self.s.write_all(&a).unwrap();
                let id = link::parse_msg_id(&r.payload).unwrap();
                return (id, r.payload[6..r.payload.len() - 1].to_vec());
            }
        }
        fn send(&mut self, id: u16, body: &[u8]) {
            let p = self.l.build_msg(1, id, body);
            self.s.write_all(&p).unwrap();
        }
    }

    #[test]
    fn frames_survive_splitting_and_noise() {
        let mut l = Link::new();
        let p = l.build_msg(1, 0x1234, b"abc");
        let mut rx = vec![0xFF, 0x55, 0x02, 0x00, 0xEE, 0x10, 0x00];
        rx.extend_from_slice(&p[..5]);
        assert!(next_frame(&mut rx).is_none());
        rx.extend_from_slice(&p[5..]);
        assert_eq!(next_frame(&mut rx).unwrap(), p);
        assert!(rx.is_empty());
    }

    #[test]
    fn fifo_style_transport_carries_bytes() {
        let (a, b) = UnixStream::pair().unwrap();
        let mut t = FdTransport { r: file(a.try_clone().unwrap()), w: file(a) };
        let mut peer = b;
        assert!(t.recv(&mut [0u8; 8], 10).unwrap().is_none());
        peer.write_all(b"iap").unwrap();
        let mut buf = [0u8; 8];
        assert_eq!(t.recv(&mut buf, 1000).unwrap(), Some(3));
        t.send(b"ok").unwrap();
        let mut r = [0u8; 2];
        peer.read_exact(&mut r).unwrap();
        assert_eq!(&r, b"ok");
    }

    #[test]
    fn sequence_comparison_wraps() {
        assert!(acked(255, 1));
        assert!(!acked(2, 1));
    }

    /// With `ap_ready`, the Wi-Fi details wait until the access point is up and carry its real channel.
    #[test]
    fn wifi_details_wait_for_the_access_point() {
        use std::sync::Arc;
        let (a, b) = UnixStream::pair().unwrap();
        let up = Arc::new(AtomicBool::new(false));
        let up2 = up.clone();
        let cfg = Config {
            name: "Car".into(),
            bt_mac: [1, 2, 3, 4, 5, 6],
            ap: Ap { ssid: "S".into(), psk: "password".into(), channel: 36, ips: vec!["192.168.43.1".into()] },
            ap_ready: Some(Box::new(move || up2.load(Ordering::SeqCst).then(|| Ap {
                ssid: "S".into(), psk: "password".into(), channel: 6, ips: vec!["fe80::1".into(), "192.168.43.1".into()],
            }))),
        };
        let t = std::thread::spawn(move || {
            let mut x = FdTransport { r: file(a.try_clone().unwrap()), w: file(a) };
            let stop = AtomicBool::new(false);
            let mut p = Fake;
            Session::new(&mut x, &mut p, &cfg).run(&stop).unwrap();
        });
        b.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let mut ph = Phone { s: b, l: Link::new(), rx: Vec::new() };
        let syn = ph.frame();
        ph.l.peer_seq = syn[5];
        let mut h = vec![link::SOP1, link::SOP2, 0, 9, 0xC0, 0x40, syn[5], 0];
        h.push(link::cks(&h));
        ph.l.my_seq = 0x41;
        ph.s.write_all(&h).unwrap();
        ph.send(REQ_CERT, &[]);
        assert_eq!(ph.msg().0, CERT);
        ph.send(REQ_SIGN, &group_one(0, &[7; 20]));
        assert_eq!(ph.msg().0, SIGN);
        ph.send(AUTH_OK, &[]);
        ph.send(START_ID, &[]);
        assert_eq!(ph.msg().0, ID_INFO);
        ph.send(ID_ACCEPTED, &[]);
        let asked = std::time::Instant::now();
        ph.send(REQ_WIFI, &[]);
        ph.send(CP_AVAILABLE, &[]);
        let up3 = up.clone();
        std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(700)); up3.store(true, Ordering::SeqCst); });
        let (id, body) = ph.msg();
        assert_eq!(id, WIFI_CONFIG);
        assert!(asked.elapsed() >= Duration::from_millis(600), "sent before the access point was up");
        assert_eq!(find_param(&body, 4).unwrap(), &[6]);
        assert_eq!(ph.msg().0, CP_START);
        drop(ph);
        t.join().unwrap();
    }

    fn cfg() -> std::sync::Arc<Config> {
        std::sync::Arc::new(Config {
            name: "Car".into(),
            bt_mac: [1, 2, 3, 4, 5, 6],
            ap: Ap { ssid: "S".into(), psk: "password".into(), channel: 36, ips: vec!["192.168.43.1".into()] },
            ap_ready: None,
        })
    }

    /// One accessory session on a socket pair, the phone side authenticated up to (not including) START_ID.
    fn connect(cfg: std::sync::Arc<Config>) -> (Phone, std::thread::JoinHandle<()>, std::sync::Arc<AtomicBool>) {
        connect_as(cfg, false)
    }

    fn connect_as(cfg: std::sync::Arc<Config>, guidance: bool) -> (Phone, std::thread::JoinHandle<()>, std::sync::Arc<AtomicBool>) {
        let (a, b) = UnixStream::pair().unwrap();
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        let t = std::thread::spawn(move || {
            let mut x = FdTransport { r: file(a.try_clone().unwrap()), w: file(a) };
            let mut p = Fake;
            let s = Session::new(&mut x, &mut p, &cfg);
            (if guidance { s.with_guidance() } else { s }).run(&stop2).unwrap();
        });
        b.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let mut ph = Phone { s: b, l: Link::new(), rx: Vec::new() };
        let syn = ph.frame();
        ph.l.peer_seq = syn[5];
        let mut h = vec![link::SOP1, link::SOP2, 0, 9, 0xC0, 0x40, syn[5], 0];
        h.push(link::cks(&h));
        ph.l.my_seq = 0x41;
        ph.s.write_all(&h).unwrap();
        ph.send(REQ_CERT, &[]);
        assert_eq!(ph.msg().0, CERT);
        ph.send(REQ_SIGN, &group_one(0, &[7; 20]));
        assert_eq!(ph.msg().0, SIGN);
        ph.send(AUTH_OK, &[]);
        (ph, t, stop)
    }

    /// With the test switch: guidance in the identification, 0x5200 after the CarPlay start, and a rejection falls back
    /// to the identification without it.
    #[test]
    fn guidance_is_asked_for_over_bluetooth() {
        let _one = routeinfo::TEST.lock().unwrap_or_else(|e| e.into_inner());
        let (mut ph, t, stop) = connect_as(cfg(), true);
        ph.send(START_ID, &[]);
        let (id, with) = ph.msg();
        assert_eq!((id, &with), (ID_INFO, &identification_with(Extra::Calls, &cfg().name, cfg().bt_mac, &[])));
        ph.send(ID_ACCEPTED, &[]);
        ph.send(CP_AVAILABLE, &[]);
        assert_eq!(ph.msg().0, CP_START);
        assert_eq!(ph.msg(), (routeinfo::START, start_guidance()));
        assert_eq!(ph.msg(), (nowplaying::START, start_playing()));
        assert_eq!(ph.msg(), (calls::START, start_calls()));
        stop.store(true, Ordering::Relaxed);
        t.join().unwrap();

        let (mut ph, t, stop) = connect_as(cfg(), true);
        ph.send(START_ID, &[]);
        assert_eq!(ph.msg().0, ID_INFO);
        ph.send(ID_REJECTED, &[0, 4, 0, 6, 0, 4, 0, 7]);
        assert_eq!(ph.msg(), (ID_INFO, identification_with(Extra::Music, &cfg().name, cfg().bt_mac, &[])), "the song survives");
        ph.send(ID_REJECTED, &[0, 4, 0, 6, 0, 4, 0, 7]);
        assert_eq!(ph.msg(), (ID_INFO, identification_with(Extra::Guidance, &cfg().name, cfg().bt_mac, &[])), "the directions survive");
        ph.send(ID_REJECTED, &[0, 4, 0, 30]);
        assert_eq!(ph.msg(), (ID_INFO, identification(&cfg().name, cfg().bt_mac, &[])), "the plain one, whole");
        ph.send(ID_REJECTED, &[0, 4, 0, 24]);
        assert_eq!(ph.msg(), (ID_INFO, identification(&cfg().name, cfg().bt_mac, &[24])), "the stock retry is still there");
        stop.store(true, Ordering::Relaxed);
        t.join().unwrap();
    }

    /// A control payload of only 6 bytes (header, no body; the checksum byte counted): ignored,
    /// no panic, the session goes on
    #[test]
    fn a_six_byte_control_payload_is_ignored() {
        let (mut ph, t, _stop) = connect(cfg());
        let p = ph.l.build_raw(1, &[0x40, 0x40, 0x00, 0x06, 0x1D]);
        ph.s.write_all(&p).unwrap();
        let p = ph.l.build_raw(1, &[0x40, 0x40]);
        ph.s.write_all(&p).unwrap();
        ph.send(START_ID, &[]);
        assert_eq!(ph.msg().0, ID_INFO);
        ph.send(ID_ACCEPTED, &[]);
        ph.send(CP_AVAILABLE, &[]);
        assert_eq!(ph.msg().0, CP_START);
        drop(ph);
        t.join().unwrap();
    }

    /// Rejection handling: one retry without the rejected parameters, a second rejection ends the link.
    #[test]
    fn rejected_identification_is_sent_once_more_without_the_parameters() {
        let (mut ph, t, _stop) = connect(cfg());
        ph.send(START_ID, &[]);
        assert_eq!(ph.msg(), (ID_INFO, identification("Car", [1, 2, 3, 4, 5, 6], &[])));
        ph.send(ID_REJECTED, &[0, 4, 0, 20]);
        assert_eq!(ph.msg(), (ID_INFO, identification("Car", [1, 2, 3, 4, 5, 6], &[20])));
        ph.send(ID_ACCEPTED, &[]);
        ph.send(CP_AVAILABLE, &[]);
        assert_eq!(ph.msg().0, CP_START);
        drop(ph);
        t.join().unwrap();
        // a second rejection: the link ends (nothing more is sent)
        let (mut ph, t, _stop) = connect(cfg());
        ph.send(START_ID, &[]);
        assert_eq!(ph.msg().0, ID_INFO);
        ph.send(ID_REJECTED, &[0, 4, 0, 20]);
        assert_eq!(ph.msg().0, ID_INFO);
        ph.send(ID_REJECTED, &[0, 4, 0, 24]);
        t.join().unwrap();
        let mut b = [0u8; 64];
        ph.s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        // whatever is left is acknowledgements; then the accessory has closed
        loop {
            match ph.s.read(&mut b) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
    }

    /// No route guidance: a route guidance message from the iPhone (0x5201, 0x5202) is an unknown message
    /// as any other: acknowledged, logged by id and length, nothing sent, the session goes on.
    #[test]
    fn route_guidance_messages_are_unknown_messages() {
        let (mut ph, t, stop) = connect(cfg());
        ph.send(START_ID, &[]);
        assert_eq!(ph.msg().0, ID_INFO);
        ph.send(ID_ACCEPTED, &[]);
        ph.send(CP_AVAILABLE, &[]);
        assert_eq!(ph.msg().0, CP_START);
        ph.send(0x5201, &[0, 6, 0, 0, 0, 42]);
        ph.send(0x5202, &[0, 6, 0, 1, 0, 0]);
        ph.send(TRANSPORT_ID, &[]);
        assert_eq!(ph.msg().0, WIFI_CONFIG, "nothing in answer to them; the session goes on");
        stop.store(true, Ordering::Relaxed);
        t.join().unwrap();
    }

    #[test]
    fn full_wireless_setup_flow() {
        let (a, b) = UnixStream::pair().unwrap();
        let cfg = Config {
            name: "Car".into(),
            bt_mac: [1, 2, 3, 4, 5, 6],
            ap: Ap { ssid: "S".into(), psk: "password".into(), channel: 36, ips: vec!["192.168.43.1".into()] },
            ap_ready: None,
        };
        let t = std::thread::spawn(move || {
            let mut x = FdTransport { r: file(a.try_clone().unwrap()), w: file(a) };
            let stop = AtomicBool::new(false);
            let mut p = Fake;
            Session::new(&mut x, &mut p, &cfg).run(&stop).unwrap();
        });
        b.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let mut ph = Phone { s: b, l: Link::new(), rx: Vec::new() };
        let syn = ph.frame();
        assert_eq!(syn[4], link::CTL_SYN);
        ph.l.peer_seq = syn[5];
        let mut h = vec![link::SOP1, link::SOP2, 0, 9, 0xC0, 0x40, syn[5], 0];
        h.push(link::cks(&h));
        ph.l.my_seq = 0x41;
        ph.s.write_all(&h).unwrap();

        ph.send(REQ_CERT, &[]);
        let (id, body) = ph.msg();
        assert_eq!(id, CERT);
        assert_eq!(find_param(&body, 0).unwrap().len(), 900);
        ph.send(REQ_SIGN, &group_one(0, &[7; 20]));
        let (id, body) = ph.msg();
        assert_eq!(id, SIGN);
        assert_eq!(find_param(&body, 0).unwrap().len(), 128);
        ph.send(AUTH_OK, &[]);
        ph.send(START_ID, &[]);
        assert_eq!(ph.msg().0, ID_INFO);
        ph.send(ID_ACCEPTED, &[]);
        ph.send(REQ_WIFI, &[]);
        let (id, body) = ph.msg();
        assert_eq!(id, WIFI_CONFIG);
        assert_eq!(find_param(&body, 4).unwrap(), &[36]);
        ph.send(CP_AVAILABLE, &[]);
        let (id, body) = ph.msg();
        assert_eq!(id, CP_START);
        assert_eq!(find_param(&body, 2).unwrap(), &7000u32.to_be_bytes());
        ph.send(TRANSPORT_ID, &[]);
        assert_eq!(ph.msg().0, WIFI_CONFIG);
        drop(ph);
        t.join().unwrap();
    }
}
