//! iAP2 message bodies used by the wireless flow. Layouts follow the public carplayd code and the
//! message catalog in its `spec.rs` (lvalen91/carplayd, public domain); none of this has been accepted by a real iPhone on this radio. Based on mofman's wcp (https://github.com/mofman/vw-rcd330-desay-b-version-air, GPL-3.0); modified for the RCD 330 Noname.
use crate::{calls, nowplaying, routeinfo};
use carplay_iap2_core::message::Tlv;

/// Our maker and model as iAP2 identification sends them; /info (translate/info.rs) says the same.
pub const MANUFACTURER: &str = "rcd330-wireless-carplay";
pub const MODEL: &str = "RCD330-WCP";
pub const REQ_CERT: u16 = 0xAA00;
pub const CERT: u16 = 0xAA01;
pub const REQ_SIGN: u16 = 0xAA02;
pub const SIGN: u16 = 0xAA03;
pub const AUTH_FAILED: u16 = 0xAA04;
pub const AUTH_OK: u16 = 0xAA05;
pub const START_ID: u16 = 0x1D00;
pub const ID_INFO: u16 = 0x1D01;
pub const ID_ACCEPTED: u16 = 0x1D02;
pub const ID_REJECTED: u16 = 0x1D03;
pub const CP_AVAILABLE: u16 = 0x4300;
pub const CP_START: u16 = 0x4301;
pub const WIRELESS_UPDATE: u16 = 0x4E0D;
pub const TRANSPORT_ID: u16 = 0x4E0E;
pub const REQ_WIFI: u16 = 0x5702;
pub const WIFI_CONFIG: u16 = 0x5703;

const SENT: &[u16] = &[CP_START, WIFI_CONFIG];
const RECEIVED: &[u16] = &[CP_AVAILABLE, WIRELESS_UPDATE, TRANSPORT_ID, REQ_WIFI];
const WPA2_PERSONAL: u8 = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ap {
    pub ssid: String,
    pub psk: String,
    pub channel: u8,
    pub ips: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AirPlayInfo {
    pub port: u32,
    pub device_id: String,
    pub public_key: String,
    pub source_version: String,
}

fn ids(v: &[u16]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_be_bytes()).collect()
}

/// IdentificationInformation, omitting any top-level parameter the phone rejected. Byte for byte the reference
/// identification (no route guidance parts; test `identification_is_the_reference_byte_for_byte`).
pub fn identification(name: &str, bt_mac: [u8; 6], exclude: &[u16]) -> Vec<u8> {
    build_identification(name, bt_mac, exclude, Extra::None)
}

/// What the identification offers on top, each with all before it (only with the card's test switch).
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
pub enum Extra {
    #[default]
    None,
    /// turn directions: their messages and the display component
    Guidance,
    /// and what the iPhone plays
    Music,
    /// and its phone calls
    Calls,
}

pub fn identification_with(extra: Extra, name: &str, bt_mac: [u8; 6], exclude: &[u16]) -> Vec<u8> {
    build_identification(name, bt_mac, exclude, extra)
}

/// The turn directions' identification parameters: the message lists and the display component.
pub const GUIDANCE_PARAMS: [u16; 3] = [6, 7, GUIDANCE_COMPONENT];
const GUIDANCE_COMPONENT: u16 = 30;

/// StartRouteGuidanceUpdates (0x5200): our component, then the app's name, whether it supports guidance, exit texts
/// and the time zone, each asked for.
pub fn start_guidance() -> Vec<u8> {
    let mut t = Tlv::new();
    t.u16v(0, routeinfo::COMPONENT);
    (1..=4).for_each(|i| t.none(i));
    t.0
}

/// StartNowPlayingUpdates (0x5000): the fields asked for, by group.
pub fn start_playing() -> Vec<u8> {
    let mut t = Tlv::new();
    for (group, fields) in nowplaying::WANTED {
        let mut g = Tlv::new();
        fields.iter().for_each(|f| g.none(*f));
        t.bytes(group, &g.0);
    }
    t.0
}

/// StartCallStateUpdates (0x4154).
pub fn start_calls() -> Vec<u8> {
    let mut t = Tlv::new();
    calls::WANTED.iter().for_each(|f| t.none(*f));
    t.0
}

fn build_identification(name: &str, bt_mac: [u8; 6], exclude: &[u16], extra: Extra) -> Vec<u8> {
    let guidance = extra >= Extra::Guidance;
    let (mut sent, mut received) = (ids(SENT), ids(RECEIVED));
    if guidance {
        sent.extend(ids(&[routeinfo::START, routeinfo::STOP]));
        received.extend(ids(&[routeinfo::UPDATE, routeinfo::MANEUVER, routeinfo::LANES]));
    }
    if extra >= Extra::Music {
        // the iPhone refuses a start without its stop
        sent.extend(ids(&[nowplaying::START, nowplaying::STOP]));
        received.extend(ids(&[nowplaying::UPDATE]));
    }
    if extra >= Extra::Calls {
        sent.extend(ids(&[calls::START, calls::STOP]));
        received.extend(ids(&[calls::UPDATE]));
    }
    let mut out = Tlv::new();
    let mut add = |pid: u16, f: &dyn Fn(&mut Tlv)| {
        if !exclude.contains(&pid) {
            f(&mut out);
        }
    };
    add(0, &|t| t.str(0, name));
    add(1, &|t| t.str(1, MODEL));
    add(2, &|t| t.str(2, MANUFACTURER));
    add(3, &|t| t.str(3, "0001"));
    add(4, &|t| t.str(4, "0.1.0"));
    add(5, &|t| t.str(5, "1.0"));
    add(6, &|t| t.bytes(6, &sent));
    add(7, &|t| t.bytes(7, &received));
    add(8, &|t| t.u8v(8, 0)); // Bluetooth link: this accessory provides no power to the phone
    add(9, &|t| t.u16v(9, 0));
    add(12, &|t| t.str(12, "en"));
    add(13, &|t| t.str(13, "en"));
    add(17, &|t| {
        let mut g = Tlv::new();
        g.u16v(0, 1);
        g.str(1, "IAP2-Bluetooth");
        g.none(2);
        g.bytes(3, &bt_mac);
        t.bytes(17, &g.0);
    });
    add(20, &|t| {
        let mut g = Tlv::new();
        g.u16v(0, 2);
        g.str(1, name);
        g.u8v(2, 0);
        g.str(6, name);
        t.bytes(20, &g.0);
    });
    add(24, &|t| {
        let mut g = Tlv::new();
        g.u16v(0, 2);
        g.str(1, "IAP2-Wireless");
        g.none(2);
        g.none(4);
        t.bytes(24, &g.0);
    });
    if guidance {
        add(GUIDANCE_COMPONENT, &|t| {
            let mut g = Tlv::new();
            g.u16v(0, routeinfo::COMPONENT);
            g.str(1, "Cluster");
            // longest road, destination, next road and description texts; manoeuvres; lane text; lane groups
            for (i, max) in (2..).zip([128, 128, 128, 128, 50, 128, 50]) {
                g.u16v(i, max);
            }
            t.bytes(GUIDANCE_COMPONENT, &g.0);
        });
    }
    out.0
}

/// AccessoryWiFiConfigurationInformation (0x5703).
pub fn wifi_config(ap: &Ap) -> Vec<u8> {
    let mut t = Tlv::new();
    t.str(1, &ap.ssid);
    t.str(2, &ap.psk);
    t.u8v(3, WPA2_PERSONAL);
    t.u8v(4, ap.channel);
    t.0
}

/// CarPlayStartSession (0x4301) with the wireless attributes group.
pub fn start_session(ap: &Ap, info: &AirPlayInfo) -> Vec<u8> {
    let mut w = Tlv::new();
    w.str(0, &ap.ssid);
    w.str(1, &ap.psk);
    w.u8v(2, ap.channel);
    for ip in &ap.ips {
        w.str(3, ip);
    }
    w.u8v(4, WPA2_PERSONAL);
    let mut t = Tlv::new();
    t.bytes(1, &w.0);
    t.u32v(2, info.port);
    t.str(3, &info.device_id);
    t.str(4, &info.public_key);
    t.str(5, &info.source_version);
    t.0
}

/// First value of a top-level TLV parameter. Malformed lengths end the walk.
pub fn find_param(mut b: &[u8], pid: u16) -> Option<&[u8]> {
    while b.len() >= 4 {
        let len = u16::from_be_bytes([b[0], b[1]]) as usize;
        let id = u16::from_be_bytes([b[2], b[3]]);
        if len < 4 || len > b.len() {
            return None;
        }
        if id == pid {
            return Some(&b[4..len]);
        }
        b = &b[len..];
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ap() -> Ap {
        Ap { ssid: "S".into(), psk: "password".into(), channel: 36, ips: vec!["192.168.43.1".into()] }
    }

    /// The reference identification for "RCD330 AIR" and Bluetooth address 01:..:06 (a known-good byte string).
    const REFERENCE_ID: &str = "000f00005243443333302041495200000f00015243443333302d57435000001c00027263643333302d776972656c6573732d636172706c617900000900033030303100000a0004302e312e300000080005312e30000008000643015703000c000743004e0d4e0e570200050008000006000900000007000c656e000007000d656e00002b001100060000000100130001494150322d426c7565746f6f74680000040002000a0003010203040506002d0014000600000002000f000152434433333020414952000005000200000f000652434433333020414952000024001800060000000200120001494150322d576972656c657373000004000200040004";

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn guidance_only_adds_its_own_parts() {
        let (plain, more) = (identification("N", [1; 6], &[]), identification_with(Extra::Guidance, "N", [1; 6], &[]));
        let (mut a, b) = (params(&plain), params(&more));
        a[6].1.extend([0x52, 0x00, 0x52, 0x03]);
        a[7].1.extend([0x52, 0x01, 0x52, 0x02, 0x52, 0x04]);
        assert_eq!((a[6].0, a[7].0, b.len()), (6, 7, a.len() + 1));
        assert_eq!(a[..], b[..a.len()]);
        let c = b.last().unwrap();
        assert_eq!((c.0, find_param(&c.1, 0), find_param(&c.1, 6)), (30, Some(&[0, 0x2C][..]), Some(&[0, 50][..])));
        assert_eq!(identification_with(Extra::Guidance, "N", [1; 6], &GUIDANCE_PARAMS), identification("N", [1; 6], &GUIDANCE_PARAMS));
        assert_eq!(hex(&start_guidance()), "00060000002c0004000100040002000400030004" .to_owned() + "0004");
    }

    #[test]
    fn music_only_adds_its_messages() {
        let of = |e| params(&identification_with(e, "N", [1; 6], &[]));
        let (mut a, b) = (of(Extra::Guidance), of(Extra::Music));
        a[6].1.extend([0x50, 0x00, 0x50, 0x02]);
        a[7].1.extend([0x50, 0x01]);
        assert_eq!(a, b);
        let c = of(Extra::Calls);
        a[6].1.extend([0x41, 0x54, 0x41, 0x56]);
        a[7].1.extend([0x41, 0x55]);
        assert_eq!(a, c);
        assert_eq!(hex(&start_calls()), "0004000000040001000400020004000300040004");
        assert_eq!(hex(&start_playing()), "00100000000400010004000600".to_owned() + "04000c" + "000c00010004000000040007");
    }

    /// Top-level parameters in order, as (id, value).
    fn params(mut b: &[u8]) -> Vec<(u16, Vec<u8>)> {
        let mut v = Vec::new();
        while b.len() >= 4 {
            let len = u16::from_be_bytes([b[0], b[1]]) as usize;
            v.push((u16::from_be_bytes([b[2], b[3]]), b[4..len].to_vec()));
            b = &b[len..];
        }
        v
    }

    /// The reference identification after a rejection of parameter 20 (its one retry),
    /// without route guidance parts.
    const REFERENCE_ID_NO_20: &str = "000f00005243443333302041495200000f00015243443333302d57435000001c00027263643333302d776972656c6573732d636172706c617900000900033030303100000a0004302e312e300000080005312e30000008000643015703000c000743004e0d4e0e570200050008000006000900000007000c656e000007000d656e00002b001100060000000100130001494150322d426c7565746f6f74680000040002000a00030102030405060024001800060000000200120001494150322d576972656c657373000004000200040004";

    #[test]
    fn identification_is_the_reference_byte_for_byte() {
        assert_eq!(hex(&identification("RCD330 AIR", [1, 2, 3, 4, 5, 6], &[])), REFERENCE_ID);
        assert_eq!(hex(&identification("RCD330 AIR", [1, 2, 3, 4, 5, 6], &[20])), REFERENCE_ID_NO_20);
        // no route guidance anywhere: no 0x52xx in the message lists, no parameter 30
        let b = identification("RCD330 AIR", [1, 2, 3, 4, 5, 6], &[]);
        assert!(params(&b).iter().all(|(id, _)| *id != 30));
        for p in [6, 7] {
            assert!(find_param(&b, p).unwrap().chunks(2).all(|c| c[0] != 0x52), "param {p}");
        }
    }

    #[test]
    fn identification_declares_every_wireless_message() {
        let b = identification("Car", [1, 2, 3, 4, 5, 6], &[]);
        assert_eq!(find_param(&b, 6).unwrap(), &[0x43, 0x01, 0x57, 0x03]);
        assert_eq!(find_param(&b, 7).unwrap(), &[0x43, 0x00, 0x4E, 0x0D, 0x4E, 0x0E, 0x57, 0x02]);
        let bt = find_param(&b, 17).unwrap();
        assert_eq!(find_param(bt, 3).unwrap(), &[1, 2, 3, 4, 5, 6]);
        assert!(find_param(&b, 24).is_some());
    }

    #[test]
    fn rejected_parameters_are_removed() {
        let b = identification("Car", [0; 6], &[20]);
        assert!(find_param(&b, 20).is_none());
        assert!(find_param(&b, 24).is_some());
    }

    #[test]
    fn wifi_config_layout() {
        let b = wifi_config(&ap());
        assert_eq!(find_param(&b, 1).unwrap(), b"S\0");
        assert_eq!(find_param(&b, 2).unwrap(), b"password\0");
        assert_eq!(find_param(&b, 3).unwrap(), &[2]);
        assert_eq!(find_param(&b, 4).unwrap(), &[36]);
    }

    #[test]
    fn start_session_layout() {
        let i = AirPlayInfo { port: 7000, device_id: "AA".into(), public_key: "PK".into(), source_version: "280.33.11".into() };
        let b = start_session(&ap(), &i);
        let w = find_param(&b, 1).unwrap();
        assert_eq!(find_param(w, 3).unwrap(), b"192.168.43.1\0");
        assert_eq!(find_param(&b, 2).unwrap(), &7000u32.to_be_bytes());
        assert_eq!(find_param(&b, 4).unwrap(), b"PK\0");
    }
}
