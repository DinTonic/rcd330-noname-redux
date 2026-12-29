#!/bin/bash
# Builds the whole-radio emulator (dmaniaa's QEMU fork: qemu-system-arm -M rcd330 + qemu-system-rh850)
# natively on an Apple Silicon Mac, with USB host passthrough (libusb). See docs/testing.md.
#
# Sources and the prepared radio files come out of the build volume (default rcd330-native-build, the one
# scripts/quick-build.sh uses; emulator/docker-build.sh must have run there once, in the build image). Everything lands in ~/rcd330-native-emu (outside this repository: it holds
# the radio's firmware files, which must never be committed).
#
#   emulator/build.sh            # copy (first time only), configure, build
#   emulator/build.sh --recopy   # copy sources and radio files from the volume again
#   RCD330_EMU_FW=5624 emulator/build.sh   only copies 5624's cache folder (emulator/docker-build.sh staged it in the
#                                    volume) beside 5614's and links its update file (RCD330_FW_DIR, default ~/rcd330)
#   --force: compile even while the Docker emulator (rcd330-emu) runs (it starves it; normally refused)
#   RCD330_NATIVE_DIR=<dir>          build somewhere else (default ~/rcd330-native-emu; the run scripts honour it too)
#   RCD330_EMU_VOL=<volume> / RCD330_EMU_IMG=<image>  the build volume and image to copy from (default
#                                    rcd330-native-build / rcd330-build-native)
#   RCD330_VOLUME_EMULATOR=<folder>  copy from that folder of the volume instead of emulator (e.g. emulator-next,
#                                    used while a new upstream version is tested beside the current one)
#
# Needs: Docker (only for the copy), Xcode command line tools, Homebrew: meson ninja pkgconf glib pixman
# libusb dtc. The firmware update file must be in ~/rcd330 (same file Docker mounts as /fw).
set -euo pipefail
W=${RCD330_NATIVE_DIR:-$HOME/rcd330-native-emu}
FW_DIR=${RCD330_FW_DIR:-$HOME/rcd330}
case "${RCD330_EMU_FW:=5614}" in 5614|5624) ;; *) echo "RCD330_EMU_FW: 5614 or 5624 (got: $RCD330_EMU_FW)" >&2; exit 1 ;; esac
CACHE_NAME=std_plus_pss-6.5inch_${RCD330_EMU_FW}_VW_PQ_ROW
VOLEMU=${RCD330_VOLUME_EMULATOR:-emulator}
EVOL=${RCD330_EMU_VOL:-rcd330-native-build}; EIMG=${RCD330_EMU_IMG:-rcd330-build-native}
case "$VOLEMU" in ''|*[!A-Za-z0-9._-]*) echo "RCD330_VOLUME_EMULATOR: one folder name, letters/digits/._- only" >&2; exit 1 ;; esac
RECOPY=0
FORCE=0
for a in "$@"; do
    case "$a" in
    --recopy) RECOPY=1 ;;
    --force) FORCE=1 ;;
    *) echo "unknown option: $a" >&2; exit 1 ;;
    esac
done
if [ "$FORCE" = 0 ] && docker ps --format '{{.Names}}' 2>/dev/null | grep -qx rcd330-emu; then
    echo "the Docker emulator (rcd330-emu) is running; compiling now can starve it (--force to override)" >&2
    exit 1
fi
COPIED=0

# another update than 5614: its cache folder only, into a native dir that already runs 5614 (same QEMU, same tools)
if [ "$RCD330_EMU_FW" != 5614 ]; then
    R=$W/src/rcd330-fw; C=$R/build/cache/$CACHE_NAME
    [ -x "$R/qemu/build/qemu-system-arm" ] || { echo "no emulator in $W yet: emulator/build.sh (5614) first" >&2; exit 1; }
    TAR=$(ls "$FW_DIR"/std_plus_pss-6*"$RCD330_EMU_FW"*.tar 2>/dev/null | head -1)
    [ -n "$TAR" ] || { echo "no $RCD330_EMU_FW firmware tar in $FW_DIR (RCD330_FW_DIR)" >&2; exit 1; }
    if [ "$RECOPY" = 1 ] || [ ! -f "$C/rootfs.base.cpio.gz" ]; then
        docker volume inspect "$EVOL" >/dev/null 2>&1 || { echo "no Docker volume $EVOL (RCD330_EMU_VOL)" >&2; exit 1; }
        rm -rf "$C" && mkdir -p "$C"
        docker run --rm -v "$EVOL":/b:ro -v "$C":/out "$EIMG" sh -c \
            "[ -f /b/$VOLEMU/rcd330-fw/build/cache/$CACHE_NAME/rootfs.base.cpio.gz ] && tar -C /b/$VOLEMU/rcd330-fw/build/cache/$CACHE_NAME -cf - . | tar -C /out -xf -" \
            || { echo "no $CACHE_NAME in the volume: EMU_ROOTFS_ONLY=1 FW=/fw/<update>.tar emulator/docker-build.sh first" >&2; exit 1; }
        cp "$C/rootfs.base.cpio.gz" "$C/rootfs.cpio.gz"
    fi
    ln -sfn "$TAR" "$R/original-fw/$CACHE_NAME.tar"
    [ -f "$C/vip_dflash.bin.orig" ] || [ ! -f "$C/vip_dflash.bin" ] || cp "$C/vip_dflash.bin" "$C/vip_dflash.bin.orig"
    echo "Ready: $C. Start with: RCD330_EMU_FW=$RCD330_EMU_FW emulator/run.sh"
    exit 0
fi

for f in meson ninja pkgconf glib pixman libusb dtc; do
    brew list --formula "$f" >/dev/null 2>&1 || { echo "missing Homebrew formula: $f (brew install $f)" >&2; exit 1; }
done

# 1. Copy sources (no Linux build dir, no git history) and the base 5614 cache out of the volume.
if [ "$RECOPY" = 1 ] || [ ! -f "$W/src/qemu/configure" ]; then
    docker volume inspect "$EVOL" >/dev/null 2>&1 || { echo "no Docker volume $EVOL (RCD330_EMU_VOL); run emulator/docker-build.sh in the build image first" >&2; exit 1; }
    rm -rf "$W/src" && mkdir -p "$W/src"
    docker run --rm -v "$EVOL":/b:ro -v "$W/src":/out "$EIMG" sh -c \
        "tar -C /b/$VOLEMU --exclude=qemu/build --exclude=qemu/.git \
             --exclude='rcd330-fw/build/cache/${CACHE_NAME}_*' -cf - qemu rcd330-fw | tar -C /out -xf -"
    COPIED=1
fi
Q=$W/src/qemu
R=$W/src/rcd330-fw
C=$R/build/cache/$CACHE_NAME

# 2. Fix the links that point into the container (/work/..., /fw/...).
ln -sfn ../qemu "$R/qemu"
TAR=$(ls "$FW_DIR"/std_plus_pss-6*5614*.tar 2>/dev/null | head -1)
[ -n "$TAR" ] || { echo "no 5614 firmware tar in $FW_DIR" >&2; exit 1; }
mkdir -p "$R/original-fw"
ln -sfn "$TAR" "$R/original-fw/$CACHE_NAME.tar"

# 3. After a copy: plain rootfs (what tests/emulator/update-test/emu.sh layer none --native does; the volume's copy may
#    hold a test layer) and a pristine VIP data flash. The fresh mtime on rootfs.cpio.gz also keeps
#    run_rcd330.sh from re-staging with Linux tools.
[ "$COPIED" = 0 ] || cp "$C/rootfs.base.cpio.gz" "$C/rootfs.cpio.gz"
# (A freshly staged cache has no vip_dflash.bin until the first boot: then nothing to keep here.)
[ -f "$C/vip_dflash.bin.orig" ] || [ ! -f "$C/vip_dflash.bin" ] || cp "$C/vip_dflash.bin" "$C/vip_dflash.bin.orig"

# 4. QEMU's configure insists on a test-only python group (setuptools, wheel) that Homebrew's python
#    lacks and --disable-download forbids fetching. Make that step a warning (idempotent).
OLD='${source_path}/pythondeps.toml tooling || exit 1'
NEW='${source_path}/pythondeps.toml tooling || echo "WARNING: python tooling group not installed (only needed for QEMU tests)"'
if grep -qF "$OLD" "$Q/configure"; then
    python3 - "$Q/configure" "$OLD" "$NEW" <<'EOF'
import sys
p, old, new = sys.argv[1:]
s = open(p).read()
open(p, 'w').write(s.replace(old, new, 1))
EOF
fi

# 4b. Two fixes we made are in dmaniaa's qemu-rcd330 since 95c4ccd8a3 (details in
#     docs/testing.md). Check they are in this checkout; an older QEMU would hang on high-speed USB
#     devices (ChipIdea port speed + SRI, marker PSPD) and lose console characters (UART FIFO, marker "nfree - 1").
grep -rqs PSPD "$Q/hw/usb" "$Q/include/hw/usb" && grep -qs 'nfree - 1' "$Q/hw/char/imx_serial.c" || {
    echo "QEMU in $Q is older than qemu-rcd330 95c4ccd8a3 (USB-speed and console fixes missing): update it" >&2; exit 1; }

# 5. Configure (VNC only, libusb for usb-host, system libfdt from Homebrew's dtc) and build.
B=$Q/build
if [ ! -f "$B/build.ninja" ]; then
    mkdir -p "$B"
    (cd "$B" && PKG_CONFIG_PATH=/opt/homebrew/lib/pkgconfig:/opt/homebrew/share/pkgconfig ../configure \
        --target-list=arm-softmmu,rh850-softmmu --disable-werror --disable-docs \
        --disable-gtk --disable-sdl --disable-tools --disable-guest-agent --disable-download --disable-slirp \
        --enable-libusb --enable-vnc --enable-fdt=system \
        --extra-cflags=-I/opt/homebrew/include --extra-ldflags=-L/opt/homebrew/lib)
fi
ninja -C "$B" -j4 qemu-system-arm qemu-system-rh850
"$B/qemu-system-arm" --version | head -1
echo "Ready. Start with: emulator/run.sh"
