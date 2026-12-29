<div align="center">
<img src="assets/icon.svg" width="96" alt="">

# rcd330-noname-redux

**Wireless CarPlay for the Volkswagen RCD 330 "Noname" (6RD035187B, software 5624), from one USB Wi-Fi and Bluetooth dongle, through the radio's own CarPlay software.**

[![Radio](https://img.shields.io/badge/radio-6RD035187B%20Noname-lightgrey.svg)](#supported-radios)
[![Software](https://img.shields.io/badge/software-5624-red.svg)](#supported-radios)
[![Dongle](https://img.shields.io/badge/dongle-RTL8821CU-orange.svg)](#the-dongle)
[![License](https://img.shields.io/badge/license-GPL--3.0-blue.svg)](LICENSE)

</div>

The Volkswagen RCD 330 "Noname" (`6RD035187B`) only does CarPlay over a cable, and unlike the Desay
version of the same radio its CarPlay software has no wireless parts at all: no wireless pairing, no Wi-Fi
encryption. This project adds a **translator**: the iPhone sees a wireless CarPlay car, and the radio sees an
ordinary cable iPhone. Plug an RTL8821CU Wi-Fi and Bluetooth dongle into the radio's USB port, pair the iPhone once,
and CarPlay runs over 5 GHz Wi-Fi on the radio's own screen, sound and CarPlay programs. With the dongle out, cable
CarPlay is exactly as stock.

You build the update from **your own** VW 5624 update file. Nothing from Volkswagen, Visteon or Apple is in this
repository.

<table>
  <tr>
    <td width="50%"><img src="assets/app-connect.png" alt="App-Connect with the Phones and Wireless buttons in the radio's own bar"></td>
    <td width="50%"><img src="assets/phones-list.png" alt="The Phones list with two made-up iPhones"></td>
  </tr>
  <tr>
    <td align="center"><em>App-Connect: Phones and Wireless in the radio's own bar</em></td>
    <td align="center"><em>Phones: the known iPhones (made-up names)</em></td>
  </tr>
  <tr>
    <td width="50%"><img src="assets/settings-page.png" alt="The Wireless CarPlay settings page"></td>
    <td width="50%"><img src="assets/car-name-keyboard.png" alt="Typing the car name with the radio's own keyboard"></td>
  </tr>
  <tr>
    <td align="center"><em>The settings page</em></td>
    <td align="center"><em>Your own car name, typed with the radio's keyboard</em></td>
  </tr>
</table>

<sub>All four pictures are from the emulator (the radio's own software, no car).</sub>

> [!CAUTION]
> **This reinstalls your radio's software.** The package is the complete VW 5624 update plus this project's files;
> a power loss during the update, or a radio that no longer reaches its menu afterwards, may need the serial (UART)
> console inside the unit, and that has not been tried on this radio. The update **wipes paired phones** and the
> phonebook, like any full reinstall. It has run in one car, with one iPhone and one dongle; it is not a finished
> product. Read [docs/install.md](docs/install.md) before flashing, keep your plain VW update on a separate stick,
> and use it entirely at your own risk.

## What it adds

| Feature | State |
|---|---|
| **Wireless CarPlay**: picture (up to 60 fps), touch, music through the car speakers | ✅ |
| **Automatic reconnect** to a known iPhone at each start and after a short stop | ✅ |
| **Cable CarPlay** unchanged with the dongle unplugged | ✅ |
| **Dongle pulled out and plugged in again** while the radio runs | ✅ |
| **Siri**: steering-wheel button and "Hey Siri" | ✅ |
| **App-Connect**: Phones and Wireless buttons in the radio's own bar, the radio's own pop-ups, the iPhone's name | ✅ (made at build time by the locator from your own update) |
| **Phones list**: forget a phone, add a phone; **Disconnect** pauses wireless | ✅ (switching between two iPhones: not tried yet) |
| **Log page** at `http://car.local` on the car's Wi-Fi; full logs on any SD card | ✅ |
| **Settings page** (Wireless on/off, Keep connected, Wi-Fi channel, log page, Reset) and **own car name** typed with the radio's keyboard | ✅ (known issues: the keyboard sometimes opened with the radio's Bluetooth name and could change it, fix not yet car-tested; an iPhone may keep showing the first name it saw) |
| **On after the flash**: wireless, the native screen and the settings page need no card | ✅ |
| Phone calls, navigation prompts | Not tried yet |
| **Steering-wheel** next/previous over wireless | ✅ |

✅ = seen working on the real radio, on the test build with 1.0.0's features and defaults that ran in the car on 26 Dec
2026 (one car, one iPhone, one dongle). [docs/status.md](docs/status.md) has the detail and the known limits.

## How it works

The radio already has a CarPlay receiver (`carplayd`), an Apple authentication chip and USB; it lacks a radio link
and everything wireless CarPlay adds on top of cable CarPlay. The update adds files under `/opt/wcp`, two
background lines in the radio's start script, and (for the native screen) a reversible change to the radio's screen
program, made at the flash with the original kept twice.

- **Kernel modules** for the dongle (`cfg80211`, Bluetooth, `rfcomm`, `btusb`, `8821cu`), built from the radio's
  Linux 3.0.35 tree so that every symbol CRC matches the radio's own kernel.
- **`wcpd`** (Rust), the translator: Bluetooth pairing and iAP2 with the radio's own Apple chip, the Wi-Fi hand-over,
  the wireless AirPlay pairing and encryption the radio cannot do, a cable-style session into the radio's `carplayd`,
  and AAC/Opus decoding to the plain PCM the radio plays.
- **`hostapd`** and **`udhcpd`**: a WPA2 access point on 5 GHz (20 MHz like the commercial dongles, with fallbacks) for the CarPlay session.
- **The plug-in** (`wcpdev.so`, `wcpbind`, `wcpcm.so`): sits in front of the radio's CarPlay device plug-in, passes
  every call through and only adds "network ready" while a wireless session runs with no cable iPhone; hides the
  dongle from the radio's phone manager.
- **`wcp-vmf`**: the translator's line on the radio's internal message bus, so the screen gets the same messages as
  for a cable iPhone.
- **The native screen** (`hmiprep` and the link source): Phones/Wireless buttons and pop-ups inside the radio's own
  screen program. The hook sites are found at build time in your own update file.
- **`rtk-btfw`**, **`wcp-eject`**, **`wcp-racecalm`**: the dongle's Bluetooth firmware, its virtual CD, and a calmer
  SD-card watcher; shipped as one program (`wcp-multi`).
- **The boot scripts** (`src/boot`): check every file, start everything in the background, watch cards, the dongle
  and standby, copy logs. They never restart the radio.

[docs/how-it-works.md](docs/how-it-works.md) explains a session step by step, start-up and safety.

## Supported radios

| Radio | Part number | Software | State |
|---|---|---|---|
| Volkswagen RCD 330 "Noname" (6.5", VW PQ) | `6RD035187B` | 5614 or 5624 before the flash, 5624 after it | Earlier 5614-based builds ran in the car; the 5624 package is tested in the emulator |
| The Desay version (same part number) | `6RD035187B` | | Not this project: see [mofman's Desay mod](https://github.com/mofman/vw-rcd330-desay-b-version-air) and [DinTonic/rcd330-desay-redux](https://github.com/DinTonic/rcd330-desay-redux) |
| Other update files | | | Not supported: the build refuses any update whose SHA-256 differs from `config/pins.env` |

The package is VW's whole 5624 update, so a radio on 5614 installs it directly and ends up on 5624. Older software
should end up on 5624 too; newer software would be downgraded to 5624. Neither has been tried. 5614 is no longer a
build base.

### The dongle

An RTL8821CU USB Wi-Fi and Bluetooth dongle. The one used in the car is an **ALFA Network RTL8821CU dongle**
(`0bda:c820`; exact ALFA model not recorded); dongles that first appear as a driver CD (`0bda:1a2b`) are ejected at every start.
[docs/dongles.md](docs/dongles.md) has the detail.

## Requirements

- **Docker** (Docker Desktop on a Mac; tested with Docker 29.7 on an Apple-silicon Mac with 10 CPUs and 8 GB given to
  Docker). On Apple Silicon the build uses the native arm64 image, on x86-64 Linux or an Intel Mac the amd64 image;
  `./build.sh` picks it. Nothing else needs installing on the Mac or Linux machine: no Homebrew package, no Rust, no
  cross-compiler (all of it is inside the image).
- **Disk:** about 6 GB for a first build: the build image ~2.5 GB, the Docker volume `rcd330-native-build` ~2 GB,
  and in your checkout `carplayd/` (~280 MB) and `out/` (~230 MB, the package). Compiled programs stay in the
  volume (from 1.0.1 there is no `src/wcpd/target/` in the checkout).
- **Network** for the pinned downloads (about 1 GB; list in [docs/building.md](docs/building.md#what-the-build-downloads)).
- **Your own VW 5624 update file**, the one pinned in `config/pins.env` (`FIRMWARE_SHA256`): VW's
  `std_plus_pss-6.5inch_5624_VW_PQ_ROW.tar` (about 213 MiB). No other file is accepted.
- An RTL8821CU dongle, a FAT32 USB stick for the update, and an SD card for logs.
- For the emulator only: a Mac with Homebrew (the emulator is not part of the build).

## Build

```bash
git clone https://github.com/DinTonic/rcd330-noname-redux
cd rcd330-noname-redux
cp /path/to/your-5624-update.tar firmware/   # on a Mac, cp -c makes an APFS clone (no extra space)
shasum -a 256 firmware/*.tar                 # must print FIRMWARE_SHA256 from config/pins.env
./build.sh
```

Or point at the file with `FW=/path/to/update.tar ./build.sh`. The first build takes about 10 minutes (half of it
downloads); a second `./build.sh` about 4 minutes. It ends with the package's SHA-256 and its build details:

```
version 1.0.1
date <today, UTC>
commit <the commit you built, e.g. 08903bb; with "+" if you changed tracked files>
github DinTonic/rcd330-noname-redux
```

After a full build, `scripts/quick-build.sh` rebuilds only what changed and repackages in a few minutes;
`scripts/quick-build.sh --full --no-flash` runs the boot-safety rehearsal on what you built (docs/building.md).

| Output | Contents |
|---|---|
| `out/std_plus_pss-6.5inch_5624_VW_PQ_ROW_WCPFULL.tar` | The install package: your 5624 update plus this project's files (about 218 MiB) |
| `out/SHA256SUMS` | Its checksum, to check the copy on the stick |

The build never touches a radio, a stick or a card. **`out/` contains your VW firmware: never publish it**, and never
attach a package to an issue, pull request or release. If something stops the build, see
[docs/building.md](docs/building.md#troubleshooting).

What the build does, step by step, and the tests: [docs/building.md](docs/building.md).

## Install

Work through [docs/install.md](docs/install.md) first. In short:

1. Check Settings > System information: part number `6RD035187B`, software `5614` or `5624`.
2. Copy only the `WCPFULL` `.tar` from `out/` to a FAT32 USB stick, and check its SHA-256 against `out/SHA256SUMS`.
3. Engine running (or a charger on), no SD card in the radio. Stick in, hold **Setup** for 5-6 seconds, then
   **Update software**, pick the file and confirm. Touch nothing until the radio has restarted by itself.
4. Plug in the dongle.

## Use

**Connect an iPhone.** On the iPhone open **Settings > General > CarPlay** and choose **RCD 330 Air XXXX** (XXXX is
your radio's own code). Not the Bluetooth list. You never type a Wi-Fi password: the radio sends it over Bluetooth.
After that the radio reconnects by itself at each start. With a cable iPhone plugged in (dongle out), the radio is
stock. See [docs/carplay.md](docs/carplay.md).

**App-Connect.** **Phones** lists known phones (tap one to switch, forget one, add one); **Wireless** turns wireless
off or on and opens the settings page.

**Card switches.** Empty files at the root of an SD card. Nothing needs a card to turn on: after the flash, wireless
CarPlay, the native screen and the settings page are on. The cards are the ways back:

| File | Effect |
|---|---|
| `wcp-off` | Wireless CarPlay off at once and at every start, also after a flash, until Wireless > Turn on |
| `wcp-nativeui-off` (or `wcp-stockhmi`) | The radio's own screen program back from the next start (a flash of the same build keeps it off) |
| `wcp-settingspage-off` / `wcp-settingspage` | The settings page off / on from the next start |
| `wcp-resetsettings` | The settings page's values back to the defaults (phones and the Wi-Fi password are kept) |
| `wcp-rescue` | The next start (two knobs) runs the radio's updater from the USB stick, without the screen program |

Any SD card left in the radio also gets the full logs of every start (`wcp-logs/`). Files of test builds before 1.0.0
(for example `wcp-normal`, `wcp-test`, `wcp-nativeui`) are ignored.

The full list, the settings files (`wcp-ap.txt`, `wcp-standby.txt`, ...) and the log files are in
[docs/switches-and-logs.md](docs/switches-and-logs.md).

## Undo it

- **Turn wireless off:** Wireless > Turn off, or a `wcp-off` card. It stays off until Wireless > Turn on.
- **The radio's own screen back:** a `wcp-nativeui-off` card, then restart with the two knobs. A native start that
  goes wrong (a crash, a stopped screen, buttons that stop working) switches back by itself; after two starts in a row
  in which the native screen never appeared, the next start shows the radio's own screen. **Black screen after the
  flash:** restart with the two knobs twice; see
  [docs/recovery.md](docs/recovery.md#the-screen-stays-black-after-the-flash).
- **Remove it:** flash your plain VW 5624 update the same way. The radio's own start script and screen program come
  back; this project's folders stay on the radio, unused. (Tried in the emulator only.)

None of this helps if the radio no longer reaches its menu; see [docs/recovery.md](docs/recovery.md).

## When something is wrong

Leave any SD card in the radio: every start's logs go to `wcp-logs/NNN/` on it. Or, while wireless CarPlay runs, open
`http://car.local` in Safari on the iPhone and tap **Download logs**. [docs/carplay.md](docs/carplay.md#if-something-goes-wrong)
has a troubleshooting table.

**Before you share logs, remove personal data:** your iPhone's name, Bluetooth and Wi-Fi addresses, serial numbers,
and the line with the car's Wi-Fi password (it is in the logs). Issues are off in this repository. **Test reports go to
[Discussions](https://github.com/DinTonic/rcd330-noname-redux/discussions)** (category "Test reports", which has a
form); fixes are welcome as pull requests, and security problems go through **Security > Report a vulnerability**.

## Testing without a car

| Tool | What it runs | Where |
|---|---|---|
| Boot-gate rehearsal | The install and start scripts under the radio's own BusyBox shell version, with fake radio files | `tests/rehearse.sh` |
| Native emulator (macOS) | The radio's own kernel, VIP and software in QEMU, screen on VNC, a real USB device passed through | `emulator/` |
| Emulator boot gate | Install through the radio's updater, cold starts, fallbacks, the update menu | `tests/emulator/` |
| Desk test | The dongle on the Mac, our drivers and Bluetooth on the emulated radio | `tests/desk-test/` |

The emulator is [dmaniaa](https://github.com/dmaniaa)'s ([rcd330-fw](https://github.com/dmaniaa/rcd330-fw),
[qemu-rcd330](https://github.com/dmaniaa/qemu-rcd330)); `emulator/` builds it natively on a Mac from your own update
file. All of it is described in [docs/testing.md](docs/testing.md).

## Layout

| Path | Purpose |
|---|---|
| `src/wcpd` | `wcpd`, the translator: Bluetooth, iAP2, Wi-Fi hand-over, AirPlay pairing and encryption, audio |
| `src/plugin` | The dual-mode CarPlay device plug-in, its bind tool and the phone-manager filter |
| `src/wcp-vmf` | The translator's helper on the radio's message bus |
| `src/hmiprep` | Applies and undoes the native screen change on the radio |
| `src/wcpui` | Shared screen headers (texts, layout) |
| `src/native/locator` | Finds the native screen's hook sites in the screen program of your own 5624 update at build time (rules and our scene data; no VW bytes, no address table) |
| `src/native/link` | The native screen's own code (Phones list, settings page, pop-ups), built into the screen patch |
| `src/rtk-btfw` | Realtek Bluetooth firmware loader |
| `src/wcp-eject` | Switches driver-CD dongles to Wi-Fi |
| `src/wcp-racecalm` | Calms the radio's SD-card watcher |
| `src/wcp-multi` | The four small tools above in one program |
| `src/boot` | The start-up, watcher and install scripts |
| `kernel/` | Kernel and driver patches (GPL-2.0) and configuration |
| `config/` | Pinned sources and the firmware pin, build number, build configurations |
| `docker/` | The build images |
| `scripts/` | The build steps |
| `tools/` | Symbol-CRC recovery and checks |
| `tests/` | The boot-gate rehearsal, emulator boot gate, desk test, audio test clips |
| `emulator/` | The native macOS emulator build and its tools |
| `firmware/` | Where your 5624 update goes (its contents are never committed) |
| `assets/` | Pictures |
| `docs/` | The guides below |
| `.github/` | CI (what needs no VW file), the pull request template, the test report form |

## Documentation

| Guide | Contents |
|---|---|
| [Installing](docs/install.md) | Before flashing, the stick, flashing, the first start, going back to stock |
| [Using wireless CarPlay](docs/carplay.md) | Pairing, everyday use, App-Connect, several phones, troubleshooting |
| [Switches, logs and settings](docs/switches-and-logs.md) | Every card switch, the settings files, the logs, `car.local` |
| [Dongles](docs/dongles.md) | Which dongle, checking it, its virtual CD |
| [Recovery](docs/recovery.md) | When the radio does not reach its menu |
| [Status](docs/status.md) | What has run in the car, known limits, ideas |
| [How it works](docs/how-it-works.md) | A session step by step, the parts, start-up and safety |
| [Building](docs/building.md) | Full and quick builds, what the build does, the boot gate |
| [Testing without a car](docs/testing.md) | The rehearsal, the native emulator, the boot gate, the desk test |
| [Developing](docs/developing.md) | Conventions, package safety rules, where things live |
| [The translator](docs/translator.md) | `wcpd --translate` in detail: both sides, keys, streams, audio, logs |
| [The device plug-in wrapper](docs/dual-mode-plugin.md) | How cable CarPlay stays stock while wireless gets its "network ready" |
| [The radio's AirPlay server](docs/airplay-server.md), [its device plug-in](docs/device-plugin.md) | Background: what the radio's CarPlay software expects |
| [Restarting the radio](docs/clean-restart.md) | Why only the two knobs restart it |
| [CarPlay video](docs/carplay-video.md) | Frame rate and smoothness: what limits them, what is done about it |
| [Changes](CHANGELOG.md) | What each release contains |
| [Contributing](CONTRIBUTING.md) | Branches, pull requests, test reports |

## Disclaimers

No firmware, file system images or other software from Volkswagen, Visteon or Apple are included in or distributed
through this repository, and none will be provided on request. Use only an update file for a radio you own, and
never share a built package: it contains VW's whole update.

This project is not affiliated with or endorsed by Volkswagen AG, Visteon, Apple Inc. or Realtek. CarPlay and iPhone
are trademarks of Apple Inc. Product names are used only to identify hardware.

Changing your radio's software may affect its warranty, and is at your own risk. The software is provided without
any warranty. Do not use the radio's screen in a way that distracts you while driving.

## Third-party code

What is downloaded at build time, what is stored here, and their licences: [THIRD-PARTY.md](THIRD-PARTY.md).

## License

[GPL-3.0](LICENSE). The kernel and driver patches in `kernel/` are GPL-2.0, like the code they apply to.

## Credits

- [mofman/vw-rcd330-desay-b-version-air](https://github.com/mofman/vw-rcd330-desay-b-version-air) (GPL-3.0): the
  Desay wireless mod that started it all. `wcpd`'s Bluetooth, iAP2 and Wi-Fi hand-over core and the `rtk-btfw` and
  `wcp-eject` tools are ported from its `wcp`.
- [dmaniaa](https://github.com/dmaniaa): the emulator ([rcd330-fw](https://github.com/dmaniaa/rcd330-fw)) and its
  QEMU machine ([qemu-rcd330](https://github.com/dmaniaa/qemu-rcd330)), which boot the radio's own software. Without
  them none of the testing here would have been possible.
- [lvalen91/carplayd](https://github.com/lvalen91/carplayd): the iAP2 library and Bluetooth modules `wcpd` builds on,
  and a protocol reference throughout.
- [DinTonic/rcd330-desay-redux](https://github.com/DinTonic/rcd330-desay-redux), for the layout of this repository.
- The authors of hostapd, BusyBox, FFmpeg, libopus, OpenSSL's CRYPTOGAMS, the RustCrypto crates, the RTL8821CU driver
  and the Linux kernel.
