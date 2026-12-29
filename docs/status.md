# Status

Tested on one Volkswagen RCD 330 "Noname" (`6RD035187B`, hardware 541, software 5614) in one car, with one
ALFA Network RTL8821CU dongle (`0bda:c820`) and one iPhone. "In the car" means seen working on the real radio in its
logs (or, where marked, reported by the tester), not proven over months of driving. The rows below were seen with
packages built on 5614. 5614 is no longer a build base: the package is now built on VW's 5624 update, and a radio on
5614 installs it directly; this project's part on 5624 is tested in the emulator.

> [!NOTE]
> **What ran in the car on 26 Dec 2026** is the last test build, which has 1.0.0's features and defaults (wireless,
> the native screen and the settings page on after the flash, no card needed). The 1.0.0 package built from this
> repository differs from it in how it is built (the native screen patch is made at build time by the locator), in
> log and version texts, and in the build information shown on System information (the native screen's code is
> recompiled for it). That package itself has not been flashed in a car yet.

## Features

| Feature | State |
|---|---|
| Install through the radio's own updater, from a USB stick; room check; logs of the install | In the car |
| Cable CarPlay through this project's plug-in wrapper, normal sound | In the car |
| Bluetooth pairing from Settings > General > CarPlay, the radio's Apple chip accepted, the iPhone joins the car's Wi-Fi | In the car |
| **Wireless CarPlay**: picture, touch, music (AAC) | In the car, many sessions |
| Up to 60 fps; whole sessions with 0 dropped frames | In the car, several sessions |
| FM (or another source) then APP: back to CarPlay | In the car |
| Comes back by itself at each start (known phone, no action on the iPhone) | In the car |
| Session kept through a short stop (standby and wake) | In the car |
| Dongle pulled out and plugged in again | In the car |
| Cable CarPlay with the dongle unplugged | In the car |
| Cable CarPlay right after a wireless session (dongle pulled, cable in) | In the car |
| Steering-wheel next/previous during wireless CarPlay | In the car (reported by the tester) |
| 5 GHz access point at 80 MHz | In the car |
| 5 GHz CarPlay profile (20 MHz, full Apple element, Interworking) and keep-awake | In the car since beta.3, being judged |
| WMM rules for the iPhone's video, per-probe keep-awake log | Built, not yet in the car |
| Siri from the steering-wheel button (microphone stream up, Siri listens and answers) | In the car |
| "Hey Siri" over wireless | In the car (reported by the tester) |
| Day/night switching of the CarPlay screen | Reported in the car |
| Log download page at `http://car.local` on the car's Wi-Fi | In the car |
| Native App-Connect screen: Phones and Wireless buttons in the radio's own bar, the radio's own pop-ups | In the car, from a private patch |
| Native screen in **public builds** (hook sites found by the build-time locator in your own update file) | Built and checked in the emulator; for the same link sources the locator made the same patch as the one tested in the car. Not flashed in a car yet |
| Phones list: forget a phone, add a phone | In the car |
| Phones list: switch the car between two known iPhones | Not tried yet (one iPhone) |
| Disconnect pauses wireless (the dongle keeps power); Turn on brings it back | In the car (earlier test builds reconnected slowly or not at all) |
| Wireless > Turn off / Turn on | In the car (back in about 5 s). A reconnect within about 10 s of the iPhone leaving often failed; the fix (the radio holds the Wi-Fi details until 12 s after the iPhone left) is not yet confirmed in the car |
| A bad native start falls back to the radio's own screen and puts the radio's own file back | Emulator only |
| Two starts in a row in which the native screen never appeared bring the radio's own screen back for one start; three such rounds turn it off | Host tests only (changed after a 1.0.0 car log: a start woken with the screen off had turned the native screen off) |
| `wcp-rescue` (starts the radio's updater without its screen program) | Emulator only |
| Early dongle start (drivers and Bluetooth load right after start-up) | Ran in the car once |
| Settings page (Wireless on/off, Keep connected, Wi-Fi channel, log page, Reset) | In the car (opened and used; not every row checked one by one) |
| Car name typed with the radio's own keyboard | In the car: saved and applied to Bluetooth at once. Known issues below |
| Everything on after the flash, no card needed (wireless, normal mode, native screen) | In the car |
| Phone calls | Not tried yet |
| Navigation prompts | Not tried yet |
| Going back to stock by flashing the plain VW update | Emulator only |
| A radio on 5614 flashed with the 5624 package | VW's part: yes, on a car. Ours was refused there for room (fixed since: 20 MiB margin, matching boot loader and kernel names); a second flash installed it. Not yet seen in one flash |
| Software older than 5614 or newer than 5624 before the flash (older: update; newer: downgrade) | Not tried |

## Numbers from the car

- Switch-on to the first CarPlay picture with a known iPhone: about 32-33 s in the starts measured.
- Video: about 52-56 fps while moving, cable about 57; peaks at 60; short pauses mostly in the first minute.
- Radio CPU during a wireless session: about 54 % on average in the latest sessions, of which the translator
  (`wcpd`) about 16 % (99-100 % before the CPU work described in [carplay-video.md](carplay-video.md)).
- Latest sessions: 0 dropped frames, 0 audio errors.

## Known limits

- One radio, one iPhone, one dongle. No software version other than 5614 and 5624 has been tried.
- Short picture pauses, mostly in the first minute of a session.
- In the latest sessions the picture pauses were about 50 ms each; most were frames the iPhone held back in its
  Wi-Fi power save before they reached the radio.
- The car-name keyboard sometimes opened with the radio's own Bluetooth name filled in, and its OK then changed the
  radio's own Bluetooth name. Fixed after 1.0.1 (not yet checked in the car). If your radio's Bluetooth name was
  changed this way, set it back in the radio's Setup > Bluetooth > Name.
- After the car name is changed, an iPhone that paired before may keep showing the first name it saw.
- In the latest test some sessions ended after about a minute; whether the tester ended them is not yet checked.
- The radio restarts only with the two knobs (or a power cycle). This project never restarts the radio by itself:
  a software restart bypasses the chip that runs the amplifier and breaks the radio's sound
  ([clean-restart.md](clean-restart.md)).
- Only RTL8821CU dongles, one at a time ([dongles.md](dongles.md)).
- No tested recovery without the radio's menu ([recovery.md](recovery.md)).

## Ideas

- Smoother scrolling (less translator CPU, the iPhone's late frames).
- Calls with the same Bluetooth hand-over a cable does.
- Navigation arrows on the instrument cluster (risky: needs the radio's car-interface chip).
- Wireless Android Auto (research only).
