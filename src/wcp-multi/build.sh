#!/bin/bash
# Builds wcp-multi (src/wcp-multi/multi.c; flash space): ONE static ARM program (musl) for the small tools
# rtk-btfw, wcp-racecalm, wcp-eject, wcp-btloop and hmiprep, picked by the name it runs under -> $OUT/wcp-multi, which the package
# ships as /opt/wcp/ui/hmiprep. Run inside the build container: scripts/build-all.sh multi (or with
# FW=/fw/<5624 update>.tar MUSL=... OUT=... directly).
# Each tool's source is compiled unchanged, with its main() renamed (-Dmain=<tool>_main) and every other symbol of it
# made local (ld -r, objcopy -G), so they cannot clash; the C library is linked once.
# Like the tools' own builds, the hmi's size and SHA-256 (hmiprep) and the SD card watcher's words (wcp-racecalm,
# sites.py) and the Bluetooth program's site and state words (wcp-btloop, spec.py) are read from your update file into
# a temporary folder: nothing of the radio's goes into the repository or stays in build/, only inside the built program.
# When spec.py finds nothing (another bt, or a number of VW's file in the repository) wcp-btloop is built without its
# spec and does nothing; a WARNING says so here.
# Checks here (build machine only; nothing built here has run on the radio):
#   1. hmiprep's host tests (src/hmiprep/test/host_test.sh; the build's only run of them) on a HOST build of the same
#      multi-tool program, run through a link named hmiprep; wcp-racecalm's host tests (its rc_core matching, sites.py);
#   2. the ARM program is static, carries the hmi's, the watcher's and (with its spec) bt's SHA-256 and each tool's own texts;
#   3. (when the container runs ARM programs, as for the rehearsal) each name of the ARM program gives exactly the
#      output and exit status of that tool's own build ($OUT/rtk-btfw, $OUT/wcp-eject, $OUT/wcp-racecalm,
#      build/hmiprep/hmiprep, when there) for the same arguments.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
HERE=$ROOT/src/wcp-multi
OUT=${OUT:-$ROOT/build/out}
MUSL=${MUSL:-$ROOT/build/sysroot/bin/musl-gcc}
HPOUT=${HMIPREP_OUT:-$ROOT/build/hmiprep}
export REALGCC=${REALGCC:-arm-linux-gnueabi-gcc-9}
FW=${FW:-$(ls /fw/*5624*.tar /fw/*/*5624*.tar 2>/dev/null | head -n1 || true)}
fail() { echo "src/wcp-multi/build.sh: $*" >&2; exit 1; }
[ -n "$FW" ] && [ -f "$FW" ] || fail "no update file (FW=/fw/<5624 update>.tar)"
[ -x "$MUSL" ] || fail "no musl-gcc at $MUSL (scripts/build-all.sh makes build/sysroot)"
TMP=$(mktemp -d /tmp/wcp-multi.XXXXXX)
trap 'rm -rf "$TMP"' EXIT
mkdir -p "$OUT"
HP=$ROOT/src/hmiprep RC=$ROOT/src/wcp-racecalm BT=$ROOT/src/rtk-btfw EJ=$ROOT/src/wcp-eject BL=$ROOT/src/wcp-btloop

# what the tools need from the update file (only into $TMP)
tar -xf "$FW" -C "$TMP" opt/hmi opt/stdplus.ini opt/bt usr/bin/race_daemon || fail "no opt/hmi, opt/bt or usr/bin/race_daemon in $FW"
SIZE=$(stat -c %s "$TMP/opt/hmi"); HSHA=$(sha256sum "$TMP/opt/hmi" | cut -d' ' -f1)
HFW=$(sed -n 's/^CUSTM_PQ=\([0-9]*\).*/\1/p' "$TMP/opt/stdplus.ini" | head -n 1)   # named in hmiprep's messages
[ "$HFW" = 5624 ] || fail "$FW: not a 5624 update (5614 is no longer a build base)"
WSHA=$(sha256sum "$TMP/usr/bin/race_daemon" | cut -d' ' -f1)
python3 -I "$RC/sites.py" "$TMP/usr/bin/race_daemon" /usr/bin/race_daemon "$TMP/racecalm_sites.h"
BLDEF= BSHA=
if python3 -I -B "$BL/spec.py" "$TMP/opt/bt" /opt/bt "$TMP/btloop_spec.h" "$ROOT"; then
    BLDEF=-DBTLOOP_SPEC BSHA=$(sha256sum "$TMP/opt/bt" | cut -d' ' -f1)
else
    echo "WARNING: wcp-btloop built WITHOUT its spec (spec.py above): the radio's Bluetooth loop fix does nothing in this build"
fi
rm -rf "$TMP/opt" "$TMP/usr"
DEFS="-DHMI_SIZE=$SIZE -DHMI_SHA256=\"$HSHA\" -DHMI_FW=\"$HFW\""

# one partly linked object per tool, <tool>_main the only global symbol it keeps
tool() { # $1 cc, $2 tool, $3 flags (one string), rest: sources
    local cc=$1 t=$2 fl=$3 i=0 objs=; shift 3
    for s in "$@"; do i=$((i+1)); $cc $fl -Dmain=${t}_main -c "$s" -o "$TMP/o/$t.$i.o"; objs="$objs $TMP/o/$t.$i.o"; done
    ${LD:-ld} -r -o "$TMP/o/$t.r.o" $objs
    ${OBJCOPY:-objcopy} -G ${t}_main "$TMP/o/$t.r.o" "$TMP/o/$t.o"
}
both() { # $1 cc, $2 common flags, $3 ld, $4 objcopy: the tools and the dispatcher -> $TMP/o/*.o
    rm -rf "$TMP/o"; mkdir -p "$TMP/o"
    local cc=$1 cf=$2; LD=$3; OBJCOPY=$4
    tool "$cc" hmiprep "$cf -Wall -Wextra -Werror $5" "$HP/hmiprep.c"
    tool "$cc" rtkbtfw "$cf" "$BT/rtk_btfw.c"
    tool "$cc" eject "$cf" "$EJ/wcp_eject.c"
    tool "$cc" racecalm "$cf -Wall -Wextra -I$TMP -I$RC" "$RC/racecalm.c" "$RC/rc_core.c"
    tool "$cc" btloop "$cf -Wall -Wextra -Werror -I$TMP -I$BL -I$RC $BLDEF" "$BL/btloop.c" "$BL/bl_core.c" "$RC/rc_core.c"
    $cc $cf -Wall -Wextra -Werror -c "$HERE/multi.c" -o "$TMP/o/multi.o"
    unset LD OBJCOPY
}

echo "=== host tests (hmiprep through a link named hmiprep in a host build of the multi-tool program; wcp-racecalm's own)"
python3 -I "$HP/test/mkfake.py" "$TMP/fake-hmi"
both gcc "-O1" ld objcopy "-DHMIPREP_TEST -DHMI_SIZE=4096 -DHMI_SHA256=\"$(sha256sum < "$TMP/fake-hmi" | cut -d' ' -f1)\""
mkdir -p "$TMP/host"
gcc -o "$TMP/host/wcp-multi" "$TMP/o/multi.o" "$TMP/o/hmiprep.o" "$TMP/o/rtkbtfw.o" "$TMP/o/eject.o" "$TMP/o/racecalm.o" "$TMP/o/btloop.o"
ln -s wcp-multi "$TMP/host/hmiprep"
HMIPREP_HOST="$TMP/host/hmiprep" HMIPREP_FAKE="$TMP/fake-hmi" bash "$HP/test/host_test.sh" > "$TMP/host.out" 2>&1 || { cat "$TMP/host.out"; fail "hmiprep's host tests failed through the multi-tool program"; }
tail -n 3 "$TMP/host.out"
grep -q '^FAIL' "$TMP/host.out" && { grep '^FAIL' "$TMP/host.out"; fail "hmiprep's host tests failed through the multi-tool program"; }
sh "$RC/test/run_tests.sh"

echo "=== ARM (static, musl)"
both "$MUSL" "-march=armv7-a -marm -Os -ffunction-sections -fdata-sections" arm-linux-gnueabi-ld arm-linux-gnueabi-objcopy "$DEFS"
$MUSL -march=armv7-a -marm -static -s -Wl,--gc-sections -o "$OUT/wcp-multi" \
    "$TMP/o/multi.o" "$TMP/o/hmiprep.o" "$TMP/o/rtkbtfw.o" "$TMP/o/eject.o" "$TMP/o/racecalm.o" "$TMP/o/btloop.o"
file "$OUT/wcp-multi" | grep -q 'ARM.*statically linked' || fail "CHECK FAILED: not a static ARM program"
grep -qa "$HSHA" "$OUT/wcp-multi" || fail "CHECK FAILED: no hmi SHA-256 in it (hmiprep)"
grep -qa "$WSHA" "$OUT/wcp-multi" || fail "CHECK FAILED: no watcher SHA-256 in it (wcp-racecalm)"
[ -z "$BSHA" ] || grep -qa "$BSHA" "$OUT/wcp-multi" || fail "CHECK FAILED: no Bluetooth program SHA-256 in it (wcp-btloop)"
for s in "usage: rtk-btfw hciN" "usage: wcp-eject" "usage: wcp-racecalm" "usage: hmiprep go" "usage: wcp-btloop"; do grep -qa "$s" "$OUT/wcp-multi" || fail "CHECK FAILED: no '$s' in it"; done
# exactly the five entry points and the dispatcher: nothing else of the tools is global (they cannot clash)
[ "$(arm-linux-gnueabi-nm -g --defined-only "$TMP/o/hmiprep.o" "$TMP/o/rtkbtfw.o" "$TMP/o/eject.o" "$TMP/o/racecalm.o" "$TMP/o/btloop.o" | grep -c ' T ')" = 5 ] || fail "CHECK FAILED: the tools' objects export more than their <tool>_main"

echo "=== each name against the tool's own build (same arguments: output and exit status)"
if printf 'int main(void){return 0;}' | $MUSL -march=armv7-a -static -x c -o "$TMP/armok" - 2>/dev/null && "$TMP/armok" 2>/dev/null; then
    mkdir -p "$TMP/run"; for n in rtk-btfw wcp-racecalm wcp-eject hmiprep wcp-btloop; do ln -s "$OUT/wcp-multi" "$TMP/run/$n"; done
    cmpn=0; cmps=0
    one() { # $1 name, $2 own build, rest: arguments
        local n=$1 own=$2; shift 2
        [ -x "$own" ] || { echo "  ($n: no own build at $own, not compared)"; cmps=$((cmps+1)); return 0; }
        mkdir -p "$TMP/own"; ln -sf "$own" "$TMP/own/$n"
        local a b ra=0 rb=0
        a=$(cd "$TMP" && timeout 20 "$TMP/run/$n" "$@" 2>&1) || ra=$?
        b=$(cd "$TMP" && timeout 20 "$TMP/own/$n" "$@" 2>&1) || rb=$?
        a=${a//$TMP\/run/D}; b=${b//$TMP\/own/D}
        [ "$a" = "$b" ] && [ "$ra" = "$rb" ] || { echo "multi: '$a' ($ra)"; echo "own:   '$b' ($rb)"; fail "CHECK FAILED: $n $* differs from its own build"; }
        cmpn=$((cmpn+1)); echo "  same: $n $* (exit $ra; $(printf '%s' "$a" | head -n 1 | cut -c1-70))"
    }
    one rtk-btfw "$OUT/rtk-btfw"
    one rtk-btfw "$OUT/rtk-btfw" hci9 /nonexistent.bin
    one wcp-eject "$OUT/wcp-eject"
    one wcp-eject "$OUT/wcp-eject" /nonexistent
    one wcp-eject "$OUT/wcp-eject" /sys/bus/usb/devices/9-9
    one wcp-racecalm "$OUT/wcp-racecalm" --bogus
    one wcp-racecalm "$OUT/wcp-racecalm" --list
    one wcp-racecalm "$OUT/wcp-racecalm" --dry
    one wcp-racecalm "$OUT/wcp-racecalm" --off /
    one hmiprep "$HPOUT/hmiprep"
    one hmiprep "$HPOUT/hmiprep" bogus
    one hmiprep "$HPOUT/hmiprep" status
    one hmiprep "$HPOUT/hmiprep" check /nonexistent /nonexistent
    one hmiprep "$HPOUT/hmiprep" version
    echo "  $cmpn call(s) the same as the tools' own builds ($cmps not compared)"
    # wcp-btloop has no own build: its name must reach it (usage, exit 2)
    rcb=0; a=$("$TMP/run/wcp-btloop" --bogus 2>&1) || rcb=$?
    [ "$rcb" = 2 ] && case $a in "usage: wcp-btloop"*) true ;; *) false ;; esac || fail "CHECK FAILED: wcp-btloop's name does not reach it ($rcb): $a"
else
    echo "  (this machine does not run ARM programs: not compared)"
fi
ls -l "$OUT/wcp-multi"; sha256sum "$OUT/wcp-multi"
echo "wcp-multi built (rtk-btfw, wcp-racecalm, wcp-eject, wcp-btloop$([ -n "$BLDEF" ] || echo ' WITHOUT its spec'), hmiprep in one program; build machine only, nothing here has run on the radio)"
