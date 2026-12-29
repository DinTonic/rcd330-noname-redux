# Running the radio's own updater on a package in the emulator

EMULATOR ONLY. A separate test radio (firmware id `..._T`, own cache folder), so the normal emulator is
never touched. Nothing here goes into a package.

This kit is driven by the boot gate (`emulator/emu-fast.py install`, `verify-install` and the suites in `../fast/`,
list in `../fast/boot-gate.txt`). `layer flash <plain VW update> --state` (back to stock) and `layer probe` also work
by hand; they are not in the per-build gate.

## Use (inside the build container)

    # once
    docker run --rm -v "$PWD":/work -v rcd330-native-build:/work/build -v "$PWD/firmware":/fw:ro rcd330-build-native \
        tests/emulator/update-test/emu.sh prepare
    # layer + boot (the layer's patched sysupdate needs the gitignored build/re/update-test/sysupdate-<firmware>-patch.txt,
    # mounted at /re-update-test because build/ is the Docker volume in the container; --native does this itself)
    docker run --rm -v "$PWD":/work -v rcd330-native-build:/work/build -v "$PWD/firmware":/fw:ro \
        -v "$PWD/build/re/update-test":/re-update-test:ro rcd330-build-native \
        tests/emulator/update-test/emu.sh layer flash /work/build/packages/std_plus_pss-6.5inch_5624_VW_PQ_ROW_WCPFULL.tar
    docker run -d -t --name rcd330-flash -v "$PWD":/work -v rcd330-native-build:/work/build -v "$PWD/firmware":/fw:ro rcd330-build-native \
        tests/emulator/update-test/emu.sh run
    docker logs rcd330-flash 2>&1 | tr -d '\r' | grep -a '^TEST'          # progress
    docker exec rcd330-flash python3 -I /work/emulator/tools/screenshot.py /tmp/s.png /tmp/mon.sock
    docker logs rcd330-flash > build/update-test/<name>.log 2>&1; docker rm -f rcd330-flash

`emu.sh run` gives the guest 1536 MiB (`RCD330_MEM`, applied to `tools/run_rcd330.sh` by
`emulator/docker-build.sh`). For a second package starting from the first one's result:
`docker logs rcd330-flash 2>&1 | docker run -i --rm … emu.sh state <first pkg>` (checks every file's md5
against what the guest printed), then `emu.sh layer flash <second pkg> /work/build/update-test-state/state.tar`.
This needs the report (`TEST END`) of the first run; this Docker path has not been used yet.

## What the layer holds (second cpio appended to the initramfs)

- `/sysupdate/flag.ini` + `update_info.ini`: boot straight into update mode with the package name.
- `/usb.img`: FAT image holding the package, attached to `/dev/loop0` by the rcS test lines.
- `/etc/rc.d/rcS` (`rcS-update-test.diff` + `pathfix` in `emu.sh`): puts `/test/bin` first in `PATH`, where
  `cp find xargs awk free` point to a full busybox (see below; the emulator's own `/bin/busybox` has only 50
  applets and no `find`/`xargs`/`awk`/`free`, which the normal-mode menu needs), snapshots
  `/opt`, `/pss1`, `/pss2` (md5 list + copies of `launch.sh` and both `stdplus.ini`), starts `/test/watch.sh`.
- `/test/watch.sh`: every 10 s prints memory, file counts, running cp/tar/scripts, OOM lines; runs the
  report once the install has been quiet for 60 s (or 60 s after `flag.ini` changes, or at the time limit). (`du` is useless here: files on the RAM root file system show 0 blocks.)
- `/sbin/reboot` (`reboot-stub.sh`): the report (changed files with md5, diffs of the three files, CRLF
  counts, version lines, base64 of the small changed files for `emu.sh state`), once, instead of rebooting.
- `/bin/mount` (`mount-wrapper.sh`), `/pss1/config/sysupdate.conf` (stock, `ENABLE=1`), `/opt/sysupdate`
  patched by `patch_sysupdate_for_emulator.py` (emulated VIP never answers the update handshake).

## Native Mac emulator

Same kit, with `--native` (see `docs/testing.md`). The layers go into the native emulator's own cache
(`~/rcd330-native-emu`), the stick is a FAT32 image attached as a real USB stick (`--usb`), not a loop file.

    E=tests/emulator/update-test/emu.sh
    $E layer flash std_plus_pss-6.5inch_5624_VW_PQ_ROW_WCPFULL.tar --native    # update mode, stick image built
    $E run --stick --native        # report ends with TEST END (~2 min); stop: printf 'quit\n' | nc -U /tmp/mon.sock
    $E state std_plus_pss-6.5inch_5624_VW_PQ_ROW_WCPFULL.tar --native           # console.log -> update-state.tar
    $E layer installed --native; $E run --native                                 # normal boot of the result
    $E layer flash <second pkg> --state --native; $E run --stick --native   # e.g. the plain VW update on top
    $E layer probe <pkg> --native  # normal boot + stick + /sysupdate watcher (menu path: hold Setup 6 s)
    $E layer none --native         # back to the plain radio

Nothing persists natively: each QEMU start, and also a `system_reset`, reloads the RAM root from the
initramfs; a typed `reboot` does nothing. So the result of one run is carried to the next with `emu.sh state`.

## Kit notes

- **The emulated VIP never answers the update handshake,** so the updater never asks for its reboot: the test copy of
  `sysupdate` is patched to go on (test layer only), and the layer's `reboot` stub prints the report instead. The
  `system("reboot")` and `cp /pss1/stdplus.ini /opt/` sit in `sysupdate`'s VIP message handler.
- **In the Docker image `cp` is `lsusb`** (the firmware's `usr/bin/cp`, first in the emulator init's `PATH`); the layer
  puts a full busybox first. That was the old "backup never finishes".
- The updater's coding restore rewrites `/opt/stdplus.ini` (e.g. adds `RVC=0`); normal mode copies
  `/pss1/stdplus.ini` over it at the next start anyway.
- **Space check:** the emulator's root reports no size. `UT_OPTFS=<MiB> emu.sh layer flash … --native` puts `/opt` on
  a tmpfs of its own (`pre.sh`), so WCPFULL's free-space check measures real numbers (only `/opt` is modelled).
- **`/bin/mount` shim ignores every mount under `/tmp`.** With `UT_CARDTEST` the layer passes exactly
  `mount -t tmpfs … /tmp/wcp` to the real mount. The emulator's `/tmp` is a 735 MB tmpfs (the radio's: 5 MB).
- **Seed for a state with the right coding:** a state file holding only `opt/stdplus.ini` and `pss1/stdplus.ini` as a
  real normal-mode start leaves them (`[CODING] BT=1 CODINGS=3 RVC=1`, `[VIP]` section), copied to `update-state.tar`,
  then `layer flash … --state`. Without it the coding is 0/0/0 and the screen software shows Chinese.
  `desk-state.tar` is made this way.
- Card and state knobs: `UT_CARDTEST=1` (stand-in card `cardtest-card.sh`), `UT_CARDTEST=2`, `UT_CARDDIR=` (a card
  folder from an earlier boot), `UT_CARDEMPTY=`, `UT_CARDKB=`, `UT_CARDMOUNT=shim` (our mount ignored), `UT_HISTORY=`,
  `UT_STANDBY=`, `UT_STATE=`, `UT_RAMDISK=`. `UT_WCPUI=1`: GL extras + a stand-in back end. They reach the layer build
  through `tests/emulator/native.sh` as they are, so their paths are the container's (the native cache is
  `/native-cache` there). The card test mode they were made for has been removed from the radio scripts.
- `wcpbind` always fails in the emulator (its root is a ramfs that refuses bind sources), so the test boot falls
  back to the listen test. The emulator's init does not reap orphans: zombies are expected.
- Give `state` a log path without spaces.

## Back to stock with the plain VW update

The plain update must be on the stick (and in the volume's and the Mac's `build/packages`, for `layer` and `state`)
under a name the updater finds: `std_plus_pss-6.5inch_…` (some downloads say `6_5inch`).
- `layer probe <plain update> --state` (normal boot of an installed state): Setup 6 s → Software update → Update
  software → release → "Are you sure" → Continue → Next: `IsPackageValid() ret=1 error_result=0`, `flag.ini` =
  `FLAG_UPDATE_HOST`. A state whose AP_VER equals the update's (the plain seed) gives `ret=0 error_result=6`, "Error:
  Variant conflict". Tap points: list rows (400, 100), Continue (210, 438), Next (590, 438).
- `layer flash <plain update> --state` (update mode): `launch.sh` back to the stock file, CUSTM 5624; `/opt/wcp` stays.
