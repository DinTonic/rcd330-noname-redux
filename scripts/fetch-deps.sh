#!/bin/sh
# Fetches the pinned third-party sources this project builds against.
#   scripts/fetch-deps.sh          the sources of the default build, at the commits in config/pins.env
#   scripts/fetch-deps.sh carplayd only lvalen91/carplayd into ./carplayd (enough for `cargo test` in src/wcpd)
#   scripts/fetch-deps.sh codecs   only the audio codec sources for `scripts/build-all.sh codecs`
#                                  (docs/translator.md): FFmpeg and libopus release tarballs from
#                                  their official sites, into build/src/codecs/, checked against pinned SHA-256
set -e
cd "$(dirname "$0")/.."
if [ "${1:-}" = codecs ]; then
    mkdir -p build/src/codecs
    cd build/src/codecs
    # FFmpeg 9.0.3 (LGPL-2.1-or-later as configured here). The hash was taken after checking the release
    # signature (ffmpeg-9.0.3.tar.xz.asc) with gpgv against https://ffmpeg.org/ffmpeg-devel.asc, key
    # FCF986EA15E6E293A5644F10B4322F04D67658D8 ("FFmpeg release signing key").
    # libopus 1.6.1 (BSD-3-Clause): hash as published in https://downloads.xiph.org/releases/opus/SHA256SUMS.txt
    for f in "https://ffmpeg.org/releases/ffmpeg-9.0.3.tar.xz ca9648b3add91f598ae8fecdddc18d8e58adc210efff22fd14a3ed39664aa7da" \
             "https://downloads.xiph.org/releases/opus/opus-1.6.1.tar.gz 6ffcb593207be92584df15b32466ed64bbec99109f007c82205f0194572411a1"; do
        set -- $f
        n=$(basename "$1")
        [ -f "$n" ] || curl -sSfL --retry 3 --retry-all-errors -o "$n.part" "$1" && { [ -f "$n" ] || mv "$n.part" "$n"; }
        echo "$2  $n" | sha256sum -c - >/dev/null || { echo "checksum mismatch: $n (removed)" >&2; rm -f "$n"; exit 1; }
    done
    exit 0
fi
# the commits are pinned in config/pins.env
. config/pins.env
[ -d carplayd ] || git clone -q "$CARPLAYD_URL" carplayd
git -C carplayd checkout -q "$CARPLAYD_COMMIT"
[ "${1:-}" != carplayd ] || exit 0
for f in kernel/linux-commit.txt:$LINUX_COMMIT kernel/rtl8821cu-commit.txt:$RTL8821CU_COMMIT; do
    grep -q "^${f#*:}" "${f%%:*}" || { echo "${f%%:*} does not name ${f#*:} (config/pins.env): keep them equal" >&2; exit 1; }
done
# blobless: the checkout fetches the tip's files only; HEAD is checked below
[ -d build/linux ] || git clone --depth 1 --filter=blob:none -b "$LINUX_BRANCH" "$LINUX_URL" build/linux
[ "$(git -C build/linux rev-parse HEAD)" = "$LINUX_COMMIT" ] || {
    echo "build/linux is not at LINUX_COMMIT $LINUX_COMMIT (config/pins.env): the branch moved upstream?" >&2; exit 1; }
[ -d build/rtl8821cu ] || git clone "$RTL8821CU_URL" build/rtl8821cu
git -C build/rtl8821cu checkout -q "$RTL8821CU_COMMIT"
