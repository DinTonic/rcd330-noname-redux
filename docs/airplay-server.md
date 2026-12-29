# Background: the radio's AirPlay server

What a cable iPhone talks to on this radio (AirPlay 210.81, inside `carplayd`; analysed on software 5614), and so what the
translator has to look like on its radio side. This page describes behaviour only: what the server accepts, what it
sends and what it expects. It was worked out by reading the radio's programs and by running the radio's own
`carplayd` in the emulator; no part of the radio's software and no position in it is in this repository.

Marks: **[radio]** read in the radio's programs; **[emulator]** seen with the radio's own `carplayd` in the emulator;
**[public]** public protocol knowledge (lvalen91/carplayd's receiver code, UxPlay, the openairplay notes);
**[inferred]** nobody has seen it.

## In short

- **Port:** TCP 5000, IPv4 and IPv6, on **all interfaces** (also `127.0.0.1`); if 5000 is taken it falls back to a
  random port. **[radio]**
- **No pairing:** no `/pair-setup`, `/pair-verify` or `/fp-setup`. The control channel is plain RTSP. **[radio]**
- **`/auth-setup` (MFi-SAP) is optional:** it does not gate the session. **[radio]**
- **Screen:** video frames are always decrypted with AES-128-CTR, from a 16-byte session key: the one the client sends
  in SETUP, otherwise **16 zero bytes**. **[radio, emulator]**
- **Audio is not decrypted at all:** plain RTP. **[radio]**
- So the translator controls every key on the radio side. It must open what the iPhone sends (ChaCha20-Poly1305) and
  re-encrypt only the video bodies.

## Listening and Bonjour

- One listener per address family, bound to the wildcard address; the server runs as long as one of the two works,
  so a kernel without IPv6 still gets IPv4. No device or address filter. **[radio]**
- Every other socket (timing, events, screen, audio) is ephemeral, in the family of the control connection's peer.
  **[radio]**
- The radio registers `_airplay._tcp` through its mDNS daemon, with `deviceid`, `features`, `flags`, `model` and
  `srcvers=210.81`, and **no pairing key**. The feature word equals a genuine CarPlay head unit's low word, with only
  the "Car" bit of the high word. **[radio; bit names public]**
- If that registration reached the dongle's Wi-Fi, the iPhone could see the radio's own receiver next to the
  translator's; this project keeps it off the Wi-Fi.

## Requests

Each request is answered in its own protocol (`RTSP/1.0`, or `HTTP/1.1`); every reply carries
`Server: AirTunes/210.81`. There is no authentication check before dispatch. **[radio]**

| Request | What it does | Needs |
|---|---|---|
| `OPTIONS *` | Lists methods; ANNOUNCE, PAUSE and FLUSH are listed but answered 404 (FLUSH: 501 in the emulator) | — |
| `GET /info`, `POST /info` | Server info as a binary plist | — |
| `POST /auth-setup` | MFi-SAP: a 33-byte body, signed through the radio's Apple chip daemon | — |
| `POST /command` | `modesChanged`, `requestUI`, `updateFeedback` | a session |
| `POST /feedback` | The client's keep-alive | a session |
| `SETUP` | Session, then streams (binary or XML plist; anything else 400) | — |
| `RECORD` | Starts the session | a session, else 455 |
| `GET_PARAMETER`, `SET_PARAMETER` | Properties | a session, else 455 |
| `TEARDOWN` | Some streams, or the whole session | — |

Also: a second client's SETUP either takes over the session or is refused, by a setting **[radio strings, inferred
policy]**; after RECORD the server watches the control socket's interface and ends the session if it goes down
**[radio]**; a session with no request and no media for about 30 seconds is ended **[car]** (the translator sends
`/feedback` itself while the iPhone is quiet).

## SETUP

- **Session:** the radio reads the client's identity keys (`deviceID`, `name`, `model`, `sessionUUID` as data, the
  client's `timingPort`, optional key fields) and replies with its own `eventPort` and `timingPort`. With no key
  fields it uses the zero key. **[radio, emulator]**
- **Streams:** `110` screen (TCP: the radio listens on a `dataPort`), `100` main audio and `101` alt audio (UDP), each
  with a `streamConnectionID`. The radio skips stream types it does not know, among them `102` (buffered media).
  **[radio]**

### Stream encryption on the radio

```
key = SHA-512("AirPlayStreamKey" + decimal(streamConnectionID) ‖ sessionKey16)[0:16]
iv  = SHA-512("AirPlayStreamIV"  + decimal(streamConnectionID) ‖ sessionKey16)[0:16]
```

AES-128-CTR, one continuous keystream across all frames of a stream. The screen stream is a repeated 128-byte header
(body size little-endian in bytes 0-3, an opcode in byte 4) plus a body; only video bodies (opcode 0) are decrypted,
the codec configuration and keep-alives are plain. **[radio, emulator byte for byte]** This is the derivation UxPlay
uses for legacy mirroring. **[public]**

## Radio to iPhone

- **Event channel:** the radio listens on its `eventPort`; once the client connects, the radio is the HTTP client and
  sends plain `POST /command` plists: `changeModes`, `requestUI`, `forceKeyFrame`, `requestSiri`, `setNightMode`,
  `setLimitedUI`, and `hidSendReport` (touch and buttons). **[radio strings, emulator]**
- **Timing:** the radio sends NTP-style requests to the client's `timingPort`; the client answers. **[radio, emulator]**
- **Microphone:** type 100 RTP from the radio to the client's `dataPort`. **[radio]**
- **Every return path goes to the control connection's peer**, so with the translator as the client everything comes
  back to the translator. **[radio]**

## What a wireless iPhone does instead [public]

Wi-Fi details over Bluetooth iAP2, then `_airplay._tcp` with a pairing key, `GET /info`, `/pair-setup` (SRP-6a,
transient or MFi-signed) and `/pair-verify` (X25519 + Ed25519), then a ChaCha20-Poly1305 control channel, an encrypted
event channel, and streams sealed with keys derived from the pair-verify secret. SETUP carries no key fields. The
translator does all of that and turns it into the cable-style session above: [translator.md](translator.md).
