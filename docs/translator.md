# The translator

The radio's CarPlay software (`carplayd`, AirPlay 210.81) only does cable CarPlay. The translator
(`wcpd --translate`, code in `src/wcpd/src/translate/`) stands in the middle:

- **towards the iPhone**, over Wi-Fi, it is a wireless CarPlay receiver: pairing, encrypted control and event
  channels, encrypted media;
- **towards the radio**, on `127.0.0.1:5000`, it is a cable iPhone: plain RTSP, the radio's own all-zero session key,
  AES-CTR video, plain audio.

How a whole session is set up (Bluetooth, the Apple chip, the Wi-Fi hand-over) is in
[how-it-works.md](how-it-works.md). This page is the AirPlay part.

Sources used throughout: the public wireless CarPlay captures and the wired receiver code in
[lvalen91/carplayd](https://github.com/lvalen91/carplayd) (a protocol reference; no code copied), the pairing labels
of shairport-sync / owntone `pair_ap`, UxPlay, the openairplay notes, mofman's Desay mod docs, and what this project
saw in the emulator with the radio's own `carplayd` and in the car.

## Who talks to whom

```
 iPhone ── Wi-Fi ──> wcpd --translate (port 7000) ── 127.0.0.1 ──> carplayd AirPlay server (port 5000)
   control  TCP  pair-verify, then encrypted frames │  plain RTSP, one connection per wireless session
   events   TCP  iPhone connects to our event port  │  we connect to the radio's event port
   screen   TCP  iPhone -> our data port            │  we connect to the radio's data port
   audio    UDP  iPhone -> our port; mic -> iPhone  │  plain RTP to the radio; mic from the radio
   timing   UDP  the radio's NTP requests ─────────────── relayed to the iPhone, replies back
```

The radio sends every return path to the control connection's peer, so everything comes back to the translator,
never straight to the iPhone.

## The requests

| Request | iPhone side | Radio side |
|---|---|---|
| Discovery | The Wi-Fi details go over Bluetooth iAP2 with our address and port; the translator advertises `_airplay._tcp` with its own key and the CarPlay feature bits | The radio's own Bonjour never appears on the dongle's Wi-Fi |
| `GET /info` | Answered by the translator: the radio's `/info` (fetched once), our identity, the display, touch device and modes the radio does not list, the audio formats of the chosen preset | `GET /info` once |
| `POST /pair-verify` (and `/pair-setup` if asked) | `hap.rs`: X25519 + Ed25519, then a ChaCha20-Poly1305 control channel | — (the radio has no pairing) |
| `POST /auth-setup` | Opened, re-sealed | Forwarded to the radio's own `/auth-setup`, which signs with the radio's Apple chip; the reply goes back |
| `SETUP` (session) | The iPhone's plist read; the reply carries **our** event and timing ports | Forwarded with our relay timing port and the session id in the radio's format, no key fields (so the radio uses its zero key); then we connect to the radio's event port |
| Timing | The radio's NTP requests go to the iPhone's timing port; the replies come back | The radio syncs to the iPhone's clock as with a cable |
| Events | The iPhone connects to our event port; frames sealed with the `Events-*` keys | Relayed to and from the radio's plain event connection (`changeModes`, `requestUI`, touch reports, night mode, Siri) |
| `RECORD`, `/command`, `/feedback`, `GET/SET_PARAMETER` | Opened | Forwarded with our own CSeq; the radio's status and body go back under the iPhone's |
| `SETUP` (streams) | Our ports in the reply | Forwarded with our radio-side ports |
| `TEARDOWN` | Opened | Forwarded; if the iPhone just disappears, the translator sends it |
| `POST /fp-setup` | 404, logged loudly (only an Apple TV profile asks for it) | — |

## Keys

| Key | Derivation | Direction |
|---|---|---|
| control | HKDF-SHA512(shared, `Control-Salt`, `Control-Write…` / `Control-Read…`) | swapped: the car reads with Write |
| events | HKDF-SHA512(shared, `Events-Salt`, `Events-Read…` / `Events-Write…`) | not swapped |
| stream output | HKDF-SHA512(shared, `DataStream-Salt` + stream id, `DataStream-Output-Encryption-Key`) | iPhone to car |
| stream input | … `DataStream-Input-Encryption-Key` | car to iPhone (microphone) |
| radio screen | SHA-512(`AirPlayStreamKey` / `AirPlayStreamIV` + decimal stream id ‖ 16 zero bytes), first 16 bytes; AES-128-CTR | translator to radio |

`shared` is the pair-verify X25519 secret. `cargo test` has known-answer tests for the radio key (checked against the
radio in the emulator), AES-CTR (NIST SP 800-38A) and ChaCha20-Poly1305 (RFC 8439). The HKDF labels have no published
vectors: they are pinned against Python's `cryptography`, which proves only that two implementations agree.

## Streams

| Stream | iPhone side | Translator | Radio side |
|---|---|---|---|
| 110 screen (TCP) | 128-byte header + body; video bodies sealed with ChaCha20-Poly1305 (header as AAD, frame counter nonce); codec config and keep-alives plain | Opens each video body and re-encrypts it with the radio's AES-CTR keystream, or hands it over unencrypted (below); a frame that does not open is dropped | The radio decrypts only video bodies, one continuous keystream |
| 100 main audio (UDP) | RTP, sealed per packet; the microphone goes back to the iPhone's port | Opens, sends plain RTP to the radio; seals the radio's microphone with the input key | plain RTP |
| 101 alt audio (UDP) | as 100, no microphone | as 100 | as 100 |
| 102 buffered media | Offered only by the `opus` preset (below) | Decoded to PCM onto the radio's 100 | — |

**One encryption less.** The device plug-in runs inside `carplayd`. After a key handshake through files in RAM (the
translator publishes the stream's radio key; the plug-in acknowledges only a matching key; the translator goes ahead
only on a matching acknowledgement) the translator hands the screen stream over unencrypted and the radio skips its
decrypt for that one stream. Any mismatch, or no acknowledgement, keeps the normal re-encryption. This saves a full
AES pass over every video byte on the radio's single core.

## Audio presets

The radio plays PCM only; over Wi-Fi the iPhone refuses a PCM-only offer (reported by mofman's Desay mod, and seen
here). The preset comes from `wcp-audio.txt` (default `opus`):

| Preset | Offered to the iPhone | What the translator does |
|---|---|---|
| `opus` (default) | Opus 16 kHz mono for voice (Siri, calls) and 48 kHz for alerts on 100/101; AAC-LC 48 kHz stereo on 102 for media; PCM only as the compatibility entry | Media: a jitter queue, FFmpeg's AAC decoder, paced on its own clock after a prebuffer, into the radio's 100. Voice: libopus decode as it comes. Microphone: collected into whole 20 ms frames, Opus-encoded, sealed |
| `pcm-typed` | Typed PCM entries from the radio's own masks | Relays |
| `pcm` | The radio's own lists, byte for byte | Relays |

Optional lines in the file tune it (`prebuffer_ms`, `mic_bitrate`, `pcm_order`); anything not understood is logged
and ignored. Nothing in these paths can end a session: a packet that does not open or decode is counted and
becomes silence of the same length.

## The radio side

The translator drives the radio's screen software the way a cable iPhone's arrival does, through a small helper,
`wcp-vmf` (`src/wcp-vmf`), on the radio's internal message bus (VMF). The helper is linked at run time against the
radio's own client library, which a static `wcpd` cannot load.

**Begin** (at the end of the iPhone's Bluetooth set-up, so the CarPlay page is on screen while the iPhone still joins
the Wi-Fi):
1. refuse, sending nothing, if a cable device is present, the dongle is gone, or the last start for this phone failed
   less than two minutes ago;
2. write the plug-in's flag file (below);
3. announce a device (a cable-style "device added" with the CarPlay app bit), then the phone's name and a stable
   serial made from its Bluetooth address (so the radio's phone list knows the same phone again), then
   "authenticated" and "identified";
4. wait for the radio's CarPlay start request and for port 5000 to listen;
5. relay the iPhone's session.

**End** (TEARDOWN, the iPhone gone, the dongle pulled, a failed start): remove the flag, wait briefly for the radio's
CarPlay app to close, then send "not authenticated" and the device removal. **With a cable device present nothing is
sent:** the radio's own messages for the real phone are then the right ones.

**Idle sessions.** `carplayd` ends a session that has seen no request for about 30 seconds. A cable iPhone keeps
sending `/feedback`; an idle wireless iPhone sends only small keep-alives the radio never sees. So when the iPhone is
quiet the translator sends `/feedback` itself (never doubling the iPhone's own). Without this, switching to FM ended
the session.

**Standby.** `wcpd --power-watch` follows the radio's power mode. At standby a running session is kept for the
Keep-connected time (2 minutes by default) and ended after it; new sessions wait for the wake. On wake the translator
redials the iPhone, and `run.sh` restarts Wi-Fi and Bluetooth if no session comes back.

## Cable CarPlay comes first

The translator's guard reads sysfs and `/proc` every 0.5 s. "Cable" is any of: an Apple USB device on the port, a
`usb0` network interface in use, or someone else connected to `carplayd`'s port 5000. "No dongle" is `wlan0` gone.

| Situation | What happens |
|---|---|
| A cable iPhone (dongle out: the car has one port) | No `wlan0`: no session, port 5000 never touched; the stock path runs untouched |
| Dongle pulled mid-session | Within 0.5 s: TEARDOWN to `carplayd`, every socket closed, the end messages sent |
| Dongle back | The access point comes back (`run.sh`); the next iPhone connection is a new session |
| A cable appears during a wireless session (only with a hub) | The session ends; if another client already holds `carplayd`'s session, the translator closes its sockets without a TEARDOWN |

## The plug-in's flag

`/tmp/wcp/wireless-session`, three lines (`pid=`, `if=`, `up=`), written to a temporary name and renamed; rewritten
every 5 s while waiting (the plug-in accepts it only when under 60 s old); removed on every exit and at `wcpd`'s
start. See [dual-mode-plugin.md](dual-mode-plugin.md).

## Logs

| File (card / `car.local`) | What |
|---|---|
| `wcp-translate.txt` / `translate.log` | Everything: requests, VMF sends, and a `stat` line every 2 s |
| `wcp-vmf.txt` / `vmf.log` | The message-bus view only, uptime-stamped; at 1 MiB it moves to `.1` |

A `stat` line: `fps_in`/`fps_out` (frames in and out), `drop`, `mbit`, `rewrap_us` (time per frame), `write_us`,
`gap_ms` (longest gap between frames), audio counters (`aud_in`, `aud_out`, `aud_bad`), touch reports (`hid`),
`/feedback` count (`fb`), CPU of the radio, `wcpd` and `carplayd`, and the load. A frozen stream shows `fps_in=0`
lines, because the reporter runs on its own clock.

## Code layout (`src/wcpd/src/translate/`)

| File | What |
|---|---|
| `mod.rs` | Entry, listener, one control connection = one session, request routing, the idle `/feedback`, session end |
| `keys.rs` | Every derivation and cipher above, with the known-answer tests |
| `media.rs` | Timing relay, screen re-wrap, audio relay and microphone uplink |
| `skipenc.rs` | The key handshake for handing the screen over unencrypted |
| `events.rs` | The event-channel bridge |
| `info.rs` | The iPhone's `/info` |
| `radio.rs` | The plain RTSP client to port 5000, and the cable/dongle guard |
| `rtsp.rs`, `plist.rs` | Message and binary-plist codecs |
| `vmf.rs` | The radio side over VMF, the flag file, the VMF log |
| `stats.rs` | The timing and frame-rate lines |
| `audio.rs`, `audio_session.rs`, `transcode.rs`, `codec.rs` | The audio presets, the stream mapping, the decode/encode paths, the FFmpeg/libopus wrapper |

`hap.rs` (pairing) is shared with the rest of `wcpd` and is not changed by the translator.
