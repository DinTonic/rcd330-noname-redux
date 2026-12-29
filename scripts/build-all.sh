#!/bin/bash
# Rebuilds everything from source: sysroot, kernel modules, Wi-Fi driver, userland, wcpd and the
# update packages. Run inside the build container (see docs/building.md) or on Ubuntu 24.04.
#
#   FW=/path/to/std_plus_pss-6_5inch_5614_VW_PQ_ROW_CarPlayCallSoundFixed.tar scripts/build-all.sh
#
# Output: build/out/ (built files) and build/packages/ (WCPFULL, the only install package, built from FW and the
# intermediate WCPTEST8); out/ gets WCPFULL only (the Phones button is inside
# WCPFULL; there is no separate remove package): back to stock = flash the plain VW 5614 update.
# Stages can be run on their own: scripts/build-all.sh sysroot|radio|kernel|driver|userland|hostapd|wcpd|codecs|
# wcpd_audio|radioparts|racecalm|hmiprep|multi|bb120|package. The packages ship wcpd-audio (wcpd with the translator's audio decoders, stages
# codecs + wcpd_audio) as /opt/wcp/fast/wcpd; the plain wcpd (stage wcpd) is not in the default run.
# The default run builds independent stage chains in parallel (logs in build/stage-logs/).
# WCP_REUSE=1: skip sysroot, kernel, driver and userland when their stamp (build/stage-stamps/) matches. For quick
# local builds only, never for a build that goes to a car or a release.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
B=$ROOT/build
SYS=$B/sysroot
OUT=$B/out
SRC=$B/src
: "${FW:?set FW to your 5614 update .tar}"
export REALGCC=arm-linux-gnueabi-gcc-9
MUSL=$SYS/bin/musl-gcc
KM="ARCH=arm CROSS_COMPILE=arm-linux-gnueabi- CC=arm-linux-gnueabi-gcc-9 HOSTCFLAGS=-fcommon"
J=$(nproc)
mkdir -p "$B" "$OUT/modules" "$SRC"
log() { echo; echo "=== $*"; }
STAMPS=$B/stage-stamps

# A stamp: line 1 the hash of a stage's inputs, then the sha256 of its outputs (files or folders, one per line on stdin)
stamp() {
    local o; mkdir -p "$STAMPS"
    { echo "$2"; while IFS= read -r o; do
        if [ -d "$o" ]; then find "$o" -type f -print0 | sort -z | xargs -0 -r sha256sum; elif [ -f "$o" ]; then sha256sum "$o"; fi
      done; } > "$STAMPS/$1.new" && mv "$STAMPS/$1.new" "$STAMPS/$1"
}
# 0 = the stamp has these inputs and its outputs are unchanged
reusable() {
    local f=$STAMPS/$1
    [ -f "$f" ] && [ "$(head -n1 "$f")" = "$2" ] && [ "$(wc -l < "$f")" -gt 1 ] &&
        tail -n +2 "$f" | sha256sum -c --quiet --strict - >/dev/null 2>&1
}
# contents only (no paths), for the input hashes
fhash() { local f; for f; do sha256sum < "$f"; done; }
# every file of these source trees, path and contents
treehash() { local d; for d; do echo "$d"; (cd "$d" && find . -type f -print0 | LC_ALL=C sort -z | xargs -0 -r sha256sum); done 2>&1 | sha256sum | cut -d' ' -f1; }
cc_ids() { arm-linux-gnueabi-gcc-9 --version | head -n1; gcc --version | head -n1; }
drv_epoch() { git -C "$B/rtl8821cu" log -1 --format=%ct; }
globals() { echo "ROOT=$ROOT B=$B SYS=$SYS OUT=$OUT SRC=$SRC MUSL=$MUSL REALGCC=$REALGCC KM=$KM REMAP=${REMAP:-}"; }
# build/linux as headers_install sees it: commit, changed and new files, the header folders' contents
linux_hdr() { local L=$B/linux; git -C "$L" rev-parse HEAD; git -C "$L" status --porcelain
    git -C "$L" diff HEAD -- include arch/arm/include | sha256sum
    (cd "$L" && git ls-files -o -z -- include arch/arm/include | xargs -0 -r sha256sum); }
# a stage built on the sysroot: its outputs as last stamped (not its inputs: build/linux may be changing meanwhile)
dep_sysroot() { tail -n +2 "$STAMPS/sysroot"; }
# musl and libnl3 build inside their source trees: their state after the stage goes into the stamp's first line
tree_of() { case $1 in sysroot) treehash "$SRC"/musl-*/ "$SRC"/libnl3-*/ ;; *) echo - ;; esac; }

# input hashes (errors go into the hash, so a missing input never matches)
in_sysroot() { { set +e; declare -f stage_sysroot; globals; ls -d "$SRC"/musl-*/ "$SRC"/libnl3-*/; linux_hdr; cc_ids; true; } 2>&1 | sha256sum | cut -d' ' -f1; }
in_kernel() { { set +e; declare -f stage_kernel; globals; echo "${SOURCE_DATE_EPOCH:-}"; git -C "$B/linux" rev-parse HEAD
    fhash "$ROOT"/kernel/patches/0*.patch "$ROOT/kernel/patches/compiler-gcc9.h" "$ROOT/kernel/config-modules" "$B/radio/radio.symvers"; cc_ids; true; } 2>&1 | sha256sum | cut -d' ' -f1; }
in_driver() { { set +e; declare -f stage_driver; in_kernel; echo "${WCP_DRIVER_FULL:-}"; git -C "$B/rtl8821cu" rev-parse HEAD
    fhash "$ROOT"/kernel/patches/1*.patch; cc_ids; true; } 2>&1 | sha256sum | cut -d' ' -f1; }
in_userland() { { set +e; declare -f stage_userland stage_hostapd; globals; dep_sysroot; echo "${SOURCE_DATE_EPOCH:-}"
    treehash "$SRC"/wpa-*/ "$SRC"/busybox-*/; fhash "$SRC"/linux-firmware-realtek_*.deb
    fhash "$ROOT"/config/hostapd.config "$ROOT"/config/hostapd-country-wait.patch "$ROOT"/config/busybox.config \
        "$ROOT"/config/busybox-full-emulator.config "$ROOT"/src/wcp-eject/wcp_eject.c "$ROOT"/src/rtk-btfw/rtk_btfw.c; cc_ids; true; } 2>&1 | sha256sum | cut -d' ' -f1; }
out_sysroot() { echo "$SYS"; }
out_kernel() { local m; for m in cfg80211 bluetooth rfcomm btusb; do echo "$OUT/modules/$m.ko"; done
    echo "$B/linux/Module.symvers"; echo "$B/linux/net/wireless/Module.symvers"; echo "$B/linux/net/bluetooth/Module.symvers"; }
out_driver() { echo "$OUT/modules/8821cu.ko"; }
out_userland() { local f; for f in hostapd busybox wcp-eject rtk-btfw rtl8821c_fw.bin rtl8821c_config.bin; do echo "$OUT/$f"; done
    echo "$B/busybox-full-emulator/busybox"; }

# runs one stage; stamped stages are skipped with WCP_REUSE=1 when their stamp matches
st() {
    local s=$1 h=
    case $s in sysroot|kernel|driver|userland) h=$(in_$s) ;; esac
    if [ -n "$h" ] && [ -n "${WCP_REUSE:-}" ] && reusable "$s" "$h $(tree_of "$s")"; then
        log "$s: reused (WCP_REUSE, stamp matches)"
    else
        [ -z "$h" ] || rm -f "$STAMPS/$s"
        cd "$ROOT"   # the same start folder whatever ran before
        "stage_$s"
        [ -z "$h" ] || "out_$s" | stamp "$s" "$h $(tree_of "$s")" || echo "stamp for $s not written"
    fi
    # the driver's date stays exported for the stages after it, also when it was reused
    [ "$s" != driver ] || export SOURCE_DATE_EPOCH=$(drv_epoch)
}

stage_sources() {
    log "sources"
    "$ROOT/scripts/fetch-deps.sh"
    cd "$SRC"
    # Ubuntu 24.04's patched sources at the versions in config/pins.env, as used for the files that were tested.
    . "$ROOT/config/pins.env"
    # Kept only if it is the pinned version (its .dsc, one unpacked tree); otherwise the old one goes first.
    local p n v old d miss=
    for p in "musl=$UBUNTU_SRC_MUSL" "libnl3=$UBUNTU_SRC_LIBNL3" "wpa=$UBUNTU_SRC_WPA" "busybox=$UBUNTU_SRC_BUSYBOX"; do
        n=${p%%=*}; v=${p#*=}
        set -- "$n"-*/
        [ -f "${n}_${v#*:}.dsc" ] && [ $# -eq 1 ] && [ -d "$1" ] || miss="$miss $p"
    done
    # apt-get download writes an epoch's colon as %3a
    v=$UBUNTU_DEB_LINUX_FIRMWARE_REALTEK; d=linux-firmware-realtek_${v/:/%3a}_all.deb
    [ -f "$d" ] || miss="$miss linux-firmware-realtek=$v"
    [ -n "$miss" ] || return 0
    # The image drops apt's package lists to stay small; fetched only when something is missing.
    ls /var/lib/apt/lists/*Sources* >/dev/null 2>&1 || apt-get -o APT::Update::Error-Mode=any update -q >/dev/null
    # Root downloads into the volume: no apt sandbox user (it cannot write there).
    for p in $miss; do
        n=${p%%=*}; v=${p#*=}
        if [ "$n" = linux-firmware-realtek ]; then
            old=$(ls linux-firmware-realtek_*.deb 2>/dev/null | tr '\n' ' ' || true)
            [ -z "$old" ] || { echo "sources: ${old% } replaced by $d"; rm -f linux-firmware-realtek_*.deb; }
            apt-get -o APT::Sandbox::User=root download "$p" >/dev/null
            continue
        fi
        old=$(ls "$n"_*.dsc 2>/dev/null | sed "s/^${n}_//; s/\.dsc\$//" | tr "\n" " " || true); old=${old% }
        [ -z "$old$(ls -d "$n"-*/ 2>/dev/null)" ] || echo "sources: $n ${old:-unknown version} replaced by $v"
        rm -rf "$n"-*/ "$n"_*
        apt-get -o APT::Sandbox::User=root source -q "$p" >/dev/null
    done
}

stage_sysroot() {
    log "musl sysroot, kernel headers, libnl"
    cd "$SRC"/musl-*/
    ./configure --prefix="$SYS" --target=arm-linux-gnueabi --enable-wrapper=gcc CROSS_COMPILE=arm-linux-gnueabi- CC=arm-linux-gnueabi-gcc-9 >/dev/null
    make -j"$J" >/dev/null; make install >/dev/null
    # Linux 3.0's headers_install empties its target, so install aside and merge without overwriting musl.
    rm -rf "$B/khdr"
    make -C "$B/linux" ARCH=arm headers_install INSTALL_HDR_PATH="$B/khdr" >/dev/null
    cp -rn "$B/khdr/include/." "$SYS/include/"
    cd "$SRC"/libnl3-*/
    ./configure --host=arm-linux-gnueabi CC="$MUSL" "CFLAGS=-march=armv7-a -marm -Os" --prefix="$SYS" \
        --enable-static --disable-shared --disable-cli --disable-pthreads >/dev/null
    make -j"$J" >/dev/null; make install >/dev/null
    cp "$(arm-linux-gnueabi-gcc-9 -print-file-name=libgcc_eh.a)" "$SYS/lib/libunwind.a"   # for Rust's std
}

stage_radio() {
    log "radio kernel symbols from your update file"
    mkdir -p "$B/radio"
    tar -xOf "$FW" kernelImage > "$B/radio/kernelImage"
    python3 -I "$ROOT/tools/symvers/k.py" "$B/radio/kernelImage" "$B/radio"
    python3 -I "$ROOT/tools/symvers/rec.py" "$B/radio/vmlinux.bin" "$B/radio/radio.symvers"
    wc -l < "$B/radio/radio.symvers"
}

stage_kernel() {
    log "kernel modules"
    cd "$B/linux"
    git checkout -q -- . && git clean -qfd
    cp "$ROOT/kernel/patches/compiler-gcc9.h" include/linux/
    for p in "$ROOT"/kernel/patches/0*.patch; do git apply "$p"; done
    cp "$ROOT/kernel/config-modules" .config
    { yes "" 2>/dev/null || true; } | make $KM oldconfig >/dev/null
    make $KM prepare modules_prepare >/dev/null
    awk '{printf "%s\t%s\tvmlinux\tEXPORT_SYMBOL\n", $1, $2}' "$B/radio/radio.symvers" > Module.symvers
    # (flash space) no crypto modules (arc4, hmac, sha256_generic, ccm): nothing imports them, so M=crypto is not
    # built
    make $KM M=net/wireless modules >/dev/null
    make $KM M=net/bluetooth modules >/dev/null
    make $KM M=drivers/bluetooth KBUILD_EXTRA_SYMBOLS="$PWD/net/bluetooth/Module.symvers" modules >/dev/null
    for m in net/wireless/cfg80211 \
             net/bluetooth/bluetooth net/bluetooth/rfcomm/rfcomm drivers/bluetooth/btusb; do
        # (flash space) --strip-unneeded (not just --strip-debug): also the local symbols, which only name code in a
        # kernel oops; every symbol a relocation or the module loader needs stays (as OpenWrt ships its modules)
        arm-linux-gnueabi-strip --strip-unneeded -o "$OUT/modules/$(basename $m).ko" "$m.ko"
    done
}

stage_driver() {
    log "RTL8821CU driver"
    cd "$B/rtl8821cu"
    git checkout -q -- . && git clean -qfd
    # (flash space) 14-*: without MP, P2P and BR_EXT (~100 KiB less in wifi.tar.gz). WCP_DRIVER_FULL=1 builds the
    # driver with patches 10-13 only
    # the driver prints its build time (__DATE__/__TIME__ in core/rtw_debug.c): fixed to the driver commit's date so
    # that the same sources give the same 8821cu.ko (and the same payload as config/version records)
    export SOURCE_DATE_EPOCH=$(drv_epoch)
    for p in "$ROOT"/kernel/patches/1*.patch; do
        case "${p##*/}" in 14-*) [ -z "${WCP_DRIVER_FULL:-}" ] || { echo "WCP_DRIVER_FULL: ${p##*/} left out"; continue; } ;; esac
        git apply "$p"
    done
    make -C "$B/linux" $KM M="$PWD" KBUILD_EXTRA_SYMBOLS="$B/linux/net/wireless/Module.symvers" \
        CONFIG_RTL8821CU=m CONFIG_PLATFORM_I386_PC=n \
        USER_EXTRA_CFLAGS="-DCONFIG_LITTLE_ENDIAN -DCONFIG_IOCTL_CFG80211 -DRTW_USE_CFG80211_STA_EVENT -Wno-error -Wno-date-time" modules >/dev/null
    arm-linux-gnueabi-strip --strip-unneeded -o "$OUT/modules/8821cu.ko" 8821cu.ko   # as the modules above
}

# hostapd from Ubuntu's wpa source, in a fresh copy with our one patch (config/hostapd-country-wait.patch:
# the country wait made settable). Also a stage of its own: scripts/build-all.sh hostapd.
stage_hostapd() {
    log "hostapd (wpa source + config/hostapd-country-wait.patch)"
    local W=$B/hostapd-build
    rm -rf "$W"; mkdir -p "$W"
    cp -r "$SRC"/wpa-*/. "$W/"
    (cd "$W" && patch -p1 --no-backup-if-mismatch < "$ROOT/config/hostapd-country-wait.patch" >/dev/null)
    cd "$W/hostapd"
    cp "$ROOT/config/hostapd.config" .config
    make clean >/dev/null; make -j"$J" SYSROOT="$SYS" CC="$MUSL" PKG_CONFIG=false hostapd >/dev/null
    arm-linux-gnueabi-strip -o "$OUT/hostapd" hostapd
}

stage_userland() {
    log "hostapd, busybox, small tools, Bluetooth firmware"
    stage_hostapd
    # (flash space) the shipped busybox (config/busybox.config) has no shell (CONFIG_SHELL_ASH off, SH_IS_NONE,
    # ~56 KiB): run.sh and boot.sh run under the radio's own /bin/sh (BusyBox 1.20.2), nothing runs our busybox's sh, and
    # the rehearsal checks every applet the scripts call through it against the shipped one. The rehearsal's and the
    # emulator's busybox (busybox-full-emulator) keeps its shell.
    for v in "" -full-emulator; do
        rm -rf "$B/busybox$v"; cp -r "$SRC"/busybox-*/ "$B/busybox$v"
        cp "$ROOT/config/busybox$v.config" "$B/busybox$v/.config"
        (cd "$B/busybox$v" && { yes "" 2>/dev/null || true; } | make oldconfig >/dev/null && make -j"$J" CC="$MUSL" CROSS_COMPILE=arm-linux-gnueabi- busybox >/dev/null)
    done
    cp "$B/busybox/busybox" "$OUT/busybox"
    $MUSL -march=armv7-a -static -Os -s -o "$OUT/wcp-eject" "$ROOT/src/wcp-eject/wcp_eject.c"
    $MUSL -march=armv7-a -static -Os -s -o "$OUT/rtk-btfw" "$ROOT/src/rtk-btfw/rtk_btfw.c"
    mkdir -p "$B/fw" && dpkg-deb -x "$SRC"/linux-firmware-realtek_*.deb "$B/fw"
    for f in rtl8821c_fw.bin rtl8821c_config.bin; do zstd -dfq "$B/fw/lib/firmware/rtl_bt/$f.zst" -o "$OUT/$f"; done
}

# (flash space) std built with cargo's default features minus "backtrace": the shipped wcpd is stripped, so a
# backtrace could name nothing; panic messages stay. Drops gimli/addr2line/object/miniz (~177 KiB of wcpd).
STDFEAT=-Zbuild-std-features=default,panic-unwind
# (flash space) shorter source paths in wcpd's panic messages (std's and the crates' file names, ~150 of them; the
# text only, no code change): /rust/library/... and /crates/<crate>/... instead of the build machine's long folders
REMAP="--remap-path-prefix=/usr/lib/rust-1.91/lib/rustlib/src/rust=/rust --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}/registry/src=/crates"
# cargo build for the radio with -Zbuild-std. A rebuild in a reused target folder can stop with E0460/E0463 ("found
# possibly newer version of crate `cfg_if` which `std` depends on", "can't find crate for `crypto_common`", seen on
# a fresh clone's second ./build.sh): then the target's ARM part is removed and built once more from scratch.
cargo_arm() {
    local T=$CARGO_TARGET_DIR/armv7-unknown-linux-musleabi S=$CARGO_TARGET_DIR/wcpd-src.sha256 h
    # cargo trusts file times: sources older than the last build (another checkout or worktree on the same volume)
    # would ship the old wcpd. On a content change, wcpd's own fingerprints go (std and the crates stay).
    h=$(find . -path ./target -prune -o -type f -print0 | LC_ALL=C sort -z | xargs -0 sha256sum | sha256sum | cut -d' ' -f1)
    [ "$(cat "$S" 2>/dev/null)" = "$h" ] || rm -rf "$T"/release/.fingerprint/wcpd-* "$CARGO_TARGET_DIR"/release/.fingerprint/wcpd-*
    rm -f "$S"
    if ! /usr/lib/rust-1.91/bin/cargo build -q --release --target armv7-unknown-linux-musleabi -Zbuild-std=std,panic_abort $STDFEAT "$@"; then
        echo "cargo failed; building the ARM target once more from scratch (rm -rf $T)" >&2
        rm -rf "$T"
        /usr/lib/rust-1.91/bin/cargo build -q --release --target armv7-unknown-linux-musleabi -Zbuild-std=std,panic_abort $STDFEAT "$@"
    fi
    echo "$h" > "$S"
}
stage_wcpd() {
    log "wcpd"
    cd "$ROOT/src/wcpd"
    # the target folder in the build volume (case-sensitive, not the Mac disk), as for wcpd-audio below
    export RUSTC_BOOTSTRAP=1 RUSTC=/usr/lib/rust-1.91/bin/rustc CARGO_TARGET_DIR="$B/wcpd-target"
    export CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABI_LINKER="$MUSL"
    export CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABI_RUSTFLAGS="-C target-feature=+crt-static -C link-self-contained=no -C link-arg=-lc $REMAP"
    cargo_arm
    cp "$CARGO_TARGET_DIR/armv7-unknown-linux-musleabi/release/wcpd" "$OUT/wcpd"
    # wcpd's own unit tests are kept but are no part of the boot-safety gate: only with WCP_CARGO_TEST=1
    [ -z "${WCP_CARGO_TEST:-}" ] || env -u CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABI_LINKER /usr/lib/rust-1.91/bin/cargo test -q --release 2>&1 | grep "test result"
    unset CARGO_TARGET_DIR
}

# ---- audio decoders for the translator (docs/translator.md). In the default run:
# the packages ship wcpd-audio as /opt/wcp/fast/wcpd (without wcp-audio.txt on the card it behaves like the plain wcpd).
# Rebuilding only the decoder wcpd and the packages: scripts/build-all.sh codecs wcpd_audio package
# Source offer (LGPL/BSD): the exact tarballs (fetch-deps.sh codecs, sha256 pinned there) and the configure lines
# below are what goes into the package; THIRD-PARTY.md "Audio decoders" repeats them.
# codecs: FFmpeg 9.0.3 (only the float AAC decoder `aac`; (flash space) without the fixed-point `aac_fixed`, so a
# card choice `aac_decoder=fixed` in wcp-audio.txt has no decoder: wcpd
# uses the float decoder and says so; no --enable-gpl/--enable-nonfree, so LGPL-2.1-or-later) and libopus 1.6.1 (fixed-point, BSD-3-Clause), from the pinned
# release tarballs (fetch-deps.sh codecs), plus src/wcpd/codec/wcp_codec.c, as static libraries for the radio (musl) in
# build/codecs/arm/lib and, only with WCP_CARGO_TEST=1, for the host (cargo test) in build/codecs/host/lib.
# Each half is skipped when its stamp matches (tarballs, patch, wcp_codec.c, this stage's lines, compiler);
# WCP_CODECS_FORCE=1 rebuilds.
# Radio flags: libopus as armv7-a soft-float (no FPU code; its NEON paths are chosen at run time).
# FFmpeg and wcp_codec.c with VFP/NEON code in the soft-float calling convention (-mfloat-abi=softfp: links with the
# rest of wcpd, which is soft-float), tuned for the radio's Cortex-A9 (i.MX6, VFPv3 + NEON; /proc/cpuinfo on the radio),
# FFmpeg's ARM assembly on (the float decoder's NEON window/butterfly helpers) and -O2 instead of FFmpeg's default -O3
# (same output, less code). The NEON code has no run-time check: the radio always has NEON.
# Measurement (build machine, qemu-arm -cpu cortex-a9 instruction counts, 48 kHz 256 kbit/s test stream):
# float `aac` ~165k instructions per 1024-sample unit, `aac_fixed` ~325k. Half of the float ones are VFP/NEON, which
# cost more cycles on a Cortex-A9: a rough cost model says 0.5x-0.85x the fixed decoder's cycles; only the radio tells.
# aac_fixed is not built: the float decoder handles real sessions on the radio (e.g. 2347 AAC units in,
# 0 bad). Bringing it back: --enable-decoder=aac_fixed in the configure line below (wcp_codec.c picks it up by itself).
FFMPEG_V=9.0.3
OPUS_V=1.6.1
in_codecs() { { set +e; declare -f stage_codecs; globals; echo "$1 $FFMPEG_V $OPUS_V ${SOURCE_DATE_EPOCH:-}"; dep_sysroot
    fhash "$SRC/codecs/ffmpeg-$FFMPEG_V.tar.xz" "$SRC/codecs/opus-$OPUS_V.tar.gz" \
        "$ROOT/src/wcpd/codec/ffmpeg-tx-no-double.patch" "$ROOT/src/wcpd/codec/wcp_codec.c"; cc_ids; true; } 2>&1 | sha256sum | cut -d' ' -f1; }
stage_codecs() {
    log "audio codecs: FFmpeg $FFMPEG_V aac (float) + libopus $OPUS_V fixed-point (ARM; host too with WCP_CARGO_TEST=1)"
    "$ROOT/scripts/fetch-deps.sh" codecs
    local t halves=arm
    [ -z "${WCP_CARGO_TEST:-}" ] || halves="host arm"
    for t in $halves; do
        local P=$B/codecs/$t W=$B/codecs-build/$t CC CFL FCFL AR FFX OPX h
        # one section per function/object: wcpd's link (--gc-sections) drops what nothing calls
        local SECT="-ffunction-sections -fdata-sections"
        if [ $t = host ]; then
            CC=gcc; CFL="-O2 -fPIC $SECT"; AR=ar; FFX="--enable-pic --disable-asm"; OPX=""; FCFL=$CFL
        else
            CC=$MUSL; CFL="-march=armv7-a -marm -O2 $SECT"; AR=arm-linux-gnueabi-ar
            FFX="--enable-cross-compile --arch=arm --target-os=linux --cross-prefix=arm-linux-gnueabi- --optflags=-O2"; OPX="--host=arm-linux-gnueabi"
            FCFL="-march=armv7-a -mtune=cortex-a9 -marm -mfpu=neon -mfloat-abi=softfp $SECT"
        fi
        h=$(in_codecs $t)
        if [ -z "${WCP_CODECS_FORCE:-}" ] && reusable codecs-$t "$h"; then
            echo "codecs $t: skipped (stamp matches)"; continue
        fi
        rm -f "$STAMPS/codecs-$t"
        rm -rf "$P" "$W"; mkdir -p "$P" "$W"
        tar -xJf "$SRC/codecs/ffmpeg-$FFMPEG_V.tar.xz" -C "$W"
        tar -xzf "$SRC/codecs/opus-$OPUS_V.tar.gz" -C "$W"
        # (flash space; the float list kept for the float decoder) libavutil's tx without the double list
        (cd "$W/ffmpeg-$FFMPEG_V" && patch -p1 --no-backup-if-mismatch < "$ROOT/src/wcpd/codec/ffmpeg-tx-no-double.patch" >/dev/null)
        (cd "$W/opus-$OPUS_V" && ./configure $OPX CC="$CC" CFLAGS="$CFL" --prefix="$P" --enable-fixed-point \
            --disable-shared --enable-static --disable-extra-programs --disable-doc --disable-intrinsics >/dev/null \
            && make -j"$J" >/dev/null && make install >/dev/null)
        (cd "$W/ffmpeg-$FFMPEG_V" && ./configure $FFX --cc="$CC" --extra-cflags="$FCFL" --prefix="$P" \
            --disable-everything --enable-decoder=aac --disable-programs --disable-doc --disable-avdevice \
            --disable-avformat --disable-avfilter --disable-swscale --disable-swresample --disable-network \
            --disable-autodetect --disable-iconv --disable-pthreads --disable-debug --enable-static --disable-shared >/dev/null \
            && make -j"$J" >/dev/null && make install >/dev/null)
        $CC $FCFL -O2 -Wall -I"$P/include" -I"$P/include/opus" -c "$ROOT/src/wcpd/codec/wcp_codec.c" -o "$W/wcp_codec.o"
        $AR rcs "$P/lib/libwcpcodec.a" "$W/wcp_codec.o"
        ls -l "$P/lib/"*.a
        echo "$P" | stamp codecs-$t "$h" || echo "stamp for codecs $t not written"
    done
}

# wcpd with the decoders (cargo feature `codecs`, linked against build/codecs/arm) -> build/out/wcpd-audio, plus (with
# WCP_CARGO_TEST=1) the host tests with the feature. Its own target folder.
# scripts/package.py ships build/out/wcpd-audio as /opt/wcp/fast/wcpd.
stage_wcpd_audio() {
    log "wcpd with the audio decoders -> $OUT/wcpd-audio (shipped as /opt/wcp/fast/wcpd)"
    cd "$ROOT/src/wcpd"
    export RUSTC_BOOTSTRAP=1 RUSTC=/usr/lib/rust-1.91/bin/rustc CARGO_TARGET_DIR="$B/wcpd-audio-target"
    export CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABI_LINKER="$MUSL"
    export CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABI_RUSTFLAGS="-C target-feature=+crt-static -C link-self-contained=no -C link-arg=-lc $REMAP"
    cargo_arm --features codecs
    cp "$CARGO_TARGET_DIR/armv7-unknown-linux-musleabi/release/wcpd" "$OUT/wcpd-audio"
    [ -z "${WCP_CARGO_TEST:-}" ] || env -u CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABI_LINKER /usr/lib/rust-1.91/bin/cargo test -q --release --features codecs 2>&1 | grep "test result"   # (opt-in, as above)
    unset CARGO_TARGET_DIR
    ls -l "$OUT/wcpd-audio"
}

stage_radioparts() {
    log "wcp-vmf and the dual-mode plug-in (linked against the radio's own libraries from FW, never shipped from it)"
    # wcp-vmf links against the radio's libvmf_client.so: from the emulator's unpacked firmware if there is one,
    # otherwise straight from the update file (temporary folder in the build volume, never in the repo)
    # the radio's own /lib (glibc 2.13: libc, librt, libpthread and the files their links point to), which
    # src/wcp-vmf/build.sh links against in both cases below; only in the build volume, never shipped
    mkdir -p "$B/fwlib" && tar -xf "$FW" -C "$B/fwlib" --wildcards 'lib/*.so*'
    if ls "$B"/emulator/rcd330-fw/build/cache/*/stage/opt/lib/libvmf_client.so >/dev/null 2>&1; then
        OUT="$OUT" "$ROOT/src/wcp-vmf/build.sh"
    else
        tar -xf "$FW" -C "$B/fwlib" opt/lib/libvmf_client.so
        OUT="$OUT" VMF_LIB="$B/fwlib/opt/lib/libvmf_client.so" "$ROOT/src/wcp-vmf/build.sh"
    fi
    FW="$FW" "$ROOT/src/plugin/build.sh"
    mkdir -p "$OUT/plugin"
    cp "$B/plugin/wcpdev.so" "$B/plugin/wcpbind" "$B/plugin/wcpcm.so" "$OUT/plugin/"
}

# wcp-racecalm (src/wcp-racecalm): the SD card's watcher (the radio's race_daemon) polls once a second instead
# of ten times, in its running memory only, in normal mode. Its words come from FW at build time (sites.py), never the repo.
stage_racecalm() {
    log "wcp-racecalm (the SD card watcher's wait)"
    FW="$FW" OUT="$OUT" MUSL="$MUSL" "$ROOT/src/wcp-racecalm/build.sh"
}


# (flash space) wcp-multi (src/wcp-multi): one static program for rtk-btfw, wcp-racecalm, wcp-eject and hmiprep
# (picked by the name it runs under), shipped as /opt/wcp/ui/hmiprep instead of four programs (each with its own C
# library). Built from the same sources as the four tools' own builds (stages userland, racecalm, hmiprep: still built,
# for their tests and as the reference its build compares each name with), so run after them.
stage_multi() {
    log "wcp-multi (rtk-btfw, wcp-racecalm, wcp-eject, hmiprep in one program)"
    FW="$FW" OUT="$OUT" MUSL="$MUSL" bash "$ROOT/src/wcp-multi/build.sh"   # (bash: a patch file carries no exec bit)
}

# (native screen, stage 0a) hmiprep: the start/verdict/fallback tool for the RAM copy of hmi (src/hmiprep/build.sh: a static
# musl program; the 5614 hmi's size and SHA-256 come from FW; its host tests run in stage multi)
stage_hmiprep() {
    log "hmiprep (native screen start tool)"
    # with the native screen's patch when it is mounted (quick-build: /re-native, from build/re/native-hmi/ship);
    # without one src/hmiprep/build.sh runs the locator if there is one (HMIPREP_LOCATOR), else the package keeps VW's screen
    local pt=; [ -f /re-native/hmi.patch ] && pt=/re-native/hmi.patch
    FW="$FW" MUSL="$MUSL" HMIPREP_PATCH="${HMIPREP_PATCH:-$pt}" "$ROOT/src/hmiprep/build.sh"
}

# BusyBox 1.20.2, the radio's own shell version, for the rehearsal's RSHELL runs (tests/rehearse.sh, quick-build.sh
# --full): built for the build machine only, never shipped; from the pinned official tarball (config/pins.env). Does
# nothing when it is already built (BB120_FORCE=1 builds it again).
stage_bb120() {
    log "BusyBox 1.20.2 for the rehearsal (RSHELL; build machine only)"
    sh "$ROOT/scripts/build-bb120.sh"
}

# WCPFULL is the only install package (docs/install.md): the whole stock 5614
# update plus our files, only for radios already on 5614. build.py still makes WCPTEST8, but only as the build
# intermediate build_full.py takes opt/wcp and the install steps from; it never goes to out/.
stage_package() {
    log "update packages"
    mkdir -p "$B/packages"
    # the commit for opt/wcp/build-info: WCP_COMMIT from outside (the Mac), else read here (unknown without git)
    WCP_COMMIT=${WCP_COMMIT:-$(sh "$ROOT/scripts/commit-id.sh")} python3 -I "$ROOT/scripts/package.py" "$FW" "$OUT" "$B/packages"
    # the update's software (CUSTM_PQ: 5614, or 5624) names the packages
    local v; v=$(tar -xOf "$FW" opt/stdplus.ini | sed -n 's/^CUSTM_PQ=\([0-9]*\).*/\1/p' | head -n 1)
    # refuses anything but an update pinned in config/pins.env (FIRMWARE_SHA256, FIRMWARE_SHA256_5624), checked as a whole 6.5" VW PQ ROW update
    python3 -I "$ROOT/scripts/package_full.py" "$FW" "$B/packages/std_plus_pss-6.5inch_${v}_VW_PQ_ROW_WCPTEST8.tar" "$B/packages"
    ls -l "$B/packages"
    # Ready-to-flash copies in the repo's git-ignored out/ folder (README.md, Build): WCPFULL only. Nothing else
    # belongs there; anything else found there (an older WCPTEST8, WCPREMOVE, WCPPHONES or WCPPHONESREMOVE) is
    # moved aside.
    mkdir -p "$ROOT/out" "$B/packages/old"
    local p f n list="WCPFULL"
    for f in "$ROOT"/out/std_plus_pss-6.5inch_*.tar; do
        [ -f "$f" ] || continue
        n=${f##*_ROW_}; n=${n%.tar}
        case " $list " in *" $n "*) ;; *) mv "$f" "$B/packages/old/$(basename "$f" .tar)-was-in-flash.tar"; echo "moved aside: $f" ;; esac
    done
    for p in $list; do
        f=std_plus_pss-6.5inch_${v}_VW_PQ_ROW_$p.tar
        [ -f "$B/packages/$f" ] || continue
        cp "$B/packages/$f" "$ROOT/out/"
    done
    # one line per WCPFULL in out/ (a 5614 and a 5624 one may both be there)
    rm -f "$ROOT/out/SHA256SUMS"
    for f in "$ROOT"/out/std_plus_pss-6.5inch_*_VW_PQ_ROW_WCPFULL.tar; do
        if [ -f "$f" ]; then (cd "$ROOT/out" && sha256sum "$(basename "$f")" >> SHA256SUMS); fi
    done
    cat "$ROOT/out/SHA256SUMS"
}

# chain <name> <stages...>: the stages in order, in the background, output in $L/<name>.log
chain() {
    local n=$1; shift
    ( t0=$(date +%s)
      for s in "$@"; do echo "$s" > "$L/$n.stage"; st "$s"; done
      echo; echo "=== chain $n done in $(( $(date +%s) - t0 )) s" ) > "$L/$n.log" 2>&1 &
    PIDS="$PIDS $!"; NAMES="$NAMES $n"
}
# waits for every chain, then prints their logs in a fixed order; any failure fails the build
join_chains() {
    local p n bad=
    set -- $NAMES
    for p in $PIDS; do
        if wait "$p"; then :; else bad="$bad $1"; fi
        shift
    done
    for n in $NAMES; do echo; echo "##### chain $n ($L/$n.log)"; cat "$L/$n.log"; done
    [ -z "$bad" ] || {
        for n in $bad; do echo; echo "FAILED: chain $n, stage $(cat "$L/$n.stage"); last lines of $L/$n.log:"; tail -n 40 "$L/$n.log"; done
        exit 1; }
    echo "=== parallel chains done in $(( $(date +%s) - T0 )) s"
}

if [ $# -gt 0 ]; then
    for s in "$@"; do st "$s"; done
else
    st sources; st sysroot
    # Independent chains in parallel; each keeps the order and environment it had in the serial run.
    L=$B/stage-logs; rm -rf "$L"; mkdir -p "$L"; PIDS= NAMES=; T0=$(date +%s)
    chain kernel radio kernel driver radioparts   # radioparts checks against 8821cu.ko
    # the serial run exported the driver's date for every stage after it
    export SOURCE_DATE_EPOCH=$(drv_epoch)
    chain codecs codecs wcpd_audio
    chain userland userland racecalm hmiprep multi   # multi compares with the other three
    chain bb120 bb120
    echo "=== parallel chains started:$NAMES"
    join_chains
    st package
    # everything was just built from the current sources: scripts/quick-build.sh may reuse it from now on
    "$ROOT/scripts/quick-build.sh" --adopt all --status || true
fi
