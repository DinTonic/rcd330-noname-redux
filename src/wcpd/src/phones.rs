//! Paired phones: names, which was used last, and the Wi-Fi address each joined the access point with. Based on mofman's wcp (https://github.com/mofman/vw-rcd330-desay-b-version-air, GPL-3.0); modified for the RCD 330 Noname.
//! The App-Connect screen shows these names and switches between the phones (see also docs/how-it-works.md in mofman's upstream repository).
//!
//! `/pss2/wcp/phones`, one phone per line: `AA:BB:CC:DD:EE:FF<TAB>order<TAB>wifi or -<TAB>name`.
//! `order` is a counter, not a time: the radio's clock is not trusted, and only the ordering matters.
use std::fs;
use std::io;

pub const PHONES: &str = "/pss2/wcp/phones";
pub const MAX_PHONES: usize = 8; // as many as bt.rs keeps link keys for
/// The screen's word for a phone whose name is not known (never its address).
pub const NO_NAME: &str = "iPhone";
const MAX_NAME: usize = 64;

#[derive(Clone, Debug, PartialEq)]
pub struct Phone {
    pub addr: [u8; 6],
    pub order: u64,
    pub wifi: Option<[u8; 6]>,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Registry {
    pub phones: Vec<Phone>,
}

/// Addresses are kept in the kernel's bdaddr_t order (last byte first), as in sockets and mgmt events and the
/// existing `last-phone` file, and written the usual way round, as hcitool and the logs show them.
pub fn fmt_addr(a: &[u8; 6]) -> String {
    a.iter().rev().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

pub fn parse_addr(s: &str) -> Option<[u8; 6]> {
    if s.trim().len() != 17 { return None; }
    let mut v: Vec<u8> = s.trim().split(':').map(|x| u8::from_str_radix(x, 16)).collect::<Result<_, _>>().ok()?;
    v.reverse();
    v.try_into().ok()
}

/// One line, printable, at most MAX_NAME characters: the name ends up in a text file and on the screen.
pub fn clean_name(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(MAX_NAME).collect::<String>().trim().to_string()
}

impl Registry {
    pub fn parse(text: &str) -> Registry {
        let mut r = Registry::default();
        for l in text.lines() {
            let mut f = l.splitn(4, '\t');
            let (Some(a), Some(o), Some(w), Some(n)) = (f.next(), f.next(), f.next(), f.next()) else { continue };
            let (Some(addr), Ok(order)) = (parse_addr(a), o.parse()) else { continue };
            if r.get(&addr).is_some() { continue; }
            r.phones.push(Phone { addr, order, wifi: parse_addr(w), name: clean_name(n) });
        }
        r
    }

    pub fn format(&self) -> String {
        self.phones.iter().map(|p| {
            let w = p.wifi.map(|w| fmt_addr(&w)).unwrap_or_else(|| "-".into());
            format!("{}\t{}\t{}\t{}\n", fmt_addr(&p.addr), p.order, w, p.name)
        }).collect()
    }

    pub fn get(&self, addr: &[u8; 6]) -> Option<&Phone> { self.phones.iter().find(|p| &p.addr == addr) }

    fn get_mut(&mut self, addr: &[u8; 6]) -> &mut Phone {
        if self.get(addr).is_none() {
            self.phones.push(Phone { addr: *addr, order: 0, wifi: None, name: String::new() });
        }
        self.phones.iter_mut().find(|p| &p.addr == addr).unwrap()
    }

    fn next_order(&self) -> u64 { self.phones.iter().map(|p| p.order).max().unwrap_or(0) + 1 }

    /// Make this phone the most recently used one (added if new), keeping at most MAX_PHONES.
    pub fn touch(&mut self, addr: &[u8; 6]) {
        let o = self.next_order();
        self.get_mut(addr).order = o;
        self.limit();
    }

    /// Add a phone without changing which one was used last (a new pairing, not yet connected).
    /// When full, the least recently used phone makes room, never the new one.
    pub fn add(&mut self, addr: &[u8; 6]) {
        if self.get(addr).is_some() { return; }
        if self.phones.len() >= MAX_PHONES {
            let oldest = self.phones.iter().enumerate().min_by_key(|(_, p)| p.order).map(|(i, _)| i).unwrap();
            self.phones.remove(oldest);
        }
        self.get_mut(addr);
    }

    pub fn set_name(&mut self, addr: &[u8; 6], name: &str) -> bool {
        let n = clean_name(name);
        if n.is_empty() || parse_addr(&n).is_some() { return false; }
        let p = self.get_mut(addr);
        if p.name == n { return false; }
        p.name = n;
        true
    }

    /// The Wi-Fi address belongs to one phone only.
    pub fn set_wifi(&mut self, addr: &[u8; 6], wifi: [u8; 6]) -> bool {
        if self.get(addr).and_then(|p| p.wifi) == Some(wifi) { return false; }
        for p in self.phones.iter_mut() { if p.wifi == Some(wifi) { p.wifi = None; } }
        self.get_mut(addr).wifi = Some(wifi);
        true
    }

    /// Forget one phone (removed from the car by the user).
    pub fn remove(&mut self, addr: &[u8; 6]) -> bool {
        let n = self.phones.len();
        self.phones.retain(|p| &p.addr != addr);
        self.phones.len() != n
    }

    /// Forget phones whose pairing is gone (bt.rs keeps the link keys, with the same limit).
    pub fn keep_only(&mut self, paired: &[[u8; 6]]) {
        self.phones.retain(|p| paired.contains(&p.addr));
    }

    fn limit(&mut self) {
        while self.phones.len() > MAX_PHONES {
            let oldest = self.phones.iter().enumerate().min_by_key(|(_, p)| p.order).map(|(i, _)| i).unwrap();
            self.phones.remove(oldest);
        }
    }

    /// Most recently used first.
    pub fn by_recent(&self) -> Vec<&Phone> {
        let mut v: Vec<&Phone> = self.phones.iter().collect();
        v.sort_by(|a, b| b.order.cmp(&a.order));
        v
    }

    pub fn last(&self) -> Option<&Phone> { self.by_recent().into_iter().next() }

    /// A name for the screen: the phone's own, else "iPhone" (names everywhere, never an address).
    pub fn label(&self, addr: &[u8; 6]) -> String {
        match self.get(addr) {
            Some(p) if !p.name.is_empty() => p.name.clone(),
            _ => NO_NAME.to_string(),
        }
    }

    /// A name from a weaker source (the iPhone's mDNS host name on our access point, a Bluetooth remote name
    /// request, BlueZ's stored names): only fills a phone that has none. The AirPlay session's own "name" (set_name)
    /// always wins. Only for a phone already in the list.
    pub fn fill_name(&mut self, addr: &[u8; 6], name: &str) -> bool {
        let n = clean_name(name);
        match self.phones.iter_mut().find(|p| &p.addr == addr) {
            Some(p) if p.name.is_empty() && !n.is_empty() && parse_addr(&n).is_none() => { p.name = n; true }
            _ => false,
        }
    }

    pub fn load_from(path: &str) -> Registry { Registry::parse(&fs::read_to_string(path).unwrap_or_default()) }

    /// The list as read, telling "missing" (an empty list) from "unreadable" (Err): after a failed
    /// read nothing may be written back (one I/O error must not wipe the names and the order for good). Bytes that are
    /// not UTF-8 are read leniently, as a damaged line is skipped by `parse`.
    pub fn try_load_from(path: &str) -> io::Result<Registry> {
        match fs::read(path) {
            Ok(b) => Ok(Registry::parse(&String::from_utf8_lossy(&b))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Registry::default()),
            Err(e) => Err(e),
        }
    }

    /// The list to save once the file can be read again after a failed first read: the file's phones, minus the
    /// ones forgotten in this run, plus what this run learnt (new phones, names, Wi-Fi addresses, the newer order).
    pub fn merged_after_failed_read(file: &Registry, mem: &Registry, forgotten: &[[u8; 6]]) -> Registry {
        let mut r = file.clone();
        r.phones.retain(|p| !forgotten.contains(&p.addr));
        for m in &mem.phones {
            if forgotten.contains(&m.addr) { continue; }
            match r.phones.iter_mut().find(|p| p.addr == m.addr) {
                Some(p) => {
                    if !m.name.is_empty() { p.name = m.name.clone(); }
                    if m.wifi.is_some() { p.wifi = m.wifi; }
                    p.order = p.order.max(m.order);
                }
                None => r.phones.push(m.clone()),
            }
        }
        r.limit();
        r
    }

    pub fn save_to(&self, path: &str) -> io::Result<()> { crate::bt::private_write(path, self.format().as_bytes()) }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State { Idle, Connecting, Connected }

/// What the screen shows: `state=` of ui-state (the contract with the native screen).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown { Idle, Connecting, Connected, NotFound, Adding, Failed }

impl Shown {
    pub fn word(self) -> &'static str {
        match self {
            Shown::Idle => "idle",
            Shown::Connecting => "connecting",
            Shown::Connected => "connected",
            Shown::NotFound => "notfound",
            Shown::Adding => "adding",
            Shown::Failed => "failed",
        }
    }
}

/// Everything ui-state says besides the phone list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    pub shown: Option<Shown>,
    /// the phone the state is about (connecting, connected, not found, being added)
    pub phone: Option<[u8; 6]>,
    /// its name when it is not (yet) in the list: a phone being added
    pub name: Option<String>,
    /// seconds the car stays visible for pairing (none: not visible)
    pub pair_left: Option<u64>,
    /// the name of a phone added a short while ago (closes the add-on's "Add phone")
    pub added: Option<String>,
    /// State=failed: seconds until the radio's CarPlay start is tried again by itself
    pub retry: Option<u64>,
    /// State=notfound after the reconnect safety net gave up: no more automatic tries until Try again
    /// (ui-state `gaveup=1`; the screen then says "Tap Try again to call it again.", not "keeps trying by itself")
    pub gave_up: bool,
    /// The radio's page 115 ("New device detected", Connect) is up for this phone's wireless start and wcpd waits
    /// for the user's Connect (ui-state `pressconnect=1`; the screen says "Press Connect on the radio ...")
    pub press_connect: bool,
    /// The HMI counts the session's device as an iPhone: the screen add-on writes the phone's name
    pub ios_add: bool,
    /// (stock routes) with the iOS add, our 42:2 iPod name reached the HMI: the radio's own tile shows the name, the
    /// screen add-on writes none (ui-state `hminame=1`, only with `iosadd=1`)
    pub hmi_name: bool,
    /// Add-phone-only visibility on (the default; card wcp-alwaysvisible: off): the screen's "tap Phones, then Add phone" hint applies
    pub addonly: bool,
}

/// What the App-Connect preload reads from /tmp/run/wcp/ui-state. Names come last on their lines so they may
/// hold any printable character. Never an address in a name: a phone without one is "iPhone".
/// (Keys: state=idle|connecting|connected|notfound|adding, name= for every state but idle, pair_left=, added=;
/// state=failed with retry=<seconds>.)
pub fn ui_state(r: &Registry, state: State, current: Option<[u8; 6]>) -> String {
    let shown = match (state, current) {
        (State::Connecting, Some(_)) => Shown::Connecting,
        (State::Connected, Some(_)) => Shown::Connected,
        _ => Shown::Idle,
    };
    ui_view(r, &View { shown: Some(shown), phone: current, ..Default::default() })
}

pub fn ui_view(r: &Registry, v: &View) -> String {
    let shown = v.shown.unwrap_or(Shown::Idle);
    let mut s = format!("state={}\n", shown.word());
    if shown != Shown::Idle {
        let name = match (v.phone, &v.name) {
            (Some(a), _) if r.get(&a).is_some_and(|p| !p.name.is_empty()) => r.label(&a),
            (_, Some(n)) if !clean_name(n).is_empty() => clean_name(n),
            (Some(a), _) => r.label(&a),
            _ => NO_NAME.to_string(),
        };
        if let Some(a) = v.phone {
            s += &format!("addr={}\n", fmt_addr(&a));
        }
        s += &format!("name={name}\n");
    }
    if let Some(p) = r.last() { s += &format!("last={}\n", r.label(&p.addr)); }
    if let Some(n) = v.pair_left { s += &format!("pair_left={n}\n"); }
    if matches!(shown, Shown::Failed | Shown::Connected) { if let Some(n) = v.retry { s += &format!("retry={n}\n"); } }
    if shown == Shown::NotFound && v.gave_up { s += "gaveup=1\n"; }
    if v.press_connect && shown != Shown::Idle { s += "pressconnect=1\n"; }
    if v.ios_add && shown != Shown::Idle { s += "iosadd=1\n"; }
    if v.ios_add && v.hmi_name && shown != Shown::Idle { s += "hminame=1\n"; }
    if v.addonly { s += "addonly=1\n"; }
    if let Some(n) = v.added.as_deref().map(clean_name).filter(|n| !n.is_empty()) { s += &format!("added={n}\n"); }
    for p in r.by_recent() {
        let active = (matches!(shown, Shown::Connecting | Shown::Connected) && v.phone == Some(p.addr)) as u8;
        s += &format!("phone={}|{}|{}\n", fmt_addr(&p.addr), active, r.label(&p.addr));
    }
    s
}

#[derive(Debug, PartialEq)]
pub enum Command { List, Select([u8; 6]), Pair, Forget([u8; 6]), Connect, PairCancel, Addon { add: bool, p115: bool } }

pub fn parse_command(l: &str) -> Option<Command> {
    let mut w = l.split_whitespace();
    match (w.next()?, w.next(), w.next()) {
        ("list", None, _) => Some(Command::List),
        ("pair", None, _) => Some(Command::Pair),
        ("connect", None, _) => Some(Command::Connect),
        ("pair-cancel", None, _) => Some(Command::PairCancel),
        ("select", Some(a), None) => parse_addr(a).map(Command::Select),
        ("forget", Some(a), None) => parse_addr(a).map(Command::Forget),
        // The screen add-on's heartbeat (every second): `addon add=<0|1> p115=<0|1>` (Add phone reachable; the
        // radio's page 115 up for a wireless start)
        ("addon", Some(a), Some(p)) => match (a, p, w.next()) {
            ("add=0" | "add=1", "p115=0" | "p115=1", None) => Some(Command::Addon { add: a == "add=1", p115: p == "p115=1" }),
            _ => None,
        },
        _ => None,
    }
}

/// The iPhone's mDNS host name (e.g. "Tests-Iphone.local", announced on our access point) as a name for
/// the screen: the host name without ".local", as it is (its spelling is not certain to be the phone's own name).
/// None for our own names and anything that is not a plain host name.
pub fn host_name(fqdn: &str) -> Option<String> {
    let h = fqdn.trim().trim_end_matches('.');
    let h = h.strip_suffix(".local").or_else(|| h.strip_suffix(".LOCAL"))?;
    if h.is_empty() || h.contains('.') || h.len() > 63 { return None; }
    let l = h.to_ascii_lowercase();
    if l == "car" || l.starts_with("rcd330") || parse_addr(h).is_some() { return None; }
    if !h.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') { return None; }
    Some(h.to_string())
}

/// BlueZ 4's stored names (`/var/lib/bluetooth/<adapter>/names`: "AA:BB:CC:DD:EE:FF name" per line): the name of `addr`.
pub fn bluez_name(text: &str, addr: &[u8; 6]) -> Option<String> {
    let want = fmt_addr(addr);
    text.lines().find_map(|l| {
        let (a, n) = l.split_once(' ')?;
        (a.eq_ignore_ascii_case(&want)).then(|| clean_name(n)).filter(|n| !n.is_empty())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const A: [u8; 6] = [1, 2, 3, 4, 5, 6];
    const B: [u8; 6] = [0xa, 0xb, 0xc, 0xd, 0xe, 0xf];

    /// Missing = empty list, unreadable = Err (never an empty list that would be saved over the file)
    #[test]
    fn try_load_tells_missing_from_unreadable() {
        let d = std::env::temp_dir().join(format!("wcp-phones-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let f = d.join("phones");
        assert_eq!(Registry::try_load_from(f.to_str().unwrap()).unwrap(), Registry::default());
        fs::write(&f, "06:05:04:03:02:01\t3\t-\tTest's iPhone\n").unwrap();
        assert_eq!(Registry::try_load_from(f.to_str().unwrap()).unwrap().phones.len(), 1);
        // a folder in its place: the read fails (EISDIR), not an empty list
        assert!(Registry::try_load_from(d.to_str().unwrap()).is_err());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn merge_after_a_failed_read_keeps_the_file_and_this_runs_news() {
        let mut file = Registry::default();
        file.touch(&A); file.set_name(&A, "A phone");
        file.touch(&B); file.set_name(&B, "B phone");
        let mut mem = Registry::default();
        mem.add(&B); mem.set_wifi(&B, [9; 6]);
        let c = [0x11, 0x12, 0x13, 0x14, 0x15, 0x16];
        mem.add(&c); mem.set_name(&c, "C phone");
        let r = Registry::merged_after_failed_read(&file, &mem, &[A]);
        assert!(r.get(&A).is_none(), "forgotten in this run: stays gone");
        assert_eq!(r.get(&B).map(|p| (p.name.as_str(), p.wifi)), Some(("B phone", Some([9; 6]))), "the file's name kept, the new Wi-Fi added");
        assert_eq!(r.get(&c).map(|p| p.name.as_str()), Some("C phone"));
    }

    #[test]
    fn addresses_round_trip() {
        assert_eq!(fmt_addr(&A), "06:05:04:03:02:01");
        assert_eq!(parse_addr("0F:0E:0D:0C:0B:0A"), Some(B));
        assert_eq!(parse_addr("0f:0e:0d:0c:0b:0a"), Some(B));
        assert_eq!(parse_addr("0A:0B:0C:0D:0E"), None);
        assert_eq!(parse_addr("-"), None);
    }

    #[test]
    fn file_round_trips_and_skips_bad_lines() {
        let mut r = Registry::default();
        r.touch(&A);
        r.set_name(&A, "Andrew's iPhone\twith tab");
        r.touch(&B);
        r.set_wifi(&B, A);
        let text = r.format() + "garbage\nzz:zz\t1\t-\tx\n";
        let back = Registry::parse(&text);
        assert_eq!(back, r);
        assert_eq!(back.get(&A).unwrap().name, "Andrew's iPhonewith tab");
    }

    #[test]
    fn recent_order_and_limit() {
        let mut r = Registry::default();
        for i in 0..10u8 { r.touch(&[i; 6]); }
        assert_eq!(r.phones.len(), MAX_PHONES);
        assert!(r.get(&[0; 6]).is_none() && r.get(&[1; 6]).is_none());
        r.touch(&[2; 6]);
        assert_eq!(r.last().unwrap().addr, [2; 6]);
        assert_eq!(r.by_recent()[1].addr, [9; 6]);
        r.add(&[0x20; 6]); // a new pairing pushes out the least recent, not the newest
        assert!(r.get(&[3; 6]).is_none() && r.get(&[0x20; 6]).is_some());
        assert_eq!(r.last().unwrap().addr, [2; 6]);
    }

    #[test]
    fn wifi_address_belongs_to_one_phone() {
        let mut r = Registry::default();
        assert!(r.set_wifi(&A, [9; 6]));
        assert!(!r.set_wifi(&A, [9; 6]));
        assert!(r.set_wifi(&B, [9; 6]));
        assert_eq!(r.get(&A).unwrap().wifi, None);
    }

    #[test]
    fn names_are_cleaned() {
        let mut r = Registry::default();
        assert!(!r.set_name(&A, " \n "));
        assert!(r.set_name(&A, "Sam\n"));
        assert!(!r.set_name(&A, "Sam"));
        assert_eq!(clean_name(&"x".repeat(100)).len(), MAX_NAME);
        assert_eq!(r.label(&B), "iPhone", "never an address on the screen");
        assert!(!r.set_name(&B, "0F:0E:0D:0C:0B:0A"), "an address is no name");
    }

    #[test]
    fn remove_one() {
        let mut r = Registry::default();
        r.touch(&A);
        r.touch(&B);
        assert!(r.remove(&A));
        assert!(!r.remove(&A));
        assert_eq!(r.phones.len(), 1);
        assert_eq!(r.phones[0].addr, B);
    }

    #[test]
    fn keep_only_paired() {
        let mut r = Registry::default();
        r.touch(&A);
        r.touch(&B);
        r.keep_only(&[B]);
        assert_eq!(r.phones.len(), 1);
    }

    #[test]
    fn ui_state_text() {
        let mut r = Registry::default();
        assert_eq!(ui_state(&r, State::Idle, None), "state=idle\n");
        r.touch(&A);
        r.set_name(&A, "Andrew");
        r.touch(&B);
        r.set_name(&B, "Sam | 2");
        assert_eq!(ui_state(&r, State::Idle, Some(A)),
            "state=idle\nlast=Sam | 2\nphone=0F:0E:0D:0C:0B:0A|0|Sam | 2\nphone=06:05:04:03:02:01|0|Andrew\n");
        assert_eq!(ui_state(&r, State::Connecting, Some(A)),
            "state=connecting\naddr=06:05:04:03:02:01\nname=Andrew\nlast=Sam | 2\n\
             phone=0F:0E:0D:0C:0B:0A|0|Sam | 2\nphone=06:05:04:03:02:01|1|Andrew\n");
    }

    #[test]
    fn commands() {
        assert_eq!(parse_command("list"), Some(Command::List));
        assert_eq!(parse_command("pair\n"), Some(Command::Pair));
        assert_eq!(parse_command("select 06:05:04:03:02:01"), Some(Command::Select(A)));
        assert_eq!(parse_command("select nope"), None);
        assert_eq!(parse_command("select 06:05:04:03:02:01 x"), None);
        assert_eq!(parse_command("forget 06:05:04:03:02:01"), Some(Command::Forget(A)));
        assert_eq!(parse_command("forget"), None);
        assert_eq!(parse_command("reboot"), None);
        assert_eq!(parse_command("connect"), Some(Command::Connect));
        assert_eq!(parse_command("pair-cancel\n"), Some(Command::PairCancel));
        // The add-on's heartbeat
        assert_eq!(parse_command("addon add=1 p115=0\n"), Some(Command::Addon { add: true, p115: false }));
        assert_eq!(parse_command("addon add=0 p115=1"), Some(Command::Addon { add: false, p115: true }));
        assert_eq!(parse_command("addon add=1"), None);
        assert_eq!(parse_command("addon add=2 p115=0"), None);
        assert_eq!(parse_command("addon add=1 p115=0 x"), None);
        assert_eq!(parse_command("connect now"), None);
    }

    #[test]
    fn view_keys() {
        let mut r = Registry::default();
        // a new phone being added, not in the list yet: its pairing name, or "iPhone"
        let v = View { shown: Some(Shown::Adding), phone: Some(A), name: None, pair_left: Some(95), added: None, retry: None, gave_up: false, press_connect: false, ios_add: false, hmi_name: false, addonly: false };
        assert_eq!(ui_view(&r, &v), "state=adding\naddr=06:05:04:03:02:01\nname=iPhone\npair_left=95\n");
        r.touch(&A);
        r.set_name(&A, "Test\u{2019}s Iphone");
        let v = View { shown: Some(Shown::NotFound), phone: Some(A), ..Default::default() };
        assert_eq!(ui_view(&r, &v), "state=notfound\naddr=06:05:04:03:02:01\nname=Test\u{2019}s Iphone\nlast=Test\u{2019}s Iphone\nphone=06:05:04:03:02:01|0|Test\u{2019}s Iphone\n");
        let v = View { shown: Some(Shown::Idle), added: Some("Test\u{2019}s Iphone".into()), ..Default::default() };
        assert!(ui_view(&r, &v).contains("\nadded=Test\u{2019}s Iphone\n"));
        // unnamed phone: "iPhone" everywhere, the address only in addr= and phone= (for select/forget)
        r.touch(&B);
        let t = ui_view(&r, &View { shown: Some(Shown::Connected), phone: Some(B), ..Default::default() });
        assert!(t.contains("name=iPhone\n") && t.contains("last=iPhone\n") && t.contains("phone=0F:0E:0D:0C:0B:0A|1|iPhone\n"), "{t}");
        // The radio's CarPlay start failed: state=failed with the seconds until the next try by itself
        // The safety net's give-up says so (gaveup=1), only with notfound
        assert!(ui_view(&r, &View { shown: Some(Shown::NotFound), phone: Some(A), gave_up: true, ..Default::default() }).contains("\ngaveup=1\n"));
        assert!(!ui_view(&r, &View { shown: Some(Shown::NotFound), phone: Some(A), ..Default::default() }).contains("gaveup="));
        assert!(!ui_view(&r, &View { shown: Some(Shown::Connecting), phone: Some(A), gave_up: true, ..Default::default() }).contains("gaveup="));
        // Page 115 waits for Connect: said with any state but idle
        assert!(ui_view(&r, &View { shown: Some(Shown::Adding), phone: Some(A), press_connect: true, ..Default::default() }).contains("\npressconnect=1\n"));
        assert!(ui_view(&r, &View { shown: Some(Shown::Connected), phone: Some(A), press_connect: true, ..Default::default() }).contains("\npressconnect=1\n"));
        assert!(!ui_view(&r, &View { shown: Some(Shown::Idle), press_connect: true, ..Default::default() }).contains("pressconnect"));
        assert!(ui_view(&r, &View { shown: Some(Shown::Connected), phone: Some(A), ios_add: true, ..Default::default() }).contains("\niosadd=1\n"));
        assert!(!ui_view(&r, &View { shown: Some(Shown::Idle), ios_add: true, ..Default::default() }).contains("iosadd"));
        // (stock routes) the radio draws the name itself: hminame=1, only with the iOS add and not idle
        let v = ui_view(&r, &View { shown: Some(Shown::Connected), phone: Some(A), ios_add: true, hmi_name: true, ..Default::default() });
        assert!(v.contains("\niosadd=1\nhminame=1\n"));
        assert!(!ui_view(&r, &View { shown: Some(Shown::Connected), phone: Some(A), ios_add: true, ..Default::default() }).contains("hminame"));
        assert!(!ui_view(&r, &View { shown: Some(Shown::Connected), phone: Some(A), hmi_name: true, ..Default::default() }).contains("hminame"));
        assert!(!ui_view(&r, &View { shown: Some(Shown::Idle), ios_add: true, hmi_name: true, ..Default::default() }).contains("hminame"));
        assert!(!ui_view(&r, &View { shown: Some(Shown::Connecting), phone: Some(A), ..Default::default() }).contains("pressconnect"));
        let t = ui_view(&r, &View { shown: Some(Shown::Failed), phone: Some(A), retry: Some(97), ..Default::default() });
        assert!(t.starts_with("state=failed\naddr=06:05:04:03:02:01\nname=Test\u{2019}s Iphone\n") && t.contains("\nretry=97\n"), "{t}");
        assert!(t.contains("phone=06:05:04:03:02:01|0|"), "not active while failed: {t}");
        assert!(!ui_view(&r, &View { shown: Some(Shown::Connecting), phone: Some(A), retry: Some(5), ..Default::default() }).contains("retry="));
    }

    #[test]
    fn weak_names_only_fill() {
        let mut r = Registry::default();
        r.touch(&A);
        assert!(r.fill_name(&A, "Tests-Iphone"));
        assert!(!r.fill_name(&A, "other"), "a weak name never replaces one");
        assert!(r.set_name(&A, "Test\u{2019}s Iphone"), "the session's own name always wins");
        assert!(!r.fill_name(&B, "x"), "only for phones in the list");
        assert_eq!(host_name("Tests-Iphone.local"), Some("Tests-Iphone".into()));
        assert_eq!(host_name("car.local"), None);
        assert_eq!(host_name("rcd330air.local"), None);
        assert_eq!(host_name("C.D.2.ip6.arpa"), None);
        assert_eq!(host_name("x._tcp.local"), None);
        assert_eq!(bluez_name("06:05:04:03:02:01 Sam's\n", &A), Some("Sam's".into()));
        assert_eq!(bluez_name("0F:0E:0D:0C:0B:0A Sam\n", &A), None);
    }
}
