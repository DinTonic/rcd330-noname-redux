# Testing without a car

| Tool | What it runs | Good for |
|---|---|---|
| Unit and host tests | `wcpd`'s Rust tests, `hmiprep`, `wcp-racecalm` and the plug-in on the build machine | Logic, protocols, crypto known-answer tests; also run by CI |
| Rehearsal (`tests/rehearse.sh`) | The install and start scripts against fake radio files; the start path under BusyBox 1.20.2 (the radio's shell), the package checks under a current shell | Boot safety: no hang, no loop, the right files, every switch; minutes, in the build container |
| Native emulator (`emulator/`) | The radio's own kernel, car-interface chip firmware and software from your update file, in QEMU, on a Mac | Cold starts, the native screen, fallbacks, screenshots and taps; installing through the radio's updater (maintainer) |
| Emulator boot gate (`tests/emulator/`) | Scripted emulator runs | The per-build boot gate |
| Desk test (`tests/desk-test/`) | A real dongle on the Mac, passed into the emulated radio | Drivers, Bluetooth and the access point on the radio's own kernel |

None of them can test a real CarPlay session (the emulator has no Apple chip and no iPhone link), the car's power,
the car-interface chip with real hardware, video timing, or the sound. Those are tested in the car.

## Unit and host tests

| Command | What |
|---|---|
| `cargo test --release` in `src/wcpd` (build container) | `wcpd`'s tests. Needs `lvalen91/carplayd` at the commit in `config/pins.env` (`scripts/fetch-deps.sh` gets it) |
| `src/hmiprep/test/host_test.sh` | `hmiprep` against a made-up screen program; the multi build runs it, CI too |
| `sh src/wcp-racecalm/test/run_tests.sh` | `wcp-racecalm`'s matching, and its site finder on a made-up ARM program when a cross compiler is there |
| `sh src/plugin/test/run_host_test.sh`, `run_cm_test.sh`, `run_cps_test.sh` | The plug-in (by hand; `run_cps_test.sh` needs `FW=`) |

CI ([.github/workflows/ci.yml](../.github/workflows/ci.yml)) runs on every push and pull request to `main` and
`develop`, with no VW file: `wcpd`'s tests, the `hmiprep` and `wcp-racecalm` host tests, shell syntax (and
shellcheck as advice), and a compile check of every Python file.

## The boot gate

What every build must pass before it goes into a car:

| | Covers |
|---|---|
| a | The install through the radio's updater: stock files unchanged, this project's after-install steps, the room check |
| b | The radio starts to its main menu after a restart, with and without the card switches of the start path |
| c | Nothing in the start line, `boot.sh`, `run.sh` or the watcher can block, hang or loop the start; never an automatic restart |
| d | Setup > Update software stays reachable |
| e | The native screen starts when installed, and falls back to the radio's own screen program |
| f | The Wi-Fi and Bluetooth modules load without crashing the kernel |
| g | The radio's cable CarPlay start still runs |

The standing set for every build:

| Step | Command | Covers |
|---|---|---|
| Rehearsal | `scripts/quick-build.sh --full` | a b c d e f |
| Install | `emulator/emu-fast.py install` | a |
| Verify | `emulator/emu-fast.py verify-install` | a |
| s3 | `emulator/emu-fast.py run tests/emulator/fast/boot.steps --no-snapshot` | b c f g |
| s8 | a native seed, then `emulator/emu-fast.py run tests/emulator/fast/native.steps --no-snapshot --opt extra=<seed>` (`--opt verdict=1` also waits for the 60 s verdict) | b e |
| s11 | this build installed over the previous release's native state (`install --console-only --expect-native`): after-script status 0, native on, `/opt/hmi`'s SHA-256 = the patch's `result` line | a e |

`tests/emulator/fast/gate.sh --seed <main seed> --s11-seed <previous native state>` runs the emulator steps on both
emulator instances (install, verify-install and s3 on the first; s11, then s8 on the second) and prints one PASS/FAIL
table. The conditional cases below turn on by themselves when their code changed since `origin/develop` (committed or
not; no git or no `origin/develop` turns both on), and the gate says why; `--native` and `--early` force them,
`--no-auto` skips the detection. It stops at once when the main seed's `nativeui-off` does not name the package's
`hmi.patch`. `--dry-run` prints the plan.

Only when the matching part changed:

- `hmiprep` or the native part of the install: the fallback cases (crash, restore, both undo copies damaged, an
  interrupted flash job, starts that never drew changing nothing, the rescue card).
- The early dongle start: `tests/emulator/fast/early.steps`.

The rehearsal works the same way: `--full` runs three parts only when their code changed since the last passing
rehearsal that ran them (the race poller and safety net, the native flash job, the early dongle start). Force them
with `scripts/quick-build.sh --full --all` (or `RALL=1`; one part: `RNET=1`, `RFLASH=1`, `REARLY=1`).

A starting state (seed) with the native screen switched off (`/pss2/wcpui/nativeui-off`) must name the patch of the
build under test: the mark's first word is `patch=<sha256 of this package's wcp/ui/hmi.patch>`. The off mark is tied to one patch, so with an
older patch's sha the install rightly turns the native screen on, and the steps that start from that state then fail
on a changed screen program. Make a new seed whenever the patch changes.

The exact commands, seeds and what each step reads are in `tests/emulator/fast/boot-gate.txt`. Every emulator run is
a cold boot (`--no-snapshot`). A step that fails for the first time may be the step's text, not the build: read the
console log before you change code.

**What a public clone can run today:** the rehearsal, and the emulator steps that need no install. The install step
uses the updater test layer, which needs one maintainer-only part (below), and the installed state is what s3 and s8
start from; s11 needs a saved native state of the previous build. So the maintainer runs the emulator part of the gate
before `develop` goes into a car, and says so in the pull request.

## Native emulator (macOS)

The emulator is [dmaniaa](https://github.com/dmaniaa)'s: [rcd330-fw](https://github.com/dmaniaa/rcd330-fw) and its QEMU
machine [qemu-rcd330](https://github.com/dmaniaa/qemu-rcd330) (`qemu-system-arm -M rcd330` for the i.MX6 and
`qemu-system-rh850` for the car-interface chip), which boot the radio's own, unmodified software. The scripts in
`emulator/` build it as a native program on an Apple Silicon Mac, with USB passthrough. It boots to the FM page in
well under a minute.

<!-- TODO(publish): a self-contained emulator/ (pins file, macOS patches, guest helpers built with zig, no Docker
     step) is being prepared separately; until it replaces these scripts, this section describes the scripts below. -->

### Build

```bash
brew install meson ninja pkgconf glib pixman libusb dtc   # once
FW=/fw/<your 5614 update>.tar emulator/docker-build.sh     # inside the build container (see below), once
emulator/build.sh                                          # on the Mac: copy out of the build volume, configure, build
```

`emulator/docker-build.sh` runs inside the build container, in the same Docker volume as the main build
(`rcd330-native-build`; for example `docker run --rm -v "$PWD":/work -v rcd330-native-build:/work/build
-v ~/rcd330:/fw:ro -w /work rcd330-build-native ...`). It clones rcd330-fw and qemu-rcd330 at the commits written in the
script and stages the radio's kernel, root file system and car-interface chip image from your update into the volume.
`emulator/build.sh` then copies the sources and that staged cache out of the volume (`RCD330_EMU_VOL` /
`RCD330_EMU_IMG` choose another volume or image; `--recopy` copies again) and builds QEMU natively in
`~/rcd330-native-emu` (`RCD330_NATIVE_DIR` chooses another place). Your update file is expected in `~/rcd330`.

VW's 5624 update ([firmware/README.md](../firmware/README.md)) gets a cache folder of its own beside
5614's, in the same native dirs:

```bash
EMU_ROOTFS_ONLY=1 FW=/fw/<your 5624 update>.tar emulator/docker-build.sh   # inside the build container, once
RCD330_EMU_FW=5624 RCD330_FW_DIR=<folder of the 5624 update> emulator/build.sh   # on the Mac: copies that cache only
```

`RCD330_EMU_FW=5624` (default 5614) then selects it for `emulator/run.sh`, `emulator/emu-fast.py`, the layer kits and
`tests/emulator/fast/gate.sh` (whose package default becomes the 5624 WCPFULL). The gate's seeds must be 5624 ones, their `opt/stdplus.ini` naming the boot loader and kernel a real radio runs
(`uboot_1.4.1`, `uImage_5.1.10`, what VW's updater writes there when its screen opens; the gate starts straight in the
update, so a seed with VW's 5624 names makes the emulator rewrite the kernel, which a radio would not).

**`~/rcd330-native-emu` holds files made from VW's update: never publish, attach or upload it.**

### Run

```bash
emulator/run.sh                          # screen on VNC 127.0.0.1:5900, root shell on this terminal
emulator/run.sh --usb-host 0bda:c820     # also hand the Mac's USB device VID:PID to the radio
emulator/run.sh --dry-run                # print the QEMU command lines only
```

| Port / socket | What |
|---|---|
| VNC `127.0.0.1:5900` | The screen. Any VNC viewer; whether macOS Screen Sharing (`open vnc://127.0.0.1:5900`) works without a password is not settled: if it asks for one, use TigerVNC or RealVNC |
| TCP `127.0.0.1:4444` | Car-interface chip control port: faceplate keys (`emulator/tools/key.py SETUP 6` opens the update menu) |
| `/tmp/mon.sock` | QEMU monitor (`emulator/tools/screenshot.py /absolute/path/shot.png`) |
| `/tmp/qmp.sock` | QMP (`emulator/tools/tap.py 400 240` taps the touch screen) |
| `/tmp/rcd330-vipmon.sock` | The car-interface chip's QEMU monitor (snapshots) |

Stop with **Ctrl-C** (ends both QEMUs). Every start resets the car-interface chip's saved settings to the copy kept
after the first boot (`--keep-vip-state` keeps them). For scripted runs: `emulator/console/boot.sh` and `emulator/console/type.py <command>`, or
`emulator/emu-fast.py` (the step runner the boot gate uses). A second emulator can run beside the first with
`RCD330_EMU_INSTANCE=2` (`emulator/instance.sh`: `~/rcd330-native-emu-i2`, an APFS clone that emu-fast.py makes; VNC
5901, port 4445, sockets `/tmp/rcd330-i2-*`, no USB passthrough).

USB passthrough gives the device to the emulated radio, and macOS no longer sees it while the emulator runs. Pass
only the device you are testing. Devices you never want passed through (your own USB sticks) go in `tests/desk-test/usb-never.local`
(one VID:PID per line, `#` starts a comment; gitignored). `emulator/run.sh --usb-host` and the desk test refuse them.

### Updating the emulator

`emulator/check-upstream.sh` lists dmaniaa's commits newer than the versions pinned in `emulator/docker-build.sh`
(read-only). The boot gate and `emulator/run.sh` print a short warning when a newer upstream exists (the
last result at once, renewed in the background once a day; `RCD330_NO_UPSTREAM_CHECK=1` turns it off). To update: read the new commits, stage them beside the current ones (`EMU_FW_REV` / `EMU_QEMU_REV` with
`EMU_ROOTFS_ONLY=1`, into another volume folder), build that natively with `RCD330_VOLUME_EMULATOR=<folder>` and
`RCD330_NATIVE_DIR=<another dir>`, boot it and run the boot gate before you change the pins.

### Maintainer-only material

- **The updater install** (`tests/emulator/update-test/`): the emulated car-interface chip never answers the update
  handshake, so a copy of the radio's updater has to be patched to go on anyway. That patch is reverse-engineering
  data for one VW program and is not in this repository. Without it the emulator boots and runs normally, but cannot
  install a package through the radio's own updater.
- **Saved test states** are made from a real install in the emulator, so they need the item above.

## Desk test

<!-- TODO(publish): the desk test's prepared radio state dates from an early test build; check it against the
     current package before documenting it as working. -->

With the dongle plugged into the Mac:

```bash
tests/desk-test/desk-test.sh --dry-run   # must name the dongle's USB ID
tests/desk-test/desk-test.sh             # about 2 minutes to start; logs in a dated folder
```

It checks that the driver loads, `wlan0` and `hci0` appear, and the access point and the Bluetooth name come up. On
the iPhone the car should then appear under Settings > General > CarPlay; pairing stops at the certificate step,
because the emulator has no Apple chip.
