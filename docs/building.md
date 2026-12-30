# Building

Everything is built from source inside a Docker container (Ubuntu 24.04), from pinned downloads and Ubuntu's own
packages. Nothing is downloaded from the radio's maker; the radio's kernel, libraries and screen program are read
from **your** update file at build time and never shipped as such (the package is your own update file with this
project's files added).

## Requirements

- Docker. On Apple Silicon use the native arm64 image (`docker/build-native.Dockerfile`); on x86-64 Linux or an Intel
  Mac the amd64 image (`docker/build.Dockerfile`). `./build.sh` picks the right one. Measured on Docker Desktop 29.7,
  Apple silicon, 10 CPUs and 8 GB for Docker; nothing needs installing outside Docker (no Homebrew, Rust or
  cross-compiler on the host).
- About 6 GB of free disk: image ~2.5 GB, volume ~2 GB, ~0.5 GB in the checkout (`carplayd/`, `out/`; from 1.0.1
  compiled programs stay in the volume, no `src/wcpd/target/`). A network connection for the pinned downloads (below).
- Your VW 5624 update in `firmware/` (see [firmware/README.md](../firmware/README.md)), or `FW=/path/to/update.tar`.
  5614 is no longer a build base: a radio on 5614 installs the 5624 package directly.

Environment variables of `./build.sh`: `FW` (the update file), `IMG` and `VOL` (image and volume names; defaults
`rcd330-build-native` / `rcd330-native-build` on arm64, `rcd330-build` / `rcd330-build` elsewhere), `WCP_COMMIT`
(the commit written into the build details; default: read from your checkout), `WCP_BUILD_DATE=YYYY-MM-DD` (default
today, UTC).

The Linux kernel tree needs a case-sensitive file system, so the build folder is a Docker volume
(`rcd330-native-build` for the native image), not a folder on a Mac disk.

## Full build

```bash
./build.sh                                   # image, volume, every stage, the package into out/
FW=/path/to/your-5624-update.tar ./build.sh  # with the update elsewhere
./build.sh wcpd_audio package                # only these stages (the names of scripts/build-all.sh)
```

`./build.sh` checks the update's SHA-256 against `config/pins.env` before anything else and stops on any other file.
By hand, the same thing:

```bash
docker build -f docker/build-native.Dockerfile -t rcd330-build-native .
docker volume create rcd330-native-build
docker run --rm -it -v "$PWD":/work -v rcd330-native-build:/work/build -v "$PWD/firmware":/fw:ro -w /work \
    rcd330-build-native bash -c 'FW=/fw/<your 5624 update>.tar scripts/build-all.sh'
```

The first run takes about 10 minutes with the native image on 10 cores, of which about 4 minutes are downloads; a
second `./build.sh` about 4 minutes. Use the full build after changing `kernel/`, `config/`, the audio decoders, or the
update file.

| Stage (`scripts/build-all.sh` name) | First build, measured |
|---|---|
| build image (`docker build`, first time) | a few minutes (Ubuntu packages, ~2.5 GB) |
| `sources` (clones and source packages) | ~4 min (carplayd ~2 min, kernel tree ~1 min) |
| `sysroot`, `radio`, `kernel`, `driver`, `userland` | ~45 s together |
| `codecs`, `wcpd_audio` | ~1 min 40 s (`codecs` is skipped when its inputs are unchanged) |
| `radioparts`, `racecalm` | a few seconds |
| `hmiprep` (the locator, the native link) | ~50 s |
| `multi` (with `hmiprep`'s host tests) | ~50 s |
| `bb120`, `package` | ~15 s |

### What the build downloads

Everything is pinned; nothing is fetched from the radio's maker.

| What | From | Pin |
|---|---|---|
| Build image | `ubuntu:24.04` from Docker Hub | its digest in `docker/*.Dockerfile` |
| Build image packages (apt) | https://snapshot.ubuntu.com (the Ubuntu 24.04 archive at one point in time) | `UBUNTU_SNAPSHOT` in `docker/*.Dockerfile`; the cross compilers and Rust also by version |
| Build image packages (pip): `pyelftools`, `capstone`, `cryptography` and its dependencies | https://pypi.org | versions and SHA-256 in `docker/requirements.txt` |
| lvalen91/carplayd (~280 MB clone, into `./carplayd`) | https://github.com/lvalen91/carplayd | `CARPLAYD_COMMIT` |
| Linux 3.0.35 i.MX6 tree (depth 1) | https://github.com/boundarydevices/linux-imx6, branch `imx_3.0.35_4.1.0` | `LINUX_COMMIT` |
| RTL8821CU driver | https://github.com/axiomware/RTL8821CU_driver_v5.8.1 | `RTL8821CU_COMMIT` |
| FFmpeg 9.0.3, libopus 1.6.1 | https://ffmpeg.org/releases/, https://downloads.xiph.org/releases/opus/ | SHA-256 in `scripts/fetch-deps.sh` |
| BusyBox 1.20.2 (rehearsal only) | https://busybox.net/downloads/ | `BUSYBOX120_SHA256` |
| musl, libnl3, wpa (hostapd), busybox sources; `linux-firmware-realtek` | The same snapshot (`apt-get source`, `apt-get download`) | `UBUNTU_SRC_*`, `UBUNTU_DEB_*` in `config/pins.env` |
| Rust crates | crates.io | `src/wcpd/Cargo.lock` |

To move to newer Ubuntu packages, change the base image digest and `UBUNTU_SNAPSHOT` together (the snapshot must not
be older than the base image), then the versions in both Dockerfiles and `config/pins.env`, and check with a full
build that the package is still the same (or raise the version).

### Checking the result

```bash
cat out/SHA256SUMS
tar -xOf out/std_plus_pss-6.5inch_5624_VW_PQ_ROW_WCPFULL.tar wcp/build-info
```

`build-info` shows `version` (from `config/version`), `date`, `commit` (your checkout; `+` = tracked files changed,
`unknown` = not a git checkout) and `github`. The package log also prints `flash footprint: … KiB compressed` (must stay at
or under 8192 KiB; it needs liblzo2 in the build image), `native screen: in this package (ui/hmi.patch)` and the locator's
`lint: … 0 hits`. If it says `NO native screen in this build`, the package keeps VW's own screen (the locator's message
above it says why).

Two builds of the same commit from the same update give byte-identical packages except for the `date` line and the
files that depend on it.

## Quick build

```bash
scripts/quick-build.sh --status          # which programs are up to date
scripts/quick-build.sh --check watch     # rebuild what changed, run those rehearsal sections, package
scripts/quick-build.sh --full            # rebuild what changed, run the whole boot-safety rehearsal, package
scripts/quick-build.sh --no-flash ...    # build and check only, nothing to out/
```

`quick-build.sh` starts the build container itself (it needs one full build first). It also takes `IMG` and `VOL`,
but always defaults to the arm64 names: on amd64, or if you gave `./build.sh` other names, pass the same ones
(`IMG=rcd330-build VOL=rcd330-build scripts/quick-build.sh ...`). It finds the update in this order:
`FW=/path/to/update.tar`, else `firmware/` or one subfolder of it, else `~/rcd330`, each by VW's file name
(`FIRMWARE_FILE` in `config/pins.env`), as `./build.sh` does. It takes the lock folder `/tmp/rcd330-docker.lock` and stops at once if
another build holds it ("Docker is busy"); remove a stale lock folder only when no build runs. It rebuilds a program only when its sources changed
(`wcpd`, `wcp-vmf`, the plug-in, `hostapd`, `wcp-racecalm`, `hmiprep`, `wcp-multi`) and refuses where a full stage
is needed (kernel modules, BusyBox, the audio decoders). Run `--full` before any build goes into a car. The package
goes to `out/` only after a rehearsal with no failure, and only when the version was raised for new contents (below).
On a checkout you have not changed, or before you raise the version, rehearse with
`scripts/quick-build.sh --full --no-flash` (nothing goes to `out/`; `./build.sh` already put the package there).

## Versions

The package carries a version (in `config/version`), shown on the radio under System information and in the
Wireless pop-up. Releases on `main` are `1.0.0`, `1.1.0`, ...; test builds from `develop` are `1.1.0-beta.1`,
`1.1.0-beta.2`, ... Raise it with `scripts/bump-build.sh` before a build that goes into a car; the build never raises
it by itself, and refuses to put a package with new contents under an old version into `out/`.

## What the build does

1. **Sources** (`scripts/fetch-deps.sh`): the radio's Linux 3.0.35 tree (a shallow, blobless clone, checked against
   `LINUX_COMMIT`), the RTL8821CU driver and `lvalen91/carplayd` at the commits in `config/pins.env`; FFmpeg and libopus
   release tarballs checked against their SHA-256; Ubuntu 24.04's source packages for musl, libnl, hostapd and BusyBox;
   Realtek's Bluetooth firmware from Ubuntu's `linux-firmware-realtek`. `apt-get update` runs only when one of these
   Ubuntu packages is missing.
2. **The update file** is checked against `config/pins.env`; anything else is refused. The radio's kernel image,
   module symbol CRCs and the libraries the helpers link against are read from it.
3. **Kernel modules**: the kernel tree with `kernel/patches/0*`, then `cfg80211`, Bluetooth, `rfcomm`, `btusb`, and the
   RTL8821CU driver with `kernel/patches/1*`. The build fails unless every imported CRC matches the radio
   (`tools/symvers/`).
4. **Userland** with a small musl sysroot: `hostapd` (with `config/`'s build configuration and patch), BusyBox
   (the radio's, and BusyBox 1.20.2 for the rehearsal: the radio's own shell version).
5. **`wcpd`**: Rust for `armv7-unknown-linux-musleabi`, with the FFmpeg AAC decoder and libopus linked in, and
   OpenSSL's ARMv7 assembly for the screen re-wrap. The decoder libraries are rebuilt only when their stamp changes
   (tarballs, patch, `wcp_codec.c`, configure lines, compiler; `WCP_CODECS_FORCE=1` rebuilds). Their host build is
   made only with `WCP_CARGO_TEST=1`. The plain `wcpd` (stage `wcpd`) is not in the default run.
6. **Radio parts**: the plug-in, `wcp-vmf`, `hmiprep`, `wcp-racecalm` (its host tests run first), `wcp-multi` (with
   `hmiprep`'s host tests, run on the program that ships), and the native screen (its hook sites located in your
   update file's screen program by `src/native/locator`, which then checks that no located value is in any file of the
   repository: `lint: … 0 hits`). `wcp-multi` also takes `wcp-btloop`, whose patch site `src/wcp-btloop/spec.py` finds in
   your update's `/opt/bt` and checks against `bt.pin` (another `bt`: a WARNING, and the tool then does nothing).
7. **Package** (`scripts/package.py`, `scripts/package_full.py`): your whole update, every original file byte for byte
   and in order, with this project's files as a separate folder and the after-install wrapper. It refuses anything but
   a whole 5624 6.5" VW PQ update and checks that this project's part on flash stays at or under 8 MiB. The start
   scripts are shipped without comments, after checking that the shell parses them exactly as the source.
8. **Rehearsal** (with `--full`): see [testing.md](testing.md#the-boot-gate).

After `sources` and `sysroot`, the default run builds four chains in parallel: `radio kernel driver radioparts`,
`codecs wcpd_audio`, `userland racecalm hmiprep multi` and `bb120`. Each chain keeps its order and environment, so
the output is the same as a serial run. Each chain logs to `build/stage-logs/<chain>.log`; the logs are printed in
that order when all are done, and any failed chain fails the build with the end of its log. `package` runs last.

`WCP_REUSE=1` (off by default; an environment variable of `scripts/build-all.sh` in the container) skips `sysroot`,
`kernel`, `driver` and `userland` when their stamp in `build/stage-stamps/` matches: the same inputs (scripts, source
trees, build/linux's state, compilers), and outputs unchanged since that stage last ran. It is for quick local builds
only: never use it for a build that goes into a car or for a release.

## Troubleshooting

| Message | Cause and fix |
|---|---|
| `Put VW's 5624 update (…) in firmware/ (once), or set FW=...` | No file of that name in `firmware/` or one of its subfolders, or more than one. Keep one, or use `FW=`. |
| `refused: … is not the pinned VW 5624 update` | Another file (5614, another variant or version, or a damaged copy). Only the update with `FIRMWARE_SHA256` is supported. |
| `docker build` stops at `apt-get` (`Version '…' for '…' was not found`, `Failed to fetch https://snapshot.ubuntu.com/…`) or at `pip3` (`THESE PACKAGES DO NOT MATCH THE HASHES`) | A download failed (run again), or a pin in `docker/*.Dockerfile` / `docker/requirements.txt` was changed by hand and does not exist: put it back. |
| `E: Can not find version '…' of package '…'` or `E: Version '…' for 'linux-firmware-realtek' was not found` (stage `sources`) | `config/pins.env`'s `UBUNTU_SRC_*` / `UBUNTU_DEB_*` do not match the image's snapshot: keep them equal. |
| `Cannot connect to the Docker daemon` | Start Docker Desktop (or the Docker service) and run again. |
| `build/linux is not at LINUX_COMMIT` | The kernel branch moved upstream. Remove the clone: `docker run --rm -v rcd330-native-build:/b rcd330-build-native rm -rf /b/linux`, run again; if it repeats, report it. |
| `checksum mismatch: ffmpeg-…` / `opus-…` (often after a `curl: (35) … SSL_connect` or other `curl:` error) | A failed or broken download (each is tried 4 times); the file was removed, run again. |
| `no /work/build/fwlib/lib/libc.so.6 (the radio's own /lib)` | Builds before 1.0.1 did not extract the radio's `/lib`. Update, or once: `docker run --rm -v rcd330-native-build:/work/build -v "$PWD/firmware":/fw:ro rcd330-build-native bash -c 'mkdir -p /work/build/fwlib && tar -xf /fw/*5624*.tar -C /work/build/fwlib --wildcards "lib/*.so*"'`, then `./build.sh` again. |
| `error[E0460]: found possibly newer version of crate 'cfg_if' which 'std' depends on` (then `can't find crate for 'crypto_common'`, `could not compile 'digest'`) | A stale `-Zbuild-std` target from an earlier run. 1.0.1 and later rebuild it by themselves; before that run `./build.sh wcpd` (or remove `src/wcpd/target/armv7-unknown-linux-musleabi`) and `./build.sh` again. |
| `WARNING: the payload differs from the one first built as 1.0.0` | Your files differ from the release's recorded payload. Expected after you changed code; raise the version with `scripts/bump-build.sh` before the build goes into a car. On an unchanged release checkout (1.0.1 and later) it should not appear: report it. |
| `quick-build: NOT for out/: the payload differs …` | As above; quick-build keeps such a package out of `out/`. Use `--no-flash` to rehearse anyway. |
| `quick-build: Docker is busy (…)` | Another build holds `/tmp/rcd330-docker.lock`. Wait, or remove the folder if no build runs. |
| `NO native screen in this build (VW's own screen)` | The locator did not find every hook site exactly once in your update's screen program, or found a VW value in the repository. The package is still valid, without the Phones/Wireless buttons. |

## Output

| File | Contents |
|---|---|
| `out/std_plus_pss-6.5inch_5624_VW_PQ_ROW_WCPFULL.tar` | The install package |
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
| `src/wcpd` | `cargo test --release` in `src/wcpd`, inside the build container: `docker run --rm -v "$PWD":/work -v rcd330-native-build:/work/build -w /work/src/wcpd rcd330-build-native env RUSTC=/usr/lib/rust-1.91/bin/rustc CARGO_TARGET_DIR=/work/build/wcpd-target /usr/lib/rust-1.91/bin/cargo test --release` (the image has no `cargo` on its PATH) |
| `src/hmiprep` | `src/hmiprep/test/host_test.sh` (the multi build runs it too) |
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

`--full` must end with 0 failures and every rehearsal run finished (start-path sections under the radio's shell, realbin, package and space under both).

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

The fallback cases (crash, restore, starts that never drew changing nothing, damaged undo copies, the rescue card) run when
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
the pull request is merged as a **squash**. Its title becomes the commit message, so keep it short and plain (see
[CONTRIBUTING.md](../CONTRIBUTING.md#branches)).

### 7. In a car, then `main`

A maintainer builds the beta from `develop`, flashes it in a car, and collects the logs. Car testers report through
**Discussions > Test reports**. Only when the build ran in the car does `develop` go into `main`, by a pull request
merged as a **squash**, tagged `v1.x.y`, with its [CHANGELOG.md](../CHANGELOG.md) section and a source-only release
(never a package).
