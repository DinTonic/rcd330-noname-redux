//! Event channel bridge. The radio (carplayd) and the wireless receiver role are both the HTTP *client* on
//! their event connection: the iPhone connects to our eventPort, we connect to the radio's. The radio's
//! `POST /command` requests (changeModes, requestUI, ...) go to the iPhone encrypted with the Events keys;
//! the iPhone's responses come back to the radio plain. Requests the iPhone might send on this channel are
//! answered here with 200 (never seen; logged).
//!
//! The touch shortcut (touchfast.rs): touch reports the device plug-in hands us directly go out on the same
//! connection, built from carplayd's own requests; their answers stay here. Once any device is live, one request is
//! in flight at a time (ours or carplayd's), as carplayd's own sender does. Without the shortcut (off, no plug-in
//! connection, nothing live yet) the requests go out at once.
use super::keys::Framed;
use super::media::{is_timeout, Stats};
use super::plist;
use super::rtsp::Msg;
use super::touchfast::{self, Gate, Item, Owner, Tf};
use super::log;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn command(m: &Msg) -> Option<String> {
    plist::decode(&m.body).and_then(|v| v.get("type").and_then(|t| t.str().map(String::from)))
}

fn describe(m: &Msg) -> String {
    match command(m) {
        Some(t) => format!("{} type {t}", m.start),
        None => m.summary(),
    }
}

/// Touch/button reports (`hidSendReport`, one per finger movement) logged in full before only a count is kept
/// (`hid=` in the stat lines), with the iPhone's 200 answers to them.
const HID_LOGGED: u64 = 5;

/// What goes to the iPhone, in order (one writer at a time: the gate's lock is held while encrypting and writing, so
/// the Events cipher's counter and the byte stream keep the same order).
struct Out {
    gate: Mutex<Gate>,
    chan: Mutex<Framed>,
    phone_w: Mutex<TcpStream>,
    stats: Arc<Stats>,
}

impl Out {
    /// Write what the gate lets go now. false = the iPhone's side failed.
    fn pump(&self) -> bool {
        let mut g = self.gate.lock().unwrap();
        while let Some(it) = g.next(Instant::now()) {
            let wire = self.chan.lock().unwrap().encrypt(&it.plain);
            if it.hid {
                let t = super::media::ns(self.stats.start.elapsed()) + 1;
                self.stats.timing.last_touch_ns.store(t, Ordering::Relaxed);
                let _ = self.stats.timing.first_touch_ns.compare_exchange(0, t, Ordering::Relaxed, Ordering::Relaxed);
            }
            if self.phone_w.lock().unwrap().write_all(&wire).is_err() {
                return false;
            }
        }
        true
    }
    /// A reply of ours to a request the iPhone sent (never seen), outside the gate's order but under its lock.
    fn reply(&self, plain: &[u8]) {
        let _g = self.gate.lock().unwrap();
        let wire = self.chan.lock().unwrap().encrypt(plain);
        let _ = self.phone_w.lock().unwrap().write_all(&wire);
    }
}

/// Accept the iPhone's event connection, then bridge it to `radio` until the session ends.
/// `connected` goes true once the iPhone is in (RECORD waits for it).
pub fn spawn(listener: TcpListener, radio: TcpStream, ikm: Vec<u8>, connected: Arc<AtomicBool>, stats: Arc<Stats>, alive: Arc<AtomicBool>) {
    crate::thr::spawn("events", move || {
        let _ = listener.set_nonblocking(true);
        let start = Instant::now();
        let phone = loop {
            match listener.accept() {
                Ok((s, peer)) => {
                    log(&format!("events: iPhone connected from {peer}"));
                    break s;
                }
                Err(e) if is_timeout(&e) => {
                    if !alive.load(Ordering::Relaxed) || start.elapsed() > Duration::from_secs(60) {
                        log("events: the iPhone never connected to the event port");
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(e) => return log(&format!("events: accept failed: {e}")),
            }
        };
        let _ = phone.set_nonblocking(false);
        // small touch and event messages go out at once in both directions (Nagle's algorithm could hold one
        // back until the previous one is acknowledged)
        let nd = (phone.set_nodelay(true).is_ok(), radio.set_nodelay(true).is_ok());
        log(&format!("events: TCP_NODELAY iPhone side {}, radio side {}", if nd.0 { "on" } else { "FAILED" }, if nd.1 { "on" } else { "FAILED" }));
        log(&format!("events: packets to the iPhone marked {}", super::media::mark_urgent(&phone)));
        // (touch freezes of 0.3-0.9 s on the radio were retransmission timeouts on this socket) a thin
        // stream: a lost report is resent on the first duplicate ACK, and repeated losses are not doubled
        {
            let fd = phone.as_raw_fd();
            let one: libc::c_int = 1;
            let set = |name| unsafe {
                libc::setsockopt(fd, libc::IPPROTO_TCP, name, &one as *const libc::c_int as *const libc::c_void, std::mem::size_of::<libc::c_int>() as libc::socklen_t) == 0
            };
            let (lt, da) = (set(16 /* TCP_THIN_LINEAR_TIMEOUTS */), set(17 /* TCP_THIN_DUPACK */));
            log(&format!("events: thin stream on the iPhone side: linear timeouts {}, quick resend {}", if lt { "on" } else { "FAILED" }, if da { "on" } else { "FAILED" }));
        }
        let _ = phone.set_read_timeout(Some(Duration::from_millis(500)));
        let _ = radio.set_read_timeout(Some(Duration::from_millis(500)));
        connected.store(true, Ordering::Relaxed);
        stats.event_fd.store(phone.as_raw_fd(), Ordering::Relaxed); // TCP_INFO in the stat lines
        let (Ok(pw), Ok(radio_r)) = (phone.try_clone(), radio.try_clone()) else {
            return log("events: cannot duplicate the event sockets");
        };
        let out = Arc::new(Out { gate: Mutex::new(Gate::default()), chan: Mutex::new(Framed::events_car(&ikm)), phone_w: Mutex::new(pw), stats: stats.clone() });
        // HID requests not logged whose answers are still to come (their 200 answers are not logged either)
        let quiet = Arc::new(AtomicU64::new(0));
        let how = Arc::new(AtomicU64::new(0)); // the first match is described once in the log
        // an answer to one of our own touch requests that was not a plain 200 (the reader tells the sender)
        let tf_fail: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

        // radio -> iPhone (the radio's requests, and the touch shortcut's)
        {
            let (radio_r, out, alive, quiet, stats, tf_fail) = (radio_r, out.clone(), alive.clone(), quiet.clone(), stats.clone(), tf_fail.clone());
            crate::thr::spawn("events-touch", move || {
                // touch reports go out ahead of the screen and our logging when the core is busy (on the radio
                // the picture lagged the finger at 80-100 % CPU)
                log(&format!("events: touch/button thread (radio -> iPhone): {}", super::media::thread_fast(-5)));
                radio_to_phone(radio_r, &out, &alive, &quiet, &stats, &tf_fail);
            });
        }

        // iPhone -> radio (its responses)
        let mut phone_r = phone;
        let mut radio_w = radio;
        let mut raw = Vec::new();
        let mut plain = Vec::new();
        let mut tmp = [0u8; 8192];
        let mut ours_answered = 0u64;
        while alive.load(Ordering::Relaxed) {
            match phone_r.read(&mut tmp) {
                Ok(0) => {
                    log("events: the iPhone closed the event connection");
                    break;
                }
                Ok(n) => raw.extend_from_slice(&tmp[..n]),
                Err(e) if is_timeout(&e) => continue,
                Err(_) => break,
            }
            match out.chan.lock().unwrap().decrypt(&mut raw) {
                Ok(p) => plain.extend_from_slice(&p),
                Err(()) => {
                    log("events: iPhone data does NOT decrypt with the Events keys; stopping the bridge");
                    break;
                }
            }
            loop {
                match Msg::take(&mut plain) {
                    Ok(Some(m)) if m.is_response() => {
                        // exact: the front request in flight is the one answered (the iPhone answers in order)
                        let who = out.gate.lock().unwrap().answered();
                        if let Some((owner, t, hid)) = who {
                            let ns = t.elapsed().as_nanos().min(u64::MAX as u128) as u64;
                            if hid {
                                stats.timing.rtt(ns);
                            }
                            if how.fetch_add(1, Ordering::Relaxed) == 0 {
                                log(&format!("events: answers matched by order (request CSeq none, answer CSeq {}); first round trip {} ms", m.cseq().unwrap_or("none"), ns / 1_000_000));
                            }
                            if owner == Owner::Video {
                                // the answer to a message of video/mod.rs or iapchan.rs: nobody waits for it
                                if m.status() != 200 {
                                    log(&format!("events: the iPhone answered a video message with {}", m.start));
                                    if super::iapchan::active() {
                                        crate::routeinfo::note(&format!("the iPhone answered a message of ours with {}", m.status()));
                                    }
                                }
                                if !out.pump() {
                                    log("events: cannot write to the iPhone");
                                }
                                continue;
                            }
                            if owner == Owner::Ours {
                                // the answer to a touch request wcpd sent itself: it stays here
                                ours_answered += 1;
                                if m.status() != 200 || !m.body.is_empty() {
                                    let mut f = tf_fail.lock().unwrap();
                                    if f.is_none() {
                                        *f = Some(format!("the iPhone answered a touch request of ours with {} ({} body bytes)", m.start, m.body.len()));
                                    }
                                }
                                if !out.pump() {
                                    log("events: cannot write to the iPhone");
                                }
                                continue;
                            }
                        } else if how.load(Ordering::Relaxed) > 0 {
                            log(&format!("events: an answer with no request in flight: {} (passed to the radio)", m.summary()));
                        }
                        let skip = m.status() == 200 && quiet.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |q| q.checked_sub(1)).is_ok();
                        if !skip {
                            log(&format!("events: iPhone -> radio: {}", m.summary()));
                        }
                        if radio_w.write_all(&m.to_bytes()).is_err() {
                            log("events: cannot write to the radio");
                        }
                        if !out.pump() {
                            log("events: cannot write to the iPhone");
                        }
                    }
                    Ok(Some(m)) => {
                        log(&format!("events: iPhone sent a request on the event channel (answered here): {}", describe(&m)));
                        out.reply(&m.reply(200, "OK", None, Vec::new()).to_bytes());
                    }
                    Ok(None) => break,
                    Err(e) => {
                        log(&format!("events: iPhone sent garbage ({e})"));
                        plain.clear();
                        break;
                    }
                }
            }
        }
        if ours_answered > 0 {
            log(&format!("events: answers to wcpd's own touch requests kept here: {ours_answered}"));
        }
        stats.event_fd.store(-1, Ordering::Relaxed);
        let _ = radio_w.shutdown(std::net::Shutdown::Both);
        let _ = out.phone_w.lock().unwrap().shutdown(std::net::Shutdown::Both);
    });
}

/// The shortcut's side of one bridge: its state and the connection to the plug-in.
struct Short {
    tf: Tf,
    link: Option<OwnedFd>,
    gen: u64,
    said_conn: bool,
    /// messages on the current connection (0 at its end: an older session's connection, not a failure)
    msgs: u64,
}

impl Short {
    fn apply(&mut self, a: touchfast::Acts, out: &Out) {
        for c in &a.control {
            if c.get(4) == Some(&touchfast::K_LIVE) {
                // from now on one request in flight (before the plug-in can send a single fast report)
                out.gate.lock().unwrap().on = true;
            }
            if let Some(fd) = &self.link {
                if !touchfast::link::send(fd.as_raw_fd(), c) {
                    log("events: touch shortcut: a message to the plug-in could not be sent");
                }
            }
        }
        for l in &a.logs {
            log(l);
        }
    }
    fn release(&mut self, out: &Out) {
        let fast = self.tf.release();
        if !fast.is_empty() {
            let mut g = out.gate.lock().unwrap();
            for p in fast {
                out.stats.hid.fetch_add(1, Ordering::Relaxed);
                out.stats.hid_fast.fetch_add(1, Ordering::Relaxed);
                g.push(Item { plain: p, owner: Owner::Ours, hid: true });
            }
        }
    }
    /// Everything the plug-in has sent so far (never waits).
    fn drain(&mut self, out: &Out) {
        if let Some(fd) = touchfast::link::take(&mut self.gen) {
            if !self.said_conn {
                self.said_conn = true;
                log(&format!("events: touch shortcut ({}): connected to the device plug-in", self.tf.mode.word()));
            }
            self.link = Some(fd);
            self.msgs = 0;
            let a = self.tf.new_link();
            self.apply(a, out);
        }
        let mut buf = [0u8; 512];
        while let Some(fd) = self.link.as_ref().map(|f| f.as_raw_fd()) {
            match touchfast::link::recv(fd, 0, &mut buf) {
                Ok(Some(n)) => match touchfast::parse(&buf[..n]) {
                    Ok(m) => {
                        self.msgs += 1;
                        let a = self.tf.on_link(m, Instant::now());
                        self.apply(a, out);
                    }
                    Err(e) => {
                        let a = self.tf.link_lost(&format!("a bad message: {e}"));
                        self.apply(a, out);
                        self.link = None;
                    }
                },
                Ok(None) => break,
                Err(e) if self.msgs == 0 => {
                    // closed before it said anything: the connection of an earlier session (the plug-in closes it at
                    // the session's end); this session's comes with its own wireless decision
                    log(&format!("events: touch shortcut: a connection from the plug-in ended before any message ({e}): not this session's, waiting for the next"));
                    self.link = None;
                }
                Err(e) => {
                    let a = self.tf.link_lost(&e.to_string());
                    self.apply(a, out);
                    self.link = None;
                }
            }
        }
        self.release(out);
    }
}

fn radio_to_phone(mut radio_r: TcpStream, out: &Out, alive: &AtomicBool, quiet: &AtomicU64, stats: &Stats, tf_fail: &Mutex<Option<String>>) {
    let mut short = match touchfast::mode() {
        Some(m @ (touchfast::Mode::On | touchfast::Mode::Shadow)) => Some(Short { tf: Tf::new(m), link: None, gen: 0, said_conn: false, msgs: 0 }),
        _ => None,
    };
    let mut buf = Vec::new();
    let mut tmp = [0u8; 8192];
    while alive.load(Ordering::Relaxed) {
        // wait for the radio or the plug-in (100 ms: the time-outs below are checked at least that often)
        let lfd = short.as_ref().and_then(|s| s.link.as_ref()).map(|f| f.as_raw_fd());
        let mut p = [libc::pollfd { fd: radio_r.as_raw_fd(), events: libc::POLLIN, revents: 0 }, libc::pollfd { fd: lfd.unwrap_or(-1), events: libc::POLLIN, revents: 0 }];
        let r = unsafe { libc::poll(p.as_mut_ptr(), if lfd.is_some() { 2 } else { 1 }, if short.is_some() || super::iapchan::active() { 100 } else { 500 }) };
        if let Some(s) = short.as_mut() {
            s.drain(out);
        }
        if r > 0 && p[0].revents != 0 {
            match radio_r.read(&mut tmp) {
                Ok(0) => {
                    log("events: the radio closed its event connection");
                    break;
                }
                Ok(n) => buf.extend_from_slice(&tmp[..n]),
                Err(e) if is_timeout(&e) => {}
                Err(_) => break,
            }
        }
        loop {
            match Msg::take(&mut buf) {
                Ok(Some(m)) => {
                    // anything the plug-in sent before carplayd made this request is handled first (order)
                    if let Some(s) = short.as_mut() {
                        s.drain(out);
                    }
                    let report = touchfast::hid_report(&m.body);
                    let n = if report.is_some() { stats.hid.fetch_add(1, Ordering::Relaxed) + 1 } else { 0 };
                    if n > HID_LOGGED {
                        quiet.fetch_add(1, Ordering::Relaxed);
                    } else {
                        log(&format!("events: radio -> iPhone: {}{}", describe(&m), if n == HID_LOGGED { " (further hidSendReport only counted: hid= in the stat lines)" } else { "" }));
                    }
                    // (log only) the answer to the HMI's screen ask (vmf.rs ScreenAsk)
                    if report.is_none() {
                        if let Some(c) = command(&m).filter(|c| c == "changeModes" || c == "requestUI") {
                            super::vmf::screen_answered(&c);
                        }
                    }
                    let plain = m.to_bytes();
                    if let (Some(s), Some(r)) = (short.as_mut(), report.as_ref()) {
                        let a = s.tf.stock_hid(&plain, r);
                        s.apply(a, out);
                    }
                    out.gate.lock().unwrap().push(Item { plain, owner: Owner::Radio, hid: n > 0 });
                    if let Some(s) = short.as_mut() {
                        s.release(out);
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    log(&format!("events: radio sent garbage ({e}); stopping the bridge"));
                    if let Some(s) = short.as_ref() {
                        log(&s.tf.summary());
                    }
                    return;
                }
            }
        }
        if let Some(s) = short.as_mut() {
            let now = Instant::now();
            let busy = out.gate.lock().unwrap().radio_busy();
            let a = s.tf.expire(now, busy);
            s.apply(a, out);
            s.release(out);
            if let Some(why) = tf_fail.lock().unwrap().take() {
                let mut a = touchfast::Acts::default();
                if s.tf.off.is_none() {
                    s.tf.off = Some(why.clone());
                    a.logs.push(format!("events: touch shortcut OFF for this session: {why}"));
                    a.control.push(touchfast::encode(touchfast::K_STOP, 0, 0, 0, why.as_bytes()));
                }
                s.apply(a, out);
            }
            let stuck = out.gate.lock().unwrap().stuck(now);
            if stuck {
                let why = format!("no answer to a touch request of ours in {} s", touchfast::ANSWER_MAX.as_secs());
                let mut a = touchfast::Acts::default();
                if s.tf.off.is_none() {
                    s.tf.off = Some(why.clone());
                    a.control.push(touchfast::encode(touchfast::K_STOP, 0, 0, 0, why.as_bytes()));
                }
                a.logs.push(format!("events: touch shortcut OFF: {why}; requests no longer wait for answers"));
                s.apply(a, out);
                out.gate.lock().unwrap().on = false;
            }
        }
        for plain in super::video::outgoing().into_iter().chain(super::iapchan::outgoing()) {
            out.gate.lock().unwrap().push(Item { plain, owner: Owner::Video, hid: false });
        }
        if !out.pump() {
            log("events: cannot write to the iPhone");
            break;
        }
    }
    if let Some(s) = short.as_ref() {
        let g = out.gate.lock().unwrap();
        log(&format!("{}; requests waiting at most {}, still waiting {}", s.tf.summary(), g.queued_max, g.waiting()));
    }
}
