# Changelog

All notable changes to this project. Versions follow [Semantic Versioning](https://semver.org/): releases on `main`
are `X.Y.Z`; test builds from `develop` are `X.Y.Z-beta.N` and are not listed here one by one.

## [Unreleased]

### Faster start

- The Wi-Fi driver (`8821cu.ko`) is on flash uncompressed, in `fast/` with the other start-up files, instead of in
  `wifi.tar.gz`: no unpacking at the start, so the driver loads sooner and the radio's own start has more CPU
  (expected 0.3-1 s; to be seen in the car logs). About 650 KiB more on flash, still well inside the 8 MiB limit. A damaged driver still means no Wi-Fi with
  Bluetooth and the rest running.
- The native screen no longer reads the whole screen program (10 MB) again at every start to compare its SHA-256: the
  quick check before it starts (size, time, inode against the install's record) stays.

### Video while parked (in development)

- The car is offered to the iPhone as an AirPlay target for videos inside CarPlay. The iPhone's side only: a plain
  `http` MP4 is fetched through the iPhone and its frames are counted. Nothing is shown or heard yet, `https`, HLS and
  protected video are refused, and no picture is let through until the software knows the car's speed. See
  `docs/parked-video.md`.
- A one-time picture test from the SD card for a parked car (`wcp-videoclips`): three test clips on the CarPlay
  screen, to learn what the radio's own screen path can show. See `docs/carplay-video.md`.

### Turn directions from the iPhone (test, off)

- An optional directions test over Bluetooth or Wi-Fi, off by default.
- `wcp-navtest.txt` on a settings card (`bluetooth` or `wifi`) asks the iPhone for its turn directions and logs what
  comes in `wcp-nav.txt`, without road or place names. It also times 20 echoes of the radio's CAN
  chip. Without the file nothing changes. See `docs/switches-and-logs.md`.
- The test starts by itself when the card goes in: no restart of the radio, wireless CarPlay restarts once.
- `wcp-navdemo` on a card starts a made-up route on the instrument cluster (parked car only). It needs a changed program
  in the radio's CAN chip, which no package contains; without it the log only says so.
- With that program in the chip, the test also shows the iPhone's route (arrow, distance, street) and CarPlay's song
  (title, artist, album) on the instrument cluster. A call over the radio's own Bluetooth keeps the audio page; the song
  comes back after it. Three starts in a row that end soon after the first command to the chip: no more commands until
  another build is installed or the test ends. Seen working in one car.
- The arrow shows the junction's other roads and how sharp the turn is, and a bar runs down over the last 300 m. The
  street the car is on goes to the cluster too. The last stretch counts down to the destination and shows its name, a
  short step back of the phone inside a junction no longer flips the arrow, and "arrived" goes after 15 seconds.
- New directions reach the cluster within about 0.1 s instead of up to 0.5 s, and a new arrow goes out before the street
  names.
- Over the last 300 m the distance stands before the street name, in steps of 10 m: the cluster's own number goes in
  steps of 50 m, never below 100, and the bar hides it.
- "Keep left" and "keep right" use the cluster's own picture of a fork.
- The song's title is the big line of the audio page, with the artist above it and the album below; of a radio station
  its name.
- The cluster gets the arrival time in place of the minutes left, when the iPhone gives one. Only its page without an
  arrow has room for it: that page shows until 1.5 km before the turn, with the distance to it, then the arrow comes.
- Long street names are shortened ("Ulica" to "Ul."), emoji and signs the cluster has no picture for are left out, and
  Serbian Cyrillic goes out in Latin letters, because the cluster's fonts lack some of its letters.
- The audio page names the app that plays instead of always "CarPlay", and shows who calls during CarPlay. An iPhone
  that refuses the request for calls keeps song and directions.
- Without CarPlay's music the audio page shows what the radio itself plays: the FM or AM station, or the song over
  Bluetooth, from USB or SD.
- With a chip program that can do it, the directions test also sends the sign camera (Sign Assist) the road data a factory
  navigation sends while it knows nothing, later with the country, and logs what the camera answers. Seen on one car:
  speed signs on the cluster, together with "availability currently limited".
- An install keeps `wcp-navtest.txt`'s setting: the cluster works from the first start after it, without the card.

### Recovery

- `wcp-rescue`: the radio now restarts by itself once the updater is armed and the USB stick is there, no knobs; the
  stick may also go in later. It works from a card the radio cannot write, once per card. See `docs/recovery.md`.

### Settings page

- A new car name now also asks "Restart now" or "Later" on Back: the Wi-Fi name only changes when wireless restarts,
  so an iPhone paired before that still got the old one. A channel or Keep connected change made before the rename
  no longer loses its question.

### Logging

- Less logging while CarPlay runs, so the picture never waits on a log line: nothing is written per frame or every
  few seconds during a session. `translate.log` keeps the session's start and end, one summary per session (frame
  rate, frame rate in motion, hitches, gap totals, `wcpd`'s threads) and errors.
- Removed: `screen.log` and the CarPlay plug-in's screen frame counter (no more hook on every video frame, cable or
  wireless), `vmf.log` and the radio Bluetooth spy, `load.log`, `irq.log`, `threads.log`, the slow-start snapshots
  (`hmi-slow.txt`), the per-hitch packet capture, the periodic `stat`, `gaps` and heavy-scrolling lines, the
  keep-awake probe lines, the start's packet trace and full mDNS dumps, and the full `/command` and `/info` dumps
  (one short line each now). `udhcpd`'s output stays in RAM and is no longer in the logs.
- The session sampler only folds counters while a session runs; `wcpd`'s per-thread CPU is read at the start and end.
- Kept: `bt.log` and `btloop.log` (the radio Bluetooth fix), `cpu.log`, `result.log`, `native.log`, `hostapd.log`,
  `devplugin.log` and the radio's own records.

## [1.1.0] - 2026-12-30

Built from VW's 5624 update only. Test builds 1.1.0-beta.1 to beta.8 ran in the car; the radio Bluetooth loop fix
is proven in the emulator, not yet on a cold start in the car.

### Firmware

- 5614 is no longer a build base: the build takes VW's 5624 update only (`config/pins.env`, `./build.sh` with no
  `FW=` finds it in `firmware/`) and refuses 5614. A radio on 5614 installs the 5624 package directly: it carries
  VW's whole 5624 update. The emulator and the boot gate run 5624 only.

### VW 5624

- The build also accepts VW's stock 5624 update (`FW=…5624….tar ./build.sh`; see `firmware/README.md`), native screen
  included. This project's part is tested in the emulator only (boot gate, native-screen safety cases, App-Connect,
  Phones and Settings screens). The package installs over 5614 or 5624.
- 5624 keeps 20 MiB free for VW's later updates (5614: 24 MiB): with 24 MiB the first car install had too little room
  and installed only VW's part.
- 5624: our files may take up to 8 MiB on flash (was 5 MiB): a car had 29660 KiB free after the whole 5624 update
  with matching boot loader and kernel names (26752 with VW's: the updater then also keeps both on flash).
- Install: when our part does not fit on a flash that also wrote the radio's boot loader or kernel (a radio coming
  from an older VW version), `wcp-install.txt` says to flash the same package again; the next flash skips both and
  has about 3 MiB more room. The note also lists the updater's folder `/sysupdate/system`.
- The package names the boot loader and kernel a 5624 radio really runs (1.4.1, 5.1.10), so VW's updater no longer
  writes the same boot loader and kernel again at every flash.

### Wireless CarPlay

- Screen latency: the radio gets `latencyMs` 30 in the screen stream SETUP instead of the iPhone's 75 (a cable's
  frames are due about 29 ms ahead), so frames are due about 45 ms sooner. `latency=N` in `wcp-video.txt` sets
  another value, `latency=0` keeps the iPhone's.

- Car name: one name for Bluetooth, CarPlay and Wi-Fi. The Wi-Fi name is the car name with only A-Z, a-z, 0-9, spaces
  and `-` kept (at most 32 characters; nothing left = the default); the default is now `RCD 330 Air XXXX` for Wi-Fi
  too (was `RCD330-Air-XXXX`). It applies at the next start of wireless, never in a running session; the iPhone gets
  it with the Wi-Fi details. `wcp-oldname` keeps `RCD330-TEST`.
- Wi-Fi: the access point first tries the CarPlay profile of the commercial dongles: 20 MHz, no U-APSD, Apple's
  element with the name, maker and model, and Interworking in the association answer (as Apple asks). An iPhone that
  never joins it within 45 s drops it until the next install; `wcp-ap.txt` `wide` keeps the earlier 80 MHz first.
- Keep-awake on by default: while the iPhone's screen is still, a small packet every 20 ms, against the late first
  frame after a still spell. `wcp-ap.txt` `nokeepawake` turns it off.
- Wi-Fi: the access point tells the iPhone to use a shorter backoff (7 to 63 slots) and a 3 ms send window for
  normal data, where its video goes, so a frame goes out in one turn on the air. `wcp-ap.txt` `nowmmvideo` keeps the
  standard rules.
- Dongle pulled and plugged back in: while it is out, the check looks every second (was every 2 s, and it waited 2 s
  more once the dongle was back), so wireless starts again about 3 s sooner.

### On the radio's screen

- Native screen: a start in which the screen never draws (the radio woken with its screen off, e.g. at unlocking) no
  longer turns the native screen off. No drawing 60 s after the start, or no screen program 30 s after it, is no
  verdict any more, and starts that end without drawing are never counted (no "two in a row" rule any more: a radio
  woken with the screen off a few times reverted the screen on 5624). A screen that stays black: `wcp-rescue`.
- Car name: the keyboard opened from the Car name row sometimes came up as the radio's own Bluetooth-name keyboard (a
  timing race), with the radio's name filled in, and its OK then saved the typed text as the radio's own Bluetooth
  name. The row's keyboard now stays ours until it closes: our name in the field, and its OK never saves the radio's
  name. If your radio's own Bluetooth name was changed this way, set it back in the radio's Setup > Bluetooth > Name.
- Pop-ups: "Restart now?" is two lines (it was cut off); other pop-up lines over about 38 characters are
  shorter or wrapped at 38.

### Install, safety and recovery

- The radio's own Bluetooth re-init loop is stopped (on by default; emulator-tested only): when the radio's Bluetooth
  chip fails its set-up, `wcp-btloop` changes one instruction of the running `/opt/bt` in memory only (never on
  flash), so it tries once more and then stays in VW's own quiet off state instead of resetting the chip every ~15 s
  all drive. Healthy starts are never changed; the stock instruction goes back at the first good set-up. The place is
  found at build time in your own update (`src/wcp-btloop/spec.py`, pinned in `bt.pin`); no address is in the
  repository. Card switches `wcp-btloopfix-off` / `wcp-btloopfix` (watch only / default again) and `wcp-nobtloop`;
  log `wcp-btloop.txt`.

- Install room check: our files are counted at the size the radio's file system stores them (LZO-compressed; about
  1.1 MiB less than the raw count and still above the real use measured on three car installs), and an earlier
  install's native-screen files that this install replaces count as free. The 24 MiB kept for the updater is
  unchanged. The build image needs liblzo2 (rebuild it).
- Install: a "bad" mark written only because the screen never drew is set aside, so the native screen comes back.
- No more safe start: after two starts in a row in which the screen program showed nothing, the next start ran without
  our plug-in and without wireless. A radio woken with its screen off (car unlocked) looks the same, so this cost a
  drive its wireless CarPlay. Such starts are only logged now; the way back from a dark screen is `wcp-rescue`.

### Logs and diagnostics

- Screen log: `smotion` lines give the frame rate of the moving picture only (2-s windows of 300 kB/s or more: median,
  lowest, lower quarter, windows under 50 fps) for cable and wireless alike, every 10 s and at the session's end, so a
  download in the middle of a session has them too.

- Keep-awake log: each probe answered after 50 ms or more (or not within 100 ms) gets a line with its send time in
  ms; the round trip uses the kernel's arrival time, so a busy CPU does not add to it. The totals separate answered
  late from lost (the earlier `unanswered` also counted answers that came after 100 ms). Hitch lines add their time
  on the same clock and keep-awake's last answer before them.
- Logs: a start whose screen has not drawn by 18 s writes what every program is doing (state, CPU, wait point; the
  screen program's threads one by one) to `hmi-slow.txt`, again 15 s later and once it draws (log page:
  `radio/hmi-slow.txt`).
- Logs: no false "screen ask NOT answered" WARNING after the App key (carplayd's answer can go out just before the
  radio's request comes in).
- Logs: every name sent out (Bluetooth, iAP2, `/info`, Bonjour, Wi-Fi name, the car name keyboard's start text) gets
  one "name out" line per change, saying where it came from. `result.log`'s Bluetooth lines show the name in use, not
  the default.
- Log page: the native screen's records (`hmi-history`, `hmi-state`, the marks) are in the download.
- Wi-Fi: the iPhone's join line carries the wall clock, to line it up with `hostapd.log`.

### Development

- Build and tests: a warm full build takes about 1 min (independent stages in parallel; unchanged codecs skipped;
  `WCP_REUSE=1` for quick local builds). The rehearsal checks start-up safety only, and its conditional parts run
  when their code changed (`--all` runs everything). One emulator gate command, `tests/emulator/fast/gate.sh`, runs
  both emulators at once and prints one PASS/FAIL table.
- Build: the image's base, apt packages (one Ubuntu snapshot), pip packages (with hashes) and Ubuntu's source
  packages are pinned; the BusyBox 1.20.2 download is retried.
- Build: `wcpd` is rebuilt whenever its sources change, also when their file times are older than the last build
  (another checkout on the same build volume shipped the old `wcpd`).
- Emulator: dmaniaa's latest rcd330-fw and QEMU (the car-interface chip starts on its first access; more
  tolerant of a slow start). The boot gate and `emulator/run.sh` warn when a newer upstream exists (checked in the
  background once a day; `RCD330_NO_UPSTREAM_CHECK=1` turns it off); `emulator/check-upstream.sh` also counts the
  HMI rebuild's files.

## [1.0.1] - not released on its own (part of 1.1.0)

Build fixes found by building 1.0.0 from a fresh clone, as a newcomer. The radio side is unchanged but for the
RTL8821CU driver's build-time string.

- `./build.sh` on a fresh clone stopped at `no /work/build/fwlib/lib/libc.so.6`: the build now extracts the radio's
  own `/lib` from your update for `wcp-vmf`'s link (build volume only, never shipped).
- The RTL8821CU driver is built with `SOURCE_DATE_EPOCH` (its commit date): the same sources give the same
  `8821cu.ko`, so an unchanged checkout no longer warns that the payload differs from the release.
- `wcpd`'s plain build uses a target folder in the build volume and rebuilds its ARM target once from scratch on a
  stale `-Zbuild-std` error (`E0460` … `could not compile digest`).
- `./build.sh` writes the commit into the build details from the host and prints them at the end.
- `scripts/quick-build.sh` finds the update in `firmware/` or at `FW=` (it only looked in `~/rcd330`).
- Docs: requirements (disk, Docker), what the build downloads, time per stage, checking the result, troubleshooting.
- `scripts/fetch-deps.sh` retries a failed codec download 3 times (a TLS blip at downloads.xiph.org stopped a build).
- Docs from a second clean build: expected build details 1.0.1, disk use (no `src/wcpd/target/` in the checkout),
  quick-build's update lookup order and its `IMG`/`VOL` defaults, `curl:` errors in the checksum-mismatch row.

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

[Unreleased]: https://github.com/DinTonic/rcd330-noname-redux/compare/v1.1.0...develop
[1.1.0]: https://github.com/DinTonic/rcd330-noname-redux/releases/tag/v1.1.0
[1.0.0]: https://github.com/DinTonic/rcd330-noname-redux/releases/tag/v1.0.0
