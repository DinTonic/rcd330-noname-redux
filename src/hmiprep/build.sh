#!/bin/bash
# Builds hmiprep (the native screen's start, verdict and fallback; stage 0a) for the radio: a static ARM program (musl,
# the same toolchain as wcp-eject and rtk-btfw in scripts/build-all.sh) in build/hmiprep/hmiprep, after the host
# tests (src/hmiprep/test/host_test.sh, a host build with its paths under a test folder and the mounts faked).
# Run inside the native build container, after build-all.sh has made build/sysroot (musl):
#
#   docker run --rm -v "$PWD":/work -v rcd330-native-build:/work/build -v ~/rcd330:/fw:ro -w /work \
#       rcd330-build-native src/hmiprep/build.sh
#
# The size and SHA-256 of the 5614 hmi are read from your own update (FW=/fw/<file>.tar, default the first
# /fw/*5614*.tar) and baked into the program; nothing of VW's is written into the repository or into build/hmiprep.
# Nothing built here has run on the real radio.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
HERE=$ROOT/src/hmiprep
OUT=${HMIPREP_OUT:-$ROOT/build/hmiprep}
MUSL=${MUSL:-$ROOT/build/sysroot/bin/musl-gcc}
export REALGCC=${REALGCC:-arm-linux-gnueabi-gcc-9}
TMP=$(mktemp -d /tmp/hmiprep.XXXXXX)
trap 'rm -rf "$TMP"' EXIT
fail() { echo "src/hmiprep/build.sh: $*" >&2; exit 1; }
mkdir -p "$OUT"
[ -x "$MUSL" ] || fail "no musl-gcc at $MUSL (scripts/build-all.sh makes build/sysroot)"
FW=${FW:-$(ls /fw/*5614*.tar 2>/dev/null | head -n1 || true)}
[ -n "$FW" ] && [ -f "$FW" ] || fail "no update file (mount your ~/rcd330 at /fw, or FW=...)"
tar -xf "$FW" -C "$TMP" opt/hmi || fail "no opt/hmi in $FW"
SIZE=$(stat -c %s "$TMP/opt/hmi")
SHA=$(sha256sum "$TMP/opt/hmi" | cut -d' ' -f1)
DEFS="-DHMI_SIZE=$SIZE -DHMI_SHA256=\"$SHA\""

echo "=== host tests"
python3 -I "$HERE/test/mkfake.py" "$TMP/fake-hmi"
gcc -O1 -Wall -Wextra -Werror -DHMIPREP_TEST -DHMI_SIZE=4096 -DHMI_SHA256="\"$(sha256sum < "$TMP/fake-hmi" | cut -d' ' -f1)\"" \
    -o "$TMP/hmiprep-host" "$HERE/hmiprep.c"
HMIPREP_HOST="$TMP/hmiprep-host" HMIPREP_FAKE="$TMP/fake-hmi" bash "$HERE/test/host_test.sh"

# the patch (stage 0b on; HMIPREP_PATCH=<file>): checked at build time against your 5614 hmi by a host build of the
# same code (overlaps, bounds, old bytes, the segment header, the result line; both variants of opt lines), then
# shipped as hmi.patch
gcc -O1 -Wall -Wextra -Werror $DEFS -o "$TMP/hmiprep-check" "$HERE/hmiprep.c"
rm -f "$OUT/hmi.patch"
# No patch given: the LOCATOR, if there is one, makes it from your own 5614 hmi at build time (no VW bytes and no
# address table in the repository). Contract: "$HMIPREP_LOCATOR <VW's hmi> <patch to write>", exit 0 = the patch is
# written; anything else (a rule found 0 or 2 places, ...) = no native screen. Default: src/native/locator/make-patch
# when it exists. A located patch that fails the check below is dropped with a message (the build goes on with VW's own
# screen); a patch given by HMIPREP_PATCH that fails stops the build, as before.
LOCATED=
LOC=${HMIPREP_LOCATOR:-$ROOT/src/native/locator/make-patch}
if [ -z "${HMIPREP_PATCH:-}" ] && [ -f "$LOC" ]; then
    echo "=== locator: $LOC"
    if "$LOC" "$TMP/opt/hmi" "$TMP/hmi.patch.located" && [ -s "$TMP/hmi.patch.located" ]; then
        HMIPREP_PATCH=$TMP/hmi.patch.located; LOCATED=1
    else
        echo "src/hmiprep/build.sh: the locator made no patch: NO native screen in this build (VW's own screen)"
    fi
fi
if [ -n "${HMIPREP_PATCH:-}" ]; then
    echo "=== patch check: $HMIPREP_PATCH"
    pok=1
    "$TMP/hmiprep-check" check "$HMIPREP_PATCH" "$TMP/opt/hmi" || pok=
    # opt lines (the Phones list's gate word, switch listoff): the left-out variant must check out too (optresult)
    if [ -n "$pok" ] && grep -q '^opt ' "$HMIPREP_PATCH"; then
        grep -q '^optresult ' "$HMIPREP_PATCH" && grep -q '^result ' "$HMIPREP_PATCH" || pok=
        [ -z "$pok" ] || HMIPREP_CHECK_OPT=off "$TMP/hmiprep-check" check "$HMIPREP_PATCH" "$TMP/opt/hmi" || pok=
    fi
    if [ -n "$pok" ]; then cp "$HMIPREP_PATCH" "$OUT/hmi.patch"
    elif [ -n "$LOCATED" ]; then echo "src/hmiprep/build.sh: the located patch does not check out: NO native screen in this build (VW's own screen)"
    else fail "the patch does not check out (with its opt lines, or with them left out)"; fi
fi
[ -f "$OUT/hmi.patch" ] || echo "src/hmiprep/build.sh: no hmi.patch: the package will keep VW's own screen (scripts/package.py says so too)"
rm -f "$TMP/opt/hmi"

echo "=== ARM (static, musl)"
$MUSL -march=armv7-a -marm -static -Os -Wall -Wextra -Werror $DEFS -o "$OUT/hmiprep" "$HERE/hmiprep.c"
arm-linux-gnueabi-strip "$OUT/hmiprep"
file "$OUT/hmiprep" 2>/dev/null || true
ls -l "$OUT/hmiprep"
sha256sum "$OUT/hmiprep"
echo "hmiprep built for the 5614 hmi of $SIZE bytes (its SHA-256 baked in)"
