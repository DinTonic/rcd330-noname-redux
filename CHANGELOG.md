# Changelog

All notable changes to this project. Versions follow [Semantic Versioning](https://semver.org/): releases on `main`
are `X.Y.Z`; test builds from `develop` are `X.Y.Z-beta.N` and are not listed here one by one.

## [Unreleased]

Nothing yet.

## [1.0.0] - 2026-12-26

The first public release. Nothing from Volkswagen, Visteon or Apple is included: you build the package from your own
VW 5614 update. What ran in the car is listed in [docs/status.md](docs/status.md).

### Wireless CarPlay

- Wireless CarPlay on the VW RCD 330 "Noname" (`6RD035187B`, software 5614) with one RTL8821CU Wi-Fi and Bluetooth
  dongle, through the radio's own CarPlay software (`wcpd --translate`): picture up to 60 fps, touch, music, Siri
  from the steering-wheel button, steering-wheel next/previous.
- Pairing from the iPhone's Settings > General > CarPlay; the Wi-Fi password is sent over Bluetooth.
- Automatic reconnect to a known iPhone at every start; the session is kept through a short stop (Keep connected,
  2 minutes by default).
- AAC and Opus decoded to the PCM the radio plays; the car's microphone encoded to Opus.
- 5 GHz access point at 80 MHz (channel 44 by default, 20 MHz fallback).
- Cable CarPlay unchanged: with the dongle out the radio is stock; a cable iPhone always wins; pulling the dongle
  stops the wireless side cleanly; a dongle plugged in later is picked up.

### On the radio's screen

- Native App-Connect screen: Phones and Wireless buttons in the radio's own bar, the radio's own pop-ups, the
  iPhone's name in the tile. Built at the flash into the radio's screen program, with the original kept twice and put
  back by itself after a bad start. The hook sites are found at build time in your own update file (the locator);
  a package built from a public clone has not been flashed in a car yet.
- Phones list: known phones, forget a phone, add a phone, hand the car to another known iPhone (switching between two iPhones not tried yet).
- Disconnect pauses wireless; Turn on brings it back.
- Settings page: Wireless on/off, Keep connected, Wi-Fi channel, the log page, Reset settings.
- Your own car name for Bluetooth and CarPlay, typed with the radio's keyboard (known issues in
  [docs/status.md](docs/status.md)).

### Install, safety and recovery

- One install package: the complete VW 5614 update plus this project's files, installed through the radio's own
  updater; a room check; at most 6 MiB on flash; every file checked by SHA-256.
- Everything on after the flash: no SD card needed for wireless, the native screen or the settings page.
- Never an automatic restart; never an automatic wireless-off.
- Bad native starts fall back to the radio's own screen: a crash, a frozen screen or buttons that stop working, and
  two starts in a row in which the native screen never appeared.
- Card switches to turn things off: `wcp-off`, `wcp-nativeui-off`, `wcp-settingspage-off`, `wcp-resetsettings`, and
  `wcp-rescue` (the radio's updater without its screen program).
- Back to stock by flashing the plain VW 5614 update.

### Logs and diagnostics

- Full logs of every start on any SD card left in the radio (`wcp-logs/`, capped at 50 MiB).
- A read-only log page at `http://car.local` on the car's Wi-Fi, with a one-tap download.
- Frame-rate, CPU and timing lines during a session.

### Development

- Builds from source in Docker from pinned sources; refuses any update file but the pinned 5614 one.
- Boot-safety rehearsal under the radio's own shell version; a native macOS emulator of the whole radio; an emulator
  boot gate; CI for everything that needs no VW file.

[Unreleased]: https://github.com/DinTonic/rcd330-noname-redux/compare/v1.0.0...develop
[1.0.0]: https://github.com/DinTonic/rcd330-noname-redux/releases/tag/v1.0.0
