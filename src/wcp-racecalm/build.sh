#!/bin/bash
# Builds wcp-racecalm for the radio (racecalm.c): static ARM (musl), stripped -> $OUT/wcp-racecalm. Run inside the build
# container: scripts/build-all.sh racecalm (or with FW=/fw/<5624 update>.tar MUSL=... OUT=... directly).
# The SD-card watcher program is read from your update file into a temporary folder; sites.py writes the words the
# tool checks and changes as a header there (racecalm_sites.h). Nothing of the radio's goes into the repository or
# stays in build/: it is only inside the built tool. The host unit tests (test/run_tests.sh) run first.
# Nothing built here has run on the real radio.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
HERE=$ROOT/src/wcp-racecalm
OUT=${OUT:-$ROOT/build/out}
MUSL=${MUSL:-$ROOT/build/sysroot/bin/musl-gcc}
export REALGCC=${REALGCC:-arm-linux-gnueabi-gcc-9}
FW=${FW:-$(ls /fw/*5624*.tar /fw/*/*5624*.tar 2>/dev/null | head -n1 || true)}
[ -n "$FW" ] && [ -f "$FW" ] || { echo "no update file (FW=/fw/<5624 update>.tar)" >&2; exit 1; }
TMPD=$(mktemp -d /tmp/racecalm.XXXXXX)
trap 'rm -rf "$TMPD"' EXIT
mkdir -p "$OUT"
sh "$HERE/test/run_tests.sh"
tar -xOf "$FW" usr/bin/race_daemon > "$TMPD/watcher"
python3 -I "$HERE/sites.py" "$TMPD/watcher" /usr/bin/race_daemon "$TMPD/racecalm_sites.h"
$MUSL -march=armv7-a -marm -static -Os -s -Wall -Wextra -ffunction-sections -fdata-sections -Wl,--gc-sections \
    -I"$TMPD" -I"$HERE" -o "$OUT/wcp-racecalm" "$HERE/racecalm.c" "$HERE/rc_core.c"
# the tool carries the watcher program's SHA-256 (it refuses any other program) and is a static ARM program
grep -qa "$(sha256sum "$TMPD/watcher" | cut -d' ' -f1)" "$OUT/wcp-racecalm" || { echo "CHECK FAILED: no program hash in the tool" >&2; exit 1; }
file "$OUT/wcp-racecalm" | grep -q 'ARM.*statically linked' || { echo "CHECK FAILED: not a static ARM program" >&2; exit 1; }
ls -l "$OUT/wcp-racecalm"
echo "wcp-racecalm built (build machine only; nothing here has run on the radio)"
