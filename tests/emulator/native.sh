# EMULATOR ONLY. Sourced by update-test/emu.sh and emulator/emu-fast.py: puts their test layer on the native Mac
# emulator (emulator/run.sh) instead of the Docker volume's emulator.
#
# How: on the Mac, "--native" (or NATIVE=1) runs the same script again in the build container (the cross compiler
# lives there), with the native cache folder mounted at /native-cache and, read-only, at the stage path the layer
# scripts read (build/emulator/rcd330-fw/build/cache/<id>). The container builds the layer as usual and writes
# rootfs.cpio.gz = native rootfs.base.cpio.gz + layer into the native cache. No emulator Docker volume is needed. "none" is done on the Mac alone (copy of the base, no Docker).
# The fresh mtime of rootfs.cpio.gz keeps run_rcd330.sh from staging the rootfs again (it re-stages when a
# dependency such as the firmware tar or tools/*.sh is newer than rootfs.cpio.gz).
# Works with macOS's bash 3.2.

# RCD330_EMU_FW: the update the emulator runs, 5614 (the default) or 5624; each has its own cache folder and states
case "${RCD330_EMU_FW:=5614}" in 5614|5624) ;; *) echo "RCD330_EMU_FW: 5614 or 5624 (got: $RCD330_EMU_FW)" >&2; exit 1 ;; esac
export RCD330_EMU_FW
NATIVE_ID=std_plus_pss-6.5inch_${RCD330_EMU_FW}_VW_PQ_ROW
NATIVE_DIR=${RCD330_NATIVE_DIR:-$HOME/rcd330-native-emu}
NATIVE_HOST_CACHE=$NATIVE_DIR/src/rcd330-fw/build/cache/$NATIVE_ID
# The build volume and image the layer is built in (the ones quick-build.sh uses): RCD330_LAYER_VOL / RCD330_LAYER_IMG.
NATIVE_LVOL=${RCD330_LAYER_VOL:-rcd330-native-build}
NATIVE_LIMG=${RCD330_LAYER_IMG:-rcd330-build-native}

# Mac side: refuse while a native emulator runs (a running QEMU has already read its rootfs, but the next start,
# maybe someone else's, would get the new one). NATIVE_FORCE=1 overrides.
native_check_free() {
    if [ "${NATIVE_FORCE:-0}" != 1 ] && pgrep qemu-system- >/dev/null; then
        echo "a native emulator (qemu-system-arm/rh850) is running; stop it first (NATIVE_FORCE=1 to override)" >&2
        exit 1
    fi
    [ -f "$NATIVE_HOST_CACHE/rootfs.base.cpio.gz" ] || { echo "no $NATIVE_HOST_CACHE/rootfs.base.cpio.gz (emulator/build.sh)" >&2; exit 1; }
}

# Mac side: back to the plain rootfs.
native_none() {
    native_check_free
    cp "$NATIVE_HOST_CACHE/rootfs.base.cpio.gz" "$NATIVE_HOST_CACHE/rootfs.cpio.gz.tmp"
    mv "$NATIVE_HOST_CACHE/rootfs.cpio.gz.tmp" "$NATIVE_HOST_CACHE/rootfs.cpio.gz"
    touch "$NATIVE_HOST_CACHE/rootfs.cpio.gz"
    cmp -s "$NATIVE_HOST_CACHE/rootfs.base.cpio.gz" "$NATIVE_HOST_CACHE/rootfs.cpio.gz"
    echo "native rootfs: none (plain, same as rootfs.base.cpio.gz)"
}

# Mac side: run <script relative to the repo> <args...> in the build container, writing into the native cache.
native_in_docker() {
    native_check_free
    command -v docker >/dev/null || { echo "docker not found (the layer is built in the build image)" >&2; exit 1; }
    # build/ is the Docker volume in the container, so the Mac's gitignored build/re/<topic> folders (5614-only
    # numbers kept out of the repository) are passed in read-only at /re-<topic> when they exist: phones (Phones
    # button tests), update-test (patch_sysupdate_for_emulator.py).
    # (One variable each: the repository path may contain spaces.)
    re_ph=; [ ! -d "$ROOT/build/re/phones" ] || re_ph="$ROOT/build/re/phones"
    re_ut=; [ ! -d "$ROOT/build/re/update-test" ] || re_ut="$ROOT/build/re/update-test"
    # per-instance work folder in the volume: two instances never share build/update-test
    ut_work=/work/build/update-test; [ "${RCD330_EMU_INSTANCE:-1}" = 1 ] || ut_work=$ut_work-i$RCD330_EMU_INSTANCE
    docker run --rm -v "$ROOT":/work -v "$NATIVE_LVOL":/work/build -v "$NATIVE_HOST_CACHE":/native-cache \
        -v "$NATIVE_HOST_CACHE":/work/build/emulator/rcd330-fw/build/cache/$NATIVE_ID:ro -w /work \
        ${re_ph:+-v "$re_ph":/re-phones:ro} ${re_ut:+-v "$re_ut":/re-update-test:ro} \
        -e NATIVE_CACHE=/native-cache -e UT_WORK="$ut_work" -e RCD330_EMU_FW -e P3_PASSES -e P3_DEVPLUG -e WCPUI_VARIANT -e WCPUI_SEED -e WCPUI_NOSOCK -e WCPUI_PHONES -e WCPUI_P3 -e WCPUI_BADICON -e WCPUI_NORMAL -e WCPUI_BUILDINFO -e WCPUI_TMPWCP -e WCPUI_WCPD -e UT_WCPUI -e UT_WCPUI_STANDIN -e UT_RAMDISK -e UT_CARDTEST -e UT_STANDBY -e UT_OPTFS -e UT_CARDDIR -e UT_CARDKB -e UT_CARDMOUNT -e UT_CARDEMPTY -e UT_HISTORY -e UT_STATE "$NATIVE_LIMG" "$@"
    touch "$NATIVE_HOST_CACHE/rootfs.cpio.gz"   # newer than every staging dependency, seen from the Mac
    ls -l "$NATIVE_HOST_CACHE/rootfs.base.cpio.gz" "$NATIVE_HOST_CACHE/rootfs.cpio.gz"
}

# Container side (NATIVE_CACHE set): native rootfs.cpio.gz = native base + <layer.cpio.gz>. <stage base> must be the
# same file as the native base (it is: the stage path is the native cache, mounted read-only).
native_stack() {   # <volume base> <layer.cpio.gz>
    cmp -s "$1" "$NATIVE_CACHE/rootfs.base.cpio.gz" || {
        echo "the stage's rootfs.base.cpio.gz differs from the native cache's (both should be the native cache)" >&2; exit 1; }
    cat "$NATIVE_CACHE/rootfs.base.cpio.gz" "$2" > "$NATIVE_CACHE/rootfs.cpio.gz.tmp"
    mv "$NATIVE_CACHE/rootfs.cpio.gz.tmp" "$NATIVE_CACHE/rootfs.cpio.gz"
    touch "$NATIVE_CACHE/rootfs.cpio.gz"
    echo "native rootfs: base + $(basename "$(dirname "$2")")/$(basename "$2")"
}
