# How it works

The radio's CarPlay software (`carplayd`, CarPlay 210.81) speaks cable CarPlay only: AirPlay over the USB network a
cable iPhone brings up. It has none of what wireless CarPlay adds: no Bluetooth set-up of the Wi-Fi, no wireless
AirPlay pairing (pair-setup, pair-verify), no encryption of the AirPlay channel, and it plays only PCM sound, while a
wireless iPhone sends AAC or Opus. The Desay version of this radio has a newer CarPlay with all of that built in;
this one does not, so instead of switching wireless on, this project puts a **translator** between the iPhone and the
radio.

The radio's screen, sound and CarPlay programs stay the radio's own. What the update adds lives in `/opt/wcp` (files
on flash, checked at every start) and in a RAM disk while it runs, plus two background lines in the radio's start
script and, for the native screen, a reversible change to the radio's screen program.

## A CarPlay session

1. **Bluetooth.** `wcpd` makes the dongle visible as **RCD 330 Air XXXX**. The iPhone pairs (from Settings > General
   > CarPlay) and opens iAP2 over Bluetooth.
2. **Authentication.** `wcpd` answers Apple's accessory authentication with the radio's own Apple chip, then
   identifies the car as a wireless CarPlay accessory.
3. **Wi-Fi hand-over.** `wcpd` sends the access point's name and password (`hostapd`, WPA2, 5 GHz, 20 MHz
   like the commercial dongles, with 80 MHz and other fallbacks). The iPhone joins and gets an address from `udhcpd`.
4. **AirPlay pairing and encryption.** The iPhone connects to the AirPlay server that `wcpd` announces on the Wi-Fi
   and expects wireless-era pairing and an encrypted channel. `wcpd` does both itself, since the radio cannot.
5. **Translation.** `wcpd` opens a session into the radio's own `carplayd` that looks like a cable connection. Video
   and touch pass through (re-wrapped for the radio, with ARMv7 NEON crypto); sound is decoded from AAC/Opus to PCM,
   and the car's microphone is encoded for the iPhone.
6. **Screen.** Through `wcp-vmf`, the radio's screen software gets the same messages as for a cable iPhone, so the
   APP key, switching to FM and back, and the radio's own pages behave as with a cable.
7. **Device plug-in.** `wcpdev.so` sits in front of the radio's CarPlay device plug-in, passes every call through
   unchanged and only adds "network ready" while a wireless session runs and no cable iPhone is connected.

## Parts

| Part | What it does |
|---|---|
| Kernel modules (`cfg80211`, Bluetooth, `rfcomm`, `btusb`, `8821cu`) | Drivers for the dongle, built from the radio's Linux 3.0.35 tree so every symbol CRC matches the radio's own kernel (checked at each build) |
| `wcpd` (Rust, `src/wcpd`) | Bluetooth pairing, iAP2, Wi-Fi hand-over, known phones and names, the AirPlay server and its pairing and encryption, the translation into `carplayd`, audio decoding and encoding, the log page |
| `hostapd`, `udhcpd` | The access point and its addresses |
| `wcpdev.so`, `wcpbind` (`src/plugin`) | The dual-mode device plug-in, put in front of the radio's own with bind mounts (no write to flash) |
| `wcpcm.so` (`src/plugin`) | Hides the dongle from the radio's phone manager, which would take it for an Android phone |
| `wcp-vmf` (`src/wcp-vmf`) | `wcpd`'s line on the radio's internal message bus (a small helper linked against the radio's own client library on the radio, at run time) |
| `hmiprep` (`src/hmiprep`) and the native screen | Applies the native screen change to the radio's screen program at the flash, checks it at every start, undoes it |
| `rtk-btfw`, `wcp-eject`, `wcp-racecalm`, `wcp-btloop` (one program, `wcp-multi`) | The dongle's Bluetooth firmware; ejecting a driver-CD dongle; making the radio's SD-card watcher poll once a second instead of ten times (about 5 % of the CPU); ending the radio's own Bluetooth re-init loop (below) |
| `boot.sh`, `run.sh` (`src/boot`) | Start-up: check every file, bind the plug-in before `carplayd` starts, start the dongle side, watch cards, the dongle and standby, copy logs |
| `after_install.sh`, `full_after.sh` (`src/boot`) | The install step that runs after VW's own install has succeeded |

## The native screen

App-Connect's Phones and Wireless buttons, the pop-ups and the settings page are drawn **inside the radio's own screen
program**, with its own buttons, fonts and frames. That needs small changes to that program:

- The change is made **at the flash**, on the radio, from your own copy of the program. It is written in one atomic
  step, only after it has been proven that the changed file plus the kept undo data give the original back exactly;
  the undo data are kept twice.
- **This repository holds no part of the radio's program and no table of positions in it.** The places to hook are
  found at build time in the screen program of your own update file, by a locator that matches code patterns and
  refuses anything it cannot match exactly (`src/native/locator`). The native screen's own code is
  `src/native/link`. If the locator cannot match your file, the build goes on with the radio's own screen and says why.
- Every start is judged; a bad start (a crash, a stopped screen program, a damaged file) turns the native screen off
  and puts the original back. A start in which the screen never appears is not judged (the radio also wakes with
  its screen off, e.g. when the car is unlocked); a screen that stays black is handled with a card
  ([recovery.md](recovery.md#the-native-screen-goes-wrong)). With it off, wireless CarPlay still works on the radio's
  own App-Connect.

## The radio's own Bluetooth loop

After some starts (seen after the car was off for a while), the radio's own Bluetooth program cannot finish setting up
its Bluetooth chip. It then resets the chip and starts again every ~15 seconds for the whole drive: CPU bursts, and
the radio's own Bluetooth does not work on that drive. Wireless CarPlay uses the dongle, not that chip.

`wcp-btloop` (`src/wcp-btloop`) watches that program's state at every start, read only. Only when it has seen a set-up
fail in this start and none succeed, it changes **one instruction of the running program in memory** (never the file
on flash): a failed set-up then asks for one more try with the value the program itself uses for "set up once"; if
that fails too, the program takes its own "Bluetooth not wanted" branch and stays quiet with the chip held in reset. The
original instruction goes back as soon as a set-up works, when the fix is switched off, or at an update start; a new
start always begins with the original program. Healthy starts are never changed.

As with the native screen, the place is found at build time in the Bluetooth program of your own update file by its
shape (`src/wcp-btloop/spec.py`); the program's SHA-256 and what was found must match `src/wcp-btloop/bt.pin`, or the
tool is built without it and only says so. On the radio it checks the program file, its memory and the changed
instruction again before and after every write. On by default; `wcp-btloopfix-off` makes it watch only, `wcp-nobtloop`
stops it ([switches-and-logs.md](switches-and-logs.md)). Not yet run on the real radio.

## Start-up and safety

- **Two background lines** in the radio's start script. Each is backgrounded or time-limited and does nothing unless
  this project's files check out, so the radio's own start can never wait on them. With the native screen, the
  line that starts the radio's screen program runs a time-limited `hmiprep` check first, then starts the radio's
  own start program in every case (a byte-exact copy of the original start script is kept; a plain VW flash puts
  the original back).
- **Every file is checked** (SHA-256) at the install. At every start each file is checked against the install's
  record (size, time, inode; a full SHA-256 again when that differs). A file that does not match is not used.
- **Early bind.** About 5 seconds after power-on the plug-in is bound in front of the radio's own, before `carplayd`
  starts. Without the dongle, it passes everything through; cable CarPlay is unchanged.
- **The dongle side** starts when the dongle is on USB (early in the start when it is already in), and stops cleanly
  when it is pulled out or a cable iPhone arrives.
- **Standby.** When the car is switched off, the session is kept for the Keep-connected time (2 minutes by default);
  then Wi-Fi and Bluetooth go off until the radio wakes.
- **Never a restart.** The radio's sound depends on a restart going through the chip that runs the amplifier, which
  only the two knobs (or a power cycle) do. Nothing in this project restarts the radio, and nothing turns wireless
  off by itself.
- **Logs** are kept in RAM and copied to an SD card about every 30 seconds, also during a session.

## The install

The package is your whole 5624 update, every original file byte for byte and in order, plus a folder of this
project's files that the radio's updater does not copy. VW's after-install script runs first, unchanged; only if it
succeeds does this project's step check the free room (its files plus 20 MiB for later updates), copy and check its
files, and add the start lines. This project's part on flash stays at or under 8 MiB.

## Further reading

- [translator.md](translator.md): the translator in detail, and its logs.
- [dual-mode-plugin.md](dual-mode-plugin.md): the device plug-in wrapper.
- [airplay-server.md](airplay-server.md), [device-plugin.md](device-plugin.md): background on the radio's AirPlay
  server and device plug-in.
- [clean-restart.md](clean-restart.md): why only the two knobs restart the radio.
- [carplay-video.md](carplay-video.md): frame rate and smoothness.
