# CarPlay video: frame rate and smoothness

The radio advertises a 800×480 display at 60 fps. In the car, wireless CarPlay runs at about 52-56 fps while moving
(cable about 57), with peaks at 60 and short pauses mostly in the first minute of a session. This page explains what
limits it, and what the code does about it. The rule for every change: **never cap the frame rate**; make the radio's
side cheaper instead.

## How the iPhone decides

- **The receiver has almost no knobs.** The only frame-rate input is `maxFPS` in the display entry of `/info`, and it
  is a ceiling, not a request. There is no message from the receiver that asks for more frames.
  (catplay's source, UxPlay's docs.)
- **The iPhone paces itself.** Apple's design for real-time screen sharing prepares the next frame only when the
  previous one has (nearly) left its send buffer (S. Cheshire, "Source Buffer Management", IETF draft). A slow link
  or slow acknowledgements from the receiver then lower the frame rate **at the source**: the frames are never made.
  So a stall anywhere (radio CPU busy, USB or Wi-Fi receive backlog, Wi-Fi retries, the iPhone's radio away on another
  channel) looks exactly like "the iPhone sent fewer frames".
- **A still picture sends nothing.** A finger held still on a list shows nothing new, so a gap there is expected;
  only gaps while the picture should change matter.
- **Apple devices leave the Wi-Fi channel briefly for AWDL** (AirDrop and friends) unless the network is on one of
  AWDL's social channels (44 or 149 at 5 GHz): 30-90 ms spikes about once a second have been measured on Macs.

## Where the time goes on the radio

The radio has one Cortex-A9 core at 800 MHz. Before the CPU work below, it sat at 99-100 % while scrolling, and both
the translator and `carplayd` waited for the CPU. Every video byte passes the dongle's USB driver, the translator
(open the iPhone's ChaCha20-Poly1305), and `carplayd` (AES-CTR decrypt, then the screen plug-in).

## What the code does

| Measure | Where | Why |
|---|---|---|
| ARMv7 NEON assembly (OpenSSL's CRYPTOGAMS) for the screen re-wrap | `src/wcpd/asm/`, `translate/media.rs` | 2-4 times faster than portable Rust on this core |
| Screen handed to `carplayd` unencrypted after a key handshake | `translate/skipenc.rs`, `src/plugin/wcpdev.c` | Saves the second full AES pass over every video byte ([translator.md](translator.md#streams)) |
| USB receive batching in the dongle's driver (about 3 ms) | `kernel/patches/13-*` | Fewer interrupts and wake-ups per frame |
| Priority marks for touch and timing packets (and IPv6 WMM priority in the driver) | `translate/media.rs`, `kernel/patches/12-*` | Touch and clock packets jump the queue on the air |
| `TCP_NODELAY` on the event sockets, quick acknowledgements on the screen socket | `translate/` | The iPhone's pacing waits for our acknowledgements |
| Real-time priority for the screen, touch and audio threads, and a priority boost for `carplayd` during a wireless session | `translate/media.rs`, `src/boot/run.sh` | The video path is not starved by background work |
| The radio's SD-card watcher polls once a second instead of ten times | `src/wcp-racecalm` | About 5 % of the CPU back |
| Logs written at low priority and copied to the card only outside a session | `src/boot/run.sh` | No card writes while CarPlay runs |
| 5 GHz access point on channel 44 by default (an AWDL social channel): first the CarPlay profile of the commercial dongles (20 MHz, no U-APSD, Apple's element with name, maker and model, Interworking), then 80 MHz, then 20 MHz | `src/boot/run.sh`, `config/hostapd*` | As Apple and the dongles do it; an iPhone that never joins drops the profile; settings page and `wcp-ap.txt` change it |
| Keep-awake: a small packet to the iPhone every 20 ms while its screen is still | `translate/keepawake.rs` | Against a late first frame after a still spell (its power save) |
| WMM for normal data: backoff 7-63 slots, 3 ms send window | `src/boot/run.sh` (hostapd) | The iPhone's video frame out in one turn on the air |
| Dongle power saving and USB autosuspend off | `src/boot/run.sh` | No wake-up latency |
| Screen `latencyMs` 30 to the radio (the iPhone asks 75 on Wi-Fi) | `translate/media.rs` | Frames due about 45 ms sooner, as on a cable; `latency=0` in `wcp-video.txt` keeps the iPhone's |

The settings page's Wi-Fi channel and the `wcp-video.txt` / `wcp-ap.txt` card files (see
[switches-and-logs.md](switches-and-logs.md)) change some of these for tests.

## Measuring

- The translator writes a `stat` line every 2 seconds (`translate.log`, card `wcp-translate.txt`): frames in and out,
  drops, time per frame for the re-wrap and the write, the longest gap, CPU of the radio, `wcpd` and `carplayd`
  ([translator.md](translator.md#logs)).
- `wcp-screen.txt` / `screen.log`: frames per second as the radio's screen plug-in sees them, for cable and wireless,
  so the two can be compared with the same logging.
- Gap histograms: `gaps:` / `gapsum:` in `translate.log` and `sgaps` in `screen.log` (cable and wireless, same bins).
  They split each gap into "the iPhone made no frame", "arrived late" and "ours"
  ([translator.md](translator.md#gap-lines)).
- `wcp-load.txt`, `wcp-cpu.txt`, `wcp-irq.txt`, `wcp-threads.txt`: load, per-program CPU, interrupts and scheduling
  during the session.

## Ideas not done

- Advertising AP settings like commercial dongles (DTIM 1, short beacon interval, an Interworking element): small
  expected effect.
- Logging the iPhone's own streaming statistics, if the screen stream carries them.
- Lowering `maxFPS` (the fix some commercial dongles offer) is **not** wanted: smoother but fewer frames.

## Sources

- Apple, WWDC 2017 session 717 "Developing Wireless CarPlay Systems": https://developer.apple.com/videos/play/wwdc2017/717/
- S. Cheshire, "Source Buffer Management": https://www.ietf.org/archive/id/draft-cheshire-sbm-04.txt
- catplay (open-source wireless CarPlay dongle): https://github.com/catplay-labs/catplay
- UxPlay: https://github.com/FDH2/UxPlay
- Unofficial AirPlay protocol notes: https://openairplay.github.io/airplay-spec/
- AWDL latency (IIJ research, reported): https://www.theregister.com/2025/10/23/apple_airdrop_awdl_latency_research/
