#!/bin/sh
# Build-machine rehearsal of WCPFULL, the only install package (no radio,
# no emulator). The wireless install steps are run as WCPFULL's own after_app_update.sh, with a stand-in for the radio's
# after-script that ends with status 0 (the WCPFULL section below also runs the real one). WCPTEST8 is only the build
# intermediate WCPFULL takes opt/wcp and the steps from; it is checked only as that. Run inside the build
# container; the scripts run under the package-era busybox sh (ARM, via the container's ARM user-mode emulation):
#
#   docker run --rm --tmpfs /small:size=80m,exec -v "$PWD":/work -v rcd330-native-build:/work/build -v ~/rcd330:/fw:ro \
#       -w /work rcd330-build-native sh tests/rehearse.sh
#
# The --tmpfs gives a small real file system for the "too little room" checks of WCPFULL (without it they FAIL).
# WCPFULL's after-script takes our files from the package on the USB stick (/sysupdate/mntPoint/<package>, as the
# updater mounts it); here the stick is a folder in each test root holding a link to a small stand-in package with
# WCPFULL's wcp/ members only (all the script takes from it), or to WCPFULL itself.
#
# Uses the launch.sh and stdplus.ini from your update file as the radio's files (never written to the repo).
# Prints PASS/FAIL lines and the package listing and checksums.
#
# Boot safety only: the radio must still boot after a knob restart, with no hang and no boot loop; everything else is
# tested by hand. The sections below check the
# install through the radio's updater, our launch.sh lines, boot.sh, the watcher and the start path (normal mode and
# the card switches that change it), the stock fallbacks and the space check. Wireless sessions, audio, logs, the
# screens' looks, settings, speed and reconnect are tested by hand in the car; they have no checks here.
#
# Quick mode: RONLY="<section> ..." (spaces or commas) runs only those sections, plus the setup they need from the
# sections before them (never their checks). Without RONLY everything runs, as always. A partial run never prints
# "ALL REHEARSAL CHECKS PASSED": it prints the sections it ran and its own tally, and exits 1 on a FAIL.
#   install   WCPFULL's after-script as the wireless install (fresh radio, failures, manifest checks)
#   lines     the two launch.sh lines
#   boot      boot.sh bind: watchdogs (wcpbind on, cm, cp), the RAM disk at /tmp/wcp
#   watch     run.sh: the watcher and the card handler (marker, one watcher, root rw/ro windows, never a restart)
#   archive   run.sh: wifi.tar.gz, the fast/ files and ui/hmiprep at the start (damaged or missing: our start stops;
#             boot.sh's RAM limit)
#   diag      boot.sh's early exits and its trace limits, run.sh's free-RAM limits
#   realbin   the package's own ARM busybox unpacking the archive, the shipped scripts and the applets they use,
#             the four-tool program
#   limits    run.sh's time limits and pid ownership checks (the watcher hang class)
#   normal    normal mode (the default; wcp-off), bind every start, with and without the dongle or the card; the
#             start-path card switches (native screen)
#   verify    the stat record (/pss2/wcp/verified) never lets a changed or damaged module or program through
#   safestart the start after hung starts (safe start), the start order, the carplay_App race
#             poller and its safety net (at most two restarts, never on cable), the watcher hang
#   early     the early dongle start (run.sh early): dongle in (one insmod per module, the handler uses its
#             results), a damaged module, no dongle, wcp-earlydongle-off, a stuck one (the handler goes on), late or twice
#   wphones   the native screen's start line inside WCPFULL: install, failures, the
#             whole launch.sh run by the shell, an earlier version's add-on files removed, the flash job with VW's hmi
#   package   WCPFULL's members (native screen files, manifest)
#   full      WCPFULL member by member, its after-script (radio's script first, reflash, failures)
#   space     WCPFULL's space check on a real small file system (needs the --tmpfs /small)
#   report    WCPFULL's read-only system report in wcp-install.txt cannot hang or change the install
# Groups: run = watch archive diag realbin normal verify safestart early; wcpfull = install full space report.
#   docker run ... -e RONLY="run boot" ... sh tests/rehearse.sh
# PKG=<folder> takes every package from there (default build/packages; scripts/quick-build.sh points it at its
# staging folder); P8, PF, PR name single packages. Each section's time is printed at the end.
set -u
FW=${FW:-$(ls /fw/*5614*.tar | head -n1)}
PKG=${PKG:-build/packages}
P8=${P8:-$PKG/std_plus_pss-6.5inch_5614_VW_PQ_ROW_WCPTEST8.tar}      # build intermediate only
PF=${PF:-$PKG/std_plus_pss-6.5inch_5614_VW_PQ_ROW_WCPFULL.tar}
[ -f $PF ] || { echo "FAIL no $PF (scripts/build-all.sh package)"; exit 1; }
# A WCPFULL built without the native screen's patch (scripts/package.py: VW's own screen) has wcp/ui/hmiprep only, and its
# install leaves launch.sh without the start line ("ui/hmi.patch is not in the manifest"): the checks that expect the
# start line or hmi.patch check their absence instead. NUI = the start lines expected in launch.sh.
NATIVE=1; NUI=1; UIPF=wcp/ui/hmi.patch
tar -tf $PF | grep -qx wcp/ui/hmi.patch || { NATIVE=; NUI=0; UIPF=; echo "== this WCPFULL has no native screen (no wcp/ui/hmi.patch): VW's own screen; the start-line checks check its absence"; }
# RSHELL=<busybox> (opt-in): our scripts run under that busybox's sh, with its applets as the commands (e.g. the
# radio's own version, 1.20.2, built from source: build/bb120/src/busybox-1.20.2/busybox). The stand-in programs
# keep the default busybox (OBBX). Default: unchanged.
BBX=${RSHELL:-build/busybox-full-emulator/busybox}; OBBX=build/busybox-full-emulator/busybox
[ -z "${RSHELL:-}" ] || echo "== RSHELL: our scripts under $($BBX 2>&1 | head -n 1)"
W=$(mktemp -d /tmp/rehearse8.XXXXXX)
trap 'rm -rf "$W"' EXIT
# the busybox applets as commands; stubs (no-op sleep, insmod, reboot ...) come first where a test asks
mkdir -p $W/bb $W/stubs
for a in $($BBX --list); do ln -s "$PWD/$BBX" $W/bb/$a; done
for c in insmod dmesg reboot; do printf '#!/bin/sh\necho "$0 $*" >> %s/stub-calls\nexit 0\n' "$W" > $W/stubs/$c; done
# mount: "mount -t tmpfs ... <dir>" (our RAM disk) is modelled by a line in <root>/proc/mounts, which is all boot.sh and
# run.sh look at; it also notes whether the folder was empty. With $W/no-mount it does nothing and still exits 0 (as the
# emulator's mount shim can). Also used where the scripts run without the other stubs ($W/mstub).
# "mount -o remount,rw|ro /" (run.sh's write windows on the radio's read-only root file system) is modelled by the "/"
# lines of <root>/proc/mounts, which is all run.sh reads; $W/no-remount: the root cannot be made writable (status 1);
# $W/ro-stuck: it cannot be made read-only again.
cat > $W/stubs/mount <<'EOF'
#!/bin/sh
echo "$0 $*" >> @W@/stub-calls
case " $* " in
*" -o remount,rw / "*|*" -o remount,ro / "*)
    [ -e @W@/no-remount ] && { echo "mount: permission denied" >&2; exit 1; }
    case "$*" in *remount,ro*) o=ro; [ -e @W@/ro-stuck ] && { echo "mount: / is busy" >&2; exit 1; } ;; *) o=rw ;; esac
    sed -i "s#^\([^ ]* / [^ ]* \)r[ow]#\1$o#" $R/proc/mounts ;;
*" -o remount,size=48m "*)
    # our RAM disk grown to 48 MiB (run.sh, enough free RAM); $W/no-grow: the remount does nothing
    for d in "$@"; do :; done
    [ -e @W@/no-grow ] || sed -i "s#^\(wcp $d tmpfs [^ ]*\)size=24576k#\1size=49152k#" $R/proc/mounts ;;
*" -t tmpfs "*)
    for d in "$@"; do :; done
    echo "tmpfs $d empty=$([ -z "$(ls -A "$d" 2>/dev/null)" ] && echo yes || echo no)" >> @W@/mount-calls
    [ -e @W@/no-mount ] || echo "wcp $d tmpfs rw,relatime,size=24576k,mode=755 0 0" >> $R/proc/mounts ;;
esac
exit 0
EOF
sed -i "s#@W@#$W#g" $W/stubs/mount
mkdir -p $W/mstub; ln -s $W/stubs/mount $W/mstub/mount
printf '#!/bin/sh\necho "sleep $*" >> %s/sleep-calls\nexit 0\n' "$W" > $W/stubs/sleep
# (1.36.1's sh has sleep built in, so this stand-in is never reached there; an older busybox (RSHELL, 1.20.2) has
# no built-in sleep: then the stand-in sleeps for real, as the built-in does)
[ -z "${RSHELL:-}" ] || printf '#!/bin/sh\necho "sleep $*" >> %s/sleep-calls\nexec %s sleep "$@"\n' "$W" "$PWD/$OBBX" > $W/stubs/sleep
chmod +x $W/stubs/*
SH="$PWD/$BBX sh"
BBPATH=$W/bb
fails=0
ok() { echo "PASS $*"; passes=$((passes+1)); }
bad() { echo "FAIL $*"; fails=$((fails+1)); }
check() { if eval "$2"; then ok "$1"; else bad "$1"; [ -z "${RDEBUG:-}" ] || { echo "  -- debug: mounts:"; sed 's/^/     /' $W/ra/proc/mounts 2>/dev/null
          echo "  -- stub-calls:"; tail -n 8 $W/stub-calls 2>/dev/null | sed 's/^/     /'; echo "  -- history:"; tail -n 5 $W/ra/opt/wcp/state/history.txt 2>/dev/null | sed 's/^/     /'
          echo "  -- card:"; ls $W/ra/card 2>/dev/null | tr '\n' ' '; echo; tail -n 6 $W/ra/card/wcp-status.txt 2>/dev/null | sed 's/^/     /'; tail -n 6 $W/ra/card/wcp-result.txt 2>/dev/null | sed 's/^/     /'; }; fi; }
sum() { sha256sum "$1" | cut -c1-16; }
# RONLY: the sections to run (see the top); RSEL empty = all of them
SECTIONS="install lines boot watch archive diag realbin limits normal verify safestart early wphones package full space report"
RSEL=
for _s in $(echo "${RONLY:-}" | tr ',' ' '); do
    case "$_s" in
    run) RSEL="$RSEL watch archive diag realbin normal verify safestart early" ;;
    wcpfull) RSEL="$RSEL install full space report" ;;
    all) RSEL="$RSEL $SECTIONS" ;;
    *) case " $SECTIONS " in *" $_s "*) RSEL="$RSEL $_s" ;; *) echo "FAIL RONLY: unknown section '$_s' (sections: $SECTIONS; groups: run wcpfull all)"; exit 2 ;; esac ;;
    esac
done
[ -z "${RONLY:-}" ] || [ -n "$RSEL" ] || { echo "FAIL RONLY is set but names no section"; exit 2; }
issel() { [ -z "$RSEL" ] && return 0; case " $RSEL " in *" $1 "*) return 0 ;; esac; return 1; }
anysel() { for _x in "$@"; do issel $_x && return 0; done; return 1; }
_cur=; _t0=; STIMES=; passes=0
secend() { [ -z "$_cur" ] || STIMES="$STIMES $_cur=$(( $(date +%s) - _t0 ))s"; _cur=; }
sec() { issel $1 || return 1; secend; _cur=$1; _t0=$(date +%s); return 0; }   # a section starts (if selected)

NAME=std_plus_pss-6.5inch_5614_VW_PQ_ROW_WCPFULL.tar
BN=$(sed -n 1p config/version); MKF=5614                          # the version mark (always plain 5614)
# the USB stick as WCPFULL's after-script finds it: <root>/sysupdate/mntPoint/<package> (a link) and the package's
# name in <root>/sysupdate/update_info.ini, as the updater leaves them
stick() { # $1 = root, $2 = package file ("" = a stick without it)
    rm -rf $1/sysupdate; mkdir -p $1/sysupdate/mntPoint
    printf '[Package]\nCURRENT_LANG=0\nPACK_NAME=%s\nPACK_STATUS=NEW\n' $NAME > $1/sysupdate/update_info.ini
    case "$2" in '') ;; /*) ln -s "$2" $1/sysupdate/mntPoint/$NAME ;; *) ln -s "$PWD/$2" $1/sysupdate/mntPoint/$NAME ;; esac
}
# a radio root with the radio's own files, as the updater leaves it before after_app_update.sh runs, with the
# package on its stick
newroot() { # $1 = dir, $2 = package on the stick ("" = none)
    rm -rf $1; mkdir -p $1/opt $1/pss1 $1/pss2 $1/tmp $1/proc/sys/kernel/random
    echo boot-1 > $1/proc/sys/kernel/random/boot_id
    echo 5ac1d2e3-0f4b-4c6d-8e9f-0a1b2c3d4e5f > $1/proc/sys/kernel/random/uuid   # the random car code (no serial here)
    tar -xOf "$FW" opt/launch.sh > $1/opt/launch.sh; chmod 755 $1/opt/launch.sh
    tar -xOf "$FW" opt/stdplus.ini > $1/pss1/stdplus.ini
    stick $1 "$2"
    echo "100.00 90.00" > $1/proc/uptime
    mem $1 600000 100000
}
mem() { printf 'MemTotal:      1000000 kB\nMemFree:        %s kB\nBuffers:           100 kB\nCached:         %s kB\n' $2 $3 > $1/proc/meminfo; }   # free RAM as run.sh/boot.sh read it
wfiles() { tar -xf $PS -C $1/opt wcp; }   # our files in <root>/opt/wcp as an install leaves them (run.sh, boot.sh checks)
# Stand-ins for the programs run.sh takes from flash: the files are hash-checked, so a test that wants its own wcpd,
# hostapd ... puts it in <root>/xsrc and calls repack: a start-up program (a fast/<name> line in
# <root>/opt/wcp/MANIFEST.sha256) goes to <root>/opt/wcp/fast/ with its line updated; the rest into a new archive (with
# its own manifest inside) and the archive's line, as build.py makes them. The shipped run.sh has no switch for this.
# the names of the four-tool program (ui/hmiprep: rtk-btfw, wcp-eject, wcp-racecalm) get a stand-in ui/hmiprep
# that hands each name to its own stand-in in <root>/xsrc (the real one picks the tool by the name it runs under too)
repack() { # $1 = root; 8821cu.ko goes into wifi.tar.gz (gzip)
    rm -rf $1/xarch $1/xwifi; mkdir -p $1/xarch $1/xwifi $1/opt/wcp/fast
    for _f in $(ls $1/xsrc); do
        [ "$_f" = MANIFEST.sha256 ] && continue
        case "$_f" in rtk-btfw|wcp-eject|wcp-racecalm)
            printf '#!%s sh\ncase "${0##*/}" in rtk-btfw|wcp-eject|wcp-racecalm) exec %s/xsrc/"${0##*/}" "$@" ;; esac\nexit 0\n' "$PWD/$OBBX" "$1" > $1/opt/wcp/ui/hmiprep
            chmod 755 $1/opt/wcp/ui/hmiprep $1/xsrc/$_f   # (the stand-in itself is run from xsrc)
            sed -i "s#^[0-9a-f]*  ui/hmiprep\$#$(sha256sum < $1/opt/wcp/ui/hmiprep | cut -c1-64)  ui/hmiprep#" $1/opt/wcp/MANIFEST.sha256
            continue ;;
        esac
        if grep -q "  fast/$_f\$" $1/opt/wcp/MANIFEST.sha256; then
            cp $1/xsrc/$_f $1/opt/wcp/fast/$_f; chmod 755 $1/opt/wcp/fast/$_f
            sed -i "s#^[0-9a-f]*  fast/$_f\$#$(sha256sum < $1/opt/wcp/fast/$_f | cut -c1-64)  fast/$_f#" $1/opt/wcp/MANIFEST.sha256
        elif [ "$_f" = 8821cu.ko ]; then
            cp $1/xsrc/$_f $1/xwifi/$_f
        else
            cp $1/xsrc/$_f $1/xarch/$_f
        fi
    done
    for _a in xwifi:wifi.tar.gz; do   # (the Wi-Fi driver's archive, gzip: the only one)
        _an=${_a#*:}
        (cd $1/${_a%%:*} && sha256sum * > ../xman && mv ../xman MANIFEST.sha256 && chmod 755 * && tar --format=ustar -cf - *) | case $_an in *.gz) gzip -9n ;; *) xz -1 --check=crc32 ;; esac > $1/opt/wcp/$_an
        sed -i "s/^[0-9a-f]*  $_an\$/$(sha256sum < $1/opt/wcp/$_an | cut -c1-64)  $_an/" $1/opt/wcp/MANIFEST.sha256
    done
    rm -rf $1/xarch $1/xwifi
}
# a stand-in package with a damaged copy of our files: $1 runs in the unpacked wcp/ folder; makes $W/bad.tar
badstick() {
    rm -rf $W/bx; mkdir -p $W/bx; tar -xf $PS -C $W/bx; (cd $W/bx/wcp && eval "$1"); tar -cf $W/bad.tar -C $W/bx wcp; rm -rf $W/bx
}
run() { # $1 = root, $2 = script, rest = env
    _root=$1; _script=$2; shift 2
    env -i PATH=$W/mstub:$BBPATH R=$_root "$@" $SH $_script
}
tar -xOf "$FW" opt/launch.sh > $W/launch.orig
tar -xOf "$FW" opt/stdplus.ini > $W/ini.orig
tar -xf $P8 -C $W script/after_app_update.sh && mv $W/script/after_app_update.sh $W/install8.sh   # the intermediate's, compared below
tar -xOf $PF script/after_app_update.sh > $W/installF.sh                     # what the radio runs after a WCPFULL copy
printf '#!/bin/sh\nexit 0\n' > $W/after_app_update.stock.sh                 # stand-in for the radio's own after-script
mkdir -p $W/wx && tar -xf $PF -C $W/wx wcp && tar -cf $W/stick.tar -C $W/wx wcp && rm -rf $W/wx
PS=$W/stick.tar                                                              # stand-in package: WCPFULL's wcp/ members
# the radio's stdplus.ini as WCPFULL leaves it when nothing else changes: AP_VER 7.4.0.5 (the plain VW update,
# 7.4.0.3, and WCPFULL, 7.4.0.4, are both accepted afterwards; the line VIPAP_VER=7.4.0.3 stays)
sed 's/^AP_VER=7\.4\.0\.3\r$/AP_VER=7.4.0.5\r/' $W/ini.orig > $W/ini.ap5
# WCPFULL also installs the native screen's start line (one line) (tag /opt/wcpui/): taken out again, as
# full_after.sh's ui_off does (the pwr_agent line back as the radio has it; any other /opt/wcpui/ line gone): what the wireless checks
# compare. The harness's own copy, not taken from a package.
wout() { while IFS= read -r l || [ -n "$l" ]; do case "$l" in *'/opt/wcpui/'*'pwr_agent'*) printf '%s\n' './pwr_agent -o -v &' ;; *'/opt/wcpui/'*) ;; *) printf '%s\n' "$l" ;; esac; done < "$1"; }
L1W='[ -f /pss2/wcp/bind-next-boot ] && [ -f /opt/wcp/boot.sh ] && /bin/sh /opt/wcp/boot.sh </dev/null >/dev/null 2>&1 &'
L2W='[ -f /opt/wcp/run.sh ] && /bin/sh /opt/wcp/run.sh </dev/null >/dev/null 2>&1 &'
{ cat $W/launch.orig; printf '%s\n%s\n' "$L1W" "$L2W"; } > $W/launch.w     # the update file's + the two wireless lines

if sec install; then
echo "== install (fresh radio): WCPFULL's after-script, the radio's own one stood in (status 0)"
newroot $W/r1 $PS
run $W/r1 $W/installF.sh
check "launch.sh: exactly two lines of ours" '[ "$(grep -c /opt/wcp/ $W/r1/opt/launch.sh)" = 2 ]'
check "launch.sh: the radio's lines unchanged (once the native screen's start line is taken out again)" '[ "$(wout $W/r1/opt/launch.sh | grep -v /opt/wcp/)" = "$(cat $W/launch.orig)" ] && [ "$(grep -c /opt/wcpui/ $W/r1/opt/launch.sh)" = $NUI ]'
check "launch.sh: boot.sh line first, both end with &" '[ "$(grep /opt/wcp/ $W/r1/opt/launch.sh | cut -c1-22 | tr "\n" "|")" = "[ -f /pss2/wcp/bind-ne|[ -f /opt/wcp/run.sh ]|" ] && [ "$(grep /opt/wcp/ $W/r1/opt/launch.sh | grep -c "&$")" = 2 ]'
check "launch.sh: still executable" '[ -x $W/r1/opt/launch.sh ]'
check "saved copy = the radio's launch.sh, byte for byte" 'cmp -s $W/r1/opt/wcp/launch.sh.orig $W/launch.orig'
check "stdplus.ini: CUSTM_PQ/MQB = $MKF with \\r\\n" 'grep -q "^CUSTM_PQ=$MKF.$" $W/r1/pss1/stdplus.ini && grep -q "^CUSTM_MQB=$MKF.$" $W/r1/pss1/stdplus.ini'
check "stdplus.ini: AP_VER 7.4.0.3 -> 7.4.0.5 (VIPAP_VER kept), \\r\\n kept" 'grep -q "^AP_VER=7.4.0.5.$" $W/r1/pss1/stdplus.ini && grep -q "^VIPAP_VER=7.4.0.3.$" $W/r1/pss1/stdplus.ini'
check "stdplus.ini: only AP_VER differs (the CUSTM lines stay plain 5614; older versions changed three lines)" '[ "$(diff $W/ini.orig $W/r1/pss1/stdplus.ini | grep -c "^[<>]")" = 2 ]'
check "files executable" '[ -x $W/r1/opt/wcp/boot.sh ] && [ -x $W/r1/opt/wcp/busybox ] && [ -x $W/r1/opt/wcp/plugin/wcpbind ] && [ -x $W/r1/opt/wcp/fast/wcpd ] && [ -x $W/r1/opt/wcp/fast/hostapd ] && [ -x $W/r1/opt/wcp/fast/wcp-vmf ] && [ -x $W/r1/opt/wcp/ui/hmiprep ]'
a=$(sum $W/r1/opt/launch.sh); b=$(sum $W/r1/pss1/stdplus.ini)
run $W/r1 $W/installF.sh
check "install twice: launch.sh unchanged" '[ "$(sum $W/r1/opt/launch.sh)" = "$a" ]'
check "install twice: stdplus.ini unchanged" '[ "$(sum $W/r1/pss1/stdplus.ini)" = "$b" ]'
echo "  launch.sh after install: ...$(tail -n 4 $W/r1/opt/launch.sh | od -c | tail -n 3 | head -n 2 | tr -s ' ')"

echo "== install failures leave the radio's files untouched"
newroot $W/r3 $PS
printf '#!/bin/sh\nexit 1\n' > $W/stubs/mv; chmod +x $W/stubs/mv
env -i PATH=$W/stubs:$BBPATH R=$W/r3 $SH $W/installF.sh
rm -f $W/stubs/mv
check "mv fails: launch.sh byte-identical" 'cmp -s $W/r3/opt/launch.sh $W/launch.orig'
check "mv fails: stdplus.ini byte-identical" 'cmp -s $W/r3/pss1/stdplus.ini $W/ini.orig'
check "mv fails: no temporary files left" '[ -z "$(ls $W/r3/opt/ | grep -E "\.(new|base)$")" ] && [ ! -f $W/r3/pss1/stdplus.ini.new ]'
newroot $W/r4 $PS
sed -i 1d $W/r4/opt/launch.sh; cp $W/r4/opt/launch.sh $W/launch.noshebang
run $W/r4 $W/installF.sh
check "launch.sh without #!/bin/sh: left alone" 'cmp -s $W/r4/opt/launch.sh $W/launch.noshebang'
newroot $W/r5 $PS
rm $W/r5/opt/launch.sh
run $W/r5 $W/installF.sh
check "no launch.sh: none created" '[ ! -e $W/r5/opt/launch.sh ]'

echo "== install: every file is checked against the manifest first (a full /opt can leave one short)"
check "the manifest lists every file of wcp/ but itself, with its SHA-256" '[ "$(tar -tf $PS | grep "^wcp/.*[^/]$" | grep -v MANIFEST.sha256 | sed "s#^wcp/##" | sort)" = "$(tar -xOf $PS wcp/MANIFEST.sha256 | cut -c67- | sort)" ] && (cd $W/r1/opt/wcp && sha256sum -c --status MANIFEST.sha256)'
check "the install script carries the manifest's own SHA-256" 'grep -q "^MAN_SHA=$(tar -xOf $PS wcp/MANIFEST.sha256 | sha256sum | cut -c1-64)$" $W/installF.sh && grep -q "^P_MAN_SHA=$(tar -xOf $PS wcp/MANIFEST.sha256 | sha256sum | cut -c1-64)$" $W/installF.sh'
unverified() { # $1 = name, $2 = root (with a damaged stick), $3 = expected launch.sh, $4 = expected stdplus.ini
    _r=$2; _l=$3; _i=$4                 # (check's eval sees its own $1, $2)
    run $_r $W/installF.sh > $_r.out 2>&1
    check "$1: no line of ours, launch.sh as expected" 'cmp -s $_r/opt/launch.sh $_l && ! grep -q /opt/wcp/ $_r/opt/launch.sh'
    check "$1: version mark plain 5614, AP_VER 7.4.0.5 (stdplus.ini as expected)" 'cmp -s $_r/pss1/stdplus.ini $_i'
    check "$1: nothing of ours left in /opt (no /opt/wcp), no temporary files" '[ ! -e $_r/opt/wcp ] && [ ! -e $_r/tmp/wcp-install ] && [ -z "$(ls $_r/opt/ | grep -E "\.(new|base)$")" ] && [ ! -f $_r/pss1/stdplus.ini.new ] && grep -q "NOT installed" $_r.out'
}
badstick 'head -c 5000 plugin/wcpdev.so > x; cat x > plugin/wcpdev.so; rm x'; newroot $W/m1 $W/bad.tar
unverified "wcpdev.so truncated" $W/m1 $W/launch.orig $W/ini.ap5
badstick 'head -c 500000 wifi.tar.gz > x; cat x > wifi.tar.gz; rm x'; newroot $W/m1 $W/bad.tar   # (the Wi-Fi driver's archive is ~700 KB)
unverified "the archive (wifi.tar.gz) cut short" $W/m1 $W/launch.orig $W/ini.ap5
badstick 'printf X | dd of=ui/hmiprep bs=1 seek=50000 conv=notrunc 2>/dev/null'; newroot $W/m1 $W/bad.tar
unverified "the four-tool program (ui/hmiprep: rtk-btfw, wcp-eject, wcp-racecalm, hmiprep) one byte changed" $W/m1 $W/launch.orig $W/ini.ap5
badstick 'rm boot.sh'; newroot $W/m1 $W/bad.tar
unverified "a file missing" $W/m1 $W/launch.orig $W/ini.ap5
badstick 'printf X | dd of=fast/wcpd bs=1 seek=100000 conv=notrunc 2>/dev/null'; newroot $W/m1 $W/bad.tar
unverified "a start-up program on flash (fast/wcpd) one byte changed" $W/m1 $W/launch.orig $W/ini.ap5
badstick 'rm fast/rtl8821c_config.bin'; newroot $W/m1 $W/bad.tar
unverified "a fast/ file missing" $W/m1 $W/launch.orig $W/ini.ap5
badstick 'chmod 644 fast/wcpd fast/hostapd fast/wcp-vmf ui/hmiprep'; newroot $W/m1 $W/bad.tar; run $W/m1 $W/installF.sh > $W/m1.out 2>&1
check "fast/ programs and ui/hmiprep arrive without the execute bit (they run from flash): installed, and made executable" '[ "$(grep -c /opt/wcp/ $W/m1/opt/launch.sh)" = 2 ] && [ -x $W/m1/opt/wcp/fast/wcpd ] && [ -x $W/m1/opt/wcp/fast/hostapd ] && [ -x $W/m1/opt/wcp/fast/wcp-vmf ] && [ -x $W/m1/opt/wcp/ui/hmiprep ]'
badstick 'rm MANIFEST.sha256'; newroot $W/m1 $W/bad.tar
unverified "manifest missing" $W/m1 $W/launch.orig $W/ini.ap5
badstick "sed -i '\$d' MANIFEST.sha256"; newroot $W/m1 $W/bad.tar
unverified "manifest short a line" $W/m1 $W/launch.orig $W/ini.ap5
badstick 'head -c 100000 busybox > x; cat x > busybox; rm x'; newroot $W/m1 $W/bad.tar
unverified "our busybox truncated (no sha256sum)" $W/m1 $W/launch.orig $W/ini.ap5
badstick 'rm busybox'; newroot $W/m1 $W/bad.tar
unverified "our busybox missing" $W/m1 $W/launch.orig $W/ini.ap5
newroot $W/m1 ""
unverified "no package on the stick" $W/m1 $W/launch.orig $W/ini.ap5
badstick 'head -c 5000 plugin/wcpdev.so > x; cat x > plugin/wcpdev.so; rm x'
newroot $W/m1 $PS; run $W/m1 $W/installF.sh; stick $W/m1 $W/bad.tar
unverified "installed before, then a damaged install over it: the earlier lines and files come out" $W/m1 $W/launch.orig $W/ini.ap5
badstick 'rm boot.sh'; newroot $W/m1 $W/bad.tar; run $W/m1 $W/installF.sh; stick $W/m1 $PS; run $W/m1 $W/installF.sh
check "a damaged install, then the package again (whole): same as a fresh install" '[ "$(sum $W/m1/opt/launch.sh)" = "$a" ] && [ "$(sum $W/m1/pss1/stdplus.ini)" = "$b" ]'
fi

if sec lines; then
echo "== launch.sh lines (paths moved into the test root)"
newroot $W/r8 $PS
run $W/r8 $W/installF.sh
check "install: run.sh's state folder made (empty) while the root file system is writable" '[ -d $W/r8/opt/wcp/state ] && [ -z "$(ls -A $W/r8/opt/wcp/state)" ]'
grep /opt/wcp/ $W/r8/opt/launch.sh | sed "s#/pss2/#$W/r8/pss2/#g; s#/opt/wcp/#$W/r8/opt/wcp/#g; s#/bin/sh #$SH #g" > $W/lines.sh
printf '#!/bin/sh\necho "$*" >> %s/wcpbind-calls\nexit 0\n' "$W" > $W/r8/opt/wcp/plugin/wcpbind
# run.sh replaced by a marker so the line's effect is visible without its watching
cp $W/r8/opt/wcp/run.sh $W/run.real; printf 'echo ran > %s/runsh-ran\n' "$W" > $W/r8/opt/wcp/run.sh
t0=$(date +%s); env -i PATH=$W/mstub:$BBPATH R=$W/r8 $SH $W/lines.sh; t1=$(date +%s); sleep 2
check "lines return at once" '[ $((t1-t0)) -le 1 ]'
check "L1 (old /pss2 marker place, nothing writes it now) is false: boot.sh not run, wcpbind not run, nothing in /tmp" '[ ! -f $W/wcpbind-calls ] && [ ! -e $W/r8/tmp/wcp ] && [ ! -e $W/r8/tmp/wcp-boot.trace ]'
check "L2 ran run.sh (in the background)" '[ -f $W/runsh-ran ]'
mkdir -p $W/r8/pss2/wcp; echo x > $W/r8/pss2/wcp/bind-next-boot
rm -f $W/mount-calls; env -i PATH=$W/mstub:$BBPATH R=$W/r8 $SH $W/lines.sh; sleep 2
check "an OLD /pss2 marker left over: L1 starts boot.sh without 'bind': the old file removed, nothing bound or mounted, said so in the trace" '[ ! -e $W/r8/pss2/wcp/bind-next-boot ] && [ ! -f $W/wcpbind-calls ] && [ ! -f $W/mount-calls ] && grep -q "started without .bind. (old launch.sh line" $W/r8/tmp/wcp-boot.trace'
cp $W/run.real $W/r8/opt/wcp/run.sh
fi

bs() { _root=$1; shift; env -i PATH=$W/mstub:$BBPATH R=$_root "$@" $SH $_root/opt/wcp/boot.sh bind; }   # boot.sh as run.sh calls it
rbd() { rm -rf $W/rb; newroot $W/rb ""; wfiles $W/rb; rm -f $W/wcpbind-calls $W/mount-calls
        printf '#!/bin/sh\necho "$1 $([ -f %s/rb/proc/mounts ] && grep -c " tmpfs " %s/rb/proc/mounts)" >> %s/wcpbind-calls\n' "$W" "$W" "$W" > $W/rb/opt/wcp/plugin/wcpbind; }
if sec boot; then
echo "== boot.sh bind (called by run.sh at every normal-mode start): watchdog"
newroot $W/r9 ""; wfiles $W/r9
HS=$((1000 + $$ % 8000))   # a sleep length of this rehearsal only (groups run in parallel: pgrep must not see another group's)
printf '#!/bin/sh\n[ "$1" = on ] && exec sleep %s\nexit 0\n' $HS > $W/r9/opt/wcp/plugin/wcpbind
t0=$(date +%s); bs $W/r9 WAIT=3; t1=$(date +%s)
check "wcpbind hangs: boot.sh ends after the 3 s limit" '[ $((t1-t0)) -ge 2 ] && [ $((t1-t0)) -le 6 ]'
check "wcpbind hangs: killed and logged" 'grep -q "killed" $W/r9/tmp/wcp/boot.log && ! pgrep -f "sleep $HS\$" >/dev/null'
check "trace: wcpbind's watchdog exit in boot.sh's trace (end: wcpbind exit 137)" 'grep -q "^end: wcpbind exit 137 up=" $W/r9/tmp/wcp-boot.trace'
echo "== the RAM disk at /tmp/wcp: order, and what happens without it"
rbd; bs $W/rb
check "boot.sh: the RAM disk is mounted before wcpbind runs and before anything is written there" '[ "$(cat $W/mount-calls)" = "tmpfs $W/rb/tmp/wcp empty=yes" ] && [ "$(head -n 1 $W/wcpbind-calls)" = "on 1" ] && [ ! -e $W/rb/tmp/wcp/marker-consumed ]'
bs $W/rb; bs $W/rb
check "... already mounted: not mounted a second time" '[ "$(grep -c "" $W/mount-calls)" = 1 ]'
rbd; : > $W/no-mount; bs $W/rb; rm -f $W/no-mount
check "mount does nothing (exit 0, no RAM disk): no bind, nothing left in the radio's /tmp but boot.sh's trace" '[ ! -f $W/wcpbind-calls ] && [ "$(ls -A $W/rb/tmp)" = wcp-boot.trace ]'
rbd; mkdir -p $W/rb/tmp/wcp; echo x > $W/rb/tmp/wcp/somefile; bs $W/rb WAIT=1
check "/tmp/wcp there already with a file, not a RAM disk: never mounted over, no bind, the file untouched" '[ ! -f $W/mount-calls ] && [ ! -f $W/wcpbind-calls ] && [ "$(cat $W/rb/tmp/wcp/somefile)" = x ] && [ "$(ls $W/rb/tmp/wcp)" = somefile ]'
check "trace: /tmp/wcp there already: mkdir failed, waited, exit reason" 'grep -q "^ramdisk: $W/rb/tmp/wcp exists already (mkdir failed)" $W/rb/tmp/wcp-boot.trace && grep -q "^exit: no RAM disk at $W/rb/tmp/wcp: no bind" $W/rb/tmp/wcp-boot.trace'
echo "== boot.sh: the dongle filter for connect_mgr (wcpbind cm), after the plug-in"
rbd; bs $W/rb
check "dongle filter: wcpbind cm runs once, right after wcpbind on (RAM disk mounted), before status" '[ "$(sed -n 1p $W/wcpbind-calls)" = "on 1" ] && [ "$(sed -n 2p $W/wcpbind-calls)" = "status 1" ] && [ "$(sed -n 3p $W/wcpbind-calls)" = "cm 1" ] && [ "$(grep -c "^cm" $W/wcpbind-calls)" = 1 ]'
check "dongle filter: its exit in boot.log and the trace; the trace still ends with the plug-in's end line" 'grep -q "wcpbind cm (dongle filter) exit 0" $W/rb/tmp/wcp/boot.log && grep -q "^dongle filter for connect_mgr: wcpbind cm exit 0 up=" $W/rb/tmp/wcp-boot.trace && tail -n 1 $W/rb/tmp/wcp-boot.trace | grep -q "^end: wcpbind exit 0 up="'
check "dongle filter: wcpcm.so is in the package's plugin folder" '[ -s $W/rb/opt/wcp/plugin/wcpcm.so ] && grep -q "WCPCM-FILTER-1 /tmp/wcp/stock/connect_mgr" $W/rb/opt/wcp/plugin/wcpcm.so && grep -q "  plugin/wcpcm.so$" $W/rb/opt/wcp/MANIFEST.sha256'
rbd; rm $W/rb/opt/wcp/plugin/wcpcm.so; bs $W/rb
check "dongle filter: no wcpcm.so: no wcpbind cm, said so in the trace; the plug-in bind as usual" '! grep -q "^cm" $W/wcpbind-calls && grep -q "^on" $W/wcpbind-calls && grep -q "^dongle filter: no wcpcm.so: connect_mgr stays stock$" $W/rb/tmp/wcp-boot.trace'
rbd; printf '#!/bin/sh\necho "$1" >> %s/wcpbind-calls\n[ "$1" = cm ] && exec sleep %s\nexit 0\n' "$W" $((HS+1)) > $W/rb/opt/wcp/plugin/wcpbind
t0=$(date +%s); bs $W/rb WAIT=3; t1=$(date +%s)
check "dongle filter: wcpbind cm hangs: killed after the limit, logged, boot.sh ends (plug-in bind done before)" '[ $((t1-t0)) -ge 2 ] && [ $((t1-t0)) -le 6 ] && grep -q "wcpbind cm took more than 3 s: killed (exit 137)" $W/rb/tmp/wcp/boot.log && grep -q "^dongle filter for connect_mgr: wcpbind cm exit 137 " $W/rb/tmp/wcp-boot.trace && [ "$(head -n 1 $W/wcpbind-calls)" = on ] && ! pgrep -f "sleep $((HS+1))\$" >/dev/null'
rbd; printf '#!/bin/sh\necho "$1" >> %s/wcpbind-calls\n[ "$1" = cm ] && exit 1\nexit 0\n' "$W" > $W/rb/opt/wcp/plugin/wcpbind; bs $W/rb
check "dongle filter refused (exit 1): logged, boot.sh goes on to its end" 'grep -q "^dongle filter for connect_mgr: wcpbind cm exit 1 " $W/rb/tmp/wcp-boot.trace && tail -n 1 $W/rb/tmp/wcp-boot.trace | grep -q "^end: wcpbind exit 0 up="'
echo "== boot.sh: the CarPlay start in order (wcpbind cp), after the dongle filter"
rbd; bs $W/rb
check "start in order: wcpbind cp runs once, after on/status/cm (RAM disk mounted)" '[ "$(sed -n 4p $W/wcpbind-calls)" = "cp 1" ] && [ "$(grep -c "^cp" $W/wcpbind-calls)" = 1 ] && [ "$(grep -c "" $W/wcpbind-calls)" = 4 ]'
check "start in order: its exit in boot.log and the trace; the trace still ends with the plug-in's end line" 'grep -q "wcpbind cp (CarPlay start in order) exit 0" $W/rb/tmp/wcp/boot.log && grep -q "^CarPlay start in order: wcpbind cp exit 0 up=" $W/rb/tmp/wcp-boot.trace && tail -n 1 $W/rb/tmp/wcp-boot.trace | grep -q "^end: wcpbind exit 0 up="'
rbd; printf '#!/bin/sh\necho "$1" >> %s/wcpbind-calls\n[ "$1" = cp ] && exec sleep %s\nexit 0\n' "$W" $((HS+2)) > $W/rb/opt/wcp/plugin/wcpbind
t0=$(date +%s); bs $W/rb WAIT=3; t1=$(date +%s)
check "start in order: wcpbind cp hangs: killed after the limit, logged, boot.sh ends (plug-in bind and filter done before)" '[ $((t1-t0)) -ge 2 ] && [ $((t1-t0)) -le 6 ] && grep -q "wcpbind cp took more than 3 s: killed (exit 137)" $W/rb/tmp/wcp/boot.log && grep -q "^CarPlay start in order: wcpbind cp exit 137 " $W/rb/tmp/wcp-boot.trace && tail -n 1 $W/rb/tmp/wcp-boot.trace | grep -q "^end: wcpbind exit 0 up=" && ! pgrep -f "sleep $((HS+2))\$" >/dev/null'
rbd; printf '#!/bin/sh\necho "$1" >> %s/wcpbind-calls\n[ "$1" = cp ] && exit 1\nexit 0\n' "$W" > $W/rb/opt/wcp/plugin/wcpbind; bs $W/rb
check "start in order refused (exit 1: stock start_carplay.sh stays): logged, boot.sh goes on to its end" 'grep -q "^CarPlay start in order: wcpbind cp exit 1 " $W/rb/tmp/wcp-boot.trace && tail -n 1 $W/rb/tmp/wcp-boot.trace | grep -q "^end: wcpbind exit 0 up="'
fi

# $W/ra: the radio root of every run.sh section (ra_setup); the later sections start from it as the watch section
# leaves it (ra_setup, plus the card's line in /proc/mounts)
ra_setup() {
    newroot $W/ra ""; wfiles $W/ra
    mkdir -p $W/ra/card $W/ra/sys/class/net $W/ra/sys/bus/usb/devices $W/ra/opt/lib
    # the radio's /proc/mounts: rootfs first, then its UBIFS root, READ-ONLY (rcS remounts it so before launch.sh)
    printf 'rootfs / rootfs rw 0 0\nubi0:rootfs / ubifs ro,relatime 0 0\n' > $W/ra/proc/mounts
    printf '#!/bin/sh\necho "$*" >> %s/wcpbind-calls\n' "$W" > $W/ra/opt/wcp/plugin/wcpbind
}
ST=$W/ra/opt/wcp/state; HI=$ST/history.txt
# the watcher, one look at the cards (WPOLLS=1)
rs() { env -i PATH=$W/stubs:$BBPATH R=$W/ra STEP=0 ROUNDS=0 WPOLLS=1 WSTEP=0 "$@" $SH $W/ra/opt/wcp/run.sh; }
# the card handler alone, as the watcher starts it for /card
rsc() { env -i PATH=$W/stubs:$BBPATH R=$W/ra STEP=0 ROUNDS=0 "$@" $SH $W/ra/opt/wcp/run.sh card /card "$(awk '$2=="/card"{print $4}' $W/ra/proc/mounts)"; }
newboot() { rm -rf $W/ra/tmp/*; sed -i '/ tmpfs /d' $W/ra/proc/mounts; echo "$1" > $W/ra/proc/sys/kernel/random/boot_id; echo "20.00 1.00" > $W/ra/proc/uptime; rm -f $W/stub-calls $W/wcpbind-calls $W/sleep-calls; }
rootro() { [ "$(awk '$2=="/"{o=$4} END{print o}' $W/ra/proc/mounts | cut -d, -f1)" = ro ]; }
windows() { echo "$(grep -c "remount,rw /$" $W/stub-calls 2>/dev/null)/$(grep -c "remount,ro /$" $W/stub-calls 2>/dev/null)"; }   # rw/ro remounts of /
mkdir -p $W/wstubs; for c in insmod dmesg mount reboot; do cp $W/stubs/$c $W/wstubs/; done
wrs() { env -i PATH=$W/wstubs:$BBPATH R=$W/ra STEP=0 ROUNDS=0 WSTEP=1 "$@" $SH $W/ra/opt/wcp/run.sh; }
if sec watch; then
echo "== run.sh: the watcher (sleep, insmod, mount, reboot, dmesg are stubs here); normal mode is the default, the card test mode is gone"
ra_setup
WP2=$W/ra/pss2/wcp; WNS=$WP2/log/summary.txt
newboot b0; rs
check "first start, no card, no /pss2/wcp: normal mode (the default): boot.sh bound the plug-in (/pss2/wcp made: its log, the mode file), one write window (root rw, then ro again), start and bind lines in the history, last-boot = this boot" '[ "$(windows)" = 1/1 ] && rootro && [ "$(cat $ST/last-boot)" = b0 ] && grep -q "^b0 up=20.00 start: 5614; watcher pid [0-9]*; launch.sh L1 x0 L2 x0; free RAM 700000 KiB; root ro; /pss2/wcp present, 2 files (log mode)$" $HI && grep -q "^b0 up=20.00 normal mode: plug-in bound$" $HI && grep -q "^on" $W/wcpbind-calls'
check "... nothing on the card, no restart, nothing loaded (no dongle: no handler), no marker anywhere" '[ -z "$(ls $W/ra/card)" ] && ! grep -q reboot $W/stub-calls && ! grep -q insmod $W/stub-calls && [ ! -e $ST/bind-next-boot ] && [ ! -e $W/ra/tmp/wcp/marker-consumed ]'
h0=$(wc -l < $HI); rm -f $W/stub-calls; rs
check "a second start in the same boot (last-boot holds its id): stops at once, writes nothing" '[ "$(wc -l < $HI)" = $h0 ] && [ ! -f $W/stub-calls ]'
mkdir -p $WP2; newboot b1; rs
check "/pss2/wcp there, no mode file: bound (on is the default), /pss2/wcp/mode written \"normal\" (the native link reads it)" '[ "$(cat $WP2/mode)" = normal ] && grep -q "^on" $W/wcpbind-calls && grep -q "^b1 up=20.00 normal mode: plug-in bound$" $HI'
echo off > $WP2/mode; newboot b2; rs
check "mode \"off\" (the screen's Turn off, a wcp-off card): nothing bound, said in the history, the file kept" '! grep -q "^on" $W/wcpbind-calls 2>/dev/null && grep -q "^b2 up=20.00 normal mode is off" $HI && [ "$(cat $WP2/mode)" = off ] && rootro'
echo normal > $WP2/mode
echo "/dev/mmcblk0p1 /card vfat ro,relatime 0 0" >> $W/ra/proc/mounts
newboot b3; rs
check "an empty card: nothing written to the card, the card in the summary (normal mode: after the start window), still bound" '[ -z "$(ls $W/ra/card)" ] && grep -q "^b3 up=20.00 cards: /card$" $WNS && grep -q "^on" $W/wcpbind-calls && rootro'
# removed card files (of earlier versions) are ignored: one "no longer used" line, nothing renamed, never an error
for f in wcp-test wcp-test.armed wcp-normal wcp-minutes.txt wcp-faststart wcp-nativeui wcp-list-off; do echo x > $W/ra/card/$f; done
newboot b4; rs 2> $W/w45gone.err
check "removed card files (wcp-test, wcp-normal, wcp-faststart, wcp-nativeui, ...): left as they are, ONE \"no longer used\" line in the summary, no error, still bound, no marker" '[ -f $W/ra/card/wcp-test ] && [ -f $W/ra/card/wcp-normal ] && [ -f $W/ra/card/wcp-faststart ] && [ -f $W/ra/card/wcp-nativeui ] && [ "$(grep -c "no longer used" $WNS)" = 1 ] && grep "no longer used" $WNS | grep -q "wcp-normal" && [ ! -s $W/w45gone.err ] && grep -q "^on" $W/wcpbind-calls && [ ! -e $ST/bind-next-boot ] && [ ! -e $W/ra/pss2/wcp/bind-next-boot ]'
rm -f $W/ra/card/*
# the settings files mirror the card looked at last (no stale "card channel=44"); an empty card changes nothing
mkdir -p $WP2/opts; echo ch44 > $WP2/opts/wcp-ap.txt; echo x > $WP2/opts/wcp-nobtnice; echo keepawake > $W/ra/card/wcp-ap.txt; : > $W/ra/card/wcp-carname-off; : > $W/ra/card/wcp-namelive-off
newboot b5; rs
check "settings files mirrored from the card: wcp-ap.txt as on the card (no stale ch44 from an older card), a file of a removed switch dropped from /pss2/wcp/opts, the kept wcp-carname-off and wcp-namelive-off stored (the handler reads them from its copy)" '[ "$(cat $WP2/opts/wcp-ap.txt)" = keepawake ] && [ ! -e $WP2/opts/wcp-nobtnice ] && [ -e $WP2/opts/wcp-carname-off ] && [ -e $WP2/opts/wcp-namelive-off ]'
rm -f $W/ra/card/wcp-ap.txt $W/ra/card/wcp-carname-off $W/ra/card/wcp-namelive-off; echo off > $W/ra/card/wcp-video.txt; newboot b6; rs
check "... a card without wcp-ap.txt (but with another settings file): the stored wcp-ap.txt dropped, wcp-video.txt stored" '[ ! -e $WP2/opts/wcp-ap.txt ] && [ "$(cat $WP2/opts/wcp-video.txt)" = off ]'
rm -f $W/ra/card/*; newboot b7; rs
check "... an empty card: the stored files kept" '[ "$(cat $WP2/opts/wcp-video.txt)" = off ]'
# only a card with a wcp-* word of its own is a settings card: a log-only card (our wcp-logs and
# wcp-status.txt, a spent wcp-off.done), and a music/nav card (other files, a removed word) change nothing
mkdir -p $W/ra/card/wcp-logs/001; echo x > $W/ra/card/wcp-status.txt; : > $W/ra/card/wcp-off.done; newboot b7a; rs
check "a card with only wcp-logs/, wcp-status.txt and wcp-off.done: the stored files kept" '[ "$(cat $WP2/opts/wcp-video.txt)" = off ]'
rm -rf $W/ra/card/*; echo x > $W/ra/card/song.mp3; mkdir -p $W/ra/card/Music; echo x > $W/ra/card/wcp-normal; newboot b7b; rs
check "a music card (files, none of our settings; a removed word wcp-normal): the stored files kept, the removed word still logged" '[ "$(cat $WP2/opts/wcp-video.txt)" = off ] && grep -q "b7b.*no longer used: wcp-normal" $WNS'
: > $W/ra/card/wcp-earlydongle-off; newboot b7c; rs
check "the same card with one wcp-* word of ours (wcp-earlydongle-off): a settings card, wcp-video.txt dropped, wcp-earlydongle-off stored" '[ ! -e $WP2/opts/wcp-video.txt ] && [ -e $WP2/opts/wcp-earlydongle-off ]'
rm -rf $W/ra/card/*
rm -rf $WP2/opts $WP2/log
rm $W/ra/proc/uptime; newboot x; rm $W/ra/proc/uptime; rs; echo "20.00 1.00" > $W/ra/proc/uptime
check "uptime unreadable: the watcher does not start" '[ ! -f $W/stub-calls ] && [ -z "$(ls -A $W/ra/tmp)" ]'
newboot x2; echo "130.00 1.00" > $W/ra/proc/uptime; rs; echo "20.00 1.00" > $W/ra/proc/uptime
check "started 130 s after power-on (the shutdown pass): nothing" '[ ! -f $W/stub-calls ] && [ -z "$(ls -A $W/ra/tmp)" ]'
newboot x3; mkdir $W/ra/tmp/wcp-watch; rs
check "the lock folder (same /tmp) stops a second watcher" '[ ! -f $W/stub-calls ] && [ "$(ls -A $W/ra/tmp)" = wcp-watch ]'
newboot x4; rm -f $ST/last-boot; mkdir -p $W/ra/proc/4711; printf '/bin/sh\000/opt/wcp/run.sh\000' > $W/ra/proc/4711/cmdline; rs; rm -rf $W/ra/proc/4711
check "another run.sh alive (/proc): nothing" '[ ! -f $W/stub-calls ] && [ -z "$(ls -A $W/ra/tmp)" ]'
rm -f $W/ra/proc/sys/kernel/random/boot_id; rm -rf $W/ra/tmp/*; rm -f $W/stub-calls; rs
check "no boot id: the watcher does not start" '[ ! -f $W/stub-calls ] && [ -z "$(ls -A $W/ra/tmp)" ]'
check "run.sh never restarts the radio (no reboot outside comments)" '! grep -v "^ *#" $W/ra/opt/wcp/run.sh | grep -qw reboot'
: > $W/no-remount; newboot b8; rs; rm -f $W/no-remount
check "root file system cannot be made writable: bound all the same (the bind is before the window), no history written, no restart" '! grep -q reboot $W/stub-calls && grep -q "^on" $W/wcpbind-calls && ! grep -q "^b8 " $HI 2>/dev/null'
: > $W/ro-stuck; newboot b9; rs; rm -f $W/ro-stuck; sed -i 's#^\(ubi0:rootfs / ubifs \)rw#\1ro#' $W/ra/proc/mounts
check "root stays writable (remount ro refused): bound, the start lines written, no restart, no hang" '! grep -q reboot $W/stub-calls && grep -q "^on" $W/wcpbind-calls && grep -q "^b9 up=20.00 start: " $HI'
rm -rf $ST; mkdir -p $ST; i=0; while [ $i -lt 120 ]; do echo "old$i up=1.00 start: an older line of about eighty characters to fill the file up ......" >> $HI; i=$((i+1)); done
echo x > $W/ra/card/x.txt; newboot ac; rs; rm -f $W/ra/card/x.txt
check "history capped: past 8 KiB the oldest lines go (whole lines kept), this boot's start line kept" '[ "$(wc -c < $HI)" -le 8192 ] && [ "$(wc -c < $HI)" -ge 5000 ] && head -n 1 $HI | grep -q "^old[0-9]* up=1.00 start: " && [ "$(grep -c "^ac up=20.00 start: " $HI)" = 1 ] && ! grep -q "^old0 " $HI'
check "L1 is never made true by run.sh: no /pss2/wcp/bind-next-boot after all of the above" '[ ! -e $W/ra/pss2/wcp/bind-next-boot ]'
rm -rf $ST $W/ra/card/* $W/ra/pss2
elif anysel archive diag realbin normal verify safestart early; then
    ra_setup; echo "/dev/mmcblk0p1 /card vfat ro,relatime 0 0" >> $W/ra/proc/mounts
fi

# a normal-mode start with the dongle on USB (the watcher binds, the handler runs; the early
# dongle start off so the handler does every step itself, as these checks expect); its result in the newest card log
# folder ($RES)
AP2=$W/ra/pss2/wcp; AU=$W/ra/sys/bus/usb/devices
tboot() { rm -rf $W/ra/card/* $ST $AP2; mkdir -p $AP2/opts; echo normal > $AP2/mode; : > $AP2/opts/wcp-earlydongle-off
          mkdir -p "$AU/1-1"; echo 0bda > "$AU/1-1/idVendor"; echo c820 > "$AU/1-1/idProduct"
          newboot d2; rm -f $W/stub-calls; rs "$@"; RES=$(ls -d $W/ra/card/wcp-logs/[0-9][0-9][0-9] 2>/dev/null | tail -n 1)/wcp-result.txt; }
nothing() { ! grep -q insmod $W/stub-calls 2>/dev/null && [ ! -e $W/ra/tmp/wcp/bin ] && ! pgrep -f "$W/ra/tmp/wcp/bin/" >/dev/null && ! grep -q "load log started" $RES $W/ra/tmp/wcp/result.log 2>/dev/null; }
if sec archive; then
echo "== run.sh: the archive at the start of the test boot (damaged, cannot be unpacked, no RAM disk)"
echo "... WCPDEV-WRAPPER-1 /tmp/wcp/stock/libCarPlayPlatformDevice.so ..." > $W/ra/opt/lib/libCarPlayPlatformDevice.so
cp $W/ra/opt/wcp/wifi.tar.gz $W/wifi.real
# the archive's failure leaves out only what is in it: wifi.tar.gz the Wi-Fi driver (8821cu); the other modules
# are loaded, wcpd starts, the test runs to its end.
wifionly() { grep -q "skipped 8821cu: wifi.tar.gz is not unpacked" $RES && ! grep -q 8821cu.ko $W/stub-calls && grep -q "insmod $W/ra/tmp/wcp/bin/btusb.ko" $W/stub-calls && grep -q "^== programs: 9 start-up files" $RES && grep -q "== DONE" $RES && [ ! -e $W/ra/tmp/wcp/bin ] && [ -z "$(ls -d $W/ra/tmp/wcp/xa* 2>/dev/null)" ] && ! pgrep -f "$W/ra/tmp/wcp/bin/" >/dev/null && [ "$(grep -c "wifi.tar.gz NOT unpacked" $RES)" = 1 ] && ! grep -q "programs.tar.xz NOT unpacked" $RES && grep -q "load log started" $RES; }
# a start-up file found bad when it is about to be used: the start stops there (the modules loaded until then stay)
stopped() { grep -q "^== start stopped: .*$1" $RES && grep -q "== DONE" $RES && [ ! -e $W/ra/tmp/wcp/bin ] && [ -z "$(ls -d $W/ra/tmp/wcp/xa* 2>/dev/null)" ] && ! pgrep -f "$W/ra/tmp/wcp/bin/" >/dev/null && ! grep -q "load log started" $RES && ! grep -q "wcpd (pid" $RES && grep -q "start stopped" $RES; }
printf X | dd of=$W/ra/opt/wcp/wifi.tar.gz bs=1 seek=100 conv=notrunc 2>/dev/null; tboot
check "wifi.tar.gz damaged on flash (one byte): logged, no 8821cu, the rest runs" 'grep -q "wifi.tar.gz NOT unpacked: .*wifi.tar.gz is missing or damaged" $RES && wifionly'
rm $W/ra/opt/wcp/wifi.tar.gz; tboot
check "wifi.tar.gz missing: the same" 'grep -q "wifi.tar.gz NOT unpacked: .*missing or damaged" $RES && wifionly'
cp $W/wifi.real $W/ra/opt/wcp/wifi.tar.gz
# the four-tool program on flash (ui/hmiprep: rtk-btfw, wcp-eject, wcp-racecalm, hmiprep), checked like a fast/
# file before it is linked into RAM as rtk-btfw (the Bluetooth files' background check)
cp -p $W/ra/opt/wcp/ui/hmiprep $W/multi.real
printf X | dd of=$W/ra/opt/wcp/ui/hmiprep bs=1 seek=1000 conv=notrunc 2>/dev/null; tboot
check "the four-tool program damaged on flash (ui/hmiprep, one byte; needed as rtk-btfw): logged, the start stops before wcpd, nothing of ours left" 'stopped "/opt/wcp/ui/hmiprep is missing or damaged" && grep -q "start-up programs (bt): .*/opt/wcp/ui/hmiprep is missing or damaged" $RES'
cp -p $W/multi.real $W/ra/opt/wcp/ui/hmiprep; chmod 644 $W/ra/opt/wcp/ui/hmiprep; tboot
check "ui/hmiprep not executable on flash: the same" 'stopped "/opt/wcp/ui/hmiprep is not executable"'
chmod 755 $W/ra/opt/wcp/ui/hmiprep
# the start-up programs are plain files on flash (fast/), each checked just before it is needed
cp -p $W/ra/opt/wcp/fast/hostapd $W/hostapd.real
printf X | dd of=$W/ra/opt/wcp/fast/hostapd bs=1 seek=1000 conv=notrunc 2>/dev/null; tboot
check "a start-up program damaged on flash (fast/hostapd, one byte; found by the background check): logged, the start stops before wcpd, no load log, nothing of ours left" 'stopped "/opt/wcp/fast/hostapd is missing or damaged" && grep -q "start-up programs (ap): .*/opt/wcp/fast/hostapd is missing or damaged" $RES'
cp -p $W/hostapd.real $W/ra/opt/wcp/fast/hostapd
mv $W/ra/opt/wcp/fast/rtl8821c_config.bin $W/cfg.real; tboot
check "a fast/ file missing on flash (the Bluetooth files' check): the same" 'stopped "/opt/wcp/fast/rtl8821c_config.bin is missing or damaged"'
mv $W/cfg.real $W/ra/opt/wcp/fast/rtl8821c_config.bin
chmod 644 $W/ra/opt/wcp/fast/wcpd; tboot
check "fast/wcpd not executable on flash: the same" 'stopped "/opt/wcp/fast/wcpd is not executable"'
chmod 755 $W/ra/opt/wcp/fast/wcpd
cp -p $W/ra/opt/wcp/fast/rfcomm.ko $W/rfcomm.real
printf X | dd of=$W/ra/opt/wcp/fast/rfcomm.ko bs=1 seek=10 conv=notrunc 2>/dev/null; tboot
check "a module damaged on flash (fast/rfcomm.ko; checked just before insmod; cfg80211 is the first module): the modules before it loaded, it and the rest not, the start stops" 'stopped "/opt/wcp/fast/rfcomm.ko is missing or damaged" && grep -q "insmod $W/ra/tmp/wcp/bin/cfg80211.ko" $W/stub-calls && grep -q "insmod $W/ra/tmp/wcp/bin/bluetooth.ko" $W/stub-calls && ! grep -q "rfcomm.ko\|btusb.ko\|8821cu.ko" $W/stub-calls'
cp -p $W/rfcomm.real $W/ra/opt/wcp/fast/rfcomm.ko
# the unpacking itself fails (hash right): a busybox whose tar stops half-way with status 1 (for one archive)
mkdir -p $W/bbarm; cp $W/ra/opt/wcp/busybox $W/bbarm/busybox      # (busybox only acts as an applet runner under its own name)
printf '#!%s sh\nif [ "$1" = tar ]; then case "$3" in *xa-wifi.tar) %s "$@"; rm -f "$5/8821cu.ko"; echo "tar: short read" >&2; exit 1 ;; esac; fi\nexec %s "$@"\n' "$PWD/$OBBX" "$W/bbarm/busybox" "$W/bbarm/busybox" > $W/ra/opt/wcp/busybox
tboot
check "unpacking wifi.tar.gz fails at run time (tar status 1; in the background): logged with tar's message, the half-unpacked folder removed, no 8821cu, the rest runs" 'grep -q "wifi.tar.gz NOT unpacked: unpacking failed: tar: short read" $RES && wifionly'
printf '#!%s sh\nif [ "$1" = tar ]; then %s "$@"; r=$?; [ -f "$5/8821cu.ko" ] && echo x >> "$5/8821cu.ko"; exit $r; fi\nexec %s "$@"\n' "$PWD/$OBBX" "$W/bbarm/busybox" "$W/bbarm/busybox" > $W/ra/opt/wcp/busybox
rm -f $W/ra/pss2/wcp/verified; tboot
check "the driver comes out of wifi.tar.gz changed (tar status 0): caught by the manifest inside the archive, no 8821cu, the rest runs" 'grep -q "wifi.tar.gz NOT unpacked: 8821cu.ko came out of the archive damaged" $RES && wifionly'
# the unpacking hangs: given up after the time limit (WARCH=2 here, 60 s on the radio), its tar killed
printf '#!%s sh\nif [ "$1" = tar ]; then case "$3" in *xa-wifi.tar) exec %s sleep 30 ;; esac; fi\nexec %s "$@"\n' "$PWD/$OBBX" "$PWD/$OBBX" "$W/bbarm/busybox" > $W/ra/opt/wcp/busybox
t0=$(date +%s); tboot WARCH=2; t1=$(date +%s)
check "wifi.tar.gz's unpacking hangs: given up after the limit (WARCH, 60 s on the radio), its tar killed, no 8821cu, the rest runs" 'grep -q "wifi.tar.gz NOT unpacked: no result within 2 s (unpacking stopped)" $RES && wifionly && ! pgrep -f "$PWD/$OBBX sleep 30" >/dev/null && [ $((t1-t0)) -lt 25 ]'
cp $W/bbarm/busybox $W/ra/opt/wcp/busybox
AT0=$(date +%s); : > $W/no-mount; tboot; rm -f $W/no-mount
[ -z "${RDEBUG:-}" ] || { echo "  (debug noram: tmp=$(ls -A $W/ra/tmp | tr "\n" " ") wcpbind=$(cat $W/wcpbind-calls 2>/dev/null | tr "\n" " ")"; ls -laR $W/ra/tmp | head -30; echo ")"; }
check "normal start without a RAM disk (mount does nothing): boot.sh binds nothing, the handler unpacks, loads and starts nothing, no restart; in the radio's /tmp only boot.sh's trace, the lock and the handler's small settings copy (wcp/card)" '! grep -q "^on" $W/wcpbind-calls 2>/dev/null && ! grep -qE "reboot|insmod" $W/stub-calls 2>/dev/null && [ "$(ls -A $W/ra/tmp | tr "\n" " ")" = "wcp wcp-boot.trace wcp-watch " ] && [ "$(ls -A $W/ra/tmp/wcp)" = card ] && ! grep -q " $W/ra/tmp/wcp tmpfs" $W/ra/proc/mounts && [ $(( $(date +%s) - AT0 )) -lt 30 ]'
# free RAM (MemFree + Cached) below 24 + 64 MiB = 90112 KiB: nothing mounted, bound, unpacked or started by run.sh;
# boot.sh's own limit is 16384 KiB (it only writes a few KiB)
rbd; mem $W/rb 10000 6383; bs $W/rb
check "boot.sh with too little free RAM (16383 KiB): no RAM disk, no bind, nothing in /tmp but the trace" '[ ! -f $W/mount-calls ] && [ ! -f $W/wcpbind-calls ] && [ "$(ls -A $W/rb/tmp)" = wcp-boot.trace ]'
rbd; mem $W/rb 10000 6384; bs $W/rb
check "boot.sh with just enough (16384 KiB): RAM disk and bind as usual" '[ -f $W/mount-calls ] && grep -q "^on" $W/wcpbind-calls'
elif anysel diag realbin normal verify safestart early; then
    echo "... WCPDEV-WRAPPER-1 /tmp/wcp/stock/libCarPlayPlatformDevice.so ..." > $W/ra/opt/lib/libCarPlayPlatformDevice.so
fi
if sec diag; then
echo "== diagnostics (16 Dec 2026): boot.sh's trace in the radio's /tmp on every path; run.sh's diag lines on the card"
TB=$W/rb/tmp/wcp-boot.trace
rbd; echo "130.00 1.00" > $W/rb/proc/uptime; bs $W/rb
check "trace: started at 130 s: the start line, then the reason; nothing bound" '[ "$(grep -c "" $TB)" = 2 ] && sed -n 2p $TB | grep -q "^exit: uptime 130.00 (not < 120 s): not the start-up run$" && [ ! -f $W/wcpbind-calls ]'
rbd; rm $W/rb/proc/uptime; bs $W/rb 2>/dev/null
check "trace: uptime unreadable: reason logged, nothing bound" 'grep -q "^boot.sh start up=? " $TB && grep -q "^exit: uptime unreadable (not < 120 s)" $TB && [ ! -f $W/wcpbind-calls ]'
rbd; rm $W/rb/proc/sys/kernel/random/boot_id; bs $W/rb
check "trace: no boot id: reason logged, nothing bound" 'grep -q " id=empty " $TB && grep -q "^exit: no boot id$" $TB && [ ! -f $W/wcpbind-calls ]'
rbd; mem $W/rb 10000 6000; bs $W/rb
check "trace: too little free RAM: the number in the start line and in the reason" 'grep -q " mem=16000 " $TB && grep -q "^exit: free RAM 16000 KiB (MemFree + Cached) < 16384: no RAM disk, no bind$" $TB'
rbd; : > $W/no-mount; bs $W/rb; rm -f $W/no-mount
check "trace: mount exits 0 but nothing is mounted: status, not in /proc/mounts, folder removed, exit reason" 'grep -q "^ramdisk: mkdir ok; mount status 0 msg=\[\]$" $TB && grep -q "^ramdisk: not in /proc/mounts after mount; folder removed: yes$" $TB && grep -q "^exit: no RAM disk at $W/rb/tmp/wcp: no bind; mounts: none$" $TB'
mkdir -p $W/mfail $W/mlong
printf '#!/bin/sh\necho "mount: mounting wcp on /tmp/wcp failed: Permission denied" >&2\nexit 255\n' > $W/mfail/mount
printf '#!/bin/sh\ni=0; while [ $i -lt 50 ]; do printf eeeeeeeeee >&2; i=$((i+1)); done; exit 1\n' > $W/mlong/mount; chmod +x $W/mfail/mount $W/mlong/mount
rbd; env -i PATH=$W/mfail:$BBPATH R=$W/rb $SH $W/rb/opt/wcp/boot.sh bind
check "trace: mount fails: its exit status and message, exit reason, no bind" 'grep -q "^ramdisk: mkdir ok; mount status 255 msg=\[mount: mounting wcp on /tmp/wcp failed: Permission denied\]$" $TB && grep -q "^exit: no RAM disk" $TB && [ ! -f $W/wcpbind-calls ]'
rbd; env -i PATH=$W/mlong:$BBPATH R=$W/rb $SH $W/rb/opt/wcp/boot.sh bind
check "trace: a 500-byte mount message: the line cut to 200 bytes, no line longer" 'grep -q "^ramdisk: mkdir ok; mount status 1 msg=\[eeee" $TB && [ "$(grep "^ramdisk: mkdir ok" $TB | tr -d "\n" | wc -c)" = 200 ] && ! grep -q ".\{201\}" $TB'
rbd; rm $W/rb/opt/wcp/plugin/wcpdev.so; bs $W/rb
check "trace: plug-in files missing: reason logged" 'grep -q "^exit: plug-in files missing: no bind$" $TB && [ ! -f $W/wcpbind-calls ]'
rbd; i=0; while [ $i -lt 25 ]; do bs $W/rb; i=$((i+1)); done
check "trace: 25 runs in one boot: the file stops at 2048 bytes at most, whole lines only" '[ "$(wc -c < $TB)" -le 2048 ] && [ "$(wc -c < $TB)" -ge 1700 ] && [ "$(tail -c 1 $TB | od -An -c | tr -d " ")" = "\n" ] && [ "$(grep -c "^boot.sh start" $TB)" -ge 3 ]'
rbd; head -c 2040 /dev/zero | tr "\0" a > $TB; bs $W/rb
check "trace: a nearly full trace (2040 bytes) is left as it is; the bind still happens" '[ "$(wc -c < $TB)" = 2040 ] && grep -q "^on" $W/wcpbind-calls'
rbd; rm -rf $W/rb/tmp; : > $W/rb/tmp; bs $W/rb 2>/dev/null
check "trace cannot be written (no /tmp folder): no bind without a RAM disk" '[ ! -f $W/wcpbind-calls ]'
rm -rf $W/rb/tmp; mkdir -p $W/rb/tmp
rm -rf $ST; rm -f $W/ra/card/*
mem $W/ra 600000 100000
# normal mode: free RAM short by the time the handler unpacks (boot.sh's own limit is lower and passes)
rm -f $W/ra/card/*; tboot WPOLLS=0; mem $W/ra 50000 30000; rm -f $W/stub-calls
env -i PATH=$W/stubs:$BBPATH R=$W/ra STEP=0 ROUNDS=0 $SH $W/ra/opt/wcp/run.sh normal; RES=$W/ra/tmp/wcp/result.log
check "normal start, RAM short by the time the handler unpacks: logged with the number, nothing unpacked, nothing loaded or started" 'grep -q "free RAM before unpacking: 80000 KiB" $RES && grep -q "programs NOT unpacked: too little free RAM" $RES && nothing'
mem $W/ra 600000 100000; rm $W/ra/proc/meminfo; tboot
check "free RAM unreadable (no /proc/meminfo): counts as too little: boot.sh binds nothing, nothing started" '! grep -q "^on" $W/wcpbind-calls 2>/dev/null && ! grep -q insmod $W/stub-calls 2>/dev/null && [ ! -e $W/ra/tmp/wcp/bin ]'
mem $W/ra 600000 100000
fi
if sec realbin; then
echo "== the archive with the package's own busybox (the real ARM binary under user-mode emulation)"
mkdir -p $W/realbin $W/realwifi; t0=$(date +%s); $W/ra/opt/wcp/busybox tar -xzf $W/ra/opt/wcp/wifi.tar.gz -C $W/realwifi; wrc=$?; t1=$(date +%s)
check "our busybox unpacks the archive (status 0, $((t1-t0)) s here), every file as its manifest says; wifi.tar.gz only 8821cu.ko (+ its manifest); no programs.tar.xz" '[ $wrc = 0 ] && (cd $W/realwifi && sha256sum -c --status MANIFEST.sha256) && [ "$(ls $W/realwifi | sort | tr "\n" " ")" = "8821cu.ko MANIFEST.sha256 " ] && [ ! -e $W/ra/opt/wcp/programs.tar.xz ]'
cp -p $W/realwifi/8821cu.ko $W/realbin/; rm -rf $W/realwifi
FASTL="cfg80211.ko bluetooth.ko rfcomm.ko btusb.ko wcpd hostapd wcp-vmf rtl8821c_fw.bin rtl8821c_config.bin"
check "on flash in fast/ exactly the start-up programs (every module but 8821cu, wcpd, hostapd, wcp-vmf, the Bluetooth firmware; no crypto modules, rtk-btfw a name of ui/hmiprep), each in the install manifest, the programs executable" '[ "$(ls $W/ra/opt/wcp/fast | sort | tr "\n" " ")" = "$(printf "%s\n" $FASTL | sort | tr "\n" " ")" ] && [ "$(grep -c "  fast/" $W/ra/opt/wcp/MANIFEST.sha256)" = 9 ] && (cd $W/ra/opt/wcp && grep "  fast/" MANIFEST.sha256 | sha256sum -c --status) && [ -x $W/ra/opt/wcp/fast/wcpd ] && [ -x $W/ra/opt/wcp/fast/hostapd ] && [ -x $W/ra/opt/wcp/fast/wcp-vmf ] && [ -x $W/ra/opt/wcp/ui/hmiprep ]'
cp -p $W/ra/opt/wcp/fast/* $W/realbin/   # (the stand-ins below are made for every file of both)
# the four-tool program: every name runs its tool (the real ARM program under user-mode emulation), and an
# unknown name is hmiprep (so /opt/wcpui/hmiprep and any old name of it work as before)
mkdir -p $W/mcall; for n in rtk-btfw wcp-eject wcp-racecalm hmiprep other-name; do ln -sf $W/ra/opt/wcp/ui/hmiprep $W/mcall/$n; done
for n in rtk-btfw wcp-eject wcp-racecalm hmiprep other-name; do a=; [ $n = wcp-racecalm ] && a=--bogus-arg; timeout 20 $W/mcall/$n $a > $W/mcall/$n.out 2>&1; echo $? > $W/mcall/$n.rc; done
check "ui/hmiprep is the four-tool program: run as rtk-btfw, wcp-eject, wcp-racecalm it is that tool (its own usage line and status), as hmiprep or any other name hmiprep" 'grep -q "^usage: rtk-btfw hciN" $W/mcall/rtk-btfw.out && [ "$(cat $W/mcall/rtk-btfw.rc)" = 2 ] && grep -q "^usage: wcp-eject " $W/mcall/wcp-eject.out && [ "$(cat $W/mcall/wcp-eject.rc)" = 1 ] && grep -q "usage: wcp-racecalm " $W/mcall/wcp-racecalm.out && [ "$(cat $W/mcall/wcp-racecalm.rc)" = 2 ] && grep -q "^usage: hmiprep go" $W/mcall/hmiprep.out && grep -q "^usage: hmiprep go" $W/mcall/other-name.out && [ "$(cat $W/mcall/hmiprep.rc)" = "$(cat $W/mcall/other-name.rc)" ] && file -L $W/ra/opt/wcp/ui/hmiprep | grep -q "ARM.*statically linked"'
check "on flash only: scripts, busybox, plug-in, the start-up programs in fast/, the Wi-Fi driver's archive (no programs.tar.xz), the manifest, the native screen's files in ui/ (hmiprep, hmi.patch) and build-info (ui/hmiprep also rtk-btfw, wcp-eject, wcp-racecalm)" '[ "$(tar -tf $PS | grep "[^/]$" | sort | tr "\n" " ")" = "$( { printf "%s\n" wcp/MANIFEST.sha256 wcp/boot.sh wcp/build-info wcp/busybox wcp/plugin/plugin.conf wcp/plugin/wcpbind wcp/plugin/wcpcm.so wcp/plugin/wcpdev.so wcp/wifi.tar.gz wcp/run.sh $UIPF wcp/ui/hmiprep; for f in $FASTL; do echo wcp/fast/$f; done; } | sort | tr "\n" " ")" ]'
# run.sh and boot.sh ship without comments (scripts/package.py strip_sh): every section above ran the shipped
# copies; here: #!/bin/sh first, the radio-era shell (this run's $SH) and bash accept them, they are smaller, and bash
# parses them exactly as the repo copies (declare -f of the text as one function body keeps strings and here-documents)
mkdir -p $W/shipped; tar -xf $PS -C $W/shipped wcp/run.sh wcp/boot.sh
shparse() { bash -c 'eval "wcp_f() {
$(cat "$1")
}" && declare -f wcp_f' _ "$1"; }
for f in run.sh boot.sh; do
check "shipped $f without comments: #!/bin/sh first, sh -n and bash -n accept it, smaller than src/boot/$f, the same parse as src/boot/$f" '[ "$(head -n 1 $W/shipped/wcp/$f)" = "#!/bin/sh" ] && env -i PATH=$BBPATH $SH -n $W/shipped/wcp/$f && bash -n $W/shipped/wcp/$f && [ $(wc -c < $W/shipped/wcp/$f) -lt $(wc -c < src/boot/$f) ] && shparse $W/shipped/wcp/$f > $W/shipped/a && shparse src/boot/$f > $W/shipped/b && [ -s $W/shipped/a ] && cmp -s $W/shipped/a $W/shipped/b'
done
# the rehearsal's sections run our scripts with the emulator's full busybox (dd, od, ...): every
# applet run.sh, boot.sh and full_after.sh call through our own busybox ($B, $TBB) must be in the SHIPPED busybox
tar -xf $PS -C $W/shipped wcp/busybox
# (our busybox has no "busybox" applet, so no --list: each name is run once, "<name>: applet not found" = missing)
grep -ohE '(\$B|"?\$TBB"?) [a-z0-9_]+' src/boot/run.sh src/boot/boot.sh src/boot/full_after.sh | awk '{print $2}' | sort -u > $W/shipped/bb.used
: > $W/shipped/bb.list; : > $W/shipped/bb.missing
for a in $(cat $W/shipped/bb.used) od dd sh ash; do
    if timeout 10 $W/shipped/wcp/busybox $a --help < /dev/null 2>&1 | grep -q "applet not found"; then echo $a >> $W/shipped/bb.missing; else echo $a >> $W/shipped/bb.list; fi
done
check "every applet our scripts run through our busybox (\$B, \$TBB) is in the shipped busybox ($(grep -c '' $W/shipped/bb.used) used; missing: $(grep -vxF -f $W/shipped/bb.list $W/shipped/bb.used | tr '\n' ' '))" '[ "$(grep -c "" $W/shipped/bb.used)" -ge 20 ] && grep -qx sha256sum $W/shipped/bb.list && ! grep -vxF -f $W/shipped/bb.list $W/shipped/bb.used | grep -q .'
check "... and the test itself sees a missing applet: od and dd (not in our busybox) are reported missing" 'grep -qx od $W/shipped/bb.missing && grep -qx dd $W/shipped/bb.missing'
# which Wi-Fi driver ships: an info line only (driver patch 14 ships only after the driver stage; without
# it the driver without that patch goes in). Lines with nat25 (grep -ac): 0 = patch 14 in, 2 = without it
mkdir -p $W/shipped/wifi; tar -xf $PS -C $W/shipped wcp/wifi.tar.gz 2>/dev/null; tar -xzf $W/shipped/wcp/wifi.tar.gz -C $W/shipped/wifi 2>/dev/null
KO8=$(find $W/shipped/wifi -name 8821cu.ko 2>/dev/null | head -n 1); KO8S=?; KO8N=?
[ -n "$KO8" ] && { KO8S=$(wc -c < "$KO8"); KO8N=$(grep -ac nat25 "$KO8"; true); }
echo "  INFO: the shipped 8821cu.ko: $KO8S bytes, $KO8N lines with nat25 (0 = driver patch 14 in; without it 2)"
elif anysel normal verify safestart early; then
    mkdir -p $W/realbin
    gzip -dc $W/ra/opt/wcp/wifi.tar.gz | tar -xf - -C $W/realbin 8821cu.ko   # (the Wi-Fi driver's own archive)
    cp -p $W/ra/opt/wcp/fast/* $W/realbin/   # (and the start-up programs from fast/)
fi

if sec limits; then
echo "== time limits, pid ownership, no FIFO waits"
# run.sh's own functions, cut out of src/boot/run.sh and run in the radio's shell (RSHELL) when one is given
WD=$W/limits; rm -rf $WD; mkdir -p $WD/r/opt/wcp/fast $WD/r/pss2/wcp $WD/r/tmp/run/wcp $WD/r/tmp/wcp
WS=$WD/lim-run.sh   # (the name holds "run.sh": ownkid's word for this script's subshells)
{ echo "R=$WD/r; M=\$R/opt/wcp; T=\$R/tmp/wcp; X=\$T/bin; B=\"$PWD/$BBX\"; RSU=1"
  sed -n '/^ownlive() {/,/^}/p; /^ownpid() {/,/^}/p; /^ownkid() {/,/^}/p; /^tlim() {/,/^}/p' src/boot/run.sh
  cat <<'EOT'
up() { read _u _r < /proc/uptime; echo ${_u%.*}; }
# tlim: a program that ends by itself, its status; one that hangs: KILL after the limit, 124
tlim 5 true; a=$?; tlim 5 sh -c 'exit 3'; b=$?
t0=$(up); tlim 1 sleep 30; c=$?; t1=$(up)
[ "$a:$b:$c" = 0:3:124 ] && [ $((t1 - t0)) -le 3 ] && case "$TLIMW" in "sleep still running after 1 s: killed") ;; *) false ;; esac || { echo "tlim: $a:$b:$c $((t1 - t0)) s '$TLIMW'"; exit 1; }
echo tlim-ok
# ownpid: our pid with our word; the same pid with another program's word (a pid reused) is not ours; a pid that ended
sleep 30 & p=$!; $B usleep 300000   # (the child's command line is the shell's until its exec)
ownpid $p sleep && ! ownpid $p wcpd && ! ownpid "" sleep && ! ownpid 12x sleep || { echo "ownpid live"; exit 1; }
kill $p; wait $p 2>/dev/null
! ownpid $p sleep || { echo "ownpid dead"; exit 1; }
echo ownpid-ok
# ownkid: a child of this shell, yes; a grandchild with the same word (another parent), no
( sleep 30; : ) & k=$!
sh -c 'sleep 30 & echo $! > '"$R"'/gk; wait' & g=$!
n=0; while [ ! -s $R/gk ] && [ $n -lt 50 ]; do $B usleep 100000; n=$((n + 1)); done; gk=$(cat $R/gk); $B usleep 300000
ownkid $k lim-run.sh && ! ownkid $gk sleep && ownpid $gk sleep || { echo "ownkid $k $gk"; exit 1; }
kill $k $gk 2>/dev/null; wait $k $g 2>/dev/null
echo ownkid-ok
EOT
} > $WS
W31SH=sh; [ -z "${RSHELL:-}" ] || W31SH="$PWD/$RSHELL sh"
W31OUT=$( cd $WD && $W31SH $WS 2>&1 ); echo "$W31OUT" | sed 's/^/   /'
check "tlim: status of a program that ends, KILL + 124 for one that hangs (within 3 s for a 1 s limit), said" 'echo "$W31OUT" | grep -q "^tlim-ok$"'
check "ownpid: a pid with our program's name is ours; the same pid with another name (reused) and an ended pid are not (never killed)" 'echo "$W31OUT" | grep -q "^ownpid-ok$"'
check "ownkid: our own subshell is ours; a process with the same name under another parent is not" 'echo "$W31OUT" | grep -q "^ownkid-ok$"'
check "run.sh: no FIFO waits left (no mkfifo, no timed read, no fwinit/mkff/FWF)" '! grep -q "mkfifo\|read -t\|fwinit\|mkff\|FWF" src/boot/run.sh'
check "run.sh: the hang-prone calls have time limits (insmod, rtk-btfw, hci down, ifconfig, route)" 'grep -q "tlim 30 insmod" src/boot/run.sh && grep -q "tlim 30 \$X/rtk-btfw" src/boot/run.sh && grep -q "tlim 10 \$X/wcpd --hci-down" src/boot/run.sh && [ "$(grep -c "tlim 5 \$B ifconfig" src/boot/run.sh)" = 2 ] && grep -q "tlim 5 \$B route" src/boot/run.sh'
check "run.sh: wcpd, udhcpd/hostapd, the log page, the standby watcher and the unpacking killed only after an ownership check" 'grep -q "if ! ownpid \$BT wcpd" src/boot/run.sh && grep -q "pown udhcpd \$DHCP" src/boot/run.sh && grep -q "pown --logserve \$LS" src/boot/run.sh && grep -q "if ownpid \$PW --power-watch" src/boot/run.sh && grep -q "ownkid \$_ak run.sh" src/boot/run.sh && grep -q "ownkid \$_fp run.sh" src/boot/run.sh'
# the same functions with the radio's read: a /proc command line only up to its first NUL (seen in the radio's logs;
# this shell's own read keeps it whole, so a stand-in function takes the built-in's place). Without that, gone() would take
# the live standby watcher ("--power-watch" after the first NUL) as ended and wait for it for ever.
WS4=$WD/cut-test.sh
{ echo "R=$WD/r; M=\$R/opt/wcp; T=\$R/tmp/wcp; X=\$T/bin; B=\"$PWD/$BBX\"; OB=\"$PWD/$OBBX\"; RSU=1"
  sed -n '/^ownlive() {/,/^}/p; /^ownpid() {/,/^}/p; /^zgone() {/,/^}/p; /^cended() {/,/^}/p; /^wcpdup() {/,/^}/p' src/boot/run.sh
  cat <<'EOT'
read() { eval "_rl=\${$#}"; _rv=$($B tr '\0' '\n' | $B head -n 1); eval "$_rl=\$_rv"; [ -n "$_rv" ]; }
IFS= read -r c < /proc/$$/cmdline
case "$c" in *cut-test*) echo "the read stand-in is not in effect: $c"; exit 1 ;; esac
echo cut-on
# a live child whose word is after the first NUL (argv[0] = the busybox), as the standby watcher and udhcpd on the radio
$B sleep 30 & p=$!; $B usleep 300000
IFS= read -r c < /proc/$p/cmdline
case "$c" in *sleep*) echo "the word is in what the stand-in read: $c"; exit 1 ;; esac
ownlive $p sleep && ownpid $p sleep && ! ownlive $p wcpd || { echo "ownlive with the radio's read"; exit 1; }
echo ownlive-cut-ok
# gone()'s look: running = not ended (by its name, or by its word when the name differs); never waited for
pn=; read -r pn < /proc/$p/comm
! cended $p "$pn" nosuchword && ! cended $p othername sleep && ! zgone $p || { echo "cended: a live child taken as ended"; exit 1; }
cended $p othername nosuchword && [ -z "$CWT" ] || { echo "cended: another program on the pid"; exit 1; }
kill $p; $B usleep 300000
cended $p "$pn" sleep && [ "$CWT" = 1 ] || { echo "cended: an ended child"; exit 1; }
wait $p 2>/dev/null
echo cended-ok
# wcpdup (Forget while wcpd is not running): the wireless wcpd names ap.env after its first NUL; found with the
# package busybox's grep (OB, as on the radio) and the name wcpd; the standby watcher is not it. (Other sections may
# run wcpd stand-ins at the same moment: compared with the state before.)
_sb=$B; B=$OB
isw() { n=0; while [ $n -lt 30 ]; do c=; read -r c < /proc/$1/comm; [ "$c" = wcpd ] && return 0; $B usleep 100000; n=$((n + 1)); done; return 1; }
wcpdup; w0=$?
mkdir -p $R/fk; printf '#!/bin/sh\nwhile :; do sleep 1; done\n' > $R/fk/wcpd; chmod 755 $R/fk/wcpd
$R/fk/wcpd --power-watch $R/power & q1=$!; isw $q1
wcpdup; w1=$?
$R/fk/wcpd $R/tmp/run/wcp/ap.env & q2=$!; isw $q2
wcpdup; w2=$?
kill $q2 $q1; wait $q2 $q1 2>/dev/null; B=$_sb; $B usleep 200000
B=$OB; wcpdup; w3=$?; B=$_sb
# (the "not it" part only when no other wcpd with ap.env ran before and after)
[ $w2 = 0 ] && { [ $w0$w3 != 11 ] || [ $w1 = 1 ]; } || { echo "wcpdup: before $w0, watcher $w1, wireless wcpd $w2, after $w3"; exit 1; }
echo wcpdup-ok
EOT
} > $WS4
W34OUT=$( cd $WD && timeout 20 $W31SH $WS4 2>&1 ); echo "$W34OUT" | sed 's/^/   /'
check "ownlive with the radio's read (stops at the first NUL): a live child with its word after argv[0] is ours" 'echo "$W34OUT" | grep -q "^cut-on$" && echo "$W34OUT" | grep -q "^ownlive-cut-ok$"'
check "gone()'s look (cended): a live child is never taken as ended or waited for; a reused pid is ended without a wait; an ended one is reaped" 'echo "$W34OUT" | grep -q "^cended-ok$"'
check "wcpdup: the wireless wcpd (ap.env after the first NUL) is found; the standby watcher is not it" 'echo "$W34OUT" | grep -q "^wcpdup-ok$"'
check "run.sh: gone() waits only on a pid that does not run (no ownlive before a wait); udhcpd/standby watcher by name + word" '! grep -q "ownlive \$PW --power-watch; then" src/boot/run.sh && ! grep -q "ownlive \$DHCP udhcpd; then" src/boot/run.sh && grep -q "cended \$PW wcpd --power-watch" src/boot/run.sh && grep -q "cended \$DHCP busybox udhcpd" src/boot/run.sh'
# ssidof: the car name as a Wi-Fi name (A-Z a-z 0-9 space -, spaces joined, 32 bytes; nothing left = the default)
WS5=$WD/ssid-test.sh
{ sed -n '/^ssidof() {/,/^}/p' src/boot/run.sh
  cat <<'EOT'
d="RCD 330 Air AB12"; n=0
t() { r=$(ssidof "$1" "$d"); [ "$r" = "$2" ] || { echo "ssidof: '$1' gave '$r', not '$2'"; n=1; }; }
t "" "$d"; t "Dad's Golf" "Dads Golf"; t "  Müller  GTI-7 " "Mller GTI-7"; t "Пассат" "$d"; t "Golf.GTI_2" "GolfGTI2"
t "$(printf 'A\tB')" "A B"; t "abcdefghijklmnopqrstuvwxyz01234 5678" "abcdefghijklmnopqrstuvwxyz01234"
t "abcdefghijklmnopqrstuvwxyz0123456789" "abcdefghijklmnopqrstuvwxyz012345"; t 'a[*]b?c\d' "abcd"
[ $n = 0 ] && echo ssidof-ok
EOT
} > $WS5
W35OUT=$( cd $WD && timeout 20 $W31SH $WS5 2>&1 ); echo "$W35OUT" | sed 's/^/   /'
check "ssidof: the car name's Wi-Fi name keeps A-Z a-z 0-9 space -, joins spaces, cuts at 32 bytes; nothing left = the default" 'echo "$W35OUT" | grep -q "^ssidof-ok$"'
fi

rs2() { env -i PATH=$W/stubs2:$BBPATH R=$W/ra STEP=0 ROUNDS=0 WPOLLS=1 WSTEP=0 "$@" $SH $W/ra/opt/wcp/run.sh; }
# wcpd stand-ins: TERM ends it (as wcpd's clean stop does) or is ignored; --hci-down and --power-watch (run.sh's
# standby watcher, copying $W/power-in into the power file) as the real one is called
# from here on the programs are small stand-ins (see repack above): every file of the real archive, as an empty
# module/firmware file or a script that does nothing
mkdir -p $W/ra/xsrc
for f in $(ls $W/realbin) rtk-btfw wcp-eject wcp-racecalm; do   # (+ the four-tool program's names)
    case "$f" in MANIFEST.sha256) ;; *.ko|*.bin) : > $W/ra/xsrc/$f ;; *) printf '#!%s sh\nexit 0\n' "$PWD/$OBBX" > $W/ra/xsrc/$f ;; esac
done
mkw() { # $1 = obey|ignore (TERM)
    { printf '#!%s sh\n' "$PWD/$OBBX"
      printf '[ "$1" = --mfi-test ] && { echo "mfi $*" >> %s/mfi-calls; echo "chip stand-in"; exit 0; }\n' "$W"
      # the quick ACK switch as wcpd gets it in its environment
      printf '[ -z "$1" ] || [ "${1#--}" = "$1" ] && echo "env qa=${WCP_QUICKACK:-unset} hl=${WCP_HITCHLOG:-unset}" >> %s/qa-calls\n' "$W"
      printf '[ "$1" = --hci-down ] && { echo "hci-down $2" >> %s/wcpd-calls; echo "$2 down"; exit 0; }\n' "$W"
      printf 'if [ "$1" = --power-watch ]; then echo "watch $2 $3" >> %s/wcpd-calls; trap "exit 0" TERM; while :; do [ -f %s/power-in ] && echo "state=$(cat %s/power-in)" > "$2"; sleep 0.2; done; fi\n' "$W" "$W" "$W"
      printf 'if [ "$1" = --load-log ]; then echo "loadlog $2" >> %s/load-calls; echo "stand-in load log" > "$2"; trap "echo summary-stand-in >> $2; echo loadterm >> %s/load-calls; exit 0" TERM; while :; do sleep 0.2; done; fi\n' "$W" "$W"
      # the log page: records how it is started; TERM ends it
      printf 'if [ "$1" = --logserve ]; then echo "logserve $*" >> %s/ls-calls; trap "echo lsterm >> %s/ls-calls; exit 0" TERM; while :; do sleep 0.2; done; fi\n' "$W" "$W"
      # the log compressor: the bytes through unchanged (a stand-in), counted
      printf '[ "$1" = --gzip ] && { echo gzip >> %s/gzip-calls; cat; exit 0; }\n' "$W"
      printf 'echo "start $*" >> %s/wcpd-calls\n' "$W"
      [ "$1" = die ] && printf 'echo "[1.00] [wcpd] Bluetooth bring-up failed after 10 tries: Interrupted system call (os error 4)"; exit 4\n'
      printf 'echo "[1.00] [wcpd] discoverable as RCD330 AIR"\n'
      [ "$1" = obey ] && printf 'trap "echo term >> %s/wcpd-calls; exit 0" TERM\n' "$W" || printf 'trap "echo term >> %s/wcpd-calls" TERM\n' "$W"
      printf 'while :; do sleep 1; done\n'; } > $W/ra/xsrc/wcpd
    repack $W/ra
}
wifi_setup() {
    mkdir -p $W/ra/dev $W/ra/sys/class/bluetooth/hci0 $W/stubs2
    ln -sf /dev/urandom $W/ra/dev/urandom
    for c in insmod dmesg mount reboot; do cp $W/stubs/$c $W/stubs2/; done
    printf '#!/bin/sh\necho sync >> %s/sync-calls\n' "$W" > $W/stubs2/sync; chmod +x $W/stubs2/sync
    # (RDEBUG) each sync with its caller's command line and the last lines of run.sh's logs: where an extra one comes from
    [ -z "${RDEBUG:-}" ] || printf '#!/bin/sh\necho sync >> %s/sync-calls\n{ echo "== sync from: $(tr "\\0" " " < /proc/$PPID/cmdline)"; tail -n 1 %s/ra/tmp/wcp/result.log; tail -n 1 %s/ra/card/wcp-status.txt; } >> %s/sync-ctx 2>/dev/null\nexit 0\n' "$W" "$W" "$W" "$W" > $W/stubs2/sync      # the real sleep here: the 12 s are timed
    echo "... WCPDEV-WRAPPER-1 /tmp/wcp/stock/libCarPlayPlatformDevice.so ..." > $W/ra/opt/lib/libCarPlayPlatformDevice.so
    mkdir -p $W/ra/xsrc
    for f in $(ls $W/realbin); do
        case "$f" in MANIFEST.sha256) ;; *.ko|*.bin) : > $W/ra/xsrc/$f ;; *) printf '#!%s sh\nexit 0\n' "$PWD/$OBBX" > $W/ra/xsrc/$f ;; esac
    done
}
if anysel normal verify safestart early; then
    wifi_setup
fi

ED='ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAjY+kEWfS6uAR3sBJKIXGkX5ZNIvEzngqc4sJm//rFG me@laptop'
left() { pgrep -f "$W/ra/(opt/wcp|tmp/wcp/bin)/(wcpd|hostapd|busybox)" >/dev/null; }   # (no dropbearmulti)
# stand-ins: wcpd (mkw above), hostapd, the package busybox's ifconfig/route/udhcpd (no dropbearmulti)
ap_setup() {
    mkw obey
    printf '#!%s sh\necho "hostapd $*" >> %s/net-calls\necho "cwait ${WCP_COUNTRY_WAIT_MS:-unset}" >> %s/net-calls\necho "wcp: country wait ended after 3 ms: time limit (stand-in)"\necho AP-ENABLED\ntrap "exit 0" TERM\nwhile :; do sleep 1; done\n' "$PWD/$OBBX" "$W" "$W" > $W/ra/xsrc/hostapd
    cp $W/ra/opt/wcp/busybox $W/bb-real 2>/dev/null
    printf '#!%s sh\ncase "$1" in ifconfig|route) echo "$*" >> %s/net-calls ;; udhcpd) echo "udhcpd" >> %s/net-calls; trap "exit 0" TERM; while :; do sleep 1; done ;; *) exec %s "$@" ;; esac\n' "$PWD/$OBBX" "$W" "$W" "$PWD/$OBBX" > $W/ra/opt/wcp/busybox
    chmod +x $W/ra/opt/wcp/busybox; repack $W/ra
    mkdir -p $W/ra/sys/class/net/wlan0
}
if anysel normal verify safestart early; then
    ap_setup; rm -rf $W/ra/pss2/wcp/ssh; printf '%s\n' "$ED" > $W/ra/card/wcp-ssh-key.pub   # (the file only gets its one line)
fi
if anysel normal verify safestart early; then
mkdir -p $W/ra/sys/class/net/wlan0 $W/ra/sys/class/bluetooth/hci0
fi


# replug and replug2 (two sections so parallel runs finish sooner): the same set-up each
rp_gone() { rm -rf $W/ra/sys/class/net/wlan0 $W/ra/sys/class/bluetooth/hci0; }
rp_back() { mkdir -p $W/ra/sys/class/net/wlan0 $W/ra/sys/class/bluetooth/hci0; echo $1 > $W/ra/sys/class/net/wlan0/ifindex; }
cnt() { grep -c "$1" $2 2>/dev/null; }
rp_setup() {
    mkw obey
    # the firmware loader records its calls in net-calls too, so the order against hostapd is seen
    printf '#!%s sh\necho "btfw $*" >> %s/net-calls\necho "firmware loaded (stand-in)"\nexit 0\n' "$PWD/$OBBX" "$W" > $W/ra/xsrc/rtk-btfw
    HOK=$W/ra/xsrc/hostapd; cp $HOK $W/hostapd.keep; repack $W/ra
    printf '%s\n' "$ED" > $W/ra/card/wcp-ssh-key.pub
    rp_back 3
}
rp_clean() {
    rm -f $W/ra/card/wcp-ssh-key.pub $W/ra/sys/class/net/wlan0/ifindex; mkdir -p $W/ra/sys/class/net/wlan0 $W/ra/sys/class/bluetooth/hci0
    printf '#!%s sh\nexit 0\n' "$PWD/$OBBX" > $W/ra/xsrc/rtk-btfw; repack $W/ra
}
if anysel normal verify safestart early; then
# (normal, verify, safestart: one radio root; each part sets up the state it needs, so each also runs alone)
rp_setup; rm -f $W/ra/card/wcp-ssh-key.pub
P2=$W/ra/pss2/wcp; NS=$P2/log/summary.txt
mkdir -p $W/ra/pss2; rm -rf $P2 $W/ra/card/* $ST
grep -q " /card " $W/ra/proc/mounts || echo "/dev/mmcblk0p1 /card vfat ro,relatime 0 0" >> $W/ra/proc/mounts
U=$W/ra/sys/bus/usb/devices; rm -rf "${U:?}"/*
nmdev() { mkdir -p "$U/1-1"; echo 0bda > "$U/1-1/idVendor"; echo ${1:-c820} > "$U/1-1/idProduct"; }
nmb() { rm -f $W/wcpd-calls $W/net-calls $W/db-calls $W/load-calls; newboot "$@"; }
nmdbg() { [ -n "${NMDEBUG:-}" ] || return 0; echo "--- DBG $1 newest=$(newest)"; ls -la $W/ra/card/wcp-logs $(newest) $W/ra/tmp/wcp 2>&1 | head -40; ls $P2/log; echo "-- NS"; tail -6 $NS; echo "-- ram result tail"; tail -25 $W/ra/tmp/wcp/result.log; cat $W/wcpd-calls; cat $W/stub-calls 2>/dev/null | tail -5; }
newest() { ls -d $W/ra/card/wcp-logs/[0-9][0-9][0-9] 2>/dev/null | tail -n 1; }
UIP=$W/ra/pss2/wcpui; cp $W/ra/opt/launch.sh $W/ra-launch.keep
uiline() { sed -i 's#^./pwr_agent -o -v &$#[ -f /opt/wcpui/hmi.rec ] \&\& [ -x /opt/wcpui/hmiprep ] \&\& read wcph_up wcph_x < /proc/uptime \&\& [ "${wcph_up%%.*}" -lt 30 ] \&\& { /opt/wcpui/hmiprep go </dev/null >/dev/null 2>\&1 || :; }; ./pwr_agent -o -v \&#' $W/ra/opt/launch.sh; }   # as if installed
hmline() { sed -i 's#^./pwr_agent -o -v &$#[ -f /pss2/wcpui/nativehmi ] \&\& /opt/wcpui/hmiprep go; ./pwr_agent -o -v \&#' $W/ra/opt/launch.sh; }   # as if installed
RQD=$W/ra/tmp/run/wcp; RL=$W/ra/tmp/wcp/result.log
wfor() { i=0; until grep -q "$1" $2 2>/dev/null || [ $i -ge 300 ]; do sleep 0.1; i=$((i+1)); done; }
rq() { echo "$1" > $RQD/request.new; mv $RQD/request.new $RQD/request; }
fi
if sec normal; then
echo "== normal mode (the default; wcp-off, bind every start, with and without the dongle or the card); the start-path card switches (native screen)"
# normal mode is the default: the state a WCPFULL install leaves (mode "normal"), a stored password and one stored
# settings file, as a card's settings files would leave them
mkdir -p $P2/opts; echo normal > $P2/mode; echo normalpass1 > $P2/ap-password; printf 'off\n' > $P2/opts/wcp-video.txt
# a start without the dongle: bound, nothing else (no fail-safe counter)
nmb e01; rs2
check "normal start, no dongle: no fail-safe counter, the plug-in bound, nothing unpacked or loaded, no card log" '[ ! -e $P2/normal-starts ] && grep -q "^on" $W/wcpbind-calls && ! grep -q insmod $W/stub-calls && [ ! -e $W/ra/tmp/wcp/bin ] && [ -z "$(newest)" ] && grep -q "^e01 up=20.00 normal mode: plug-in bound$" $HI && grep -q "start: 5614, normal mode, plug-in bound: yes$" $NS && ! grep -q "fail-safe" $NS'
# a start with the dongle (USB 0bda:c820): the whole dongle side, no end until the rounds run out (ROUNDS: tests only)
nmdev; nmb e02; rs2 STEP=1 TICK=1 ROUNDS=4
NF=$(newest)
check "normal start with the dongle: no counter, bound, unpacked at nice 10, access point with the stored password, wcpd, settings from /pss2 (wcp-video.txt in the RAM card folder)" '[ ! -e $P2/normal-starts ] && grep -q "^on" $W/wcpbind-calls && grep -q "^WCP_PSK=normalpass1$" $W/ra/tmp/run/wcp/ap.env && grep -q "^WCP_CARD_DIR=$W/ra/tmp/wcp/card$" $W/ra/tmp/run/wcp/ap.env && [ "$(cat $W/ra/tmp/wcp/card/wcp-video.txt)" = off ] && [ "$(cnt "^start " $W/wcpd-calls)" = 1 ] && [ "$(cnt "^hostapd " $W/net-calls)" = 1 ] && grep -q "Wi-Fi RCD 330 Air [0-9A-F]\{4\} password: normalpass1 (stored in /pss2/wcp/ap-password)" $NF/wcp-result.txt'
check "... no root-file-system writes after the start window (history: start and bind only; test lines in /pss2/wcp/log/summary.txt); end: stopped, nothing left running" '[ "$(windows)" = 1/1 ] && rootro && ! grep -q "^e02 .*test: started" $HI && grep -q "^e02 up=[0-9.]* test: started; mode translator, plug-in bound: yes, card none; normal mode, dongle seen$" $NS && grep -q "normal mode stopped (end of the loop)" $NS && grep -q "== DONE" $NF/wcp-result.txt && ! left'
check "... the handler wrote its wcp-logs folder onto the empty card: the stored wcp-video.txt kept (an empty card changes nothing on the dongle-in path too)" '[ -d $W/ra/card/wcp-logs ] && [ "$(cat $P2/opts/wcp-video.txt)" = off ]'
# wcp-off while it runs
echo normal > $P2/mode; rm -rf $W/ra/card/wcp-logs
( i=0; until grep -q "^start " $W/wcpd-calls 2>/dev/null || [ $i -ge 300 ]; do sleep 0.1; i=$((i+1)); done; touch $W/ra/card/wcp-off ) &
nmb e05; rs2 STEP=1 TICK=1 ROUNDS=30; wait
check "wcp-off while it runs: mode off (the file says off), wcp-off.done, wireless stopped at the next round (well before 30), said on the card and in the summary, nothing left" '[ "$(cat $P2/mode)" = off ] && [ -f $W/ra/card/wcp-off.done ] && grep -q "wcp-off: normal mode ends" $(newest)/wcp-result.txt && grep -q "normal mode OFF (wcp-off, now wcp-off.done)" $W/ra/card/wcp-status.txt && grep -q "normal mode stopped (wcp-off)" $NS && [ "$(grep -c "^== [0-9.]* wcp-off" $(newest)/wcp-result.txt)" = 1 ] && ! left'
nmb e06; rs2 STEP=1 TICK=1 ROUNDS=2
check "... the next start: normal mode off, nothing bound, nothing started (no card test mode)" '! grep -q "^on" $W/wcpbind-calls 2>/dev/null && [ ! -f $W/wcpd-calls ]'
# (from here every start begins with no fail-safe count, as after a start that ran 2 minutes)
nmb() { rm -f $W/wcpd-calls $W/net-calls $W/db-calls $W/load-calls $P2/normal-starts; newboot "$@"; }
rm -f $P2/ap-password $W/ra/card/wcp-off.done; echo normal > $P2/mode
# no card: the everyday start (normal mode, dongle in, no SD card)
sed -i '/ \/card /d' $W/ra/proc/mounts; n0f=$(ls $W/ra/card/wcp-logs | wc -l)
nmb e11; rs2 STEP=1 TICK=1 ROUNDS=2
check "no card: runs the same, logs in RAM only, nothing written to the card" '[ "$(ls $W/ra/card/wcp-logs | wc -l)" = $n0f ] && [ "$(cnt "^start " $W/wcpd-calls)" = 1 ] && grep -q "== DONE" $W/ra/tmp/wcp/result.log && ! left'
echo "/dev/mmcblk0p1 /card vfat ro,relatime 0 0" >> $W/ra/proc/mounts
# the native screen = VW's /opt/hmi changed ON FLASH: the card switches wcp-nativeui / wcp-nativeui-off /
# wcp-stockhmi write or clear the switch files and start the flash job (hmiprep apply) in the background; wcp-nativehmi
# (an earlier byte-identical copy) is not read. hmiprep is a stand-in here (it records its calls); the real one is ARM.
echo "-- native screen: wcp-nativeui / wcp-nativeui-off / wcp-stockhmi (the flash job in the background), wcp-rescue"
UIP=$W/ra/pss2/wcpui; cp $W/ra/opt/launch.sh $W/ra-launch.keep
hmline32() { cp $W/ra-launch.keep $W/ra/opt/launch.sh; sed -i 's#^./pwr_agent -o -v &$#if [ -f /pss2/wcpui/nativehmi ] \&\& /opt/wcpui/hmiprep go </dev/null >/dev/null 2>\&1; then ./pwr_agent -o -v \& elif false; then :; else ./pwr_agent -o -v \& fi#' $W/ra/opt/launch.sh; }
hmline38() { cp $W/ra-launch.keep $W/ra/opt/launch.sh; sed -i 's#^./pwr_agent -o -v &$#[ -f /opt/wcpui/hmi.rec ] \&\& [ -x /opt/wcpui/hmiprep ] \&\& read wcph_up wcph_x < /proc/uptime \&\& [ "${wcph_up%%.*}" -lt 30 ] \&\& { /opt/wcpui/hmiprep go </dev/null >/dev/null 2>\&1 || :; }; ./pwr_agent -o -v \&#' $W/ra/opt/launch.sh; }   # the current start line (run.sh's hmiline38 keys on it)
hmprep() { rm -rf $UIP $W/ra/card/wcp-nativehmi* $W/ra/card/wcp-stockhmi* $W/ra/card/wcp-nativeui* $W/ra/card/wcp-status.txt $W/apply-calls; mkdir -p $UIP $W/ra/opt/wcpui; : > $UIP/enabled
    printf '#!/bin/sh\n[ "$1" = status ] && echo "native screen STUB-STATUS"\n[ "$1" = apply ] && { echo "apply $*" >> %s/apply-calls; echo "apply: stub done"; }\nexit 0\n' "$W" > $W/ra/opt/wcpui/hmiprep; chmod 755 $W/ra/opt/wcpui/hmiprep
    printf '# wcp-set: test\n# stats 1000 4\nresult %s\n' "$(printf x | sha256sum | cut -c1-64)" > $W/ra/opt/wcpui/hmi.patch; }
afor() { i=0; until grep -q "apply" $W/apply-calls 2>/dev/null || [ $i -ge 50 ]; do sleep 0.1; i=$((i+1)); done; }
hmline38
hmprep; : > $UIP/nativeui; echo "wcphmi 2 size=1" > $W/ra/opt/wcpui/hmi.rec; : > $W/ra/card/wcp-nativeui-off; nmb d0a; rs2; sleep 0.5
check "wcp-nativeui-off: nativeui removed, .done, said (the next start puts VW's file back), no flash job now" '[ ! -e $UIP/nativeui ] && [ -f $W/ra/card/wcp-nativeui-off.done ] && grep -q "^d0a up=[0-9.]* native screen OFF from the next start (wcp-nativeui-off, now .done): the next start runs VW.s hmi rebuilt in RAM and puts VW.s file back onto the flash" $NS && [ ! -e $W/apply-calls ]'
check "... /pss2/wcpui/nativeui-off names the installed hmi.patch (patch=<its SHA-256>): an install of the same build keeps native off" '[ "$(cut -d" " -f1 $UIP/nativeui-off)" = "patch=$(sha256sum $W/ra/opt/wcpui/hmi.patch | cut -c1-64)" ]'
hmprep; rm -f $W/ra/opt/wcpui/hmi.rec; : > $UIP/nativeui; : > $W/ra/card/wcp-stockhmi; nmb d0b1; rs2; sleep 0.5
check "wcp-stockhmi: the same as wcp-nativeui-off (nativeui removed, nativeui-off with the patch SHA-256, no stockhmi), .done, no flash job now" '[ ! -e $UIP/nativeui ] && [ ! -e $UIP/stockhmi ] && grep -q "^patch=[0-9a-f]\{64\} " $UIP/nativeui-off && [ -f $W/ra/card/wcp-stockhmi.done ] && grep -q "^d0b1 up=[0-9.]* native screen OFF from the next start (wcp-stockhmi, now .done)" $NS && [ ! -e $W/apply-calls ]'
hmprep; : > $UIP/nativeui; : > $W/ra/card/wcp-nativeui; nmb d0b2; rs2; sleep 0.5
check "a stray wcp-nativeui: nothing changed (not renamed, native stays on), no flash job" '[ -e $UIP/nativeui ] && [ -f $W/ra/card/wcp-nativeui ] && [ ! -e $W/apply-calls ]'
rm -f $W/ra/card/wcp-nativeui
# the restore-impossible line of this start in wcp-status.txt with the way out
hmprep; printf 'd0f up=9.1 start: restore impossible: undo copy 1 (/opt/wcpui/hmi.undo): missing; undo copy 2 (/pss2/wcpui/hmi.undo): missing (restore pending (t)). The changed hmi (patched) runs; the restore stays pending\n' > $UIP/hmi-history
nmdev; rm -rf $W/ra/card/wcp-logs; nmb d0f; rs2 STEP=1 TICK=1 ROUNDS=2; rm -rf "${U:?}"/*
check "restore impossible in this start: wcp-status.txt says it plainly with the undo reasons and the way out (VW's update, wcp-rescue)" 'grep -q "!! NATIVE SCREEN: RESTORE IMPOSSIBLE in this start: .*undo copy 1 (/opt/wcpui/hmi.undo): missing.*wcp-rescue" $W/ra/card/wcp-status.txt'
# wcp-rescue: VW's updater armed for the next start as the Setup menu does it; once; nothing else written
rsprep() { rm -f $W/ra/card/wcp-rescue* $W/ra/sysupdate/flag.ini $UIP/rescued; : > $UIP/nativeui; mkdir -p $W/ra/sysupdate/mntPoint; rm -f $W/ra/sysupdate/mntPoint/*.tar; printf '[Package]\r\nCURRENT_LANG=0\r\nPACK_NAME=old.tar\r\nPACK_STATUS=OK\r\n[Version]\r\nBT_VER=C210\r\nBAP_VER=V2.25.337.12\r\n' > $W/ra/sysupdate/update_info.ini; }
rsprep; mkdir -p $W/ra/race/mount/base/9_1; : > $W/ra/race/mount/base/9_1/std_plus_pss-6.5inch_5614_VW_PQ_ROW_TEST.tar; cp $W/ra/proc/mounts $W/mounts.keep
echo "/dev/sda1 /race/mount/base/9_1 vfat rw,relatime 0 0" >> $W/ra/proc/mounts; : > $W/ra/card/wcp-rescue; nmb a5c1; rs2; cp $W/mounts.keep $W/ra/proc/mounts; rm -rf $W/ra/race   # (the stick found through /proc/mounts, where the radio mounts media)
check "wcp-rescue: flag.ini = FLAG_UPDATE_HOST, the card file renamed .used, native off + rescued mark" '[ "$(cat $W/ra/sysupdate/flag.ini)" = FLAG_UPDATE_HOST ] && [ -f $W/ra/card/wcp-rescue.used ] && [ ! -e $W/ra/card/wcp-rescue ] && [ ! -e $UIP/nativeui ] && [ -f $UIP/rescued ] && grep -q "^patch=[0-9a-f]\{64\} rescue card used" $UIP/rescued'
check "... update_info.ini as the Setup menu writes it (the stick's package name, NEW, the radio's own BT/BAP versions, LF)" '[ "$(cat $W/ra/sysupdate/update_info.ini)" = "$(printf "[Package]\nCURRENT_LANG=0\nPACK_NAME=std_plus_pss-6.5inch_5614_VW_PQ_ROW_TEST.tar\nPACK_STATUS=NEW\n[Version]\nBT_VER=C210\nBAP_VER=V2.25.337.12")" ] || { od -c $W/ra/sysupdate/update_info.ini | head -20; false; }'
check "... said on the card (wcp-status.txt, wcp-rescue.txt) and in the summary" 'grep -q "rescue armed: restart with the knobs; the radio starts the VW updater with the USB stick, no screen program needed" $W/ra/card/wcp-status.txt && grep -q "^a5c1 up=[0-9.]* rescue armed" $NS && grep -q "rescue armed" $W/ra/card/wcp-rescue.txt || { tail -n 3 $NS; cat $W/ra/card/wcp-rescue.txt; false; }'
check "... written in a write window (root read-only again), no temporary file left" '[ ! -e $W/ra/sysupdate/flag.ini.new ] && [ ! -e $W/ra/sysupdate/update_info.ini.new ] && rootro'
rsprep; printf '[Package]\nCURRENT_LANG=0\nPACK_NAME=old.tar\nPACK_STATUS=OK\n' > $W/ra/sysupdate/update_info.ini; : > $W/ra/card/wcp-rescue; nmb a5c2; rs2
check "wcp-rescue with no package on a stick: the standard WCPFULL name, the text says the WCPFULL stick (name unchanged); no BT/BAP lines when the radio's file has none" 'grep -q "^PACK_NAME=std_plus_pss-6.5inch_5614_VW_PQ_ROW_WCPFULL.tar$" $W/ra/sysupdate/update_info.ini && ! grep -q "_VER=" $W/ra/sysupdate/update_info.ini && grep -q "the rescue expects the WCPFULL stick, file name unchanged" $W/ra/card/wcp-status.txt'
rsprep; nmb a5c3; rs2
check "no wcp-rescue (or a .used one): flag.ini not written" '[ ! -e $W/ra/sysupdate/flag.ini ]'
rm -f $W/ra/sysupdate/flag.ini $W/ra/card/wcp-rescue*; rm -rf $W/ra/sysupdate
rm -f $P2/car-code   # (the names checks are gone: no code kept from the starts above)
hmline38; rm -f $UIP/nativeui
cp $W/ra-launch.keep $W/ra/opt/launch.sh; rm -rf $UIP $W/ra/opt/wcpui/hmiprep $W/ra/card/wcp-nativehmi* $W/ra/card/wcp-stockhmi*
fi
if anysel verify safestart early; then
# the state the normal part leaves (also when it did not run): normal mode on with the stored
# settings, the card in, the radio's own launch.sh, every start begins with no fail-safe count
nmb() { rm -f $W/wcpd-calls $W/net-calls $W/db-calls $W/load-calls $P2/normal-starts; newboot "$@"; }
mkdir -p $P2/opts; [ -f $P2/opts/wcp-video.txt ] || printf 'off\n' > $P2/opts/wcp-video.txt; echo normal > $P2/mode
grep -q " /card " $W/ra/proc/mounts || echo "/dev/mmcblk0p1 /card vfat ro,relatime 0 0" >> $W/ra/proc/mounts
cp $W/ra-launch.keep $W/ra/opt/launch.sh; rm -rf $UIP $W/ra/opt/wcpui/hmiprep $W/ra/opt/wcpui/hmi.patch
fi
if sec verify; then
echo "== the stat record (/pss2/wcp/verified) never lets a changed or damaged file through"
rm -rf "${U:?}"/*; nmdev
# cheap checks: the record in /pss2/wcp/verified (size, modification time, inode + the manifest's hash)
rm -f $P2/verified; nmb e34; rs2 STEP=1 TICK=1 ROUNDS=2; NF=$(newest)
# (the first start writes the record; that the next start uses it is speed only, not checked)
cp -p $W/ra/opt/wcp/fast/hostapd $W/hostapd.new; mv $W/hostapd.new $W/ra/opt/wcp/fast/hostapd
nmb e36; rs2 STEP=1 TICK=1 ROUNDS=2; NF=$(newest)
check "... a file replaced (same bytes and time, new inode: fast/hostapd): that file checked in full again, its record line renewed, the rest by the record" 'grep -q "(ap): 1 file(s) (hostapd) in [0-9]* ms (0 by the stored record, 1 by a full SHA-256; ended up=[0-9.]*)" $NF/wcp-result.txt && grep -q "1 file(s) checked in full this start" $NF/wcp-result.txt && [ "$(grep " fast/hostapd$" $P2/verified | cut -d" " -f4)" = "$(stat -c %i $W/ra/opt/wcp/fast/hostapd)" ] && grep -q "^start " $W/wcpd-calls'
cp -p $W/ra/opt/wcp/fast/hostapd $W/hostapd.keep; printf X | dd of=$W/ra/opt/wcp/fast/hostapd bs=1 seek=1000 conv=notrunc 2>/dev/null
nmb e37; rs2 STEP=1 TICK=1 ROUNDS=2; NF=$(newest)
check "... a file changed on flash (one byte, new modification time): checked in full, found damaged, the start stops as before" 'grep -q "start stopped: .*fast/hostapd is missing or damaged" $NF/wcp-result.txt && ! grep -q "^start " $W/wcpd-calls 2>/dev/null'
cp -p $W/hostapd.keep $W/ra/opt/wcp/fast/hostapd
nmb e38; rs2 STEP=1 TICK=1 ROUNDS=2   # (hostapd's line again: restored file = new inode, full check)
cp -p $W/ra/opt/wcp/wifi.tar.gz $W/wifi.keep; _sz=$(stat -c %s $W/ra/opt/wcp/wifi.tar.gz)
printf X | dd of=$W/ra/opt/wcp/wifi.tar.gz bs=1 seek=$((_sz / 2)) conv=notrunc 2>/dev/null; touch -r $W/wifi.keep $W/ra/opt/wcp/wifi.tar.gz
nmb e39; rs2 STEP=1 TICK=1 ROUNDS=2; NF=$(newest)
[ -z "${RDEBUG:-}" ] || { echo "  (debug e39:"; grep -n "wifi\|8821\|early\|DONE" $NF/wcp-result.txt | head -n 40; grep insmod $W/stub-calls; echo ")"; }
check "... a byte flipped in the middle of wifi.tar.gz with its size, time and inode unchanged (what only UBIFS' own CRC would catch): the record matches, gunzip's CRC32 catches it: not unpacked, no 8821cu, the rest runs" 'grep -q "wifi.tar.gz NOT unpacked: unpacking failed (the archive.s own check): " $NF/wcp-result.txt && ! grep -q "insmod .*8821cu.ko" $W/stub-calls && grep -q "^start " $W/wcpd-calls && grep -q "^== DONE" $NF/wcp-result.txt'
cp -p $W/wifi.keep $W/ra/opt/wcp/wifi.tar.gz; rm -f $W/wifi.keep $W/hostapd.keep $P2/verified
fi
if sec safestart; then
echo "== the start after hung starts (safe start), the early start, the race poller and the safety net, the watcher hang"
rm -f $P2/verified   # (no stat record: the first start here writes it, the later ones use it, also after verify)
echo normal > $P2/mode
# (a watcher loop that stops at its first wait never sees a dongle plugged in after its first look and leaves
# screen requests unanswered) normal mode with our start line, no dongle at the first look: the watcher's own
# waits (rsleep, no WSTEP), a screen request answered while it waits, the dongle on USB ~3.5 s later -> the handler
# starts; no FIFO anywhere
rm -rf "${U:?}"/* $W/ra/card/wcp-logs; echo normal > $P2/mode; uiline   # (our start line: the watcher reads requests)
( i=0; until [ -f $RQD/sys-state ] || [ $i -ge 100 ]; do sleep 0.1; i=$((i+1)); done; sleep 1; rq test-ping; sleep 2; nmdev ) &
nmb e33; rs2 STEP=1 TICK=1 ROUNDS=2 WPOLLS=10 WSTEP=; wait; NF=$(newest); cp $W/ra-launch.keep $W/ra/opt/launch.sh
[ -z "${RDEBUG:-}" ] || { echo "  (debug e33:"; grep "^e33 " $NS | tail -n 8; ls -la $W/ra/tmp $RQD 2>&1 | head -20; echo ")"; }
check "the watcher keeps looking while it waits (no FIFO): a screen request answered in the wait (ignored: no wireless yet), the dongle plugged in after the first looks is seen and the handler starts; no FIFO in the radio's folders" 'grep -q "^e33 .*request from the screen .test-ping. ignored" $NS && grep -q "^e33 .*test: started" $NS && [ -n "$NF" ] && [ -z "$(find $W/ra -type p 2>/dev/null)" ] && ! left'
# the hmi start record and the safe start (WHMIW=1: the watcher's look at /proc/interrupts, off the radio only
# with it; WHMIT: its "stuck" time, 18 s on the radio). Interrupt lines in the kernel's format (synthetic values).
echo "-- hmi's graphics, the start record, the safe start"
HM=$P2/hmi; IRQ=$W/ra/proc/interrupts; nmdev
hmw() { i=0; until grep -q "$1" $HM 2>/dev/null || [ $i -ge 100 ]; do sleep 0.1; i=$((i+1)); done; sleep 0.4; }
irq() { printf '           CPU0       \n 34:        201       GIC  sdma\n 38:  %9s       GIC  imx-ipuv3\n' "$1" > $IRQ; [ -z "${2:-}" ] || printf ' 41:  %9s       GIC\n' "$2" >> $IRQ; printf ' 87:      39755       GIC  i.MX Timer Tick\nErr:          0\n' >> $IRQ; }
mkdir -p $W/ra/pss2/app_data; printf 'ab\0\0\0cd' > $W/ra/pss2/app_data/bt_paired_devs_list
rm -f $HM; irq 76 270; nmb c01; rs2 STEP=1 TICK=1 ROUNDS=2 WHMIW=1; hmw "^up "
check "hmi's graphics seen (the GPU line 41 with a count): record 'up <boot> up=… GPU interrupts 270', said in the summary; the radio's paired-device list logged by size and non-zero bytes only (no contents)" 'grep -q "^up c01 up=20.00 GPU interrupts 270$" $HM && grep -q "^c01 up=20.00 hmi.s graphics started (seen at up=20.00: GPU interrupts 270); the core idle since the watcher.s start: " $NS && grep -q "^c01 up=20.00 radio.s paired-device list: 7 bytes, 4 not zero; previous start.s hmi: no record$" $NS && ! grep -q "abcd\|ab.*cd" $NS && grep -q "^on" $W/wcpbind-calls'
rm -f $W/ra/pss2/app_data/bt_paired_devs_list; irq 30; nmb c02; rs2 STEP=1 TICK=1 ROUNDS=2 WHMIW=1; hmw "^up "
check "... no GPU line, the display's interrupts at 20 or more (the backup sign): 'up', display interrupts 30; the list 'absent'" 'grep -q "^up c02 up=20.00 display interrupts 30$" $HM && grep -q "^c02 up=20.00 radio.s paired-device list: absent; previous start.s hmi: up (c01 up=20.00 GPU interrupts 270)$" $NS'
irq 2; nmb c03; echo 1 > $P2/normal-starts; ( rs2 STEP=1 TICK=1 ROUNDS=2 WHMIW=1 WNMOK=25 ) & RSJ=$!; hmw "^stuck "; wfor "waits for hmi.s graphics" $W/ra/tmp/wcp/result.log
check "... no GPU line and the display at 2 (the hmi start hang) past the 18 s: record 'stuck', said; this start itself is bound; wcpd (VMF, Bluetooth) not started: it waits for hmi's graphics, said" 'grep -q "^stuck c03 up=20.00 no GPU line, display interrupts under 20$" $HM && grep -q "^c03 up=20.00 no sign of hmi.s graphics by 18 s .*marked stuck; one stuck start alone changes nothing: only a second one in a row makes the start after it stock (safe start)" $NS && grep -q "^on" $W/wcpbind-calls && grep -q "wcpd (Bluetooth, the translator) waits for hmi.s graphics (nothing of ours on the radio.s VMF bus before the screen runs)" $W/ra/tmp/wcp/result.log && ! grep -q "^start " $W/wcpd-calls 2>/dev/null'
[ -e $P2/normal-starts ] && NMCW=1 || NMCW=; echo "30.00 1.00" > $W/ra/proc/uptime; sleep 1.5
echo "20.00 1.00" > $W/ra/proc/uptime
irq 2 5; hmw "^up "; wait $RSJ
check "... the graphics come later in the same start (a start woken with the screen off, switched on later): taken back to 'up', said; then wcpd starts; nothing of ours left running" 'grep -q "^up c03 up=20.00 GPU interrupts 5$" $HM && grep -q "after the stuck mark: a slow start, taken back" $NS && grep -q "hmi.s graphics seen (GPU interrupts 5): wcpd (Bluetooth, the translator) starts" $W/ra/tmp/wcp/result.log && grep -q "^start " $W/wcpd-calls && ! pgrep -f "$W/ra/opt/wcp/run.sh" > /dev/null'
irq 2; nmb c04; ( rs2 STEP=1 TICK=1 ROUNDS=2 WHMIW=1 ) & RSJ=$!; hmw "^stuck "; pkill -f "$W/ra/opt/wcp/run.sh" 2>/dev/null; wait $RSJ 2>/dev/null; sleep 0.3
# one start that went off still 'stuck' is not enough for a safe start: two in a row
irq 2; nmb c04b; ( rs2 STEP=1 TICK=1 ROUNDS=2 WHMIW=1 ) & RSJ=$!; hmw "^stuck2 "; wfor "^c04b .*marked stuck" $NS; pkill -f "$W/ra/opt/wcp/run.sh" 2>/dev/null; wait $RSJ 2>/dev/null; sleep 0.3
check "one start went off still 'stuck': the next start is no safe start (bound, no SAFE START); stuck again there: record 'stuck2' (the second in a row), said (the stuck2 text)" 'grep -q "^on" $W/wcpbind-calls && ! grep -q "^c04b .*SAFE START" $NS && grep -q "^stuck2 c04b up=20.00 no GPU line, display interrupts under 20$" $HM && grep -q "^c04b up=20.00 no sign of hmi.s graphics by 18 s .*marked stuck; the second stuck start in a row (stuck2): the next start runs stock (safe start) unless they still come in this start" $NS'
irq 76 270; nmb c05; rs2 STEP=1 TICK=1 ROUNDS=2 WHMIW=1; hmw "^safe-up "; NF=$(newest)
check "safe start: the previous two starts went off still 'stuck' (record 'stuck2'): nothing bound (no plug-in, connect_mgr filter or CarPlay start in order), no wireless, no race poller; said in the summary and history; record 'safe-…'" '! grep -q "^on\|^cm\|^cp" $W/wcpbind-calls 2>/dev/null && [ ! -f $W/wcpd-calls ] && ! grep -q insmod $W/stub-calls 2>/dev/null && grep -q "^c05 up=20.00 SAFE START: hmi showed no graphics in the previous start (stuck2 c04b up=20.00 no GPU line, display interrupts under 20): this start runs stock" $NS && grep -q "^c05 up=20.00 safe start (hmi showed no graphics in the previous start, c04b): nothing bound, no wireless in this start" $HI && grep -q "^safe-up c05 " $HM'
nmb c06; rs2 STEP=1 TICK=1 ROUNDS=2 WHMIW=1; hmw "^up c06"
check "... the start after a safe start is normal again (bound, wireless), even if the safe start had shown nothing" 'grep -q "^on" $W/wcpbind-calls && grep -q "^start " $W/wcpd-calls && ! grep -q "^c06 .*SAFE START" $NS'
echo "start c07 up=20.00 watcher pid 1" > $HM; nmb c08; rs2 STEP=1 TICK=1 ROUNDS=2
check "... a start that went off before 18 s (record still 'start'): no safe start (a short start is not a hang)" 'grep -q "^on" $W/wcpbind-calls && ! grep -q "^c08 .*SAFE START" $NS'
echo "up c08 up=20.00 GPU interrupts 9" > $HM; nmb c09; rs2 STEP=1 TICK=1 ROUNDS=2
check "... a drive that went off normally (record 'up'): no safe start" 'grep -q "^on" $W/wcpbind-calls && ! grep -q "^c09 .*SAFE START" $NS'
# there is one start order (no wcp-faststart early start at nice 10)
echo "-- the start order (wcp-faststart removed)"
printf '#!/bin/sh\necho "renice $*" >> %s/renice-calls\n' "$W" > $W/renice-stub; chmod +x $W/renice-stub
RLW=$W/ra/tmp/wcp/result.log
lno() { grep -n "$1" $2 2>/dev/null | head -n 1 | cut -d: -f1; }   # the first line with $1 (empty: none)
fbefore() { _a=$(lno "$1" $3); _b=$(lno "$2" $3); [ -n "$_a" ] && [ -n "$_b" ] && [ "$_a" -lt "$_b" ]; }
echo normal > $P2/mode; rm -f $P2/normal-starts $HM $W/renice-calls; nmdev
rm -f $W/renice-calls; irq 2; nmb fa3; ( rs2 STEP=1 TICK=1 ROUNDS=2 WHMIW=1 WRENICE=$W/renice-stub ) & RSJ=$!; wfor "waits for hmi.s graphics" $RLW; sleep 0.5
check "the start (wcp-faststart gone): called after the window (old stamps; with the early dongle start's stamp), normal priority, no window wait, wcpd first (it waits for the graphics, no access point yet)" 'grep -q "^== start stamps: bind done up=[0-9.]*; root write window closed up=[0-9.]*; early dongle start started up=[0-9.]* (pid [0-9]*); handler called up=[0-9.]*; handler started up=" $RLW && [ ! -s $W/renice-calls ] && ! grep -q "^== [0-9.]* early start: \|then the access point, then wcpd" $RLW && ! grep -q "^hostapd " $W/net-calls 2>/dev/null'
irq 2 5; hmw "^up "; wait $RSJ
check "... then wcpd, then the access point" 'grep -q "^start " $W/wcpd-calls && grep -q "^hostapd " $W/net-calls && [ ! -s $W/renice-calls ]'
rm -rf "${U:?}"/*; rm -f $W/renice-calls; irq 2; nmb fa4; rs2 STEP=1 TICK=1 ROUNDS=2 WHMIW=1 WRENICE=$W/renice-stub; sleep 0.5
check "no dongle on USB: no early start, no handler, no renice" '! grep -q "start stamps" $RLW 2>/dev/null && [ ! -s $W/renice-calls ] && [ ! -f $W/wcpd-calls ]'
# no early start in a safe start (nothing bound)
irq 76 270; echo "stuck2 cx up=20.00 x" > $HM; rm -f $W/renice-calls; nmb fa5; rs2 STEP=1 TICK=1 ROUNDS=2 WHMIW=1; sleep 0.5
check "a safe start: no early start (nothing bound, no handler, no low priority)" '! grep -q "start stamps\|early start" $RLW 2>/dev/null && [ ! -f $W/wcpd-calls ] && ! grep -q "^on" $W/wcpbind-calls 2>/dev/null && [ ! -e $W/ra/tmp/wcp/fs-low ] && [ ! -f $W/renice-calls ]'
rm -f $HM
rm -rf $W/ra/proc/45[0-9][0-9] $W/renice-calls; nmdev
rm -f $HM $IRQ; pkill -f "$W/ra/opt/wcp/run.sh" 2>/dev/null
# the race poller (WRACE=1: off the radio only with it) and the safety net, with the watcher alone (test mode)
echo "-- the race poller (carplay_App's connection to carplayd) and the safety net"
rm -f $P2/mode; rm -rf "${U:?}"/*; mkdir -p $W/ra/proc/net $W/cpa
# (the safety net restarts carplay_App only once hmi's graphics are seen: the GPU line here, taken away in p5b)
printf '           CPU0       \n 38:         76       GIC  imx-ipuv3\n 41:        270       GIC\nErr:          0\n' > $W/ra/proc/interrupts
RL2=$W/ra/tmp/wcp-race.log
TCPH="  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode"
TCPL="   0: 00000000:0E8A 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 1001 1 00000000 100 0 0 10 0"
TCPE="   1: 0100007F:0E8A 0100007F:ED1D 01 00000000:00000000 00:00000000 00000000     0        0 1002 1 00000000 20 4 30 10 -1"
pstop() { : > $W/ra/tmp/wcp-race.stop; i=0; while pgrep -f "$W/ra/opt/wcp/run.sh" > /dev/null && [ $i -lt 100 ]; do sleep 0.1; i=$((i+1)); done; }
pcl() { pkill -f "$W/cpa/carplay_App" 2>/dev/null; sleep 0.3; for _l in $W/ra/proc/[0-9]*; do [ -L "$_l" ] && rm -f "$_l"; done; rm -f $W/cpa-calls $W/ra/sys/class/net/usb0/operstate $W/ra/card/wcp-nocpwatch; }
printf '#!/bin/sh
echo "start $$ $(pwd) CPV=${CPV:-}" >> %s/cpa-calls
echo "env $(env | grep -v "^PWD=\\|^OLDPWD=\\|^SHLVL=\\|^_=" | sort | tr "\\n" " ")" >> %s/cpa-calls
ln -s /proc/$$ %s/ra/proc/$$
trap "echo term $$ >> %s/cpa-calls; rm -f %s/ra/proc/$$; exit 0" TERM
while :; do sleep 0.2; done
' "$W" "$W" "$W" "$W" "$W" > $W/cpa/carplay_App; chmod 755 $W/cpa/carplay_App
cpa1() { ( cd $W/ra/opt && CPV=x exec $W/cpa/carplay_App ) > /dev/null 2>&1 & i=0; until grep -q "^start " $W/cpa-calls 2>/dev/null || [ $i -ge 50 ]; do sleep 0.1; i=$((i+1)); done; }
printf '%s
%s
%s
' "$TCPH" "$TCPL" "$TCPE" > $W/ra/proc/net/tcp
nmb p1; rs2 WRACE=1; wfor "race decided" $RL2; pstop
check "race poller: carplay_App connected to carplayd (an ESTABLISHED line with port 3722 in /proc/net/tcp): decided at once (/tmp/wcp-race 'connected up=20.00'), logged; no priority change of ours" '[ "$(cat $W/ra/tmp/wcp-race)" = "connected up=20.00" ] && grep -q "up=20.00 race decided: connected (the poller.s own CPU so far: [0-9]* tick(s) of 10 ms, [0-9]* look(s))$" $RL2 && ! grep -q "nice 19\|second look" $RL2 && grep -q "race poller started" $RL2'
printf '%s
%s
' "$TCPH" "$TCPL" > $W/ra/proc/net/tcp
nmb p3; rs2 WRACE=1; sleep 1; [ -f $W/ra/tmp/wcp-race ] && echo early > $W/p3-early; echo "26.00 1.00" > $W/ra/proc/uptime; wfor "timeout" $RL2; pstop
check "... neither (carplayd only listens): undecided at first, 'timeout' at 25 s of uptime" '[ ! -f $W/p3-early ] && [ "$(cat $W/ra/tmp/wcp-race)" = "timeout up=26.00" ] && grep -q "race not decided by 25 s of uptime: timeout" $RL2'
rm -f $W/p3-early
printf '%s\n%s\n' "$TCPH" "$TCPL" > $W/ra/proc/net/tcp
# the safety net: carplay_App alive, carplayd listening, no connection after WCPWAIT (20 s on the radio, 1 s here)
pcl; nmb p4; cpa1; rs2 WRACE=1 WCPWAIT=1 WCPAPP=$W/cpa/carplay_App; sleep 1
echo "26.00 1.00" > $W/ra/proc/uptime; wfor "restart 1 of at most 2" $RL2; i=0; until [ "$(cnt "^start " $W/cpa-calls)" = 2 ] || [ $i -ge 60 ]; do sleep 0.1; i=$((i+1)); done; sleep 1.6
echo "28.00 1.00" > $W/ra/proc/uptime; wfor "restart 2 of at most 2" $RL2; i=0; until [ "$(cnt "^start " $W/cpa-calls)" = 3 ] || [ $i -ge 60 ]; do sleep 0.1; i=$((i+1)); done; sleep 1.6
echo "34.00 1.00" > $W/ra/proc/uptime; wfor "restarted twice already" $RL2; sleep 0.5
[ -z "${RDEBUG:-}" ] || { echo "  (debug p4:"; cat $RL2 $W/cpa-calls; echo ")"; }
check "safety net: carplay_App without a connection while carplayd listens: stopped (TERM) and started again as start_carplay.sh does (its folder, exactly its old environment), at most twice, then left alone; logged" '[ "$(cnt "^start " $W/cpa-calls)" = 3 ] && [ "$(cnt "^term " $W/cpa-calls)" = 2 ] && [ "$(grep "^start " $W/cpa-calls | sed -n 2p | cut -d" " -f3-)" = "$W/ra/opt CPV=x" ] && [ "$(grep "^start " $W/cpa-calls | sed -n 3p | cut -d" " -f3-)" = "$W/ra/opt CPV=x" ] && [ "$(grep "^env " $W/cpa-calls | sed -n 3p)" = "$(grep "^env " $W/cpa-calls | sed -n 1p)" ] && grep -q "cpwatch: carplay_App started again (pid [0-9]*, folder /opt, [1-9][0-9]* environment lines)" $RL2 && grep -q "not restarted: restarted twice already" $RL2 && grep -q "race poller started (pid [0-9]*): .*safety net on" $RL2'
pcl; mv $W/ra/proc/interrupts $W/irq.keep; printf ' 38:          2       GIC  imx-ipuv3\n' > $W/ra/proc/interrupts
nmb p5b; cpa1; rs2 WRACE=1 WCPWAIT=1 WCPAPP=$W/cpa/carplay_App; sleep 1; echo "26.00 1.00" > $W/ra/proc/uptime; wfor "not restarted" $RL2; sleep 1.5; pstop; P5B=$(cat $RL2); mv $W/irq.keep $W/ra/proc/interrupts
check "the safety net while hmi shows no graphics (no GPU line, display at 2): carplay_App never restarted, said why" '[ "$(cnt "^start " $W/cpa-calls)" = 1 ] && ! grep -q "^term " $W/cpa-calls && echo "$P5B" | grep -q "not restarted: hmi shows no graphics yet: no restart of radio programs before that"'
pcl; nmb p6; mkdir -p $W/ra/sys/class/net/usb0; echo up > $W/ra/sys/class/net/usb0/operstate; cpa1; rs2 WRACE=1 WCPWAIT=1 WCPAPP=$W/cpa/carplay_App; sleep 1; echo "26.00 1.00" > $W/ra/proc/uptime; wfor "not restarted" $RL2; sleep 0.5; pstop
check "... cable CarPlay (usb0 has a link): never restarted" '[ "$(cnt "^start " $W/cpa-calls)" = 1 ] && ! grep -q "^term " $W/cpa-calls && grep -q "not restarted: cable CarPlay (usb0 has a link)" $RL2'
pcl; printf '%s
' "$TCPH" > $W/ra/proc/net/tcp; nmb p7; cpa1; rs2 WRACE=1 WCPWAIT=1 WCPAPP=$W/cpa/carplay_App; sleep 1; echo "40.00 1.00" > $W/ra/proc/uptime; sleep 2; pstop
check "... carplayd not listening at all (not started yet): never restarted" '[ "$(cnt "^start " $W/cpa-calls)" = 1 ] && ! grep -q "cpwatch" $RL2'
pcl; printf '%s
%s
%s
' "$TCPH" "$TCPL" "$TCPE" > $W/ra/proc/net/tcp; nmb p8; cpa1; rs2 WRACE=1 WCPWAIT=1 WCPAPP=$W/cpa/carplay_App; wfor "race decided" $RL2; sleep 0.5
pstop
check "... connected: the poller ends at once, never a restart" '[ "$(cnt "^start " $W/cpa-calls)" = 1 ] && ! grep -q "cpwatch" $RL2 && grep -q "race decided: connected" $RL2'
# the radio's CarPlay start in order (wcpbind cp: our line in start_carplay.sh): decided when carplayd listens
pcl; printf '%s\n%s\n' "$TCPH" "$TCPL" > $W/ra/proc/net/tcp; cp -p $W/ra/opt/start_carplay.sh $W/scp.keep 2>/dev/null
printf './carplayd &\n/opt/wcp/plugin/wcpbind cpwait # WCPCPS-WAIT-1 (test)\n./carplay_App &\n' > $W/ra/opt/start_carplay.sh
nmb p9; mkdir -p $W/ra/tmp/wcp; echo "12.10 [9] cpwait: carplayd listens on TCP 3722 after 340 ms (17 look(s)): carplay_App starts now" > $W/ra/tmp/wcp/wcpbind.log
rs2 WRACE=1; wfor "race decided" $RL2; sleep 1.5; printf '%s\n%s\n%s\n' "$TCPH" "$TCPL" "$TCPE" > $W/ra/proc/net/tcp; wfor "start in order:" $RL2; pstop
check "start in order (our wait line in start_carplay.sh): decided when carplayd listens ('listen'); the poller goes on until the connection and logs the wait's result" '[ "$(cat $W/ra/tmp/wcp-race)" = "listen up=20.00" ] && grep -q "carplayd listening (CarPlay start in order: on)" $RL2 && grep -q "race decided: listen (carplayd listens; carplay_App starts after it: start in order)" $RL2 && grep -q "start in order: .*cpwait: carplayd listens on TCP 3722 after 340 ms" $RL2'
if [ -f $W/scp.keep ]; then mv $W/scp.keep $W/ra/opt/start_carplay.sh; else rm -f $W/ra/opt/start_carplay.sh; fi; rm -f $W/ra/tmp/wcp/wcpbind.log
# start in order, but its wait ended before carplayd listened: carplay_App missed carplayd; restarted 1 s after
# carplayd listens (not after WCPWAIT, 20 s here)
pcl; printf '%s\n%s\n' "$TCPH" "$TCPL" > $W/ra/proc/net/tcp; cp -p $W/ra/opt/start_carplay.sh $W/scp.keep 2>/dev/null
printf './carplayd &\n/opt/wcp/plugin/wcpbind cpwait # WCPCPS-WAIT-1 (test)\n./carplay_App &\n' > $W/ra/opt/start_carplay.sh
nmb p12; mkdir -p $W/ra/tmp/wcp; echo "12.42 [935] cpwait: carplayd NOT listening on TCP 3722 after 3010 ms: carplay_App starts anyway (run.sh's safety net watches)" > $W/ra/tmp/wcp/wcpbind.log
cpa1; rs2 WRACE=1 WCPWAIT=20 WCPAPP=$W/cpa/carplay_App; sleep 1.5; echo "21.50 1.00" > $W/ra/proc/uptime; wfor "restart 1 of at most 2" $RL2; i=0; until [ "$(cnt "^start " $W/cpa-calls)" = 2 ] || [ $i -ge 60 ]; do sleep 0.1; i=$((i+1)); done; pstop
[ -z "${RDEBUG:-}" ] || { echo "  (debug p12:"; cat $RL2 $W/cpa-calls; echo ")"; }
check "start in order, its wait ended before carplayd listened: carplay_App restarted 1 s after carplayd listens (not after 20 s), said why" '[ "$(cnt "^start " $W/cpa-calls)" = 2 ] && [ "$(cnt "^term " $W/cpa-calls)" = 1 ] && grep -q "carplay_App missed carplayd; restarted 1 s after carplayd listens" $RL2 && grep -q "has no connection to carplayd.s TCP 3722 after 1 s (carplayd listening for 1 s): restart 1 of at most 2" $RL2'
if [ -f $W/scp.keep ]; then mv $W/scp.keep $W/ra/opt/start_carplay.sh; else rm -f $W/ra/opt/start_carplay.sh; fi; rm -f $W/ra/tmp/wcp/wcpbind.log; echo "20.00 1.00" > $W/ra/proc/uptime
pcl; rm -f $W/ra/proc/net/tcp $W/ra/proc/interrupts; rm -rf $W/cpa
fi
if sec early; then
echo "== the early dongle start (run.sh early, after the watcher's root write window; one insmod per module)"
rm -rf $P2 $W/ra/card/wcp-logs; mkdir -p $P2/opts; echo normal > $P2/mode; echo earlypass1 > $P2/ap-password
mkdir -p $W/ra/sys/class/net/wlan0 $W/ra/sys/class/bluetooth/hci0; echo 7 > $W/ra/sys/class/net/wlan0/ifindex
EL=$W/ra/tmp/wcp/early
ecnt() { grep -c "/$1.ko" $W/stub-calls 2>/dev/null; }
eonce() { for _m in cfg80211 bluetooth rfcomm btusb 8821cu; do [ "$(ecnt $_m)" = 1 ] || return 1; done; }
# e1: the dongle in from the start: the early start loads everything, the handler uses it
nmdev; nmb f01; rs2 STEP=1 TICK=1 ROUNDS=4
[ -z "${RDEBUG:-}" ] || { echo "  (debug f01:"; cat $EL/log $EL/done; grep -i "early\|loading\|H0" $RL; cat $W/stub-calls; cat $W/net-calls; echo ")"; }
check "early start, dongle in: it ran after the root write window (stamped in the start line), ended ok, each module loaded exactly once (all from its own folder), the handler loaded none itself" '[ "$(cut -d" " -f1 $EL/done)" = ok ] && eonce && ! grep -q "insmod $W/ra/tmp/wcp/bin/" $W/stub-calls && grep -q "insmod $W/ra/tmp/wcp/early/bin/8821cu.ko rtw_country_code=GB rtw_power_mgnt=0" $W/stub-calls && grep -q "start stamps: .*root write window closed up=[0-9.]*; early dongle start started up=" $RL && [ "$(grep -c "remount,ro /$" $W/stub-calls)" -ge 1 ]'
check "... the handler waited for it, took its log, skipped every insmod (done by the early start), its early up and its Bluetooth firmware (loaded once); wcpd started; H0 stamps logged" 'grep -q "early dongle start: waited here [0-9]* ms; its end: ok" $RL && [ "$(grep -c "^loading [a-z0-9]*: done by the early start at up=[0-9.]*: result 0$" $RL)" = 5 ] && grep -q "wlan0 up early: done by the early start (exit 0" $RL && grep -q "Bluetooth firmware: loaded by the early start" $RL && [ "$(grep -c "^btfw " $W/net-calls)" = 1 ] && grep -q "^start " $W/wcpd-calls && grep -q "^== H0 preamble stamps: handler=" $RL && grep -q "^== H0 [0-9.]* modules" $RL && ! left'
# e2: a module that does not check out: the early start stops before it (no claim), the handler meets the same check
cp -p $W/ra/opt/wcp/fast/rfcomm.ko $W/rfcomm.real; printf X | dd of=$W/ra/opt/wcp/fast/rfcomm.ko bs=1 seek=10 conv=notrunc 2>/dev/null
nmb f02; rs2 STEP=1 TICK=1 ROUNDS=2
check "early start, fast/rfcomm.ko damaged: it stopped without claiming rfcomm; the handler's own check stopped the start (as without the early start); rfcomm, btusb and 8821cu never loaded, the first two once" 'grep -q "^stopped: .*/opt/wcp/fast/rfcomm.ko is missing or damaged" $EL/done && [ ! -e $EL/r-rfcomm ] && [ "$(ecnt cfg80211)" = 1 ] && [ "$(ecnt bluetooth)" = 1 ] && [ "$(ecnt rfcomm)" = 0 ] && [ "$(ecnt 8821cu)" = 0 ] && grep -q "^== start stopped: .*/opt/wcp/fast/rfcomm.ko is missing or damaged" $RL && ! left'
cp -p $W/rfcomm.real $W/ra/opt/wcp/fast/rfcomm.ko
# e3: no dongle at the start: nothing early
rm -rf "${U:?}"/*; nmb f03; rs2 STEP=1 TICK=1 ROUNDS=2
check "early start, no dongle at the start: not started (no folder), nothing loaded" '[ ! -e $EL ] && ! grep -q insmod $W/stub-calls 2>/dev/null'
# e4: wcp-earlydongle-off stored: exactly the path without the early start
: > $P2/opts/wcp-earlydongle-off; nmdev; nmb f04; rs2 STEP=1 TICK=1 ROUNDS=4
check "wcp-earlydongle-off stored: no early start (said in the start line), the handler loads each module itself once" '[ ! -e $EL ] && grep -q "early dongle start off (wcp-earlydongle-off)" $RL && eonce && ! grep -q "/early/" $W/stub-calls && grep -q "^loading 8821cu$" $RL && [ "$(grep -c "^btfw " $W/net-calls)" = 1 ] && grep -q "^start " $W/wcpd-calls && ! left'
rm -f $P2/opts/wcp-earlydongle-off
# e5: a stuck early start (its insmod never returns): the handler stops it after its wait and goes on; nothing held up
cp $W/stubs2/insmod $W/insmod.keep
printf '#!/bin/sh\necho "$0 $*" >> %s/stub-calls\ncase "$*" in */early/*) echo $$ >> %s/stuck.pids; exec sleep 600 ;; esac\nexit 0\n' "$W" "$W" > $W/stubs2/insmod; chmod +x $W/stubs2/insmod
# (only this run's hanging stub is killed afterwards: the plain and the 1.20.2 groups run side by side)
# (WEJOIN 8: under a loaded rehearsal machine the early start must reach its hanging insmod first; on the radio 30 s)
nmb f05; t5=$(date +%s); rs2 STEP=1 TICK=1 ROUNDS=2 WEJOIN=8 WEOWN=2; t5=$(( $(date +%s) - t5 ))
echo "   (f05: end '$(cat $EL/done 2>/dev/null)'; insmod calls $(grep -c insmod $W/stub-calls 2>/dev/null); left: $(pgrep -fl "$W/ra/(opt/wcp|tmp/wcp/bin)/(wcpd|hostapd|busybox)" | head -n 3 | tr '\n' ' '))"
for _p in $(cat $W/stuck.pids 2>/dev/null); do kill $_p 2>/dev/null; done; rm -f $W/stuck.pids; cp $W/insmod.keep $W/stubs2/insmod
check "a stuck early start (insmod hangs): the handler stopped it after its wait (WEJOIN), did not load the claimed module, loaded no more modules, still started wcpd; the whole run took ${t5} s (< 30)" 'grep -q "^stopped by the handler after 8 s" $EL/done && grep -q "loading cfg80211: the early start was stopped during its insmod (stopped by the handler after 8 s" $RL && [ "$(grep -c "insmod" $W/stub-calls)" = 1 ] && grep -q "^start " $W/wcpd-calls && [ $t5 -lt 30 ] && ! left'
# e6: "run.sh early" late (uptime >= 120) or a second time: does nothing
nmb f06; mkdir -p $W/ra/tmp/wcp; echo "wcp $W/ra/tmp/wcp tmpfs rw 0 0" >> $W/ra/proc/mounts; echo "130.00 1.00" > $W/ra/proc/uptime
env -i PATH=$W/stubs2:$BBPATH R=$W/ra $SH $W/ra/opt/wcp/run.sh early; echo "20.00 1.00" > $W/ra/proc/uptime
check "run.sh early without the watcher's folder: nothing (no folder, no insmod)" '[ ! -e $EL ] && ! grep -q insmod $W/stub-calls 2>/dev/null'
mkdir -p $EL; echo "130.00 1.00" > $W/ra/proc/uptime; env -i PATH=$W/stubs2:$BBPATH R=$W/ra $SH $W/ra/opt/wcp/run.sh early; echo "20.00 1.00" > $W/ra/proc/uptime
check "run.sh early after 120 s of uptime: stops at once (its end says why), nothing loaded" 'grep -q "^stopped: uptime 130 s" $EL/done && ! grep -q insmod $W/stub-calls 2>/dev/null'
rm -rf $EL
mkdir -p $EL/run; env -i PATH=$W/stubs2:$BBPATH R=$W/ra $SH $W/ra/opt/wcp/run.sh early
check "run.sh early when one already ran (early/run there): nothing" '! grep -q insmod $W/stub-calls 2>/dev/null && [ ! -f $EL/log ]'
rm -rf "${U:?}"/*
fi
if anysel normal verify safestart early; then
rm -rf "${U:?}"/* $P2 $W/ra/card/wcp-logs $W/ra/card/wcp-normal.on $W/ra/card/wcp-status.txt $W/ra/card/wcp-video.txt $W/sys-on $W/sys-off $W/b-size0 $W/b-size1 $W/start-seen $W/rq-ms
rp_clean
fi

if sec wphones; then
echo "== the native screen's start line inside WCPFULL (one line: hmiprep go, then pwr_agent in every case; the screen add-on removed)"
# the start line exactly as full_after.sh writes it (the harness's own copy, not taken from a package)
UG='[ -f /opt/wcpui/hmi.rec ] && [ -x /opt/wcpui/hmiprep ] && read wcph_up wcph_x < /proc/uptime && [ "${wcph_up%%.*}" -lt 30 ] && { /opt/wcpui/hmiprep go </dev/null >/dev/null 2>&1 || :; }; ./pwr_agent -o -v &'
# an earlier version's two lines word for word (the start line with the add-on branch, the check.sh line): an install over
# such a radio takes them out (full_after.sh ui_off) and the add-on's files with them
OLD_GATE='if [ -f /opt/wcpui/hmi.rec ] && { [ ! -x /opt/wcpui/hmiprep ] || ! read wcph_up wcph_x < /proc/uptime || [ "${wcph_up%%.*}" -ge 30 ] || { /opt/wcpui/hmiprep go </dev/null >/dev/null 2>&1; [ $? != 1 ]; }; }; then ./pwr_agent -o -v & elif [ -f /opt/wcpui/libwcpui.so ] && [ -f /opt/wcpui/libwcpui-hmi.so ] && [ -f /pss2/wcpui/enabled ] && [ ! -e /pss2/wcpui/disabled ] && [ ! -e /pss2/wcpui/attempt ] && read wcpui_up wcpui_x < /proc/uptime && [ "${wcpui_up%%.*}" -lt 30 ] && read wcpui_id < /proc/sys/kernel/random/boot_id && { wcpui_k=; [ ! -f /pss2/wcpui/planned ] || read wcpui_k wcpui_x 2>/dev/null < /pss2/wcpui/planned; [ "$wcpui_k" != "$wcpui_id" ]; } && echo "start $wcpui_id" > /pss2/wcpui/attempt; then LD_PRELOAD="/opt/wcpui/libwcpui.so $LD_PRELOAD" ./pwr_agent -o -v & else ./pwr_agent -o -v & fi'
OLD_CHECK='[ -f /opt/wcpui/check.sh ] && /bin/sh /opt/wcpui/check.sh </dev/null >/dev/null 2>&1 &'
AOF="opt/wcpui/libwcpui.so opt/wcpui/libwcpui-hmi.so opt/wcpui/check.sh pss2/wcpui/enabled pss2/wcpui/disabled pss2/wcpui/attempt pss2/wcpui/why pss2/wcpui/start-fails pss2/wcpui/draw-fails pss2/wcpui/stuck-fails pss2/wcpui/planned pss2/wcpui/native-ok"
aoseed() { mkdir -p $1/opt/wcpui $1/pss2/wcpui; for f in $AOF; do echo "old add-on $f" > $1/$f; done; }   # $1 = root: an earlier version's add-on files
aogone() { for f in $AOF; do [ ! -e $1/$f ] || exit 1; done; }
w39lines() { # $1 = root: launch.sh as an earlier version's install left it (start line in place of pwr_agent, check.sh line last)
    { while IFS= read -r l || [ -n "$l" ]; do if [ "$l" = './pwr_agent -o -v &' ]; then printf '%s\n' "$OLD_GATE"; else printf '%s\n' "$l"; fi; done < $1/opt/launch.sh; printf '%s\n' "$OLD_CHECK"; } > $1/opt/launch.sh.w39
    cat $1/opt/launch.sh.w39 > $1/opt/launch.sh; rm -f $1/opt/launch.sh.w39
}
wi8() { cp $W/launch.orig $1/opt/launch.sh; chmod 755 $1/opt/launch.sh; stick $1 $PS; run $1 $W/installF.sh > $1.out 2>&1; }   # a WCPFULL flash (the updater puts the update file's launch.sh first)
wfresh() { newroot $1 $PS; run $1 $W/installF.sh > $1.out 2>&1; }
SU=$W/wui; rm -rf $SU; mkdir -p $SU; tar -xf $PS -C $SU wcp/ui                            # the package's two native screen files
wonly() { [ "$(grep -c /opt/wcpui/ $1/opt/launch.sh)" = 0 ] && cmp -s $1/opt/launch.sh $W/launch.w && grep -q "^CUSTM_PQ=$MKF.$" $1/pss1/stdplus.ini && [ -f $1/opt/wcp/run.sh ]; }   # wireless installed, no start line of ours
notmp() { [ -z "$(ls $1/opt | grep wcpui-)" ] && [ -z "$(ls $1/opt/wcpui 2>/dev/null | grep '\.new$')" ]; }

echo "-- fresh install"
wfresh $W/w1; cp $W/w1/opt/launch.sh $W/launch.F
if [ -z "$NATIVE" ]; then
check "(no native screen in this package) fresh install: wireless installed (mark $MKF), launch.sh = the update file's + the two wireless lines, no start line of ours (pwr_agent as VW has it)" 'wonly $W/w1 && notmp $W/w1'
check "(no native screen) ... the reason in the log and on the stick (ui/hmi.patch is not in the manifest; VW's own screen)" 'grep -q "native screen.s start line: NOT installed: ui/hmi.patch is not in the manifest" $W/w1.out && grep -q "^native screen.s start line: NOT installed: ui/hmi.patch is not in the manifest.*VW.s own screen" $W/w1/sysupdate/mntPoint/wcp-install.txt'
check "(no native screen) ... VW's hmi left alone: no nativeui, no record, no hmi.patch in /opt/wcpui" '[ ! -e $W/w1/pss2/wcpui/nativeui ] && [ ! -e $W/w1/opt/wcpui/hmi.rec ] && [ ! -e $W/w1/opt/wcpui/hmi.patch ]'
check "(no native screen) ... the radio's shell accepts the launch.sh (sh -n, this shell)" 'env -i PATH=$BBPATH $SH -n $W/w1/opt/launch.sh'
cat $W/launch.w > $W/w1/opt/launch.sh; w39lines $W/w1; aoseed $W/w1; run $W/w1 $W/installF.sh > $W/w1.out 2>&1
check "(no native screen) the after-script over an earlier version's two launch.sh lines and the add-on's files: both lines out, the add-on's files gone, launch.sh = the update file's + the two wireless lines" 'wonly $W/w1 && ! grep -q "libwcpui\|check.sh" $W/w1/opt/launch.sh && (aogone $W/w1) && notmp $W/w1'
else
vrecok() { [ -s $1/pss2/wcp/verified ] && [ "$(grep -c "" $1/pss2/wcp/verified)" = "$(grep -cE "  (fast/.*|ui/hmiprep|.*\.tar\.(gz|xz))$" $1/opt/wcp/MANIFEST.sha256)" ] && while read -r h a b c n; do grep -qxF "$h  $n" $1/opt/wcp/MANIFEST.sha256 && [ "$(stat -c "%s %Y %i" $1/opt/wcp/$n)" = "$a $b $c" ] || exit 1; done < $1/pss2/wcp/verified; }
check "install: the record of the checked files in /pss2/wcp/verified (every fast/ file, the archive and ui/hmiprep: the manifest's hash, size, modification time, inode as on flash), said" '(vrecok $W/w1) && grep -q "record of the checked files for the starts. quick checks: [0-9]* file(s) in /pss2/wcp/verified" $W/w1.out && grep -q " wifi.tar.gz$" $W/w1/pss2/wcp/verified && grep -q " ui/hmiprep$" $W/w1/pss2/wcp/verified'
check "fresh install: wireless installed (mark $MKF, the two wireless lines exactly), the start line in (said in the log and on the stick)" '[ "$(grep -cxF "$L1W" $W/w1/opt/launch.sh)" = 1 ] && [ "$(grep -cxF "$L2W" $W/w1/opt/launch.sh)" = 1 ] && grep -q "^CUSTM_PQ=$MKF.$" $W/w1/pss1/stdplus.ini && grep -q "native screen.s start line: in launch.sh" $W/w1.out && grep -q "^native screen.s start line: in launch.sh" $W/w1/sysupdate/mntPoint/wcp-install.txt'
check "... launch.sh: exactly ONE line of ours for the screen, word for word the start line, where the pwr_agent line was; no other line changed or added; pwr_agent named once (at its end, in the background)" '[ "$(grep -c /opt/wcpui/ $W/launch.F)" = 1 ] && [ "$(grep -cxF "$UG" $W/launch.F)" = 1 ] && [ "$(grep -nxF "$UG" $W/launch.F | cut -d: -f1)" = "$(grep -n "^./pwr_agent -o -v &$" $W/launch.orig | cut -d: -f1)" ] && [ "$(grep -c "" $W/launch.F)" = "$(grep -c "" $W/launch.w)" ] && [ "$(grep -c pwr_agent $W/launch.F)" = 1 ] && ! grep -q "^./pwr_agent" $W/launch.F && ! grep -q "libwcpui\|check.sh\|LD_PRELOAD" $W/launch.F'
check "... undoing the change gives back the update file's launch.sh + the two wireless lines, byte for byte; the copy of before in /opt/wcpui is that file" '[ "$(wout $W/launch.F | sha256sum)" = "$(sha256sum < $W/launch.w)" ] && cmp -s $W/w1/opt/wcpui/launch.sh.before $W/launch.w && cmp -s $W/w1/opt/wcp/launch.sh.orig $W/launch.orig && [ -x $W/w1/opt/launch.sh ]'
check "... /opt/wcpui: hmiprep and hmi.patch (hard links to the checked ones in /opt/wcp/ui), executable, and launch.sh.before; nothing of the add-on; no add-on marker in /pss2/wcpui; no temporary files" 'for n in hmiprep hmi.patch; do cmp -s $W/w1/opt/wcpui/$n $SU/wcp/ui/$n && cmp -s $W/w1/opt/wcp/ui/$n $SU/wcp/ui/$n && [ -x $W/w1/opt/wcpui/$n ] && [ $W/w1/opt/wcpui/$n -ef $W/w1/opt/wcp/ui/$n ] || exit 1; done && [ "$(ls $W/w1/opt/wcpui | LC_ALL=C sort | tr "\n" " ")" = "hmi.patch hmiprep launch.sh.before " ] && (aogone $W/w1) && notmp $W/w1'
check "... (native on by default, but this test root has no VW hmi: the flash job refuses) no nativeui, no record" '[ ! -e $W/w1/pss2/wcpui/nativeui ] && [ ! -e $W/w1/opt/wcpui/hmi.rec ]'
check "... the radio's shell accepts the new launch.sh (sh -n, this shell)" 'env -i PATH=$BBPATH $SH -n $W/launch.F'
a=$(sum $W/w1/opt/launch.sh)
aoseed $W/w1; wi8 $W/w1
check "WCPFULL over a radio with the add-on's files (libraries, check.sh, its markers): all removed, said with each name; the same launch.sh" '(aogone $W/w1) && grep -q "the old screen add-on.s files removed: /opt/wcpui/libwcpui.so /opt/wcpui/libwcpui-hmi.so /opt/wcpui/check.sh /pss2/wcpui/enabled" $W/w1.out && [ "$(sum $W/w1/opt/launch.sh)" = "$a" ] && notmp $W/w1'
: > $W/w1/pss2/wcpui/nativehmi; : > $W/w1/pss2/wcpui/list; : > $W/w1/pss2/wcpui/listoff; mkdir -p $W/w1/pss2/wcp/opts; echo x > $W/w1/pss2/wcp/oldname; echo "AB12 serial" > $W/w1/pss2/wcp/car-code; echo x > $W/w1/pss2/wcp/bjstock; echo ch44 > $W/w1/pss2/wcp/opts/wcp-ap.txt; : > $W/w1/pss2/wcp/ap-narrow; : > $W/w1/pss2/wcpui/markoff; : > $W/w1/pss2/wcpui/vwkbdoff; wi8 $W/w1
rm -f $W/w1/pss2/wcp/oldname $W/w1/pss2/wcp/car-code
check "WCPFULL with native on by default but no /opt/hmi of VW's (this test root has none): the flash job refuses, nativeui removed, the reason in the log" '[ ! -e $W/w1/pss2/wcpui/nativeui ] && [ ! -e $W/w1/opt/wcpui/hmi.rec ] && grep -q "native screen ON at this install (the default)" $W/w1.out && grep -q "native screen: VW.s /opt/hmi NOT changed (stays VW.s file): apply: /o" $W/w1.out'
check "... what removed switches left (/pss2/wcpui/list, listoff, markoff, /pss2/wcp/bjstock) removed, the off switch vwkbdoff cleared, each said" '[ ! -e $W/w1/pss2/wcpui/list ] && [ ! -e $W/w1/pss2/wcpui/listoff ] && [ ! -e $W/w1/pss2/wcpui/markoff ] && [ ! -e $W/w1/pss2/wcp/bjstock ] && [ ! -e $W/w1/pss2/wcpui/vwkbdoff ] && grep -q "cleared by this install: /pss2/wcpui/listoff (a removed switch: the default always)" $W/w1.out && grep -q "cleared by this install: /pss2/wcpui/vwkbdoff (an off switch: on again" $W/w1.out'
check "... the stored card settings (/pss2/wcp/opts: the stale ch44) and the 20 MHz mark (ap-narrow) cleared, said" '[ -d $W/w1/pss2/wcp/opts ] && [ -z "$(ls -A $W/w1/pss2/wcp/opts)" ] && [ ! -e $W/w1/pss2/wcp/ap-narrow ] && grep -q "stored card settings (/pss2/wcp/opts) cleared by this install: wcp-ap.txt" $W/w1.out && grep -q "20 MHz fallback mark (ap-narrow) cleared" $W/w1.out'
rm -f $W/w1/pss2/wcpui/nativehmi
run $W/w1 $W/installF.sh > $W/w1.out 2>&1
check "the after-script run twice without the updater's launch.sh: the same launch.sh (the older start line taken out before the wireless steps), launch.sh.orig still the update file's" '[ "$(sum $W/w1/opt/launch.sh)" = "$a" ] && cmp -s $W/w1/opt/wcp/launch.sh.orig $W/launch.orig'
cat $W/launch.w > $W/w1/opt/launch.sh; w39lines $W/w1; aoseed $W/w1; run $W/w1 $W/installF.sh > $W/w1.out 2>&1
check "the after-script over the add-on era's two launch.sh lines (start line with the add-on branch, check.sh line) without the updater's launch.sh: both out, the same launch.sh as a fresh install, the add-on's files gone" '[ "$(sum $W/w1/opt/launch.sh)" = "$a" ] && ! grep -q "libwcpui\|check.sh" $W/w1/opt/launch.sh && (aogone $W/w1) && notmp $W/w1'

echo "-- a start-line step fails: the wireless install and its two lines stay, no start line of ours, the reason is logged"
pfail() { # $1 = name, $2 = root, $3 = text expected in the reason
    _r=$2; _t=$3
    check "$1: wireless installed (mark $MKF, launch.sh = the update file's + the two wireless lines), no start line of ours (pwr_agent bare, as VW has it)" 'wonly $_r && notmp $_r'
    check "$1: the reason in the log and on the stick (wcp-install.txt)" 'grep -q "native screen.s start line: NOT installed: .*$_t" $_r.out && grep -q "^native screen.s start line: NOT installed: .*$_t" $_r/sysupdate/mntPoint/wcp-install.txt && grep -q "^WCPFULL: installed: /opt/wcp" $_r.out'
}
newroot $W/v1 $PS; mkdir -p $W/v1/bin
printf '#!%s sh\nfor a; do f=$a; done\ngrep -q /opt/wcpui/ "$f" && exit 1\nexec %s "$@"\n' "$PWD/$OBBX" "$SH" > $W/v1/bin/sh; chmod +x $W/v1/bin/sh
run $W/v1 $W/installF.sh > $W/v1.out 2>&1
pfail "the radio's shell refuses the new launch.sh (sh -n; its /bin/sh)" $W/v1 "does not accept the new launch.sh"
newroot $W/v2 $PS; : > $W/v2/opt/wcpui; run $W/v2 $W/installF.sh > $W/v2.out 2>&1; rm -f $W/v2/opt/wcpui
pfail "/opt/wcpui cannot be made (a file there)" $W/v2 "could not make /opt/wcpui"
newroot $W/v4 $PS; echo "./pwr_agent -o -v &" >> $W/v4/opt/launch.sh; cp $W/v4/opt/launch.sh $W/launch.v4; run $W/v4 $W/installF.sh > $W/v4.out 2>&1
check "two pwr_agent lines (not the known launch.sh): wireless installed (its two lines), no start line of ours, reason logged" '[ "$(grep -c /opt/wcpui/ $W/v4/opt/launch.sh)" = 0 ] && [ "$(grep -v /opt/wcp/ $W/v4/opt/launch.sh)" = "$(cat $W/launch.v4)" ] && [ "$(grep -c /opt/wcp/ $W/v4/opt/launch.sh)" = 2 ] && grep -q "native screen.s start line: NOT installed: launch.sh has not exactly one line" $W/v4.out'
newroot $W/v6 $PS; printf '#!%s sh\ncase "$2" in *wcpui*) exit 1 ;; esac\nexec %s/mv "$@"\n' "$PWD/$OBBX" "$W/bb" > $W/v6mv; mkdir -p $W/v6p; cp $W/v6mv $W/v6p/mv; chmod +x $W/v6p/mv
env -i PATH=$W/v6p:$W/mstub:$BBPATH R=$W/v6 $SH $W/installF.sh > $W/v6.out 2>&1
pfail "moving a start-line file into place fails (mv)" $W/v6 "could not put hmiprep in place"
badstick 'printf X | dd of=ui/hmi.patch bs=1 seek=1000 conv=notrunc 2>/dev/null'; newroot $W/v7 $W/bad.tar; run $W/v7 $W/installF.sh > $W/v7.out 2>&1
check "a start-line file damaged in the package: the manifest stops the whole install (as for any file of ours): nothing of ours, stock launch.sh, mark 5614" '[ ! -e $W/v7/opt/wcp ] && cmp -s $W/v7/opt/launch.sh $W/launch.orig && grep -q "^CUSTM_PQ=5614.$" $W/v7/pss1/stdplus.ini && [ ! -e $W/v7/opt/wcpui ] && grep -q "NOT installed" $W/v7.out'

echo "-- the new launch.sh itself, run whole by this shell (paths moved into the test root; the radio's programs and hmiprep are stand-ins)"
X=$W/wx; wfresh $X; mkdir -p $X/run
for p in vmf hal_init pwr_agent sysupdate mfid; do printf '#!%s sh\necho "%s args=$* preload=$LD_PRELOAD" >> %s/prog-calls\n' "$PWD/$OBBX" $p "$W" > $X/run/$p; chmod +x $X/run/$p; done
printf 'echo ran >> %s/runsh-ran\n' "$W" > $X/opt/wcp/run.sh; printf 'echo ran >> %s/bootsh-ran\n' "$W" > $X/opt/wcp/boot.sh
sed "s#/opt/wcpui/#$X/opt/wcpui/#g; s#/opt/wcp/#$X/opt/wcp/#g; s#/pss2/#$X/pss2/#g; s#/proc/#$X/proc/#g; s#/bin/sh #$SH #g" $X/opt/launch.sh > $W/launch-run.sh
check "(setup) only the paths moved: the same number of lines, the same text but the paths" '[ "$(grep -c "" $W/launch-run.sh)" = "$(grep -c "" $X/opt/launch.sh)" ] && [ "$(sed "s#$X##g; s#$SH #/bin/sh #g" $W/launch-run.sh)" = "$(cat $X/opt/launch.sh)" ]'
lrun() { rm -f $W/prog-calls $W/runsh-ran; t0=$(date +%s); (cd $X/run && env -i PATH=$W/stubs:$BBPATH "$@" $SH $W/launch-run.sh > $W/lrun.out 2>&1); lrc=$?; t1=$(date +%s); sleep 1; }
# every program once, pwr_agent bare (or with the preload given: $1), run.sh ran, the script returned at once
bare() { _pl=${1:-}; [ "$(grep -c "" $W/prog-calls)" = 5 ] && for p in vmf hal_init sysupdate mfid; do [ "$(grep -c "^$p args=" $W/prog-calls)" = 1 ] || exit 1; done && [ "$(grep -c "^pwr_agent args=" $W/prog-calls)" = 1 ] && grep -qx "pwr_agent args=-o -v preload=$_pl" $W/prog-calls && [ -f $W/runsh-ran ] && [ $lrc = 0 ] && [ $((t1-t0)) -le 2 ]; }
cp $X/opt/wcpui/hmiprep $W/hmiprep.real
hstub() { printf '#!%s sh\nif grep -q pwr_agent %s/prog-calls 2>/dev/null; then o=after; else o=before; fi\necho "hmiprep args=$* $o" >> %s/hmi-calls\necho noise; echo noise >&2\nexit %s\n' "$PWD/$OBBX" "$W" "$W" "${1:-0}" > $X/opt/wcpui/hmiprep; chmod 755 $X/opt/wcpui/hmiprep; rm -f $W/hmi-calls; }
REC=$X/opt/wcpui/hmi.rec; echo "5.00 1.00" > $X/proc/uptime
rm -f $REC; hstub 0; lrun
check "no record (VW's hmi on flash): hmiprep not run; pwr_agent once, bare; vmf, hal_init, sysupdate, mfid once each; run.sh ran; returned at once" '[ ! -e $W/hmi-calls ] && bare'
echo "wcphmi 2 size=1" > $REC
for rc in 0 1 5 6 2 3 139 137; do
    hstub $rc; lrun
    check "record there, hmiprep exit $rc (0 the changed hmi, 1 VW's, 5/6 neither or restore due, 2/3 no answer or error, 139 crash, 137 killed): hmiprep go once BEFORE pwr_agent, its output nowhere; pwr_agent once, bare" '[ "$(cat $W/hmi-calls)" = "hmiprep args=go before" ] && ! grep -q noise $W/lrun.out && bare'
done
hstub 1; lrun LD_PRELOAD=/lib/other.so
check "... a preload already set reaches pwr_agent unchanged (nothing of ours added)" 'grep -q "^pwr_agent args=-o -v preload=/lib/other.so$" $W/prog-calls && bare /lib/other.so'
hstub 1; echo "40.00 1.00" > $X/proc/uptime; lrun
check "record there, 40 s after power-on (launch.sh at shutdown): hmiprep not run, pwr_agent bare" '[ ! -e $W/hmi-calls ] && bare'; echo "5.00 1.00" > $X/proc/uptime
hstub 1; chmod 644 $X/opt/wcpui/hmiprep; lrun
check "record there, hmiprep not executable: not run, pwr_agent bare" '[ ! -e $W/hmi-calls ] && bare'
rm -f $X/opt/wcpui/hmiprep; lrun
check "record there, hmiprep missing: pwr_agent bare" 'bare'
cp $W/hmiprep.real $X/opt/wcpui/hmiprep; rm -f $REC

echo "-- the install's flash job with VW's real /opt/hmi (the 5614 file from the update; the real ARM hmiprep)"
HMIW=$W/hmi.vw; tar -xOf "$FW" opt/hmi > $HMIW
nroot() { newroot $1 $PS; cp $HMIW $1/opt/hmi; chmod 755 $1/opt/hmi; mkdir -p $1/pss2/wcpui; }
nflash() { HMIPREP_ROOT=$1 $1/opt/wcpui/hmiprep flash 2>/dev/null; }
nroot $W/n1; : > $W/n1/pss2/wcpui/nativeui; run $W/n1 $W/installF.sh > $W/n1.out 2>&1
check "native on at the install (nativeui): VW's /opt/hmi CHANGED on flash (hmiprep flash: patched), the record and BOTH undo copies written, nativeui kept, no .part, said in the log and on the stick with times and free space" '[ "$(nflash $W/n1)" = patched ] && ! cmp -s $W/n1/opt/hmi $HMIW && [ -s $W/n1/opt/wcpui/hmi.rec ] && [ -s $W/n1/opt/wcpui/hmi.undo ] && cmp -s $W/n1/opt/wcpui/hmi.undo $W/n1/pss2/wcpui/hmi.undo && [ -f $W/n1/pss2/wcpui/nativeui ] && [ ! -e $W/n1/opt/hmi.wcp-part ] && grep -q "native screen: flash job [0-9.]*-[0-9.]* s (uptime): apply: patched: the changed hmi on flash (variant applied) in [0-9]* ms; undo copy 1 ok, undo copy 2 ok; free [0-9]* -> [0-9]* KiB; flash now: patched; free on root before [0-9]* KiB, after [0-9]* KiB" $W/n1.out && grep -q "native screen ON: VW.s /opt/hmi is CHANGED on flash" $W/n1/sysupdate/mntPoint/wcp-install.txt'
check "... the undo copies hold no new bytes: first line the sizes, last line its own SHA-256; the changed file is the patch's result (check on the host)" 'head -n1 $W/n1/opt/wcpui/hmi.undo | grep -q "^hmiundo 1 $(stat -c %s $HMIW) $(stat -c %s $W/n1/opt/hmi)$" && tail -n1 $W/n1/opt/wcpui/hmi.undo | grep -q "^end [0-9a-f]\\{64\\}$" && grep -q "sha=$(sha256sum < $W/n1/opt/hmi | cut -c1-64) " $W/n1/opt/wcpui/hmi.rec'
HMIPREP_ROOT=$W/n1 $W/n1/opt/wcpui/hmiprep apply > $W/n1.ap0 2>&1; N1R=same; cmp -s $W/n1/opt/hmi $HMIW || N1R=changed; rm -f $W/n1/pss2/wcpui/nativeui; HMIPREP_ROOT=$W/n1 $W/n1/opt/wcpui/hmiprep apply install > $W/n1.ap 2>&1
check "... outside the install the flash is never changed while hmi could run from it: plain apply refused, /opt/hmi still the changed file" 'grep -q "^apply: hmi runs from /opt/hmi.s flash file" $W/n1.ap0 && [ $N1R = changed ]'
check "... the way back: native off, the flash job puts VW's bytes back from the undo: /opt/hmi byte-identical to the update's, record gone" 'cmp -s $W/n1/opt/hmi $HMIW && [ ! -e $W/n1/opt/wcpui/hmi.rec ] && grep -q "^apply: restored: VW.s hmi on flash (undo copy 1)" $W/n1.ap && [ "$(nflash $W/n1)" = stock ]'
nroot $W/n2; echo "bad=0 nv=1 pend=0badb00f mode=changed" > $W/n2/pss2/wcpui/hmi-state; run $W/n2 $W/installF.sh > $W/n2.out 2>&1
check "the install clears hmiprep's start counter (hmi-state of the build before: never counts towards the new build)" '[ ! -e $W/n2/pss2/wcpui/hmi-state ]'
check "a plain install, no file on the stick or card, nothing in /pss2/wcpui: native ON by default (patched, nativeui written), said" '[ "$(nflash $W/n2)" = patched ] && [ -f $W/n2/pss2/wcpui/nativeui ] && grep -q "native screen ON at this install (the default)" $W/n2.out'
nroot $W/n3; PSHA=$(tar -xOf $PS wcp/MANIFEST.sha256 | awk '$2=="ui/hmi.patch"{print $1}'); echo "patch=$PSHA native screen off by the card" > $W/n3/pss2/wcpui/nativeui-off; : > $W/n3/sysupdate/mntPoint/wcp-nativeui; run $W/n3 $W/installF.sh > $W/n3.out 2>&1
check "nativeui-off for this same hmi.patch (and a stray wcp-nativeui on the stick): native OFF, /opt/hmi byte-identical to VW's, the mark kept, both said" 'cmp -s $W/n3/opt/hmi $HMIW && [ ! -e $W/n3/pss2/wcpui/nativeui ] && [ -e $W/n3/pss2/wcpui/nativeui-off ] && grep -q "native screen OFF at this install: switched off (wcp-nativeui-off), with this same native screen" $W/n3.out && grep -q "wcp-nativeui is no longer used" $W/n3.out'
nroot $W/n3b; echo "patch=$(printf x | sha256sum | cut -c1-64) native screen off by the card" > $W/n3b/pss2/wcpui/nativeui-off; echo "old bad" > $W/n3b/pss2/wcpui/rescued; run $W/n3b $W/installF.sh > $W/n3b.out 2>&1
check "nativeui-off for another hmi.patch and a rescued mark without a patch word (an older build's): both cleared, native ON (patched), said" '[ "$(nflash $W/n3b)" = patched ] && [ -f $W/n3b/pss2/wcpui/nativeui ] && [ ! -e $W/n3b/pss2/wcpui/nativeui-off ] && [ ! -e $W/n3b/pss2/wcpui/rescued ] && grep -q "the mark nativeui-off (switched off (wcp-nativeui-off)) set aside: this package brings another hmi.patch" $W/n3b.out && grep -q "the mark rescued .* set aside" $W/n3b.out && grep -q "the mark(s) nativeui-off rescued removed (the new native screen is on flash)" $W/n3b.out && ! ls $W/n3b/pss2/wcpui/*.held 2>/dev/null'
nroot $W/n3c; : > $W/n3c/pss2/wcpui/stockhmi; run $W/n3c $W/installF.sh > $W/n3c.out 2>&1
check "an older build's forced stock (stockhmi): native OFF, turned into nativeui-off for this hmi.patch, stockhmi gone" 'cmp -s $W/n3c/opt/hmi $HMIW && [ ! -e $W/n3c/pss2/wcpui/stockhmi ] && [ "$(cut -d" " -f1 $W/n3c/pss2/wcpui/nativeui-off)" = "patch=$PSHA" ] && grep -q "native screen OFF at this install: .*forced stock" $W/n3c.out'
# a mark whose patch word has no valid SHA-256 (empty, unknown) holds: native OFF, both kept
nroot $W/n3d; echo "patch= native screen off by the card" > $W/n3d/pss2/wcpui/nativeui-off; echo "patch=unknown verdict BAD (crash)" > $W/n3d/pss2/wcpui/hmi-bad; run $W/n3d $W/installF.sh > $W/n3d.out 2>&1
check "marks with patch= empty and patch=unknown: kept, native OFF, /opt/hmi VW's, said" 'cmp -s $W/n3d/opt/hmi $HMIW && [ ! -e $W/n3d/pss2/wcpui/nativeui ] && [ -e $W/n3d/pss2/wcpui/nativeui-off ] && [ -e $W/n3d/pss2/wcpui/hmi-bad ] && grep -q "native screen OFF at this install: .*the mark does not say which hmi.patch: kept" $W/n3d.out'
# a mark of another hmi.patch, but the new native screen does not get onto flash (VW's /opt/hmi is not
# the 5614 file: the flash job refuses): the mark is put back, not lost
nroot $W/n3e; printf X | dd of=$W/n3e/opt/hmi bs=1 seek=5000 conv=notrunc 2>/dev/null; echo "patch=$(printf x | sha256sum | cut -c1-64) verdict BAD (crash)" > $W/n3e/pss2/wcpui/hmi-bad; cp $W/n3e/pss2/wcpui/hmi-bad $W/n3e.bad; run $W/n3e $W/installF.sh > $W/n3e.out 2>&1
check "another hmi.patch's bad mark, the flash job fails: the mark put back byte for byte, no .held, native off, said" 'cmp -s $W/n3e/pss2/wcpui/hmi-bad $W/n3e.bad && [ ! -e $W/n3e/pss2/wcpui/hmi-bad.held ] && [ ! -e $W/n3e/pss2/wcpui/nativeui ] && grep -q "the mark(s) hmi-bad put back (the new native screen did not get onto flash" $W/n3e.out'
# a .held left by a cut install goes back first (here for this same hmi.patch: native OFF)
nroot $W/n3f; echo "patch=$PSHA verdict BAD (crash)" > $W/n3f/pss2/wcpui/hmi-bad.held; run $W/n3f $W/installF.sh > $W/n3f.out 2>&1
check "hmi-bad.held from a cut install (same hmi.patch): back as hmi-bad, native OFF, /opt/hmi VW's" 'cmp -s $W/n3f/opt/hmi $HMIW && [ -e $W/n3f/pss2/wcpui/hmi-bad ] && [ ! -e $W/n3f/pss2/wcpui/hmi-bad.held ] && [ ! -e $W/n3f/pss2/wcpui/nativeui ] && grep -q "native screen OFF at this install: .*the last native start was bad (hmi-bad), with this same native screen" $W/n3f.out'
rm -rf $W/n3b $W/n3c $W/n3d $W/n3e $W/n3f $W/n3e.bad
nroot $W/n4; printf X | dd of=$W/n4/opt/hmi bs=1 seek=5000 conv=notrunc 2>/dev/null; cp $W/n4/opt/hmi $W/n4.hmi; : > $W/n4/pss2/wcpui/nativeui; run $W/n4 $W/installF.sh > $W/n4.out 2>&1
check "/opt/hmi not VW's 5614 file (one byte): the flash job refuses, /opt/hmi untouched, native off, no record, the reason logged" 'cmp -s $W/n4/opt/hmi $W/n4.hmi && [ ! -e $W/n4/pss2/wcpui/nativeui ] && [ ! -e $W/n4/opt/wcpui/hmi.rec ] && [ ! -e $W/n4/opt/hmi.wcp-part ] && grep -q "native screen: VW.s /opt/hmi NOT changed (stays VW.s file): apply: /opt/hmi has the 5614 size but not its SHA-256" $W/n4.out'
nroot $W/n5; mkdir -p $W/n5/opt/wcpui/hmi.undo $W/n5/pss2/wcpui/hmi.undo; : > $W/n5/opt/wcpui/hmi.undo/x; : > $W/n5/pss2/wcpui/hmi.undo/x; : > $W/n5/pss2/wcpui/nativeui; run $W/n5 $W/installF.sh > $W/n5.out 2>&1
check "neither undo copy can be written: no patch (/opt/hmi byte-identical), native off, the reason logged" 'cmp -s $W/n5/opt/hmi $HMIW && [ ! -e $W/n5/pss2/wcpui/nativeui ] && [ ! -e $W/n5/opt/hmi.wcp-part ] && grep -q "no undo copy could be written" $W/n5.out'
nroot $W/n6; mkdir -p $W/n6/pss2/wcpui/hmi.undo; : > $W/n6/pss2/wcpui/hmi.undo/x; : > $W/n6/pss2/wcpui/nativeui; run $W/n6 $W/installF.sh > $W/n6.out 2>&1
check "one undo copy cannot be written (/pss2): patched with the other one, said" '[ "$(nflash $W/n6)" = patched ] && [ -s $W/n6/opt/wcpui/hmi.undo ] && grep -q "undo copy 1 ok, undo copy 2 write" $W/n6.out'
nroot $W/n7; : > $W/n7/opt/hmi.wcp-part; mkdir -p $W/n7/opt/wcpui; echo "wcphmi 2 size=1 mtime=1 ino=1 sha=$(printf x | sha256sum | cut -c1-64) opt=- var=- patch=1.1.1" > $W/n7/opt/wcpui/hmi.rec; echo old > $W/n7/pss2/wcpui/hmi.undo; echo t > $W/n7/pss2/wcpui/hmi-restore; run $W/n7 $W/installF.sh > $W/n7.out 2>&1
check "an earlier install's files (record, undo, restore marker, a .part) with VW's /opt/hmi of the update: removed first (native off), /opt/hmi untouched" 'cmp -s $W/n7/opt/hmi $HMIW && [ ! -e $W/n7/opt/wcpui/hmi.rec ] && [ ! -e $W/n7/pss2/wcpui/hmi.undo ] && [ ! -e $W/n7/pss2/wcpui/hmi-restore ] && [ ! -e $W/n7/opt/hmi.wcp-part ]'
nroot $W/n8; : > $W/n8/pss2/wcpui/nativeui; run $W/n8 $W/installF.sh > $W/n8.out 2>&1; i8=$(stat -c %i $W/n8/opt/hmi)
aoseed $W/n8; cp $HMIW $W/n8/hmi.new; mv $W/n8/hmi.new $W/n8/opt/hmi; cp $W/launch.orig $W/n8/opt/launch.sh; stick $W/n8 $PS; run $W/n8 $W/installF.sh > $W/n8.out 2>&1
check "WCPFULL again over a native radio (the update wrote VW's /opt/hmi back; nativeui kept by the install): patched again with a new record" '[ "$(nflash $W/n8)" = patched ] && [ "$(stat -c %i $W/n8/opt/hmi)" != "$i8" ] && grep -q "ino=$(stat -c %i $W/n8/opt/hmi) " $W/n8/opt/wcpui/hmi.rec && [ -f $W/n8/pss2/wcpui/nativeui ]'
check "... a native radio of the add-on era with the add-on's files: they are gone, the native screen as it was (patched again, nativeui kept), one start line" '(aogone $W/n8) && [ "$(nflash $W/n8)" = patched ] && [ -f $W/n8/pss2/wcpui/nativeui ] && [ "$(grep -c /opt/wcpui/ $W/n8/opt/launch.sh)" = 1 ] && grep -qxF "$UG" $W/n8/opt/launch.sh'
# (gate case) a bad native start (hmiprep: hmi-bad "patch=<sha> why" + restore marker, nativeui
# removed), then a reinstall of the SAME package: native OFF, /opt/hmi stays VW's file; a legacy mark (no patch word) is
# another patch: cleared, native on
nroot $W/n9; run $W/n9 $W/installF.sh > $W/n9.out 2>&1
echo "patch=$PSHA verdict BAD (crash)" > $W/n9/pss2/wcpui/hmi-bad; echo "crash" > $W/n9/pss2/wcpui/hmi-restore; rm -f $W/n9/pss2/wcpui/nativeui
cp $HMIW $W/n9/hmi.new; mv $W/n9/hmi.new $W/n9/opt/hmi; cp $W/launch.orig $W/n9/opt/launch.sh; stick $W/n9 $PS; : > $W/n9/sysupdate/mntPoint/wcp-nativeui
run $W/n9 $W/installF.sh > $W/n9.out 2>&1
check "after a bad native start, a reinstall of the same build (same hmi.patch; a stray wcp-nativeui on the stick): native OFF, /opt/hmi byte-identical to VW's, no record, no nativeui, hmi-bad kept, said" 'cmp -s $W/n9/opt/hmi $HMIW && [ ! -e $W/n9/opt/wcpui/hmi.rec ] && [ ! -e $W/n9/pss2/wcpui/nativeui ] && [ -e $W/n9/pss2/wcpui/hmi-bad ] && grep -q "native screen OFF at this install: .*the last native start was bad (hmi-bad), with this same native screen" $W/n9.out'
echo "verdict BAD (crash)" > $W/n9/pss2/wcpui/hmi-bad; rm -f $W/n9/pss2/wcpui/hmi-restore; cp $W/launch.orig $W/n9/opt/launch.sh; stick $W/n9 $PS; run $W/n9 $W/installF.sh > $W/n9.out 2>&1
check "... a bad mark of an older build (no patch word): cleared, native ON again (patched), said" '[ "$(nflash $W/n9)" = patched ] && [ ! -e $W/n9/pss2/wcpui/hmi-bad ] && [ -f $W/n9/pss2/wcpui/nativeui ] && grep -q "the mark hmi-bad (the last native start was bad (hmi-bad)) set aside" $W/n9.out && grep -q "the mark(s) hmi-bad removed" $W/n9.out'
rm -rf $W/n2 $W/n3 $W/n4 $W/n5 $W/n6 $W/n7 $W/n8 $W/n9 $W/n4.hmi
fi   # (the native screen in the package)
echo "-- footprint"
pay=$(sed -n 's/^PAYLOAD_KB=//p' $W/installF.sh)
wk=$(tar -tvf $PS | awk '$1 ~ /^d/ {s+=4; next} {s+=int(($3+4095)/4096)*4+4} END {print s}')
uk=$(tar -tvf $PS | awk '$NF ~ /^wcp\/ui\/./ {s+=4} END {print s}')   # hard links: one entry each, no data
_bf=$W/w1/opt/wcpui/launch.sh.before; [ -f $_bf ] || _bf=$W/launch.w   # (no native screen: no copy; build_full.py counts it all the same)
bk=$(( ($(wc -c < $_bf) + 4095) / 4096 * 4 + 4 ))
echo "  PAYLOAD_KB $pay (wcp/ $wk KiB, the /opt/wcpui links $uk + launch.sh.before $bk + folder 4 KiB); needed free with the margin $((pay + 24576)) KiB; measured free on the owner's radio 31452 KiB"
check "footprint: PAYLOAD_KB counts wcp/ (ui/ included) and /opt/wcpui (the hard links, launch.sh.before, the folder); within the 6 MiB budget" '[ $pay -ge $((wk + uk + bk + 4)) ] && [ $pay -le 6144 ] && [ $((pay + 24576)) -le 31452 ]'
fi

if sec package; then
echo "== WCPFULL's members (native screen files, manifest)"
# WCPFULL's wcp/ui: the native screen's two files only (no screen add-on)
check "WCPFULL's wcp/ui: hmiprep (an ARM program) and hmi.patch, nothing else (no add-on library, no check.sh), both in the manifest" '[ "$(tar -tf $PF | grep "^wcp/ui/." | LC_ALL=C sort | tr "\n" " ")" = "${UIPF:+$UIPF }wcp/ui/hmiprep " ] && [ "$(tar -xOf $PF wcp/ui/hmiprep | head -c 4 | od -An -c | tr -d " ")" = "177ELF" ] && [ "$(tar -xOf $PF wcp/MANIFEST.sha256 | grep -c "  ui/")" = $((NUI + 1)) ] && { [ -z "$NATIVE" ] || { tar -xOf $PF wcp/ui/hmi.patch | grep -q "^segment " && tar -xOf $PF wcp/ui/hmi.patch | grep -q "^result [0-9a-f]\{64\}$" && tar -xOf $PF wcp/ui/hmi.patch | grep -q "^# stats [0-9a-f]* [0-9]*$"; }; }'
[ -z "$NATIVE" ] || check "WCPFULL's hmi.patch: the Phones list's gate word as opt listoff lines (one switch name) with one result and one optresult line, the stats line with 88 words (incl. reqs_back, 7 Disconnect, 10 mark/113, 6 page hook, 14 settings page)" '[ "$(tar -xOf $PF wcp/ui/hmi.patch | grep -c "^opt listoff ")" -ge 1 ] && [ "$(tar -xOf $PF wcp/ui/hmi.patch | grep "^opt " | cut -d" " -f2 | sort -u)" = listoff ] && [ "$(tar -xOf $PF wcp/ui/hmi.patch | grep -c "^optresult [0-9a-f]\{64\}$")" = 1 ] && [ "$(tar -xOf $PF wcp/ui/hmi.patch | grep -c "^result [0-9a-f]\{64\}$")" = 1 ] && tar -xOf $PF wcp/ui/hmi.patch | grep -q "^# stats [0-9a-f]* 88$"'
# the ship hmi.patch must come from the live src/wcpui/ headers (shared with the link): the link build writes
# "# wcpui <sha256> <names>" (the sha256 of sha256sum's lines for those src/wcpui/ files, in its SNAPSHOT order); recomputed here
# from src/wcpui/ as it is now, so a patch built from a stale frozen copy fails the package build
[ -z "$NATIVE" ] || check "WCPFULL's hmi.patch was built from today's src/wcpui/ headers (its '# wcpui' line = sha256 of sha256sum over the named live src/wcpui/ files)" '( _l=$(tar -xOf $PF wcp/ui/hmi.patch | grep "^# wcpui [0-9a-f]\{64\} "); [ "$(printf "%s\n" "$_l" | grep -c .)" = 1 ] && set -- $_l && _h=$3 && shift 3 && [ $# -ge 7 ] && cd src/wcpui && [ "$(sha256sum "$@" | sha256sum | cut -c1-64)" = "$_h" ] )'
# the link watch (run.sh linkwatch): its only action is the RAM file /tmp/wcp-link-bad that hmiprep counts
# as a bad start (back-off); never a restart, never wireless off, nothing written under /pss2/wcp; linkstats calls it
# and the event ring reader; every flash clears the six link switches (full_after.sh)
check "run.sh's link watch writes only /tmp/wcp-link-bad (no reboot, no wireless-off, no /pss2/wcp write) and linkstats calls linkwatch and linkring" '( tar -xOf $PF wcp/run.sh > $W/g-run.sh && sed -n "/^linkwatch() {/,/^}/p" $W/g-run.sh > $W/g-lw && grep -q "/tmp/wcp-link-bad" $W/g-lw && ! grep -q "reboot\|wireless-off\|/pss2/wcp/\|WLOFF\|request" $W/g-lw && [ "$(grep -c "> *\${R}/\|>> *\${R}/" $W/g-lw)" = 1 ] && sed -n "/^linkstats() {/,/^}/p" $W/g-run.sh | grep -q "^ *linkwatch \$_p \$_v" && sed -n "/^linkstats() {/,/^}/p" $W/g-run.sh | grep -q "^ *linkring \$_p" )'
check "every WCPFULL flash clears the two native link off switches left (pagehookoff, vwkbdoff) and what the removed switches left in /pss2; run.sh handles the two cards at both card sites" '( tar -xOf $PF script/after_app_update.sh > $W/g-after.sh && grep -q "^for _lo in wcpui/listoff " $W/g-after.sh && grep -q "wcpui/pagehookoff wcpui/vwkbdoff; do$" $W/g-after.sh && tar -xOf $PF wcp/run.sh > $W/g-run2.sh && [ "$(grep -cF "linkcardfiles \"\$mp\" \"\$opts\"" $W/g-run2.sh)" = 1 ] && [ "$(grep -cF "linkcardfiles \"\$NCARD\" \"\$NCARDOPTS\"" $W/g-run2.sh)" = 1 ] && grep -q "^LINKSW=\"pagehook:pagehookoff:" $W/g-run2.sh )'
check "WCPFULL holds the manifest under wcp/ and no opt/wcp member; no placeholder left in its install script (nor the intermediate's)" 'tar -tf $PF | grep -qx wcp/MANIFEST.sha256 && ! tar -tf $PF | grep -q "^opt/wcp" && ! grep -q "@[A-Z0-9_]*@" $W/installF.sh && ! grep -q "@MANIFEST" $W/install8.sh'
fi
if anysel full space report; then
echo "== WCPFULL (the whole 5614 update plus the wireless files; the radio's own scripts unchanged)"
if [ ! -f $PF ]; then echo "  (no $PF: scripts/package_full.py; WCPFULL checks skipped)"; else
mkdir -p $W/f
tar -xOf "$FW" opt/stdplus.ini > $W/f/ini.stock; tar -xOf $PF opt/stdplus.ini > $W/f/ini.full
tar -xOf "$FW" script/after_app_update.sh > $W/f/after.stock; tar -xOf "$FW" script/before_app_update.sh > $W/f/before.stock
tar -xOf $PF script/after_app_update.sh > $W/f/after.sh
# a radio root as the updater leaves it before after_app_update.sh: the update file's /opt/launch.sh and
# /opt/stdplus.ini (the package's), the package on its stick (stand-in), no /pss1/stdplus.ini (deleted because "opt" is listed), the radio's
# other /pss1 and /pss2 files (stand-ins), and script/ with the wrapper next to a stand-in for the radio's script
fullroot() { # $1 = dir, $2 = stand-in's exit status
    rm -rf $1; mkdir -p $1/opt $1/pss1/config $1/pss2/app_data $1/pss2/wcp $1/script $1/tmp
    tar -xOf $PF opt/launch.sh > $1/opt/launch.sh; chmod 755 $1/opt/launch.sh
    cp $W/f/ini.full $1/opt/stdplus.ini
    stick $1 $PS
    echo coding > $1/pss1/DIAG_PSS_CODING.pss; echo conf > $1/pss1/config/conf; echo paired > $1/pss2/app_data/x; echo key > $1/pss2/wcp/keep
    cp $W/f/after.sh $1/script/after_app_update.sh
    printf '#!/bin/sh\necho ran > %s/stock-ran\ngrep -c /opt/wcp/ %s/opt/launch.sh > %s/stock-saw-lines\nexit %s\n' $1 $1 $1 $2 > $1/script/after_app_update.stock.sh
    (cd $1 && find pss1 pss2 -type f | sort | xargs md5sum) > $1.pss.md5
}
fullrun() { env -i PATH=$BBPATH R=$1 $SH $1/script/after_app_update.sh > $1.out 2>&1; echo $? > $1.rc; }
# (/pss2/wcpui, the native screen's state, may be written on purpose; checked in the wphones section)
pssok() { [ "$( (cd $1 && find pss1 pss2 -type f | grep -v "^pss1/stdplus.ini$" | grep -v "^pss2/wcpui/" | grep -v "^pss2/wcp/verified$" | grep -v "^pss2/wcp/mode$" | sort | xargs md5sum) )" = "$(cat $1.pss.md5)" ]; }   # (the install's record of the checked files; the mode file)
if sec full; then
python3 scripts/package_full.py --compare "$FW" $PF > $W/f/compare.txt 2>&1; cmprc=$?
check "member by member: every stock member, same order, end-of-archive the same" '[ $cmprc = 0 ] && grep -q "^stock members in the same order: yes; stock members missing: 0" $W/f/compare.txt'
check "... only opt/stdplus.ini (data) and script/after_app_update.sh (size, data) changed" '[ "$(grep "^changed" $W/f/compare.txt | awk "{print \$2}" | tr "\n" " ")" = "opt/stdplus.ini script/after_app_update.sh " ] && grep "^changed  opt/stdplus.ini" $W/f/compare.txt | grep -qv "header"'
check "... added: wcp/ (WCPTEST8's opt/wcp) and script/after_app_update.stock.sh, nothing else" '[ -z "$(grep "^added" $W/f/compare.txt | awk "{print \$2}" | grep -vE "^(wcp/.*|script/after_app_update.stock.sh)$")" ] && [ "$(grep -c "^added    wcp/" $W/f/compare.txt)" = "$(tar -tf $P8 | grep -c "^opt/wcp/")" ]'
check "... the wcp/ files are WCPTEST8s opt/wcp files, byte for byte" 'for n in $(tar -tf $P8 | grep "^opt/wcp/.*[^/]$"); do [ "$(tar -xOf $P8 $n | sha256sum)" = "$(tar -xOf $PF ${n#opt/} | sha256sum)" ] || exit 1; done'
check "the updater's own steps write nothing of ours: each [file] item (opt etc usr mirrorlink lib/firmware) and each file it takes into /sysupdate/system holds the same members as in the update file" '[ "$(tar -tf $PF | grep -E "^(opt|etc|usr|mirrorlink|lib/firmware|script|bt_ac_firm)(/|$)|^(config.txt|vipImage.bin|kernelImage|u-boot.bin|compatlist.ini)$" | grep -vx script/after_app_update.stock.sh)" = "$(tar -tf "$FW" | grep -E "^(opt|etc|usr|mirrorlink|lib/firmware|script|bt_ac_firm)(/|$)|^(config.txt|vipImage.bin|kernelImage|u-boot.bin|compatlist.ini)$")" ]'
check "config.txt, before_app_update.sh: the update file's, byte for byte (all five flags 1; opt etc usr mirrorlink lib/firmware)" '[ "$(tar -xOf $PF config.txt | sha256sum)" = "$(tar -xOf "$FW" config.txt | sha256sum)" ] && [ "$(tar -xOf $PF script/before_app_update.sh | sha256sum)" = "$(sha256sum < $W/f/before.stock)" ] && [ "$(tar -xOf $PF config.txt | grep -c "_update:1")" = 5 ]'
check "after_app_update.stock.sh = the update file's after_app_update.sh, byte for byte" '[ "$(tar -xOf $PF script/after_app_update.stock.sh | sha256sum)" = "$(sha256sum < $W/f/after.stock)" ]'
check "opt/stdplus.ini: only AP_VER 7.4.0.3 -> 7.4.0.4" '[ "$(diff $W/f/ini.stock $W/f/ini.full | grep -c "^[<>]")" = 2 ] && grep -q "^AP_VER=7.4.0.4.$" $W/f/ini.full && [ "$(wc -c < $W/f/ini.stock)" = "$(wc -c < $W/f/ini.full)" ]'
sed -n '/^F=${R}\/opt\/launch.sh$/,/^# Marks the radio/p' $W/install8.sh | sed '$d' | sed -e :a -e '/^\n*$/{$d;N;ba' -e '}' > $W/f/steps8
sed -n '/^F=${R}\/opt\/launch.sh$/,/^# --- end of the WCPTEST8 steps/p' $W/f/after.sh | sed '$d' > $W/f/stepsF
check "the wrapper: the radio's script first (own process, status checked), then the WCPTEST8 steps word for word" 'grep -q "^/bin/sh \"\$D/after_app_update.stock.sh\"$" $W/f/after.sh && grep -q "^ST=\$?$" $W/f/after.sh && [ "$(grep -n "after_app_update.stock.sh\"$" $W/f/after.sh | cut -d: -f1)" -lt "$(grep -n "^F=" $W/f/after.sh | cut -d: -f1)" ] && [ -s $W/f/steps8 ] && cmp -s $W/f/steps8 $W/f/stepsF'
fullroot $W/f1 0; fullrun $W/f1
check "full install: the radio's script ran first (before any line of ours), exit status 0" '[ -f $W/f1/stock-ran ] && [ "$(cat $W/f1/stock-saw-lines)" = 0 ] && [ "$(cat $W/f1.rc)" = 0 ]'
check "full install: launch.sh = the update file's + exactly the two lines (+ the native screen's start line: one); launch.sh.orig = the update file's" '[ "$(grep -c /opt/wcp/ $W/f1/opt/launch.sh)" = 2 ] && [ "$(wout $W/f1/opt/launch.sh | grep -v /opt/wcp/)" = "$(cat $W/launch.orig)" ] && [ "$(grep -c /opt/wcpui/ $W/f1/opt/launch.sh)" = $NUI ] && cmp -s $W/f1/opt/wcp/launch.sh.orig $W/launch.orig'
check "full install: /opt/stdplus.ini CUSTM_PQ/MQB $MKF (the plain mark, unchanged), AP_VER 7.4.0.5 (the only changed line), CRLF line ends kept, nothing else" 'grep -q "^CUSTM_PQ=$MKF.$" $W/f1/opt/stdplus.ini && grep -q "^CUSTM_MQB=$MKF.$" $W/f1/opt/stdplus.ini && grep -q "^AP_VER=7.4.0.5.$" $W/f1/opt/stdplus.ini && grep -q "^VIPAP_VER=7.4.0.3.$" $W/f1/opt/stdplus.ini && [ "$(diff $W/f/ini.stock $W/f1/opt/stdplus.ini | grep -c "^[<>]")" = 2 ] && [ "$(grep -c "$(printf "\r")$" $W/f1/opt/stdplus.ini)" = "$(grep -c "" $W/f1/opt/stdplus.ini)" ]'
check "full install: /pss1 and /pss2 untouched but for /pss2/wcpui, the record /pss2/wcp/verified and /pss2/wcp/mode = normal (no /pss1/stdplus.ini made; /pss2/wcp kept)" '[ ! -e $W/f1/pss1/stdplus.ini ] && pssok $W/f1 && [ -s $W/f1/pss2/wcp/verified ] && [ "$(cat $W/f1/pss2/wcp/mode)" = normal ] && grep -q "normal mode: ON (the default; " $W/f1.out'
check "full install: run.sh's state folder there, empty; the version in the log" '[ -d $W/f1/opt/wcp/state ] && [ -z "$(ls -A $W/f1/opt/wcp/state)" ] && grep -qF "WCPFULL: WCPFULL version $BN (version mark 5614; the version shows on the Software update page when installed)" $W/f1.out'
a=$(sum $W/f1/opt/launch.sh); b=$(sum $W/f1/opt/stdplus.ini)
# what the watcher left since: history, last-boot, a marker
printf 'b1 up=12.00 start: 5614-WCPF; watcher pid 1\nb1 up=600.00 armed: wcp-test -> wcp-test.armed on /card; marker written: restarting\n' > $W/f1/opt/wcp/state/history.txt; echo b1 > $W/f1/opt/wcp/state/last-boot; echo b1 > $W/f1/opt/wcp/state/bind-next-boot
fullrun $W/f1
check "reflash: wcp-install.txt shows run.sh's state (history, last-boot, marker) from before, then the old /opt/wcp and its state are gone" 'N1=$W/f1/sysupdate/mntPoint/wcp-install.txt; grep -q "^-- /opt/wcp/state (run.sh.s history since the last install" $N1 && grep -q "^b1 up=600.00 armed: wcp-test -> wcp-test.armed on /card; marker written: restarting$" $N1 && grep -q "^- last-boot:$" $N1 && grep -q "^- bind-next-boot:$" $N1 && [ -d $W/f1/opt/wcp/state ] && [ -z "$(ls -A $W/f1/opt/wcp/state)" ]'
check "back to stock and reflash both accepted afterwards: AP_VER on the radio (7.4.0.5) differs from the plain VW update's (7.4.0.3) and from WCPFULL's (7.4.0.4)" 'ap=$(sed -n "s/^AP_VER=\(.*\)$(printf "\r")$/\1/p" $W/f1/opt/stdplus.ini); [ "$ap" = 7.4.0.5 ] && [ "$ap" != "$(sed -n "s/^AP_VER=\(.*\)$(printf "\r")$/\1/p" $W/f/ini.stock)" ] && [ "$ap" != "$(sed -n "s/^AP_VER=\(.*\)$(printf "\r")$/\1/p" $W/f/ini.full)" ]'
check "full install twice: launch.sh and stdplus.ini unchanged" '[ "$(sum $W/f1/opt/launch.sh)" = "$a" ] && [ "$(sum $W/f1/opt/stdplus.ini)" = "$b" ]'
# normal mode is the default: an install with no /pss2/wcp/mode settles it from the summary's last mode line
# (earlier versions wrote nothing for off): the old fail-safe's off -> "normal"; the user's own off -> "off"
fsroot() { fullroot $W/fs 0; mkdir -p $W/fs/pss2/wcp/log; printf '%s\n' "$@" > $W/fs/pss2/wcp/log/summary.txt; echo 2 > $W/fs/pss2/wcp/normal-starts; fullrun $W/fs; }
fsroot "aa000001 up=5.00 start: 5614-WCPF, normal mode, plug-in bound: yes, fail-safe count 1" "aa000002 up=6.00 normal mode turned itself OFF: the last 3 starts did not reach 2 minutes (fail-safe); nothing bound. A card with wcp-normal turns it on again" "aa000002 up=11.00 hmi's graphics started"
check "install, no mode file, the old fail-safe's off last: /pss2/wcp/mode = normal, the old counter removed, both said" '[ "$(cat $W/fs.rc)" = 0 ] && [ "$(cat $W/fs/pss2/wcp/mode)" = normal ] && [ ! -e $W/fs/pss2/wcp/normal-starts ] && grep -q "^WCPFULL: normal mode: ON (the default; " $W/fs.out && grep -q "^WCPFULL: normal mode.s old fail-safe counter removed" $W/fs.out'
fsroot "aa000002 up=6.00 normal mode turned itself OFF: the last 3 starts did not reach 2 minutes (fail-safe); nothing bound. A card with wcp-normal turns it on again" "aa000003 up=9.00 wireless ON from the screen: from the next start (our plug-in is not in place in this start)" "aa000004 up=70.00 wireless OFF from the screen: stopped; off from the next start too (Wireless on, or a card with wcp-normal, turns it on)"
check "... the owner's own Wireless off last: /pss2/wcp/mode = off (stays off), said" '[ "$(cat $W/fs.rc)" = 0 ] && [ "$(cat $W/fs/pss2/wcp/mode)" = off ] && grep -q "normal mode: OFF kept" $W/fs.out'
fsroot "aa000005 up=8.00 normal mode OFF: wcp-off on the card"
check "... off by a wcp-off card: /pss2/wcp/mode = off" '[ "$(cat $W/fs/pss2/wcp/mode)" = off ]'
fsroot "aa000005 up=8.00 normal mode OFF: wcp-off on the card" "aa000006 up=9.00 wireless ON from the screen: starts now (with the dongle)"
check "... switched on again after it: normal" '[ "$(cat $W/fs/pss2/wcp/mode)" = normal ]'
fullroot $W/fs 0; echo off > $W/fs/pss2/wcp/mode; fullrun $W/fs
check "... a mode file \"off\" (the screen's Turn off): kept, said" '[ "$(cat $W/fs/pss2/wcp/mode)" = off ] && grep -q "normal mode: OFF (switched off" $W/fs.out'
fullroot $W/f2 1; fullrun $W/f2
check "radio's script fails (status 1): our steps skipped, launch.sh as the update file has it, stdplus.ini too but AP_VER 7.4.0.5, status 1 passed on" '[ -f $W/f2/stock-ran ] && [ "$(cat $W/f2.rc)" = 1 ] && cmp -s $W/f2/opt/launch.sh $W/launch.orig && [ "$(diff $W/f/ini.full $W/f2/opt/stdplus.ini | grep -c "^[<>]")" = 2 ] && grep -q "^AP_VER=7.4.0.5.$" $W/f2/opt/stdplus.ini && [ ! -e $W/f2/opt/wcp/launch.sh.orig ] && pssok $W/f2'
badstick 'printf x >> ui/hmiprep'; fullroot $W/f3 0; stick $W/f3 $W/bad.tar; fullrun $W/f3
check "a damaged file of ours: nothing of ours in /opt, no line of ours, mark plain 5614 (AP_VER still 7.4.0.5)" '[ ! -e $W/f3/opt/wcp ] && [ "$(grep -c /opt/wcp/ $W/f3/opt/launch.sh)" = 0 ] && grep -q "^CUSTM_PQ=5614.$" $W/f3/opt/stdplus.ini && grep -q "^AP_VER=7.4.0.5.$" $W/f3/opt/stdplus.ini && pssok $W/f3'
fullroot $W/f4 0; cp $W/ini.orig $W/f4/pss1/stdplus.ini; (cd $W/f4 && find pss1 pss2 -type f | grep -v "^pss1/stdplus.ini$" | sort | xargs md5sum) > $W/f4.pss.md5; fullrun $W/f4
check "/pss1/stdplus.ini still there (the updater could not delete it): only AP_VER (7.4.0.3 -> 7.4.0.5) changes (CUSTM stays the plain 5614)" '[ "$(diff $W/ini.orig $W/f4/pss1/stdplus.ini | grep -c "^[<>]")" = 2 ] && grep -q "^AP_VER=7.4.0.5.$" $W/f4/pss1/stdplus.ini && grep -q "^CUSTM_PQ=$MKF.$" $W/f4/pss1/stdplus.ini && pssok $W/f4'
fullroot $W/f5 0; tar -xOf "$FW" script/after_app_update.sh | sed "s#/pss2/#$W/f5/pss2/#g; s#/race/#$W/f5/race/#g" > $W/f5/script/after_app_update.stock.sh
mkdir -p $W/f5/race/database; tar -xOf "$FW" script/before_app_update.sh | sed "s#/opt/gresfiles/#$W/f5/opt/gresfiles/#; s#of=/dev/mtdblock5#of=$W/f5/logo#; s#/sysupdate/system/script/logo.bin#/dev/null#" > $W/f5/before.sh
mkdir -p $W/f5/opt/gresfiles; env -i PATH=$W/stubs:$BBPATH $SH $W/f5/before.sh > /dev/null 2>&1; fullrun $W/f5
check "the radio's own scripts (paths moved into the test root): /opt/gresfiles and /pss2/app_data emptied, /opt/wcp and /pss2/wcp kept, our steps after them" '[ ! -e $W/f5/opt/gresfiles ] && [ -z "$(ls $W/f5/pss2/app_data)" ] && [ -f $W/f5/pss2/wcp/keep ] && [ -f $W/f5/opt/wcp/ui/hmiprep ] && [ "$(grep -c /opt/wcp/ $W/f5/opt/launch.sh)" = 2 ] && grep -q "status 0" $W/f5.out'
fi

if sec space; then
echo "== WCPFULL: our files only after a space check (root file system), all or nothing"
fullroot $W/f6 0; stick $W/f6 $PF; fullrun $W/f6
check "the real WCPFULL on the stick: our files unpacked from it, all of them byte for byte, the two lines, mark $MKF" '[ "$(grep -c /opt/wcp/ $W/f6/opt/launch.sh)" = 2 ] && grep -q "^CUSTM_PQ=$MKF.$" $W/f6/opt/stdplus.ini && (cd $W/f6/opt/wcp && sha256sum -c --status MANIFEST.sha256) && [ "$(cd $W/f6/opt/wcp && find . -type f | grep -v "^./launch.sh.orig$" | sort)" = "$(tar -tf $PF | grep "^wcp/.*[^/]$" | sed "s#^wcp/#./#" | sort)" ]'
check "... busybox taken into /tmp and removed again; the free space and the decision logged; note on the stick" '[ ! -e $W/f6/tmp/wcp-install ] && grep -q "free on the root file system: [0-9]* KiB; needed" $W/f6.out && grep -q "installed: /opt/wcp" $W/f6.out && grep -q "^installed: /opt/wcp" $W/f6/sysupdate/mntPoint/wcp-install.txt'
fullroot $W/f7 0; mkdir -p $W/f7/sysupdate/mntPoint/sub; mv $W/f7/sysupdate/mntPoint/$NAME $W/f7/sysupdate/mntPoint/sub/; fullrun $W/f7
check "package in a folder of the stick (the updater looks two levels deep): found and installed" '[ "$(grep -c /opt/wcp/ $W/f7/opt/launch.sh)" = 2 ] && [ -f $W/f7/sysupdate/mntPoint/sub/wcp-install.txt ]'
fullroot $W/f8 0; rm -rf $W/f8/sysupdate; fullrun $W/f8
check "no stick at all: nothing of ours, launch.sh the update file's, mark 5614, AP_VER 7.4.0.5" '[ ! -e $W/f8/opt/wcp ] && cmp -s $W/f8/opt/launch.sh $W/launch.orig && grep -q "^CUSTM_PQ=5614.$" $W/f8/opt/stdplus.ini && grep -q "^AP_VER=7.4.0.5.$" $W/f8/opt/stdplus.ini && grep -q "NOT installed: no package" $W/f8.out'
fullroot $W/f9 0; tar -xf $PS -C $W/f9/opt wcp; printf x >> $W/f9/opt/wcp/ui/hmiprep; echo old > $W/f9/opt/wcp/old-file; badstick 'rm boot.sh'; stick $W/f9 $W/bad.tar; fullrun $W/f9
check "reflash over an earlier install whose new files are damaged: the old /opt/wcp goes too (no old file counts as ours)" '[ ! -e $W/f9/opt/wcp ] && cmp -s $W/f9/opt/launch.sh $W/launch.orig && grep -q "^CUSTM_PQ=5614.$" $W/f9/opt/stdplus.ini'
mkdir -p $W/tarfail; printf '#!/bin/sh\ncase " $* " in *" wcp -C "*) %s/bb/tar "$@"; exit 1 ;; esac\nexec %s/bb/tar "$@"\n' $W $W > $W/tarfail/tar; chmod +x $W/tarfail/tar
fullroot $W/fa 0; env -i PATH=$W/tarfail:$BBPATH R=$W/fa $SH $W/fa/script/after_app_update.sh > $W/fa.out 2>&1
check "unpacking our files fails half-way (tar status 1): /opt/wcp removed again, launch.sh the update file's, mark 5614" '[ ! -e $W/fa/opt/wcp ] && cmp -s $W/fa/opt/launch.sh $W/launch.orig && grep -q "^CUSTM_PQ=5614.$" $W/fa/opt/stdplus.ini && grep -q "NOT installed: unpacking" $W/fa.out'
# Too little room: a real small file system (docker run --tmpfs /small:size=80m,exec, see the top), filled so that the
# script measures just below or just above what it needs (our busybox also lands on it here, in <root>/tmp).
need=$(( $(sed -n 's/^PAYLOAD_KB=//p' $W/f/after.sh) + $(sed -n 's/^MARGIN_KB=//p' $W/f/after.sh) ))
pay=$(sed -n 's/^PAYLOAD_KB=//p' $W/f/after.sh)
check "space rule: needs our files (PAYLOAD_KB $pay, at least the files' real size) + MARGIN_KB 24576" '[ "$(sed -n "s/^MARGIN_KB=//p" $W/f/after.sh)" = 24576 ] && [ "$pay" -ge $(( $(tar -tvf $PF | grep " wcp/" | awk "{s+=\$3} END {print int(s/1024)}") )) ]'
if [ -d /small ] && [ "$(df -P -k /small | awk 'NR==2 {print $2}')" -ge $((need + 16384)) ]; then
    avail() { df -P -k /small | awk 'NR==2 {print $4}'; }
    lowroot() { # $1 = root on /small, $2 = KiB the script should find above (+) or below (-) what it needs
        rm -rf /small/*; fullroot $1 0
        dd if=/dev/zero of=/small/fill bs=1024 count=$(( $(avail) - need - $2 - 300 )) 2>/dev/null
        fullrun $1
    }
    lowroot /small/r -2048
    check "too little room (2 MiB short of files + margin, the files alone would fit): nothing of ours, launch.sh the update file's, mark 5614, AP_VER 7.4.0.5" '[ ! -e /small/r/opt/wcp ] && [ ! -e /small/r/tmp/wcp-install ] && cmp -s /small/r/opt/launch.sh $W/launch.orig && grep -q "^CUSTM_PQ=5614.$" /small/r/opt/stdplus.ini && grep -q "^CUSTM_MQB=5614.$" /small/r/opt/stdplus.ini && grep -q "^AP_VER=7.4.0.5.$" /small/r/opt/stdplus.ini && [ "$(cat /small/r.rc)" = 0 ]'
    check "... the reason and both numbers logged and on the stick" 'grep -q "free on the root file system: [0-9]* KiB; needed: $need KiB" /small/r.out && grep -q "NOT installed: too little room" /small/r.out && grep -q "NOT installed: too little room" /small/r/sysupdate/mntPoint/wcp-install.txt'
    lowroot /small/r 2048
    check "just enough room (2 MiB over): installed, the two lines, mark $MKF" '[ "$(grep -c /opt/wcp/ /small/r/opt/launch.sh)" = 2 ] && grep -q "^CUSTM_PQ=$MKF.$" /small/r/opt/stdplus.ini && (cd /small/r/opt/wcp && sha256sum -c --status MANIFEST.sha256)'
    # exactly what a real radio had free after a whole 5614 update: 31452 KiB. This root's /tmp and
    # the script's output are kept off /small, and the stand-in's two note files are there before the filling, so
    # the number the script reads is exact.
    # The runs above leave BusyBox's 3 s timeout watchdogs (the report's time limits) running from the busybox copy
    # their /tmp held, here on /small: deleted but still mapped, so its 260 KiB come free only when they end. A fast
    # build machine (native arm64) can get here before that and the script then reads 260 KiB more. Wait for
    # them (at most 10 s). On the radio that copy is in /tmp (RAM), never on the root file system.
    i=0; while [ $i -lt 20 ] && grep -qs " /small/" /proc/[0-9]*/maps; do sleep 0.5; i=$((i+1)); done
    rm -rf /small/* $W/xtmp; fullroot /small/r 0; rm -rf /small/r/tmp; mkdir -p $W/xtmp; ln -s $W/xtmp /small/r/tmp
    echo ran > /small/r/stock-ran; echo 0 > /small/r/stock-saw-lines
    dd if=/dev/zero of=/small/fill bs=1024 count=$(( $(avail) - 31452 - 64 )) 2>/dev/null
    i=0; while [ "$(avail)" -gt 31452 ] && [ $i -lt 100 ]; do dd if=/dev/zero of=/small/pad$i bs=1024 count=4 2>/dev/null; i=$((i+1)); done
    env -i PATH=$BBPATH R=/small/r $SH /small/r/script/after_app_update.sh > $W/exact.out 2>&1
    check "exactly 31452 KiB free (the owner's radio after a whole 5614 update): installed, the two lines, mark $MKF, every file whole" 'grep -q "free on the root file system: 31452 KiB; needed: $need KiB" $W/exact.out && [ $need -le 31452 ] && [ "$(grep -c /opt/wcp/ /small/r/opt/launch.sh)" = 2 ] && grep -q "^CUSTM_PQ=$MKF.$" /small/r/opt/stdplus.ini && (cd /small/r/opt/wcp && sha256sum -c --status MANIFEST.sha256)'
    left=$(avail)
    check "... our files took $((31452 - left)) KiB there (at most PAYLOAD_KB $pay), $left KiB stay free: at least the 24 MiB kept for the updater" '[ $((31452 - left)) -le $pay ] && [ $left -ge 24576 ]'
    check "flash budget: our files at most 6 MiB (PAYLOAD_KB $pay)" '[ $pay -le 6144 ]'
    rm -rf /small/*
else
    bad "too-little-room checks: no /small of at least $((need + 16384)) KiB (docker run --tmpfs /small:size=80m,exec, see the top)"
fi
fi
if sec report; then
echo "== WCPFULL: the read-only system report in wcp-install.txt (every path; never changes the outcome)"
sysroot() { # $1 = dir, $2 = the radio's script's status: a radio root with the files the report looks at
    fullroot $1 $2
    mkdir -p $1/proc $1/bin $1/dev/pts $1/sys/class/ubi/ubi0 $1/sys/class/ubi/ubi0_0 $1/sys/bus/usb/devices/1-1 $1/sysupdate/system
    echo "Linux version 3.0.35-rehearsal" > $1/proc/version; echo "console=ttymxc0 root=ubi0:rootfs" > $1/proc/cmdline
    printf 'MemTotal:  1000000 kB\nMemFree:  650000 kB\n' > $1/proc/meminfo; echo "Processor : ARMv7 rehearsal" > $1/proc/cpuinfo
    echo 'mtd2: 0d000000 00020000 "rootfs"' > $1/proc/mtd; echo "ubi0:rootfs / ubifs rw 0 0" > $1/proc/mounts
    echo "ubifs 200000 2 - Live 0x7f000000" > $1/proc/modules; echo "33.50 1.00" > $1/proc/uptime
    echo 1651 > $1/sys/class/ubi/ubi0/total_eraseblocks; echo 12 > $1/sys/class/ubi/ubi0/avail_eraseblocks; echo rootfs > $1/sys/class/ubi/ubi0_0/name
    echo 1005 > $1/sys/bus/usb/devices/1-1/idVendor; echo b113 > $1/sys/bus/usb/devices/1-1/idProduct; echo 480 > $1/sys/bus/usb/devices/1-1/speed
    cp $W/ini.orig $1/pss1/stdplus.ini; printf 'BT_VER = TESTSPACED\r\nSECRETKEY = x\r\n' >> $1/pss1/stdplus.ini; printf 'FLAG_UPDATE_HOST' > $1/sysupdate/flag.ini; echo x > $1/sysupdate/system/f
    : > $1/dev/i2c-2; : > $1/dev/ttyp0; ln -s busybox $1/bin/tar; printf '#!/bin/sh\nprintf "[\\ntar\\nsh\\n"\n' > $1/bin/busybox; chmod +x $1/bin/busybox
}
mkdir -p $W/sstub $W/hstub
printf '#!/bin/sh\ni=0; while [ $i -lt 100 ]; do echo "kernel line $i"; i=$((i+1)); done\n' > $W/sstub/dmesg
# a hang length of this run's own (the 1.20.2 group runs this section at the same time: its stand-ins must not
# count as left over here)
HN=$((100 + $$ % 800)); printf '#!/bin/sh\nexec sleep %s\n' "$HN" > $W/hstub/dmesg; cp $W/hstub/dmesg $W/hstub/date; chmod +x $W/sstub/* $W/hstub/*
sysrun() { _r=$1; _p=$2; t0=$(date +%s); env -i PATH=$_p:$BBPATH R=$_r $SH $_r/script/after_app_update.sh > $_r.out 2>&1; echo $? > $_r.rc; t1=$(date +%s); N=$_r/sysupdate/mntPoint/wcp-install.txt; }
isin() { [ "$(grep -c /opt/wcp/ $1/opt/launch.sh)" = 2 ] && grep -q "^CUSTM_PQ=$MKF.$" $1/opt/stdplus.ini && grep -q "^installed: /opt/wcp" $1/sysupdate/mntPoint/wcp-install.txt; }
sysroot $W/s1 0; sysrun $W/s1 $W/sstub
check "installed with the report part run; nothing left in /tmp" 'isin $W/s1 && [ ! -e $W/s1/tmp/wcp-install ]'
cp $W/s1/opt/launch.sh $W/s.launch; cp $W/s1/opt/stdplus.ini $W/s.ini
sysroot $W/s2 0; sysrun $W/s2 $W/hstub
check "two commands hang (date, dmesg): each killed after 3 s ($((t1-t0)) s in all), the rest of the report is there, the install is the same" '[ $((t1-t0)) -ge 5 ] && [ $((t1-t0)) -le 12 ] && grep -q "^-- report done at" $N && grep -q "^-- usb" $N && isin $W/s2 && cmp -s $W/s2/opt/launch.sh $W/s.launch && cmp -s $W/s2/opt/stdplus.ini $W/s.ini && ! pgrep -fx "sleep $HN" > /dev/null'
sysroot $W/s3 0; rm $W/s3/proc/version; mkfifo $W/s3/proc/version; sysrun $W/s3 $W/sstub
check "a read that never returns (a pipe in place of /proc/version): the whole report is killed after 10 s ($((t1-t0)) s in all), the install is the same, the note says what it has" '[ $((t1-t0)) -ge 9 ] && [ $((t1-t0)) -le 16 ] && isin $W/s3 && cmp -s $W/s3/opt/launch.sh $W/s.launch && cmp -s $W/s3/opt/stdplus.ini $W/s.ini && grep -q "^uptime: script start" $N && ! grep -q "report done" $N && [ ! -e $W/s3/tmp/wcp-install ]'
sysroot $W/s4 1; sysrun $W/s4 $W/sstub
check "the radio's own script fails (status 1): the report is still written, nothing of ours installed, AP_VER 7.4.0.5, status 1 passed on" '[ "$(cat $W/s4.rc)" = 1 ] && grep -q "ended with status 1: wireless steps skipped" $N && grep -q "^== system" $N && grep -q "(status 1)" $N && grep -q "^-- report done" $N && cmp -s $W/s4/opt/launch.sh $W/launch.orig && [ "$(diff $W/f/ini.full $W/s4/opt/stdplus.ini | grep -c "^[<>]")" = 2 ] && grep -q "^AP_VER=7.4.0.5.$" $W/s4/opt/stdplus.ini && [ ! -e $W/s4/opt/wcp ] && [ ! -e $W/s4/tmp/wcp-install ]'
sysroot $W/s5 0; badstick 'rm boot.sh'; stick $W/s5 $W/bad.tar; printf 'FLAG_UPDATE_HOST' > $W/s5/sysupdate/flag.ini; sysrun $W/s5 $W/sstub
check "a damaged package: not installed, and the report is in the note all the same" 'grep -q "^NOT installed" $N && grep -q "^== system" $N && grep -q "^-- report done" $N && [ ! -e $W/s5/opt/wcp ]'
sysroot $W/s6 0; rm -rf $W/s6/sysupdate/mntPoint/*; sysrun $W/s6 $W/sstub
check "no package on the stick (so no busybox of ours, no note): the short report runs no command, nothing installed, ends at once" '[ $((t1-t0)) -le 3 ] && grep -q "NOT installed: no package" $W/s6.out && [ ! -e $W/s6/opt/wcp ] && cmp -s $W/s6/opt/launch.sh $W/launch.orig'
grep -n "sysreport\|lim \|show \|one " $W/f/after.sh | grep -v "^[0-9]*:#" > $W/f/report-lines
check "the report part writes nothing but its own two files in /tmp/wcp-install (no rm, mv, cp, dd, mount, redirect elsewhere)" '! sed -n "/^sysreport() {/,/^}/p" $W/f/after.sh | grep -qE "(^|[ ;(])(rm|mv|cp|dd|mount|umount|chmod|mkdir|sync|insmod|reboot) " | grep -v "rm -f \"\$T/dm.txt\"" && [ "$(sed -n "/^sysreport() {/,/^}/p" $W/f/after.sh | grep -c ">")" = "$(sed -n "/^sysreport() {/,/^}/p" $W/f/after.sh | grep -c "> \"\$T/dm.txt\"\|->\|2>/dev/null")" ]'
# The shipped script reads no setting from outside but R (the test root): every other name it uses is set in it.
grep -v '^ *#' $W/f/after.sh | grep -o '\$[{]*[A-Za-z_][A-Za-z_0-9]*' | sed 's/^\$[{]*//' | sort -u > $W/f/used
{ grep -v '^ *#' $W/f/after.sh | grep -oE '(^|[^A-Za-z_0-9$])[A-Za-z_][A-Za-z_0-9]*=' | sed -E 's/^[^A-Za-z_]//; s/=$//'
  grep -v '^ *#' $W/f/after.sh | grep -oE '(for|read( -r)?) [A-Za-z_][A-Za-z_0-9 ]*' | sed -E 's/^(for|read( -r)?) //' | tr ' ' '\n'; } | sort -u > $W/f/set
check "the shipped after-script takes no setting from outside but R (no test switch in it)" '[ "$(comm -23 $W/f/used $W/f/set | tr "\n" " ")" = "R " ]'
fi
fi
fi

secend
if [ -n "$RSEL" ]; then
    echo "section times:$STIMES"
    echo "PARTIAL REHEARSAL (RONLY=$RONLY: sections$RSEL): $passes passed, $fails failed (not the full rehearsal)"
    [ "$fails" = 0 ] && exit 0 || exit 1
fi
echo "section times:$STIMES"
sha256sum $PKG/*.tar
[ "$fails" = 0 ] && echo "ALL REHEARSAL CHECKS PASSED" || echo "$fails CHECK(S) FAILED"
