#!/bin/bash
# Builds the emulator used for testing: dmaniaa's QEMU fork (radio CPU + VIP chip) and the whole-radio
# file system from your update.
# Run after scripts/build-all.sh, inside the build container:
#
#   FW=/fw/<your 5614 update>.tar emulator/docker-build.sh
#   EMU_ROOTFS_ONLY=1 FW=/fw/<5624 update>.tar emulator/docker-build.sh   5624's own cache folder (emulator/build.sh
#                                                                        copies it with RCD330_EMU_FW=5624)
#
# Written from the commands used during development; the QEMU part takes ~30 minutes the first time.
# EMU_ROOTFS_ONLY=1: only the sources and the whole-radio file system (no Linux QEMU build), e.g. to
# prepare a new upstream version for the native Mac emulator (docs/testing.md "Updating to a new upstream").
#
# Pinned upstream versions: rcd330-fw b9f86a6, qemu-rcd330 f4a2c20c0b (our two QEMU fixes are upstream since
# 95c4ccd8a3). Earlier pins, for a rollback: rcd330-fw 06d3cc3c2b0495786785b3671711dd03a7d850c7, qemu
# a2ffdb7b6d73d17c4780d9619b33e4506978851d; rcd330-fw ae7adf593c81013994bfac5cad3b50d5718beafd, qemu
# 95c4ccd8a37ce5dfb52eda0252ae3ef7bb4c1490; and rcd330-fw 5bfcd05444204f4ee209e99c21c552b289f786fc, qemu
# 5f2040801e9b43bfe1e1aa4d4fa7bd042cbc300b.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
B=$ROOT/build
E=$B/emulator
: "${FW:?set FW to your 5614 update .tar}"
# the update's software (CUSTM_PQ) names its cache folder
V=$(tar -xOf "$FW" opt/stdplus.ini | sed -n 's/^CUSTM_PQ=\([0-9]*\).*/\1/p' | head -n 1)
case "$V" in 5614|5624) ;; *) echo "$FW: not a 5614 or 5624 update" >&2; exit 1 ;; esac
CACHE_NAME=std_plus_pss-6.5inch_${V}_VW_PQ_ROW
export REALGCC=arm-linux-gnueabi-gcc-9
MUSL=$B/sysroot/bin/musl-gcc
mkdir -p "$E"

echo "=== sources"
[ -d "$E/rcd330-fw" ] || git clone https://github.com/dmaniaa/rcd330-fw "$E/rcd330-fw"
# EMU_FW_REV / EMU_QEMU_REV: other upstream versions (only to stage a new upstream beside the current one, see
# docs/testing.md "Updating to a new upstream"; emulator/check-upstream.sh lists newer commits).
FW_REV=${EMU_FW_REV:-b9f86a6651409a6b3a34aeaa5f08cf507ed4a043}
QEMU_REV=${EMU_QEMU_REV:-f4a2c20c0b7bb38157362218302c1663bdfb6ee9}
[ "$(git -C "$E/rcd330-fw" rev-parse HEAD)" = "$FW_REV" ] || git -C "$E/rcd330-fw" checkout -q "$FW_REV"
[ -d "$E/qemu" ] || git clone -b rcd330 https://github.com/dmaniaa/qemu-rcd330 "$E/qemu"
[ "$(git -C "$E/qemu" rev-parse HEAD)" = "$QEMU_REV" ] || git -C "$E/qemu" checkout -q "$QEMU_REV"
# QEMU's subprojects normally download from gitlab; use the GitHub mirror of keycodemapdb instead.
if [ ! -d "$E/qemu/subprojects/keycodemapdb/.git" ] && [ ! -f "$E/qemu/subprojects/keycodemapdb/LICENSE.BSD" ]; then
    rev=$(sed -n 's/^revision *= *//p' "$E/qemu/subprojects/keycodemapdb.wrap")
    git clone https://github.com/qemu/keycodemapdb "$E/qemu/subprojects/keycodemapdb"
    git -C "$E/qemu/subprojects/keycodemapdb" checkout -q "$rev"
fi
sed -i "s|^\(\s*\)subdir('fp')|\1# subdir('fp')  # test-only, needs a download|" "$E/qemu/tests/meson.build"

echo "=== QEMU (radio CPU and VIP chip)"
if [ "${EMU_ROOTFS_ONLY:-0}" = 1 ]; then
    echo "(skipped: EMU_ROOTFS_ONLY=1)"
elif [ ! -x "$E/qemu/build/qemu-system-rh850" ]; then
    mkdir -p "$E/qemu/build" && cd "$E/qemu/build"
    ../configure --target-list=arm-softmmu,rh850-softmmu --disable-werror --disable-docs --disable-gtk \
        --disable-sdl --disable-tools --disable-guest-agent --disable-download >/dev/null
    make -j"$(nproc)" >/dev/null
fi
rm -rf "$E/rcd330-fw/qemu" && ln -s "$E/qemu" "$E/rcd330-fw/qemu"

echo "=== whole-radio file system"
cd "$E/rcd330-fw"
# The update's links point outside the unpack folder; unpack so they stay inside it.
[ -f tools/build_rootfs.sh.orig ] || cp tools/build_rootfs.sh tools/build_rootfs.sh.orig 2>/dev/null || true   # (a rerun keeps the first)
sed -i 's|^tar -xf "\$FW_SRC" -C "\$STAGE_DIR"$|python3 -I '"$ROOT"'/tests/emulator/safe_extract.py "$FW_SRC" "$STAGE_DIR"|; s#^(cd "\$FACTORY_BASE_STAGE" \&\& tar "\${FACTORY_TAR_ARGS\[@\]}" .) | (cd "\$STAGE_DIR" \&\& tar \(-Uxf -\|"\${TAR_EXTRACT_ARGS\[@\]}"\))$#(cd "$FACTORY_BASE_STAGE" \&\& tar "${FACTORY_TAR_ARGS[@]}" .) | python3 -I '"$ROOT"'/tests/emulator/safe_extract.py - "$STAGE_DIR"#' tools/build_rootfs.sh
[ "$(grep -c safe_extract.py tools/build_rootfs.sh)" = 2 ] || { echo "upstream build_rootfs.sh changed (unpack lines); update this script" >&2; exit 1; }
# Screen on VNC without the Qt window, reachable from outside the container (emulator/docker-run.sh).
sed -i 's|^if \[\[ "\$HEADLESS" -eq 0 \]\]; then$|if [[ "$HEADLESS" -eq 0 \|\| -n "${RCD330_VNC:-}" ]]; then|; s|-vnc "127.0.0.1:\${VNC_DISPLAY}"|-vnc "${RCD330_BIND:-127.0.0.1}:${VNC_DISPLAY}"|; s|socket,id=vipctl,host=127.0.0.1,|socket,id=vipctl,host=${RCD330_BIND:-127.0.0.1},|' tools/run_rcd330.sh
# Opt-in guest memory (RCD330_MEM=1536 → -m 1536; default stays the machine's 512 MiB). The update test
# (tests/emulator/update-test/emu.sh run) needs it: the whole root file system lives in RAM there.
grep -q RCD330_MEM tools/run_rcd330.sh || sed -i 's|^if \[\[ -n "\$SD_IMG" \]\]; then$|if [[ -n "${RCD330_MEM:-}" ]]; then QEMU_CMD+=(-m "$RCD330_MEM"); fi\n&|' tools/run_rcd330.sh
mkdir -p original-fw && ln -sf "$FW" original-fw/$CACHE_NAME.tar
# Guest helpers built from source rather than the prebuilt copies.
mkdir -p build/arm_init build/arm_hal_shim "$B/fwlib"
"$MUSL" -march=armv7-a -static -O2 -o build/arm_init/init tools/arm_init/init.c
python3 -I "$ROOT/tests/emulator/safe_extract.py" "$FW" "$B/fwlib" lib
L=$B/fwlib/lib
# Upstream's own build (tools/build_shims.sh, since rcd330-fw cc82dfa) refuses stack frames over 1 KiB: the radio's PSS
# worker thread has a 4 KiB stack and the shim runs inside its open(). Same check here when that upstream has it.
SHIM_CHECK=; grep -q 'frame-larger-than' tools/build_shims.sh && SHIM_CHECK=-Werror=frame-larger-than=1024
arm-linux-gnueabi-gcc-9 $SHIM_CHECK -O2 -march=armv7-a -mfpu=vfpv3 -mfloat-abi=softfp -U_TIME_BITS -U_FILE_OFFSET_BITS \
    -shared -fPIC -nostdlib -Wl,-s -o build/arm_hal_shim/libhal_gpio_shim.so tools/arm_hal_shim/hal_gpio_shim.c \
    "$ROOT/tests/emulator/glibc213_compat.c" "$L/libdl.so.2" "$L/libpthread.so.0" "$L/libc.so.6" -lgcc
# (without glibc213_compat.c the radio's hmi stops at start: "undefined symbol: fstat")
BUSYBOX_BIN="$B/busybox-full-emulator/busybox" ./tools/build_rootfs.sh --fw original-fw/$CACHE_NAME.tar >/dev/null
C=build/cache/$CACHE_NAME
[ -f $C/rootfs.base.cpio.gz ] || cp $C/rootfs.cpio.gz $C/rootfs.base.cpio.gz
# (an existing rootfs.base.cpio.gz is kept: after an upstream update, stage into a fresh folder or delete it first)
if [ "${EMU_ROOTFS_ONLY:-0}" = 1 ]; then echo "=== done (EMU_ROOTFS_ONLY=1)"; exit 0; fi

echo "=== done. Run the whole radio headless:"
echo "  cd $E/rcd330-fw && ./tools/run_rcd330.sh --fw original-fw/$CACHE_NAME.tar --headless"
