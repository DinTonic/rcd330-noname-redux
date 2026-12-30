#!/bin/bash
# Quick WCPFULL build for test iterations. Builds only WCPFULL (and the WCPTEST8 intermediate it
# is made from) from the programs already in build/out, rebuilding a program only when its sources changed, runs the
# rehearsal sections asked for, and puts the package in out/ only if the build number was raised for a new payload.
# The full build (scripts/build-all.sh) stays the reference (needed when a "refused" program below changed).
#
# On the Mac, from the repo (it starts the rcd330-build-native container itself; inside the container it runs directly):
#   scripts/quick-build.sh --check watch,archive,diag   build, rehearse those sections (~70 s in all), then out/
#   scripts/quick-build.sh --full                  build, the boot-safety rehearsal in parallel groups, then out/
#   scripts/quick-build.sh --full --all            the same with every conditional part (below)
#   scripts/quick-build.sh --check watch --no-flash --out build/quick-try    build and check only
#   scripts/quick-build.sh --status                which programs are up to date, then stop
# Options:
#   --check <sections>  rehearsal sections (tests/rehearse.sh, header: install lines boot watch archive diag
#                       realbin limits normal verify safestart early wphones package full space report; groups run, wcpfull);
#                       a named section runs whole
#   --full              the whole rehearsal: only the boot-safety checks (the radio still boots after a knob restart,
#                       with no hang and no boot loop; features are tested by hand on the radio); required before
#                       every build that goes to the radio
#   --all               with --full: the conditional parts too, changed or not (RALL=1 does the same)
#   --no-flash          nothing goes to build/packages or out/ (config/version is put back as it was whenever
#                       nothing goes to out/)
#   --out <dir>         staging folder (default build/quick; in the build volume)
#   --adopt <names|all> record the programs' current sources as matching their current outputs (only when you know
#                       they do, e.g. right after scripts/build-all.sh ran that stage); names below
#   --status            show the programs' state and stop
# Programs (sources -> output in build/out; "rebuilt" = this script rebuilds it, "refused" = run the full stage):
#   wcpd      src/wcpd/ (not codec/, target/)            -> wcpd-audio               rebuilt (build-all.sh wcpd_audio)
#   codec     src/wcpd/codec/                              -> build/codecs/arm/lib/libwcpcodec.a   refused (codecs wcpd_audio)
#   vmf       src/wcp-vmf/, glibc213_compat.c            -> wcp-vmf                  rebuilt (build-all.sh radioparts)
#   plugin    src/plugin/ (not test/)                    -> plugin/wcpdev.so, wcpbind, wcpcm.so   rebuilt (radioparts)
#   userland  config/busybox*.config, src/wcp-eject, src/rtk-btfw
#                                                      -> busybox, wcp-eject, rtk-btfw   refused (userland)
#   hostapd   config/hostapd.config, hostapd-country-wait.patch -> hostapd    rebuilt (build-all.sh hostapd)
#   kernel    kernel/ (config-modules, patches, tools) -> modules/*.ko             refused (radio kernel driver)
#   racecalm  src/wcp-racecalm/                      -> wcp-racecalm             rebuilt (build-all.sh racecalm)
#   (no screen add-on: wcpui/ holds only the headers the native link shares)
#   hmiprep   src/hmiprep/ (native screen 0a) + src/native/locator, /hmi-link (the link's sources), src/wcpui/ (or a ready-made
#             /re-native/hmi.patch) -> build/hmiprep/hmiprep + hmi.patch                 rebuilt (build-all.sh hmiprep)
#   multi     src/wcp-multi, hmiprep/, src/rtk-btfw, src/wcp-eject, src/wcp-racecalm, src/wcp-btloop -> wcp-multi (the tools in
#             one program, shipped as ui/hmiprep)                                     rebuilt (build-all.sh multi; after hmiprep)
# The state is kept in build/quick-stamps.txt: per program a hash of its sources and of its outputs. A program without
# a line there counts as up to date only if no source file is newer than its outputs (then its line is written).
# Markdown files are not counted as sources.
#
# Rehearsal: the start-path sections run under the radio's BusyBox (RSHELL) only; realbin, package and space under
# the plain shell. Conditional parts run only when their code changed since the last passing rehearsal that ran them
# (build/rehearse-stamps.txt; no stamp or code not found = run; a changed tests/rehearse.sh runs all of them):
#   net    safestart's race poller, safety net, e33, fa3/fa4   src/boot/run.sh and boot.sh (whole)
#   flash  wphones' flash job                                   hmiprep, multi, the built after-script, the shipped hmi.patch
#   early  the early section                                    src/boot/run.sh and boot.sh (whole)
# Force one with RNET=1, RFLASH=1 or REARLY=1; all with --all or RALL=1.
#
# Gate for out/ (the config/version payload logic of scripts/package_full.py): build_full.py records the payload first
# built under a build number and warns when a later build differs. This script refuses out/ on that warning (raise
# the number with scripts/bump-build.sh first), and also when out/ holds a WCPFULL with the same number but other bytes.
# out/ also needs a rehearsal (--check or --full) with no FAIL. The WCPFULL it replaces is kept in build/packages/old/
# (the volume's). On success WCPFULL + WCPTEST8 also go to build/packages: the volume's and the Mac's own copy.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
if [ "$ROOT" != /work ]; then   # on the Mac: the same command inside the build container
    # (the Mac's own build/packages, which the native emulator kit's "emu.sh state" reads, is mounted as /mac-packages)
    mkdir -p "$ROOT/build/packages"
    # Native arm64 image and its own volume (docker/build-native.Dockerfile; no Rosetta; outputs compared with the amd64 build:
    # same but for build dates and Rust's host hash). The amd64 set: IMG=rcd330-build VOL=rcd330-build.
    IMG=${IMG:-rcd330-build-native}; VOL=${VOL:-rcd330-native-build}
    # the commit for the build details on the Software update page (opt/wcp/build-info), read here on the Mac
    WCP_COMMIT=${WCP_COMMIT:-$(sh "$ROOT/scripts/commit-id.sh")}
    # WCP_RE: the private build/re of another checkout (a work tree under build/ has none of its own)
    RE=${WCP_RE:-$ROOT/build/re}
    REPH=()
    # the native screen's patch (private: link + App-Connect tables, made in build/re/native-hmi), mounted at
    # /re-native; src/hmiprep/build.sh checks it against VW's hmi and ships it as hmi.patch (build.py refuses without it)
    # Without it the package keeps VW's own screen (scripts/package.py prints why); with it a build that lost the patch
    # stops (WCP_NATIVE_REQUIRED=1), so a maintainer build never drops the native screen unnoticed.
    # The locator (src/native/locator/make-patch) makes the patch from your own hmi when the native link's sources are
    # there (HMI_LINK_SRC, default src/native/link; mounted at /hmi-link); it then wins
    # over a ready-made patch.
    NATREQ=
    LINKSRC=${HMI_LINK_SRC:-$ROOT/src/native/link}
    if [ -x "$ROOT/src/native/locator/make-patch" ] && [ -f "$LINKSRC/core.c" ]; then
        REPH+=(-v "$LINKSRC":/hmi-link:ro -e HMI_LINK_SRC=/hmi-link); NATREQ=1
    elif [ -f "$RE/native-hmi/ship/hmi.patch" ]; then
        REPH+=(-v "$RE/native-hmi/ship":/re-native:ro); NATREQ=1
    fi
    # the Docker lock, taken here unless the caller holds it (RCD330_DOCKER_LOCK_HELD=1, the lock folder
    # must exist); never waited for: busy = stop with the holder's name, run again later. Released when the build ends.
    DLK=/tmp/rcd330-docker.lock
    if [ "${RCD330_DOCKER_LOCK_HELD:-}" = 1 ]; then
        [ -d "$DLK" ] || { echo "quick-build: RCD330_DOCKER_LOCK_HELD=1 but $DLK does not exist: take it first" >&2; exit 3; }
    elif mkdir "$DLK" 2>/dev/null; then
        echo "quick-build.sh pid $$ ($*) $(date)" > "$DLK/owner"; trap 'rm -rf "$DLK"' EXIT
    else
        echo "quick-build: Docker is busy ($(cat "$DLK/owner" 2>/dev/null)); not waiting, run it again later" >&2; exit 3
    fi
    # the update file, found as ./build.sh finds it: FW=/path/on/this/machine, else firmware/$FIRMWARE_FILE or
    # firmware/*/$FIRMWARE_FILE, else ~/rcd330/$FIRMWARE_FILE; its folder is mounted at /fw and FW passed as its path
    # in the container
    if [ -n "${FW:-}" ]; then FWH=$FW
    else
        FWF=$(sed -n 's/^FIRMWARE_FILE=//p' "$ROOT/config/pins.env")
        FWH=
        for f in "$ROOT"/firmware/"$FWF" "$ROOT"/firmware/*/"$FWF" "$HOME"/rcd330/"$FWF"; do [ -f "$f" ] && { FWH=$f; break; }; done
    fi
    [ -n "$FWH" ] && [ -f "$FWH" ] || { echo "quick-build: no 5624 update: put it in firmware/ or set FW=/path/to/update.tar" >&2; exit 1; }
    FWD=$(cd "$(dirname "$FWH")" && pwd); FW=/fw/$(basename "$FWH")
    docker run --rm --tmpfs /small:size=80m,exec -v "$ROOT":/work -v "$VOL":/work/build -v "$FWD":/fw:ro ${REPH[@]+"${REPH[@]}"} \
        -v "$ROOT/build/packages":/mac-packages -e FW="$FW" -e RDEBUG="${RDEBUG:-}" -e RSERIAL="${RSERIAL:-}" \
        -e RALL="${RALL:-}" -e RNET="${RNET:-}" -e RFLASH="${RFLASH:-}" -e REARLY="${REARLY:-}" \
        -e WCP_REUSE="${WCP_REUSE:-}" -e WCP_CODECS_FORCE="${WCP_CODECS_FORCE:-}" -e WCP_CARGO_TEST="${WCP_CARGO_TEST:-}" \
        -e WCP_COMMIT="$WCP_COMMIT" -e WCP_BUILD_DATE="${WCP_BUILD_DATE:-}" -e WCP_NATIVE_REQUIRED="${WCP_NATIVE_REQUIRED:-$NATREQ}" \
        -w /work "$IMG" bash scripts/quick-build.sh "$@"
    exit $?
fi
cd /work
T0=$(date +%s)
CHECK=; FULL=; FLASH=1; STG=build/quick; ADOPT=; STATUS=; RALL=${RALL:-}
while [ $# -gt 0 ]; do
    case "$1" in
    --check) CHECK=${2:?--check needs sections}; shift ;;
    --full) FULL=1 ;;
    --all) RALL=1 ;;
    --no-flash) FLASH= ;;
    --out) STG=${2:?--out needs a folder}; shift ;;
    --adopt) ADOPT=${2:?--adopt needs names or all}; shift ;;
    --status) STATUS=1 ;;
    -h|--help) sed -n '2,/^set -euo/p' "$0" | sed '$d'; exit 0 ;;
    *) echo "unknown option $1 (--help)" >&2; exit 2 ;;
    esac
    shift
done
[ -z "$CHECK" ] || [ -z "$FULL" ] || { echo "--check or --full, not both" >&2; exit 2; }
STG=$(realpath -m "$STG")   # the staging folder's *.tar are deleted first: never one of these places
case "$STG/" in /work/out/*|/work/build/packages/*|/mac-packages/*|/fw/*|/work/|/work/build/|/) echo "--out: not $STG" >&2; exit 2 ;; esac
FW=${FW:-$(ls /fw/*5624*.tar /fw/*/*5624*.tar 2>/dev/null | head -n1 || true)}
[ -f "$FW" ] || { echo "no 5624 update file (firmware/, FW=... or ~/rcd330)" >&2; exit 1; }
export FW
# the update's software (CUSTM_PQ: 5624) names the packages; package_full.py checks the file's pin
V=$(tar -xOf "$FW" opt/stdplus.ini | sed -n 's/^CUSTM_PQ=\([0-9]*\).*/\1/p' | head -n 1)
[ "$V" = 5624 ] || { echo "quick-build: $FW: not a 5624 update (CUSTM_PQ '$V'; 5614 is no longer a build base)" >&2; exit 1; }
NAME=std_plus_pss-6.5inch_${V}_VW_PQ_ROW_WCPFULL.tar
N8=std_plus_pss-6.5inch_${V}_VW_PQ_ROW_WCPTEST8.tar
O=build/out
STAMPS=build/quick-stamps.txt
el() { echo "$(( $(date +%s) - T0 )) s"; }
say() { echo "quick-build: $*"; }

# ---- the programs: name | sources | outputs | how to bring it up to date
comp_src() {
    case "$1" in
    wcpd) echo src/wcpd ;; codec) echo src/wcpd/codec ;; vmf) echo src/wcp-vmf tests/emulator/glibc213_compat.c ;;
    plugin) echo src/plugin ;; userland) echo config/busybox.config config/busybox-full-emulator.config config/pins.env src/wcp-eject src/rtk-btfw ;;
    hostapd) echo config/hostapd.config config/hostapd-country-wait.patch config/pins.env ;;
    kernel) echo kernel/config-modules kernel/patches tools/symvers kernel/linux-commit.txt kernel/rtl8821cu-commit.txt ;;
    racecalm) echo src/wcp-racecalm ;;
    hmiprep) echo src/hmiprep /re-native/hmi.patch src/native/locator src/native/link src/wcpui ;;
    multi) echo src/wcp-multi src/hmiprep/hmiprep.c src/hmiprep/sha256.h src/rtk-btfw src/wcp-eject src/wcp-racecalm src/wcp-btloop ;;
    esac
}
comp_out() {
    case "$1" in
    wcpd) echo $O/wcpd-audio ;; codec) echo build/codecs/arm/lib/libwcpcodec.a ;; vmf) echo $O/wcp-vmf ;;
    plugin) echo $O/plugin/wcpdev.so $O/plugin/wcpbind $O/plugin/wcpcm.so ;;
    userland) echo $O/busybox $O/wcp-eject $O/rtk-btfw build/busybox-full-emulator/busybox ;;
    hostapd) echo $O/hostapd ;;
    kernel) echo $O/modules/*.ko ;;
    racecalm) echo $O/wcp-racecalm ;;
    hmiprep) echo build/hmiprep/hmiprep build/hmiprep/hmi.patch ;;
    multi) echo $O/wcp-multi ;;
    esac
}
comp_fix() {
    case "$1" in
    wcpd) echo "rebuild wcpd_audio" ;; vmf|plugin) echo "rebuild radioparts" ;;
    codec) echo "refuse codecs wcpd_audio" ;; userland) echo "refuse userland" ;; hostapd) echo "rebuild hostapd" ;;
    kernel) echo "refuse radio kernel driver" ;;
    racecalm) echo "rebuild racecalm" ;;
    hmiprep) echo "rebuild hmiprep" ;;
    multi) echo "rebuild multi" ;;
    esac
}
COMPS="wcpd codec vmf plugin userland hostapd kernel racecalm hmiprep multi"
srcfiles() { # the program's source files, sorted (no target/, no test/ of the plug-in, no codec/ for wcpd, no .md)
    local excl=; [ "$1" = wcpd ] && excl=src/wcpd/codec
    { find $(comp_src "$1") -type f ! -path '*/target/*' ! -path 'src/plugin/test/*' ! -name '*.md' ! -name '.DS_Store' \
        ! -path '*/__pycache__/*' 2>/dev/null || true; } | { if [ -n "$excl" ]; then grep -v "^$excl/" || true; else cat; fi; } | LC_ALL=C sort
}
# the update's files a program reads at build time count as its sources (outputs for one update are never reused for
# another): hmiprep and multi bake opt/hmi's size and SHA-256, racecalm race_daemon's words, plugin and vmf link the libraries
fwmembers() {
    case "$1" in
    hmiprep) echo opt/hmi ;; multi) echo opt/hmi opt/bt usr/bin/race_daemon ;; racecalm) echo usr/bin/race_daemon ;;
    plugin) echo "lib/*.so* usr/lib/*.so* opt/lib/*.so* opt/connect_mgr" ;; vmf) echo "lib/*.so* opt/lib/libvmf_client.so" ;;
    esac
}
FWIDS=" "
for c in hmiprep multi racecalm plugin vmf; do   # (once per run: read in the subshells below)
    FWIDS="$FWIDS$c=$(set -f; { tar -xOf "$FW" --wildcards $(fwmembers $c) 2>/dev/null || true; } | sha256sum | cut -c1-64) "
done
fwid() { # "fw <sha256 of the members' contents>" for a program that reads the update
    case "$FWIDS" in *" $1="*) local v=${FWIDS#*" $1="}; echo "fw ${v%% *}" ;; esac
}
srchash() { { srcfiles "$1" | while IFS= read -r f; do printf '%s  %s\n' "$(sha256sum < "$f" | cut -c1-64)" "$f"; done; fwid "$1"; } | sha256sum | cut -c1-64; }
# hmiprep's hmi.patch is optional (no patch = a build with VW's own screen): its absence is part of the hash
optout() { [ "$1" = hmiprep ] && [ "$2" = build/hmiprep/hmi.patch ]; }
outhash() { local f h=; for f in $(comp_out "$1"); do [ -f "$f" ] || optout "$1" "$f" || { echo missing; return; }; done
            for f in $(comp_out "$1"); do if [ -f "$f" ]; then h="$h$(sha256sum "$f")
"; else h="${h}absent  $f
"; fi; done
            printf '%s' "$h" | sha256sum | cut -c1-64; }
stampof() { [ -f $STAMPS ] && awk -v n="$1" '$1==n {print $2, $3}' $STAMPS || true; }
record() { local s o; s=$(srchash "$1"); o=$(outhash "$1"); touch $STAMPS
           awk -v n="$1" '$1!=n' $STAMPS > $STAMPS.new; echo "$1 $s $o $(date -u +%Y-%m-%dT%H:%MZ)" >> $STAMPS.new; mv $STAMPS.new $STAMPS; }
# state of one program: ok | adopt (no line yet, nothing newer: line written) | stale:<reason>
state() {
    local c=$1 st s o newer f
    o=$(outhash "$c"); [ "$o" != missing ] || { echo "stale:output missing ($(comp_out "$c"))"; return; }
    st=$(stampof "$c")
    if [ -z "$st" ]; then
        newer=
        for f in $(comp_out "$c"); do [ -f "$f" ] || continue; newer="$newer$(srcfiles "$c" | while IFS= read -r s; do if [ "$s" -nt "$f" ]; then echo " $s"; fi; done)"; done
        if [ -z "$newer" ]; then record "$c"; echo adopt; else echo "stale:no stamp yet and newer than the output:$(echo $newer | tr ' ' '\n' | sort -u | head -n 5 | tr '\n' ' ')"; fi
        return
    fi
    s=$(srchash "$c")
    [ "$s" = "${st%% *}" ] || { echo "stale:sources changed since the stamp"; return; }
    [ "$o" = "${st##* }" ] || { echo "stale:output changed since the stamp (rebuilt by hand? --adopt $c if it is right)"; return; }
    echo ok
}
if [ -n "$ADOPT" ]; then
    for c in $( [ "$ADOPT" = all ] && echo $COMPS || echo "$ADOPT" | tr ',' ' '); do
        case " $COMPS " in *" $c "*) ;; *) echo "--adopt: unknown program $c ($COMPS)" >&2; exit 2 ;; esac
        [ "$(outhash "$c")" != missing ] || { echo "--adopt $c: its output is missing" >&2; exit 1; }
        record "$c"; say "adopted $c (its current sources recorded as matching build/out)"
    done
fi
say "programs:"
REBUILD=; REFUSE=
for c in $COMPS; do
    st=$(state "$c"); fix=$(comp_fix "$c")
    case "$st" in
    ok) echo "  $c: up to date (reused)" ;;
    adopt) echo "  $c: up to date (no stamp yet; no source newer than the output: stamp written)" ;;
    stale:*) echo "  $c: ${st#stale:} -> ${fix%% *} ${fix#* }"
             case "$fix" in rebuild*) case " $REBUILD " in *" ${fix#rebuild }:"*) ;; *) REBUILD="$REBUILD ${fix#rebuild }:$c" ;; esac ;;
                            *) REFUSE="$REFUSE $c(scripts/build-all.sh ${fix#refuse })" ;; esac ;;
    esac
done
[ -z "$STATUS" ] || exit 0
[ -z "$REFUSE" ] || { echo "quick-build: REFUSED: these need a full stage first (expensive, not done here):$REFUSE" >&2
                      echo "  run it in the container (FW=/fw/<5624 update>.tar scripts/build-all.sh <stage>), then --adopt <name>" >&2; exit 1; }
for r in $REBUILD; do
    stage=${r%%:*}
    say "rebuilding: build-all.sh $stage ($(el))"
    scripts/build-all.sh "$stage"
    case "$stage" in wcpd_audio) record wcpd ;; hostapd) record hostapd ;; radioparts) record vmf; record plugin ;; racecalm) record racecalm ;; hmiprep) record hmiprep ;; multi) record multi ;; esac
done
# the locator lint on EVERY build: make-patch runs it when the native part is rebuilt; when it is reused, a number from
# VW's file could have come into any other file of the repository since, so it runs here (your hmi, read from $FW)
if [ -f build/hmiprep/hmi.patch ] && [ -f src/native/locator/lint.py ] && [ -z "$(echo " $REBUILD " | grep ' hmiprep:')" ]; then
    LT=$(mktemp -d /tmp/qb-lint.XXXXXX)
    tar -xf "$FW" -C "$LT" opt/hmi || { rm -rf "$LT"; echo "quick-build: no opt/hmi in $FW for the locator lint" >&2; exit 1; }
    if ! python3 -I -B src/native/locator/lint.py "$LT/opt/hmi" /work > "$LT/lint.out" 2>&1; then
        cat "$LT/lint.out" >&2; rm -rf "$LT"
        echo "quick-build: STOPPED: lint.py found a value that comes from VW's file in the repository (list above): take it out; no native patch is built or shipped from this tree" >&2
        exit 1
    fi
    say "locator lint: $(tail -n 1 "$LT/lint.out")"; rm -rf "$LT"
fi

# ---- the packages, in the staging folder
# build_full.py records the payload in config/version at the first build under a new version. That record is kept
# only when this build goes to out/: on every other exit the file is put back as it was (a failed or trial build
# must not take the number, or the fixed build would be refused as "payload differs").
mkdir -p "$STG"; rm -f "$STG"/std_plus_pss-6.5inch_*.tar "$STG"/build_full.out "$STG"/rehearse.log
cp config/version "$STG/version.before"
PROMOTED=
keepbuild() {
    [ -n "$PROMOTED" ] || cmp -s config/version "$STG/version.before" || {
        cp "$STG/version.before" config/version; say "config/version put back as it was (nothing went to out/)"; }
}
trap keepbuild EXIT
say "building WCPTEST8 (intermediate) + WCPFULL in $STG ($(el))"
python3 -I scripts/package.py "$FW" $O "$STG" > "$STG/build.out" 2>&1 || { cat "$STG/build.out"; exit 1; }
{ grep '^native screen: ' "$STG/build.out" || true; } | sed 's/^/  /'
set +e; python3 -I scripts/package_full.py "$FW" "$STG/$N8" "$STG" > "$STG/build_full.out" 2>&1; brc=$?; set -e
{ grep -v '^!!!!' "$STG/build_full.out" || true; } | sed 's/^/  /'
[ "$brc" = 0 ] || { say "build_full.py failed (status $brc)"; exit 1; }
BN=$(sed -n 1p config/version)
SHA=$(sha256sum "$STG/$NAME" | cut -c1-64)
if grep -q "^WARNING: the payload differs" "$STG/build_full.out"; then GATE=bump
elif grep -qF "version $BN: payload " "$STG/build_full.out"; then GATE=new
elif grep -qF "version $BN (same payload as first built)" "$STG/build_full.out"; then GATE=same
else GATE=unknown; fi
say "WCPFULL $SHA  version $BN (System information: $V; Software update page $BN); payload vs config/version: $(case $GATE in bump) echo "DIFFERS from the one first built as $BN: run scripts/bump-build.sh before this goes to the car" ;; new) echo "new number, payload recorded" ;; same) echo "the same payload as first built as $BN" ;; *) echo "not understood" ;; esac) ($(el))"

# ---- the version gate for out/, before the rehearsal (a forgotten bump should not cost a rehearsal)
F=out/$NAME; FSHA=; FBN=
if [ -n "$FLASH" ]; then
    case "$GATE" in
    new|same) ;;
    bump) say "NOT for out/: the payload differs from the one first built as $BN; run scripts/bump-build.sh, then build again"; exit 1 ;;
    *) say "NOT for out/: build_full.py's version line not understood (see $STG/build_full.out)"; exit 1 ;;
    esac
    if [ -f "$F" ]; then
        FSHA=$(sha256sum "$F" | cut -c1-64)
        if [ "$FSHA" = "$SHA" ]; then say "out/ already holds this WCPFULL ($SHA): nothing to copy, no rehearsal ($(el))"; exit 0; fi
        FBN=$(tar -xOf "$F" script/after_app_update.sh 2>/dev/null | sed -n 's/^BUILD=//p' | head -n 1)
        [ "$FBN" != "$BN" ] || { say "NOT for out/: it holds another WCPFULL with the same version $BN ($FSHA); run scripts/bump-build.sh"; exit 1; }
    fi
fi

# ---- rehearsal (tests/rehearse.sh, on the staging folder's packages)
# conditional parts (see the top): a hash of their code, compared with the last passing run that ran them
RSTAMPS=build/rehearse-stamps.txt
# net and early: the whole start scripts (their helpers are shared); flash: hmiprep, multi, the built after-script
# (full_after.sh with what package_full.py puts in, build numbers and hashes left out) and the shipped hmi.patch
AFTERVAR='^(BUILD|PAYLOAD_KB|UI_OLD_KB|UI_NEW_RAW_B|BB_SHA|P_MAN_SHA|P_MAN_LINES|MAN_SHA)='
parthash() { # none = its code was not found (run it)
    local t= a
    case "$1" in
    net|early) [ -f src/boot/run.sh ] && [ -f src/boot/boot.sh ] && t=$(cat src/boot/run.sh src/boot/boot.sh | sha256sum) ;;
    flash) if a=$(tar -xOf "$STG/$NAME" script/after_app_update.sh 2>/dev/null) && [ -n "$a" ]; then
               t="$(srchash hmiprep) $(srchash multi) $(printf '%s\n' "$a" | sed -E "s/$AFTERVAR.*/\\1=-/" | sha256sum)
$( { tar -xOf "$STG/$NAME" wcp/ui/hmi.patch 2>/dev/null || true; } | sha256sum)"
           fi ;;
    esac
    if [ -n "$t" ]; then { printf '%s\n' "$t"; cat tests/rehearse.sh; } | sha256sum | cut -c1-64; else echo none; fi
}
partstamp() { [ -f $RSTAMPS ] && awk -v n="$1" '$1==n {print $2}' $RSTAMPS || true; }
partrec() { touch $RSTAMPS; awk -v n="$1" '$1!=n' $RSTAMPS > $RSTAMPS.new; echo "$1 $2 $(date -u +%Y-%m-%dT%H:%MZ)" >> $RSTAMPS.new; mv $RSTAMPS.new $RSTAMPS; }
RH=none
if [ -n "$FULL$CHECK" ]; then
    # Groups in parallel, each its own rehearse.sh run. The start-path sections under the radio's BusyBox (RSHELL) only.
    # Every section of rehearse.sh's SECTIONS is covered (a new one runs alone, under RSHELL) but a skipped early.
    # RSERIAL=1: one single run (no RSHELL, every part).
    R0=$(date +%s)
    ALLSEC=$(sed -n 's/^SECTIONS="\(.*\)"$/\1/p' tests/rehearse.sh)
    RSH=build/bb120/src/busybox-1.20.2/busybox
    PLAINSEC=" realbin package space "   # the only sections under the plain shell
    # the sections this run covers (groups expanded as rehearse.sh does)
    SEL=
    for x in $( [ -n "$FULL" ] && echo "$ALLSEC" || echo "${CHECK//,/ }"); do
        case "$x" in run) SEL="$SEL watch archive diag realbin normal verify safestart early" ;; wcpfull) SEL="$SEL install full space report" ;;
        all) SEL="$SEL $ALLSEC" ;; *) SEL="$SEL $x" ;; esac
    done
    insel() { case " $SEL " in *" $1 "*) return 0 ;; esac; return 1; }
    PWHY=; ON_net=0; ON_flash=0; ON_early=0
    for p in net flash early; do
        h=$(parthash $p); eval "PH_$p=\$h"
        case $p in net) f=${RNET:-} ;; flash) f=${RFLASH:-} ;; *) f=${REARLY:-} ;; esac
        if [ "$RALL" = 1 ]; then on=1; why="--all"
        elif [ -n "${RSERIAL:-}" ]; then on=1; why="RSERIAL"
        elif [ -n "$CHECK" ]; then on=1; why="--check: whole sections"
        elif [ "$f" = 1 ]; then on=1; why="forced"
        elif [ "$h" = none ]; then on=1; why="code not found"
        elif [ -z "$(partstamp $p)" ]; then on=1; why="no stamp"
        elif [ "$h" != "$(partstamp $p)" ]; then on=1; why="changed"
        else on=0; why="unchanged"; fi
        eval "ON_$p=$on"; PWHY="$PWHY $p=$( [ $on = 1 ] && echo on || echo off) ($why)"
    done
    [ -n "$CHECK" ] || [ "$ON_early" = 1 ] || SEL=$(echo " $SEL " | sed 's/ early / /g')
    say "rehearsal: ${CHECK:+sections $CHECK}${FULL:+full}, $( [ -n "${RSERIAL:-}" ] && echo "one run" || echo "groups in parallel"); parts:$PWHY ($(el))"
    GN=(); GS=(); GR=(); RSHMISS=
    addg() { GN+=("$1"); GS+=("$2"); GR+=("$3"); }
    if [ -n "${RSERIAL:-}" ]; then
        addg all "${CHECK//,/ }" ""
    else
        if [ -x "$RSH" ]; then RS=1; else RS=; fi
        addr() { addg "${RS:+rshell-}${2%% *}" "$2" "$RS"; [ -n "$RS" ] || RSHMISS=1; }   # a start-path group (no RSHELL: plain, and fails)
        if [ -n "$FULL" ]; then
            # the longest first
            RG=("safestart" "normal" "wphones" "verify" "install lines boot" "watch archive diag limits" "full report")
            [ "$ON_early" != 1 ] || RG+=("early")
            listed=" ${RG[*]} $PLAINSEC early "
            for x in $ALLSEC; do case "$listed" in *" $x "*) ;; *) RG+=("$x") ;; esac; done
            for g in "${RG[@]}"; do addr - "$g"; done
            addg realbin "realbin package space" ""
        else
            done_=" "
            for x in $SEL; do   # (groups expanded: each section once)
                case "$done_" in *" $x "*) continue ;; esac; done_="$done_$x "
                case "$PLAINSEC" in *" $x "*) addg "$x" "$x" "" ;; *) addr - "$x" ;; esac
            done
        fi
    fi
    set +e
    rm -f "$STG"/rehearse.*.log "$STG"/rehearse.*.rc
    for i in "${!GN[@]}"; do
        ( if [ -n "${GR[$i]}" ]; then export RSHELL=$RSH; fi
          export RNET=$ON_net RFLASH=$ON_flash
          if [ -n "${RSERIAL:-}" ] && [ -n "$FULL" ]; then unset RONLY; PKG="$STG" sh tests/rehearse.sh
          else PKG="$STG" RONLY="${GS[$i]}" sh tests/rehearse.sh; fi > "$STG/rehearse.${GN[$i]}.log" 2>&1
          echo $? > "$STG/rehearse.${GN[$i]}.rc" ) &
    done
    wait
    set -e
    : > "$STG/rehearse.log"; RH=pass; times=
    for i in "${!GN[@]}"; do
        n=${GN[$i]}; rc=$(cat "$STG/rehearse.$n.rc" 2>/dev/null || echo none)
        { echo "######## group $n: sections ${GS[$i]}${GR[$i]:+ (BusyBox 1.20.2)}, exit $rc"; cat "$STG/rehearse.$n.log"; } >> "$STG/rehearse.log"
        [ "$rc" = 0 ] || RH=fail
        grep -q '^PARTIAL REHEARSAL\|^ALL REHEARSAL CHECKS PASSED$' "$STG/rehearse.$n.log" || RH=fail   # it ran to the end
        times="$times  section times $n:$(sed -n 's/^section times://p' "$STG/rehearse.$n.log" | tr -d '\n')
"
    done
    nf=$(grep -c '^FAIL' "$STG/rehearse.log" || true); np=$(grep -c '^PASS' "$STG/rehearse.log" || true)
    [ "$nf" = 0 ] || RH=fail
    # the start path must also pass under the radio's own shell: no BusyBox 1.20.2 = not passed
    if [ -n "$RSHMISS" ]; then RH=fail; say "rehearsal: no $RSH (BusyBox 1.20.2, the radio's shell; scripts/build-all.sh bb120 builds it): the RSHELL runs are missing, so not passed"; fi
    { grep '^FAIL\|^######## group' "$STG/rehearse.log" | grep -v ', exit 0$' || true; } | sed 's/^/  /'
    printf '%s' "$times"
    if [ -n "$FULL" ] && [ "$RH" = pass ]; then { sha256sum "$STG"/*.tar; echo "ALL REHEARSAL CHECKS PASSED"; } >> "$STG/rehearse.log"; fi
    # stamps only for parts that passed under RSHELL (the flash job only with a native screen in the package)
    if [ "$RH" = pass ] && [ -z "${RSERIAL:-}" ]; then
        [ "$ON_net" != 1 ] || [ "$PH_net" = none ] || ! insel safestart || partrec net "$PH_net"
        [ "$ON_early" != 1 ] || [ "$PH_early" = none ] || ! insel early || partrec early "$PH_early"
        if [ "$ON_flash" = 1 ] && [ "$PH_flash" != none ] && insel wphones && tar -tf "$STG/$NAME" > "$STG/members.txt" 2>/dev/null \
           && grep -qx wcp/ui/hmi.patch "$STG/members.txt"; then partrec flash "$PH_flash"; fi
    fi
    say "rehearsal: $RH ($np PASS, $nf FAIL, ${#GN[@]} runs, $(( $(date +%s) - R0 )) s; log $STG/rehearse.log)"
fi

# ---- out/
if [ -z "$FLASH" ]; then
    say "--no-flash: nothing copied; the package is $STG/$NAME ($(el) in all)"; exit 0
fi
[ "$RH" = pass ] || { say "NOT copied to out/: needs a rehearsal with no FAIL (--check <sections> or --full)"; exit 1; }
if [ -n "$FSHA" ]; then
    mkdir -p build/packages/old
    K=build/packages/old/WCPFULL-${FBN:-unknown}-${FSHA:0:8}-was-in-flash.tar
    [ -f "$K" ] || { cp "$F" "$K"; say "the WCPFULL that was in out/ (${FBN:-?}, ${FSHA:0:16}...) kept as $K"; }
fi
cp "$STG/$NAME" "$STG/$N8" build/packages/
[ ! -d /mac-packages ] || cp "$STG/$NAME" "$STG/$N8" /mac-packages/   # the Mac's build/packages (native emulator kit)
cp "$STG/$NAME" out/
touch out/SHA256SUMS; grep -v "  $NAME\$" out/SHA256SUMS > out/SHA256SUMS.new || true
(cd out && sha256sum "$NAME") >> out/SHA256SUMS.new; mv out/SHA256SUMS.new out/SHA256SUMS
PROMOTED=1
say "out/$NAME = $BN, sha256 $SHA (SHA256SUMS updated; WCPFULL + WCPTEST8 also in build/packages, the volume's and the Mac's) ($(el) in all)"
