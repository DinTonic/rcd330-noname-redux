# Building

Everything is built from source inside a Docker container (Ubuntu 24.04), from pinned downloads and Ubuntu's own
packages. Nothing is downloaded from the radio's maker; the radio's kernel, libraries and screen program are read
from **your** update file at build time and never shipped as such (the package is your own update file with this
project's files added).

## Requirements

- Docker. On Apple Silicon use the native arm64 image (`docker/build-native.Dockerfile`); on x86-64 Linux or an Intel
  Mac the amd64 image (`docker/build.Dockerfile`).
- Free disk space for the build volume, and a network connection for the pinned downloads.
- Your 5614 update in `firmware/` (see [firmware/README.md](../firmware/README.md)).

The Linux kernel tree needs a case-sensitive file system, so the build folder is a Docker volume
(`rcd330-native-build` for the native image), not a folder on a Mac disk.

## Full build

```bash
./build.sh                                   # image, volume, every stage, the package into out/
FW=/path/to/your-5614-update.tar ./build.sh  # with the update elsewhere
./build.sh wcpd package                      # only these stages (the names of scripts/build-all.sh)
```

`./build.sh` checks the update's SHA-256 against `config/pins.env` before anything else and stops on any other file.
By hand, the same thing:

```bash
docker build -f docker/build-native.Dockerfile -t rcd330-build-native .
docker volume create rcd330-native-build
docker run --rm -it -v "$PWD":/work -v rcd330-native-build:/work/build -v "$PWD/firmware":/fw:ro -w /work \
    rcd330-build-native bash -c 'FW=/fw/<your 5614 update>.tar scripts/build-all.sh'
```

The first run clones the kernel tree and takes a while; after that a full build takes about 6 minutes on 4 cores with
the native image. Use the full build after changing `kernel/`, `config/`, the audio decoders, or the update file.

## Quick build

```bash
scripts/quick-build.sh --status          # which programs are up to date
scripts/quick-build.sh --check watch     # rebuild what changed, run those rehearsal sections, package
scripts/quick-build.sh --full            # rebuild what changed, run the whole boot-safety rehearsal, package
scripts/quick-build.sh --no-flash ...    # build and check only, nothing to out/
```

`quick-build.sh` starts the build container itself (it needs one full build first). It rebuilds a program only when
its sources changed (`wcpd`, `wcp-vmf`, the plug-in, `hostapd`, `wcp-racecalm`, `hmiprep`, `wcp-multi`) and refuses
where a full stage is needed (kernel modules, BusyBox, the audio decoders). Run `--full` before any build goes into
a car. The package goes to `out/` only after a rehearsal with no failure, and only when the version was raised for
new contents (below).

## Versions

The package carries a version (in `config/version`), shown on the radio under System information and in the
Wireless pop-up. Releases on `main` are `1.0.0`, `1.1.0`, ...; test builds from `develop` are `1.1.0-beta.1`,
`1.1.0-beta.2`, ... Raise it with `scripts/bump-build.sh` before a build that goes into a car; the build never raises
it by itself, and refuses to put a package with new contents under an old version into `out/`.

## What the build does

1. **Sources** (`scripts/fetch-deps.sh`): the radio's Linux 3.0.35 tree, the RTL8821CU driver and
   `lvalen91/carplayd` at the commits in `config/pins.env`; FFmpeg and libopus release tarballs checked against their
   SHA-256; Ubuntu 24.04's source packages for musl, libnl, hostapd and BusyBox; Realtek's Bluetooth firmware from
   Ubuntu's `linux-firmware-realtek`.
2. **The update file** is checked against `config/pins.env`; anything else is refused. The radio's kernel image,
   module symbol CRCs and the libraries the helpers link against are read from it.
3. **Kernel modules**: the kernel tree with `kernel/patches/0*`, then `cfg80211`, Bluetooth, `rfcomm`, `btusb`, and the
   RTL8821CU driver with `kernel/patches/1*`. The build fails unless every imported CRC matches the radio
   (`tools/symvers/`).
4. **Userland** with a small musl sysroot: `hostapd` (with `config/`'s build configuration and patch), BusyBox
   (the radio's, and BusyBox 1.20.2 for the rehearsal: the radio's own shell version).
5. **`wcpd`**: Rust for `armv7-unknown-linux-musleabi`, with the FFmpeg AAC decoder and libopus linked in, and
   OpenSSL's ARMv7 assembly for the screen re-wrap.
6. **Radio parts**: the plug-in, `wcp-vmf`, `hmiprep` (its host tests run first), `wcp-racecalm` (its host tests run
   first), `wcp-multi`, and the native screen (its hook sites located in your update file's screen program; the
   locator is still being written).
7. **Package** (`scripts/package.py`, `scripts/package_full.py`): your whole update, every original file byte for byte
   and in order, with this project's files as a separate folder and the after-install wrapper. It refuses anything but
   a whole 5614 6.5" VW PQ update and checks that this project's part on flash stays at or under 6 MiB. The start
   scripts are shipped without comments, after checking that the shell parses them exactly as the source.
8. **Rehearsal** (with `--full`): see [testing.md](testing.md#the-boot-gate).

## Output

| File | Contents |
|---|---|
| `out/std_plus_pss-6.5inch_5614_VW_PQ_ROW_WCPFULL.tar` | The install package |
| `out/SHA256SUMS` | Its checksum |

**`out/` contains your VW firmware: never publish it**, and never attach a package to an issue, pull request,
discussion or release.

## Making a change, end to end

An example: you want the Wireless pop-up to show one more line, which touches `wcpd` and the boot scripts.

### 1. Branch

```bash
git switch develop && git pull
git switch -c feat/popup-line
```

### 2. Code and unit tests

Change the code next to its tests (`src/<part>/` and `src/<part>/test/`). Run what covers it:

| You changed | Run |
|---|---|
| `src/wcpd` | `cargo test --release` in `src/wcpd`, inside the build container: `docker run --rm -v "$PWD":/work -v rcd330-native-build:/work/build -w /work/src/wcpd rcd330-build-native cargo test --release` |
| `src/hmiprep` | `src/hmiprep/test/host_test.sh` (the hmiprep build runs it too) |
| `src/wcp-racecalm` | `sh src/wcp-racecalm/test/run_tests.sh` |
| `src/plugin` | `sh src/plugin/test/run_host_test.sh`, `run_cm_test.sh` (and `run_cps_test.sh`, which needs `FW=`) |
| `src/boot` (shell) | the rehearsal sections that cover it: `scripts/quick-build.sh --check <sections> --no-flash` |

The sections are listed at the top of `tests/rehearse.sh` (`install lines boot watch archive diag realbin limits
normal verify ...`).

### 3. Quick build

```bash
scripts/bump-build.sh          # next test version, e.g. 1.1.0-beta.3 (only for a build that goes into a car)
scripts/quick-build.sh --full  # rebuilds what changed, the whole boot-safety rehearsal, the package into out/
```

`--full` must end with 0 failures and every rehearsal run finished, under both shells.

### 4. Look at it in the emulator

```bash
emulator/run.sh                                   # boots the radio; screen on VNC 127.0.0.1:5900
emulator/tools/screenshot.py "$PWD/shot.png"      # a picture of the screen
emulator/tools/tap.py 400 240                     # a tap
```

Installing your package into the emulator goes through the radio's own updater; see
[testing.md](testing.md#native-emulator-macos) for what that needs.

### 5. The boot gate

Every build that goes into a car must pass the boot gate: the radio installs it, starts to its menu after a knob
restart, never hangs and never loops, and the update menu stays reachable. The standing set is:

| Step | What | Who can run it today |
|---|---|---|
| Rehearsal | `scripts/quick-build.sh --full` | Everyone |
| Install | The package installed through the radio's updater in the emulator | Maintainer (needs the updater test layer) |
| Verify | Every installed file and start line checked on the emulated radio | Maintainer (after the install) |
| s3 | Cold boot to the main menu, the start lines, modules, the cable CarPlay start path | Maintainer (uses the installed state) |
| s8 | The native screen: changed file on flash, undo copies, good verdict | Maintainer |
| s11 | This build installed over the previous release's native state | Maintainer |

The fallback cases (crash, restore, two starts that never drew, damaged undo copies, the rescue card) run when
`hmiprep` or the native part of the install changed; the early dongle start case when that changed. Details:
[testing.md](testing.md#the-boot-gate).

<!-- TODO(publish): the install step needs the maintainer-only updater layer; once a public way exists, move the
     emulator steps to "Everyone". -->

### 6. Pull request into `develop`

```bash
git push -u origin feat/popup-line
```

Open the pull request against **`develop`** and fill in the template: what changed, what you ran (unit tests,
rehearsal, emulator, boot gate steps), and what has **not** run on a real radio. CI runs on every pull request:
`wcpd`'s tests, the host tests and script syntax (nothing that needs a VW file). Review threads must be resolved;
the pull request is merged as a **squash**.

### 7. In a car, then `main`

A maintainer builds the beta from `develop`, flashes it in a car, and collects the logs. Car testers report through
**Discussions > Test reports**. Only when the build ran in the car does `develop` go into `main`, by a pull request
with a **merge commit**, tagged `v1.x.y`, with its [CHANGELOG.md](../CHANGELOG.md) section and a source-only release
(never a package).
