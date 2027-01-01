# Developing

Conventions, the package safety rules, and where things live. How to build: [building.md](building.md); how to test:
[testing.md](testing.md); the whole path of a change: [building.md](building.md#making-a-change-end-to-end).

## Rules that are never relaxed

- **Nothing from Volkswagen, Visteon or Apple is committed**: firmware, packages, the radio's programs and libraries,
  its `stdplus.ini`, fonts, pictures of its files, emulator work folders. Every user builds from their own update.
- **No reverse-engineering detail in the repository**: no code addresses, offsets into the radio's programs,
  instruction words or tables of positions. Tracked files describe behaviour (what a message means, what happens).
  Anything that needs a position finds it at build time in the user's own update file (as `src/wcp-racecalm`,
  `src/wcp-btloop` and the native screen's locator do), and refuses anything it cannot match exactly.
- **Never claim something works that has not run on the real radio.** Mark findings as seen in the car, seen in the
  emulator, read in the code, or inferred.
- **Cable CarPlay stays stock.** Wireless runs only with no cable iPhone; it yields to a cable at once; pulling the
  dongle stops the wireless side cleanly.
- **Nothing restarts the radio** ([clean-restart.md](clean-restart.md)), and nothing turns wireless off by itself.
- **Boot safety first.** Every line added to the radio's start script is backgrounded or time-limited and does
  nothing unless this project's files check out. A hang there means no menu, so no reflash, so only the serial console
  inside the radio.
- **Personal data stays out**: phone names, Bluetooth and Wi-Fi addresses, link-local addresses, serial numbers,
  passwords, your own USB device IDs, home-folder paths. Tests use made-up values (MACs `02:00:00:00:00:xx`,
  `fe80::1:2:3:4`, "Test’s iPhone").
- Keep GPL-incompatible code (for example fdk-aac) out.

## The install package

**One package: `WCPFULL`.** It is the complete VW 5624 update plus this project's files, so every radio ends up on the
same base (5624 is the only build base; a radio on 5614 installs it directly). Its rules (enforced by `scripts/package_full.py` and checked by the rehearsal):

- Every original file of the update is kept byte for byte, in the same order. Only the update's version line and the
  after-install script change; VW's own after-install script is kept byte for byte and runs first.
- This project's files are a separate folder in the package that the radio's updater does not unpack. They are
  installed by the after-install step only after VW's step ended with status 0, and only after a room check: the
  files' size on flash (counted at the build as the file system stores them: LZO-compressed, a little above the real
  use measured on the car) **plus 20 MiB** for the updater's own backup at every later update; an earlier install's
  native-screen files that this install replaces count as free. Any failure removes them
  again; the radio is then plain 5624, and `wcp-install.txt` on the stick says why.
- **At most 8 MiB on flash**. The build refuses more. Over about 6.1 MiB, a radio coming from
  an older VW version (another boot loader or kernel) needs two flashes: the first flash keeps their copies, about
  3 MiB, until the next one. Decide that per feature before going over it. Small start-up parts are plain on flash; the Wi-Fi driver is a
  compressed archive with its own manifest.
- Every file is checked (SHA-256) at the install, and again at a start when its size, time or inode changed. A file
  that does not match is not used.
- Nothing of this project goes into the radio's own small `/tmp`: it mounts its own RAM disk at `/tmp/wcp` (24 MiB at
  most, only with enough free RAM).
- The version in the package differs from VW's, because the updater refuses an equal version; after the install the
  radio has yet another one, so both this package and the plain VW update are accepted later.
- The package is named `std_plus_pss-6.5inch_5624_VW_PQ_ROW_WCPFULL.tar` (the updater looks for
  `std_plus_pss-6.5inch*.tar`); only one such file may be on the stick.

## What the radio's updater checks

Read from the updater and seen in the emulator:

- The package type must match the radio's brand and platform (VW PQ). The version must differ from the installed one
  (the first differing number decides; **there is no downgrade protection**; an equal version is refused from the
  menu). Nothing else: no part number, hardware version or region.
- Kernel, bootloader, Bluetooth and the car-interface chip are reflashed unless their versions are **equal** to the
  radio's. On a radio already on 5624 every chip step is skipped (the package names the boot loader and kernel such a
  radio runs).
- It ignores the exit status of the package's scripts, so a script cannot stop an update cleanly. That is why the
  install has no radio-side refusal.
- If one file's copy fails, the updater stops there and comes back into update mode at the next start.

## Where things live

| Path | Contents |
|---|---|
| `src/wcpd` | The translator and everything else in Rust (`hap.rs` pairing, iAP2, Bluetooth, phones, the log page) |
| `src/plugin` | The device plug-in wrapper, `wcpbind`, the phone-manager filter |
| `src/wcp-vmf` | The message-bus helper |
| `src/hmiprep` | The native screen's apply, verdict and undo on the radio |
| `src/wcpui` | Shared screen headers |
| `src/native/locator`, `src/native/link` | The native screen: build-time locator and the screen code |
| `src/rtk-btfw`, `src/wcp-eject`, `src/wcp-racecalm`, `src/wcp-btloop`, `src/wcp-multi` | The small radio tools, shipped as one program |
| `src/boot` | `boot.sh`, `run.sh`, `after_install.sh`, `full_after.sh` |
| `kernel/` | Kernel and driver patches and configuration (GPL-2.0) |
| `config/` | `pins.env` (firmware and source pins), version, build configurations |
| `docker/`, `scripts/` | Build images and steps |
| `tests/` | The rehearsal, the emulator boot gate, the desk test, audio test clips |
| `emulator/` | The native macOS emulator |
| `tools/` | Symbol-CRC recovery and checks |

Unit tests sit next to their part (`src/<part>/test/`); tests across parts are in `tests/`.

The native screen: `src/native/locator` finds the hook sites in your own screen program at build time
(`make-patch` is its entry point; `src/hmiprep/build.sh` calls it), and `src/native/link` is the code it builds
into the patch. The link is built against `src/wcpui` (the headers it shares with the rest); a change there changes
the patch, and the rehearsal checks that the package's patch was built from the headers as they are now.

## Conventions

- **Shell** that runs on the radio must pass under BusyBox 1.20.2 (the radio's shell); the rehearsal runs it under
  both shells. No bash-isms in `src/boot`.
- **Paths on the radio** (`/opt/wcp/...`, `/pss2/wcp/...`, `/tmp/wcp/...`) are not source paths: never rename them
  together with a source folder.
- **Comments** say why, not when: no dates, version numbers or history in code comments. History belongs in
  [CHANGELOG.md](../CHANGELOG.md) and the pull request.
- **Logs** go to RAM first and to the card about every 30 seconds, also during a session; every new log file needs a size cap.
- **Settings** read from a card are size-limited (4 KiB) and every value is checked; anything not understood is
  logged and ignored.
- **Every switch acts on a user action or a start**, never on a background event alone; pop-ups and lists close only
  on the user's action.
- After changing `wcpd`: `cargo test --release`, the ARM build (a quick build), and an emulator run where it applies.
