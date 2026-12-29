#!/bin/bash
# The emulator part of the boot gate (boot-gate.txt section 2), on the Mac, in the fastest safe order:
#   instance 1: install (main seed), verify-install, s3        instance 2: s11 (console only), then s8
# s8 starts once the main install has passed. One PASS/FAIL table at the end; exit 1 on any FAIL or step not run.
#
#   tests/emulator/fast/gate.sh --seed <state.tar> --s11-seed <state.tar> [options]
#     --seed <tar>      the main install's starting state (or RCD330_GATE_SEED); its nativeui-off names this patch
#     --s11-seed <tar>  the previous build's native state, for s11 (or RCD330_GATE_S11_SEED)
#     --pkg <tar>       default out/std_plus_pss-6.5inch_5614_VW_PQ_ROW_WCPFULL.tar
#     --out <dir>       a new or empty folder; default build/emu-fast/gate/<time>
#     --native          also s9, s10a-d and never-drew, split over both instances (forced; on by itself when that code
#                       changed since origin/develop: hmiprep, multi, full_after.sh, src/native, src/wcpui, the native
#                       step files, rescue.steps, seeds.sh)
#     --early           also s6b (forced; on by itself when src/boot/run.sh or early.steps changed)
#     --no-auto         no change detection: only what --native/--early ask for
#     --verdict         s8 waits for hmiprep's 60 s verdict
#     --dry-run         print the plan only (no lock, no emulator)
# Locks: the Docker lock first (/tmp/rcd330-docker.lock; already yours: RCD330_DOCKER_LOCK_HELD=1), then both emulator
# locks; all held to the end. Never waits for a lock. Works with macOS's bash 3.2.
set -u
REPO=$(cd "$(dirname "$0")/../../.." && pwd)
F=$REPO/tests/emulator/fast
E=(python3 "$REPO/emulator/emu-fast.py")
PKG=$REPO/out/std_plus_pss-6.5inch_${RCD330_EMU_FW:-5614}_VW_PQ_ROW_WCPFULL.tar
SEED=${RCD330_GATE_SEED:-}; S11=${RCD330_GATE_S11_SEED:-}; OUT=; NATIVE=; EARLY=; VERDICT=; DRY=; AUTO=1
usage() { sed -n '2,19p' "$0" | sed 's/^# \{0,1\}//'; exit 2; }
while [ $# -gt 0 ]; do
    case "$1" in
    --seed) SEED=${2:?}; shift ;;
    --s11-seed) S11=${2:?}; shift ;;
    --pkg) PKG=${2:?}; shift ;;
    --out) OUT=${2:?}; shift ;;
    --native) NATIVE=1 ;;
    --early) EARLY=1 ;;
    --no-auto) AUTO= ;;
    --verdict) VERDICT=1 ;;
    --dry-run) DRY=1 ;;
    -h|--help) usage ;;
    *) echo "gate.sh: unknown argument $1" >&2; usage ;;
    esac
    shift
done
# a newer emulator upstream: one warning here, none from each boot's run.sh
bash "$REPO/emulator/check-upstream.sh" --warn >&2 || :
export RCD330_NO_UPSTREAM_CHECK=1
die() { echo "gate.sh: $*" >&2; exit 2; }
abs() { case "$1" in /*) echo "$1" ;; *) echo "$PWD/$1" ;; esac; }
[ -n "$SEED" ] || die "no main seed: --seed <state.tar> (VW files: kept outside the repository)"
[ -n "$S11" ] || die "no s11 seed: --s11-seed <the previous build's native state.tar>"
PKG=$(abs "$PKG"); SEED=$(abs "$SEED"); S11=$(abs "$S11")
[ -n "$OUT" ] || OUT=$REPO/build/emu-fast/gate/$(date +%Y%m%d-%H%M%S)
OUT=$(abs "$OUT")
if [ -z "$DRY" ]; then
    [ -f "$PKG" ] || die "no package $PKG"
    [ -f "$SEED" ] || die "no main seed $SEED"
    [ -f "$S11" ] || die "no s11 seed $S11"
    [ ! -e "$OUT" ] || [ -z "$(ls -A "$OUT" 2>/dev/null)" ] || die "$OUT is not empty"
    mkdir -p "$OUT/seeds" || die "cannot make $OUT"
fi

# ---- the main seed's nativeui-off must name this package's hmi.patch (else the kept state has the wrong hmi)
if [ -f "$PKG" ] && [ -f "$SEED" ]; then
    psha=$(tar -xOf "$PKG" wcp/ui/hmi.patch 2>/dev/null | shasum -a 256 | cut -c1-64)
    tar -tf "$PKG" wcp/ui/hmi.patch >/dev/null 2>&1 || die "$PKG has no wcp/ui/hmi.patch (no native screen): the gate needs one"
    off=$( { tar -xOf "$SEED" pss2/wcpui/nativeui-off || tar -xOf "$SEED" ./pss2/wcpui/nativeui-off; } 2>/dev/null | head -n 1)
    [ -n "$off" ] || die "the main seed $SEED has no pss2/wcpui/nativeui-off"
    ssha=${off%% *}; ssha=${ssha#patch=}
    [ "$ssha" = "$psha" ] || die "the main seed's nativeui-off names hmi.patch ${ssha:0:16}..., this package's is ${psha:0:16}...: make a seed for this package (docs/testing.md)"
    echo "gate: main seed's nativeui-off = this package's hmi.patch (${psha:0:16}...)"
fi

# ---- --native/--early on by themselves when their code changed (against origin/develop, plus uncommitted files)
if [ -n "$AUTO" ]; then
    why_n=; why_e=; ch=
    if base=$(git -C "$REPO" merge-base HEAD origin/develop 2>/dev/null) && [ -n "$base" ] &&
       ch=$( { git -C "$REPO" diff --name-only "$base" && git -C "$REPO" ls-files --others --exclude-standard; } 2>/dev/null); then
        for f in $ch; do
            case "$f" in
            src/hmiprep/*|src/wcp-multi/*|src/boot/full_after.sh|src/native/*|src/wcpui/*|tests/emulator/fast/native*.steps|\
            tests/emulator/fast/rescue.steps|tests/emulator/fast/seeds.sh) why_n="$why_n $f" ;;
            esac
            case "$f" in src/boot/run.sh|tests/emulator/fast/early.steps) why_e="$why_e $f" ;; esac
        done
        [ -z "$why_n" ] || { [ -n "$NATIVE" ] || echo "gate: --native on by itself, changed since ${base:0:10}:$why_n" | cut -c1-300; NATIVE=1; }
        [ -z "$why_e" ] || { [ -n "$EARLY" ] || echo "gate: --early on by itself, changed since ${base:0:10}:$why_e"; EARLY=1; }
        [ -n "$why_n$why_e" ] || echo "gate: no native or early code changed since ${base:0:10} (origin/develop)"
    else
        echo "gate: no git or no origin/develop to compare with: --native and --early on"
        NATIVE=1; EARLY=1
    fi
fi

# ---- locks: Docker first, then both emulators
TAKEN=
take() {   # <lock dir> <held-by-caller variable value>
    if [ "$2" = 1 ]; then [ -d "$1" ] || die "$1 should be held by the caller but does not exist"; return 0; fi
    mkdir "$1" 2>/dev/null || die "$1 is held ($(cat "$1/owner" 2>/dev/null || echo '?')); not waiting"
    echo "gate.sh pid $$ $(date)" > "$1/owner"
    TAKEN="$1 $TAKEN"
}
LANES=
cleanup() {
    [ -z "$LANES" ] || : > "$OUT/.stop"   # no lane starts another step
    for p in $LANES; do pkill -INT -P "$p" 2>/dev/null; done   # emu-fast.py stops its QEMU on SIGINT
    for p in $LANES; do wait "$p" 2>/dev/null; done
    for l in $TAKEN; do rm -rf "$l"; done
}
if [ -z "$DRY" ]; then
    trap cleanup EXIT
    trap 'exit 130' INT TERM
    take /tmp/rcd330-docker.lock "${RCD330_DOCKER_LOCK_HELD:-0}"
    take /tmp/rcd330-emu.lock "${RCD330_EMU_LOCK_HELD:-0}"
    take /tmp/rcd330-emu2.lock "${RCD330_EMU_LOCK_HELD:-0}"
fi
export RCD330_DOCKER_LOCK_HELD=1 RCD330_EMU_LOCK_HELD=1 RCD330_EMU_PKG_HOST=1

# ---- steps
RES=$OUT/results.tsv
rec() { printf '%s\t%s\t%s\t%s\t%s\n' "$1" "$2" "$3" "$4" "$5" >> "$RES"; }
step() {   # <name> <instance> <command...>: log in $OUT/<name>.log
    local n=$1 i=$2 t0 rc st last; shift 2
    if [ -n "$DRY" ]; then echo "  i$i $n: RCD330_EMU_INSTANCE=$i $*"; return 0; fi
    [ ! -f "$OUT/.stop" ] || { rec "$n" "i$i" 'NOT RUN' 0 'gate stopped'; return 1; }
    t0=$(date +%s); echo "$(date +%H:%M:%S) i$i $n"
    RCD330_EMU_INSTANCE=$i "$@" > "$OUT/$n.log" 2>&1; rc=$?
    last=$(grep -v '^ *$' "$OUT/$n.log" | grep -v 'native cache files back' | tail -n 1 | cut -c1-110)
    if [ $rc = 0 ]; then st=PASS; else st=FAIL; fi
    rec "$n" "i$i" $st $(( $(date +%s) - t0 )) "$last"
    echo "$(date +%H:%M:%S) i$i $n $st"
    return $rc
}
notrun() { [ -n "$DRY" ] || rec "$1" "i$2" 'NOT RUN' 0 "$3"; }
run() {   # <name> <instance> <suite> [emu-fast options...]
    local n=$1 i=$2 s=$3; shift 3
    step "$n" "$i" "${E[@]}" run "$F/$s" --no-snapshot --opt pkg="$PKG" --out "$OUT/$n" "$@"
}
seeded() {   # <name> <instance> <seed kind> <suite> [emu-fast options...]
    local n=$1 i=$2 k=$3 s=$4; shift 4
    if [ -z "$DRY" ]; then
        sh "$F/seeds.sh" "$k" "$OUT/seeds/$n" > "$OUT/seeds/$n.log" 2>&1 || {
            rec "$n" "i$i" FAIL 0 "seeds.sh $k failed: $OUT/seeds/$n.log"; return 1; }
    else echo "  i$i $n: sh seeds.sh $k <out>/seeds/$n"; fi
    run "$n" "$i" "$s" --opt extra="$OUT/seeds/$n" "$@"
}

lane1() {
    trap - EXIT
    step install 1 env RCD330_EMU_SEED="$SEED" "${E[@]}" install "$PKG" --force
    rc=$?
    [ -n "$DRY" ] || echo $rc > "$OUT/.install-rc"
    if [ $rc != 0 ]; then
        why="the main install failed"
        notrun verify-install 1 "$why"; notrun s3 1 "$why"
        [ -z "$NATIVE" ] || { notrun s9 1 "$why"; notrun s10b 1 "$why"; notrun s10d 1 "$why"; }
        [ -z "$EARLY" ] || notrun s6b 1 "$why"
        return
    fi
    step verify-install 1 "${E[@]}" verify-install "$PKG"
    run s3 1 boot.steps
    if [ -n "$NATIVE" ]; then
        seeded s9 1 n38 native-crash.steps
        seeded s10b 1 n38-undobad native-undobad.steps
        seeded s10d 1 rescue rescue.steps --opt stick=update
    fi
    [ -z "$EARLY" ] || run s6b 1 early.steps
}
lane2() {
    trap - EXIT
    step s11 2 env RCD330_EMU_SEED="$S11" "${E[@]}" install "$PKG" --force --console-only --expect-native --out "$OUT/s11"
    if [ -z "$DRY" ]; then
        while [ ! -f "$OUT/.install-rc" ] && [ ! -f "$OUT/.stop" ] && kill -0 "$P1" 2>/dev/null; do sleep 2; done
        if [ "$(cat "$OUT/.install-rc" 2>/dev/null)" != 0 ]; then
            if [ -f "$OUT/.install-rc" ]; then why="the main install failed"; else why="lane 1 ended without an install result"; fi
            notrun s8 2 "$why"
            [ -z "$NATIVE" ] || { notrun s10a 2 "$why"; notrun s10c 2 "$why"; notrun never-drew 2 "$why"; }
            return
        fi
    else echo "  i2 (waits for the main install)"; fi
    if [ -n "$VERDICT" ]; then seeded s8 2 n38 native.steps --opt verdict=1; else seeded s8 2 n38 native.steps; fi
    if [ -n "$NATIVE" ]; then
        seeded s10a 2 n38-restore native-restore.steps
        seeded s10c 2 n38-killed native-killed.steps
        seeded never-drew 2 n38-nv native-restore.steps --opt case=nv
    fi
}

echo "gate: $(basename "$PKG") -> $OUT${NATIVE:+ +native}${EARLY:+ +early}${VERDICT:+ +verdict}"
if [ -n "$DRY" ]; then
    echo "lane 1:"; lane1; echo "lane 2 (beside lane 1):"; lane2; exit 0
fi
T0=$(date +%s)
lane1 & P1=$!
lane2 & P2=$!
LANES="$P1 $P2"
wait "$P1"; wait "$P2"
LANES=

# ---- table, in gate order; a step with no result counts as FAIL
TAB=$(printf '\t')
want="install s11 verify-install s3 s8"
[ -z "$NATIVE" ] || want="$want s9 s10a s10b s10c s10d never-drew"
[ -z "$EARLY" ] || want="$want s6b"
fail=0
printf '\n%-14s %-4s %-8s %5s  %s\n' step inst result secs 'last line of <out>/<step>.log'
for n in $want; do
    l=$(grep "^$n$TAB" "$RES" 2>/dev/null | tail -n 1)
    [ -n "$l" ] || l="$n$TAB-${TAB}FAIL${TAB}0${TAB}no result (the lane stopped)"
    IFS=$TAB read -r a b c d e <<EOF
$l
EOF
    printf '%-14s %-4s %-8s %5s  %s\n' "$a" "$b" "$c" "$d" "$e"
    [ "$c" = PASS ] || fail=1
done
el=$(( $(date +%s) - T0 ))
if [ $fail = 0 ]; then echo "gate: PASS in $el s ($OUT)"; else echo "gate: FAIL in $el s ($OUT)"; fi
exit $fail
