#!/bin/sh
# WCPFULL (VW's whole 5624 update plus the wireless files): script/after_app_update.sh of the package.
# 1. The radio's own after_app_update.sh from the update file runs first, unchanged (build_full.py keeps it, byte for
#    byte, as after_app_update.stock.sh next to this file), as its own process, the way the updater would run it.
# 2. Only if it ended with status 0: our files. They are NOT in any folder the updater unpacks (its [file] items opt,
#    etc, usr, mirrorlink, lib/firmware never touch them): they sit in the package under wcp/, which no step of the
#    updater names. So the radio's own files are all in place before any byte of ours is written. This script then
#    a. takes our busybox alone out of the package on the USB stick into /tmp (RAM, about 260 KiB of the radio's 5 MB
#       /tmp; nothing else of ours is ever put there) and checks its SHA-256: it gives the df and sha256sum this needs
#       (the radio's own busybox is not known to have them),
#    b. removes an earlier install's /opt/wcp (the updater has just put the update file's own launch.sh in place, so
#       nothing starts those files any more),
#    c. measures the free space of the file system holding /opt (the radio's root file system, also /usr and /lib)
#       and goes on only if it holds our files plus a margin (below),
#    d. unpacks wcp/ from the package into /opt/wcp, checks every file against the manifest, and removes /opt/wcp
#       again on any failure,
#    e. only then: WCPTEST8's install steps, word for word (every file checked against the manifest once more, then
#       the two launch.sh lines; build_full.py puts them in below). VERIFIED is set only by those steps.
#    Then the version mark: the plain software number (the build shows on System information's build row). An
#    earlier version's mark of ours (<software>-W<build number>) goes back to the plain number.
#    If anything in a-d fails (no package found, too little room, a damaged file), nothing of ours stays in /opt and
#    launch.sh stays the update file's own: the radio is a plain 5624 and System information shows 5624.
# The updater has already put the update file's own /opt/launch.sh in place (so our lines are added to that one) and,
# because the item list holds "opt", deleted /pss1/stdplus.ini. At the next start the radio's rcS copies
# /opt/stdplus.ini to /pss1, so the version mark goes into /opt/stdplus.ini. The updater writes the coding back into
# /opt/stdplus.ini after this script.
# The updater does not look at this script's exit status; it gets the radio's script's.
# Every message goes to the updater's console; a short note also goes onto the USB stick (wcp-install.txt, next to
# the package), so the numbers can be read on a computer afterwards.
# The note also gets a "== system" part on every path (installed, not installed, the radio's script failed): a
# read-only look at the radio (memory, flash layout and free space, versions, tools, device nodes, kernel log). It
# only reads /proc, /sys and a fixed list of stdplus.ini keys, stats device nodes without opening them, has a time
# limit per command (3 s) and for the whole (10 s), is cut at 64 KiB, and changes nothing about the install.
# R is only used to test this script off the radio.
case "$0" in */*) D=${0%/*} ;; *) D=. ;; esac
read UP0 _r < ${R}/proc/uptime
/bin/sh "$D/after_app_update.stock.sh"
ST=$?
read UP1 _r < ${R}/proc/uptime
echo "WCPFULL: the radio's after_app_update.sh ended with status $ST"

# Space: our files take PAYLOAD_KB on flash, counted at the build as the file system stores them (LZO-compressed
# 4 KiB blocks plus node headers; above the real use measured on the car): the scripts, busybox, the plug-in, fast/
# with the start-up programs and drivers (run.sh links them into RAM). The root file system must have PAYLOAD_KB + MARGIN_KB free before they go on, less what
# an earlier install's hmiprep and hmi.patch take when only /opt/wcpui still holds them (their /opt/wcp is gone by
# then): the native steps replace them, which frees it. That is UI_OLD_KB (this build's two, compressed) scaled by
# their raw size against UI_NEW_RAW_B, never more than UI_OLD_KB.
# Measured on a real radio after the whole update: 29660 KiB free (26752 when the updater also wrote u-boot and kernel).
# The margin (20 MiB) is for the updater itself at every later update while our files are there:
# it copies its own programs and libraries to /sysupdate/backup on this same file system before it unpacks anything
# (about 15 MiB counted in the emulator's root, plus about 2.7 MiB if the radio's libQtCore is a real file there; the
# radio's own /lib is not known), and writes the coding and its flags after this script. The rest is slack.
BUILD=@BUILD@
PAYLOAD_KB=@PAYLOAD_KB@
UI_OLD_KB=@UI_OLD_KB@
UI_NEW_RAW_B=@UI_NEW_RAW_B@
MARGIN_KB=@MARGIN_KB@
BB_SHA=@BUSYBOX_SHA256@
P_MAN_SHA=@MANIFEST_SHA256@
P_MAN_LINES=@MANIFEST_LINES@
WD=${R}/opt/wcp
T=${R}/tmp/wcp-install
M=${R}/sysupdate/mntPoint
CR=$(printf '\r')
INSTALLED=
VERIFIED=
WHY=
AV=
PKG=
say() { echo "WCPFULL: $*"; NOTE="$NOTE$*
"; }
NOTE=
TBB=$T/wcp/busybox
tsha() { s=$($TBB sha256sum "$1" 2>/dev/null) && echo "${s%% *}"; }

# a. the package on the stick: the one the updater was given (PACK_NAME), else any it would take; ours if its
#    wcp/busybox is there and has the SHA-256 built in here
PN=
if [ -f ${R}/sysupdate/update_info.ini ]; then
    while IFS= read -r l || [ -n "$l" ]; do
        case "$l" in PACK_NAME=*) PN=${l#PACK_NAME=}; PN=${PN%"$CR"}; break ;; esac
    done < ${R}/sysupdate/update_info.ini
fi
case "$PN" in */*|.|..) PN= ;; esac
rm -rf "$T"
for p in "$M/$PN" "$M"/*/"$PN" "$M"/std_plus_pss-6.5inch*.tar "$M"/*/std_plus_pss-6.5inch*.tar; do
    [ -f "$p" ] || continue
    rm -rf "$T"
    mkdir -p "$T/wcp" || break
    tar -xvf "$p" wcp/busybox wcp/MANIFEST.sha256 -C "$T" > /dev/null 2>&1   # (the manifest names this package's hmi.patch, below)
    [ -f "$TBB" ] || continue
    chmod 755 "$TBB"
    [ "$(tsha "$TBB")" = "$BB_SHA" ] && { PKG=$p; break; }
done
[ -n "$PKG" ] || { WHY="no package with our files found under /sysupdate/mntPoint (or its busybox is damaged)"; rm -rf "$T"; }
[ -z "$PKG" ] || say "package $PKG"
say "WCPFULL version $BUILD (version mark @FW_V@; the version shows on the Software update page when installed)"

# The "== system" part of the note (see the top). Read-only. With our checked busybox each command runs under its
# "timeout" (3 s, KILL); without it (no package found) only the parts the shell reads itself are collected. The whole
# runs in the background and is killed after 10 s; what it wrote until then is kept (64 KiB at most).
lim() { "$TBB" timeout -s KILL 3 "$@" 2>&1; }
show() { [ -r "$1" ] && { echo "-- $1"; while IFS= read -r l || [ -n "$l" ]; do printf '%s\n' "${l%"$CR"}"; done < "$1"; }; }
one() { l=; [ -r "$1" ] && read -r l < "$1" 2>/dev/null; printf '%s' "$l"; }
# What run.sh kept in /opt/wcp/state since the install (one-boot marker, the last watcher's boot id, the history of
# every boot: starts, cards seen, arming, bind, tests). Read with the shell alone (no command that could hang), before
# step b removes the old /opt/wcp. At most 12 KiB of the history (run.sh keeps it at about 8).
state() {
    echo "-- /opt/wcp/state (run.sh's history since the last install; removed with the old /opt/wcp below)"
    [ -d ${R}/opt/wcp/state ] || { echo "(no /opt/wcp/state)"; return 0; }
    for f in ${R}/opt/wcp/state/*; do
        [ -f "$f" ] || continue
        echo "- ${f##*/}:"
        n=0; while IFS= read -r l || [ -n "$l" ]; do n=$((n+${#l}+1)); [ $n -le 12288 ] || { echo "(cut)"; break; }; printf '%s\n' "$l"; done < "$f"
    done
}
sysreport() {
    read u _r < ${R}/proc/uptime
    echo "uptime: script start $UP0 s, after the radio's own script (status $ST) $UP1 s, report $u s"
    echo "date: $(lim date)"
    for f in version cmdline meminfo cpuinfo mtd mounts modules; do show ${R}/proc/$f; done
    echo "-- df -k"
    for d in / /opt /pss1 /pss2 /tmp /sysupdate; do echo "$d: $(lim "$TBB" df -P -k ${R}$d | "$TBB" tail -n 1)"; done
    echo "-- ubi"
    for d in ${R}/sys/class/ubi/ubi*; do
        [ -d "$d" ] || continue
        o="${d##*/}:"
        for k in name type data_bytes reserved_ebs usable_eb_size volumes_count total_eraseblocks avail_eraseblocks eraseblock_size \
                 reserved_for_bad bad_peb_count max_ec min_io_size mtd_num; do
            [ -r "$d/$k" ] && o="$o $k=$(one "$d/$k")"
        done
        echo "$o"
    done
    # an earlier version's one-boot marker and its folder (update mode never runs launch.sh, so this is what the
    # earlier boots left). Read only; nothing here deletes it.
    echo "-- /pss2 (the one-boot marker's place until the watch build)"
    lim "$TBB" ls -la ${R}/pss2 ${R}/pss2/wcp | "$TBB" head -n 40
    if [ -e ${R}/pss2/wcp/bind-next-boot ]; then echo "marker: [$(one ${R}/pss2/wcp/bind-next-boot)]"; else echo "marker: none"; fi
    state
    echo "-- du -sk"
    for d in /sysupdate/system /sysupdate/backup; do [ -e ${R}$d ] && echo "$(lim "$TBB" du -sk ${R}$d | "$TBB" tail -n 1)" || echo "$d: not there"; done
    echo "-- ls /sysupdate/system"
    lim "$TBB" ls -la ${R}/sysupdate/system | "$TBB" head -n 30
    for f in /opt/stdplus.ini /pss1/stdplus.ini; do
        [ -r ${R}$f ] || { echo "-- $f: not there"; continue; }
        echo "-- $f (listed keys only)"
        while IFS= read -r l || [ -n "$l" ]; do
            l=${l%"$CR"}
            k=${l%%[ =]*}                      # the key (the radio writes "KEY=value" and "KEY = value")
            case "$l" in '['*']') k=AP_VER ;; *=*) ;; *) k= ;; esac
            case "$k" in
                AP_VER|CUSTM_PQ|CUSTM_MQB|UIMAGE_VER|UBOOT_VER|BT_VER|VIPBL_VER|VIPAP_VER|PLAT|BRAND|CANSPEED|PARTSTR|BT|CODINGS|RVC) printf '%s\n' "$l" ;;
            esac
        done < ${R}$f
    done
    show ${R}/sysupdate/flag.ini; show ${R}/sysupdate/update_info.ini
    echo "-- tools"
    for t in tar xz unxz gunzip gzip sha256sum md5sum timeout sleep reboot mount umount df du dd find awk sed head tail busybox; do
        o="$t:"
        for d in /bin /sbin /usr/bin /usr/sbin; do
            if [ -L ${R}$d/$t ]; then o="$o $d/$t -> $(lim "$TBB" readlink ${R}$d/$t)"; elif [ -e ${R}$d/$t ]; then o="$o $d/$t"; fi
        done
        echo "$o"
    done
    for b in /bin/busybox /sbin/busybox /usr/bin/busybox; do
        [ -x ${R}$b ] && [ ! -L ${R}$b ] && { echo "$b version: $(lim ${R}$b < /dev/null 2>/dev/null | "$TBB" head -n 1 | "$TBB" head -c 200)"
                                               echo "$b --list: $(lim ${R}$b --list < /dev/null | "$TBB" head -c 3000 | "$TBB" tr '\n' ' ')"; break; }
    done
    echo "-- devices (names and types only; nothing is opened)"
    lim "$TBB" ls -ld ${R}/dev/i2c-2 ${R}/dev/ttymxc4 ${R}/dev/ptmx ${R}/dev/pts ${R}/dev/ptyp* ${R}/dev/ttyp* ${R}/dev/mtd* ${R}/dev/ubi* | "$TBB" head -c 6000
    echo "-- usb"
    for d in ${R}/sys/bus/usb/devices/*; do
        [ -r "$d/idVendor" ] && echo "${d##*/}: $(one "$d/idVendor"):$(one "$d/idProduct") speed $(one "$d/speed") $(one "$d/product")"
    done
    echo "-- dmesg (last 60 lines)"
    lim dmesg > "$T/dm.txt"; "$TBB" tail -n 60 "$T/dm.txt"; rm -f "$T/dm.txt"
    read u _r < ${R}/proc/uptime
    echo "-- report done at $u s"
}
SYS=
if [ -n "$PKG" ]; then
    ( sysreport ) > "$T/sys.txt" 2>&1 &
    RP=$!
    ( sleep 10; kill -9 $RP 2>/dev/null ) > /dev/null 2>&1 &
    RW=$!
    wait $RP 2>/dev/null
    kill $RW 2>/dev/null
    SYS=$("$TBB" head -c 65536 "$T/sys.txt" 2>/dev/null)
    rm -f "$T/sys.txt" "$T/dm.txt"
else
    # no busybox of ours: only what the shell reads by itself (no command that could hang)
    SYS="uptime: script start $UP0 s, after the radio's own script (status $ST) $UP1 s
(no checked busybox: short report)
$(for f in version cmdline meminfo mtd mounts; do show ${R}/proc/$f; done 2>&1)
$(state 2>&1)"
fi
# Version mark (System information): CUSTM_PQ/MQB <software> or an earlier mark of ours (<software>-W<nnn>) -> the
# plain software number (the build shows on System information's build row; pwr_agent reads these into 10-byte
# fields, so 9 characters at most). AP_VER: the package's (or the plain update's) -> the radio's, all three set by
# scripts/package_full.py. The updater's menu refuses a package whose AP_VER equals the radio's; with the radio's
# value both the plain VW update (the way back to stock) and any WCPFULL (the same build again too) are accepted.
# Nothing else in the radio's software compares AP_VER (pwr_agent only passes the four numbers on). Only those three
# lines change; the file's line endings are kept. /pss1/stdplus.ini is only there if the updater could not delete
# it; then it is the one the radio keeps (the updater copies it over /opt/stdplus.ini before it compares), and it
# gets the same changes.
marks() { # $1 = the version mark
    for P in ${R}/opt/stdplus.ini ${R}/pss1/stdplus.ini; do
        [ -f $P ] && grep -q '^CUSTM_PQ=@FW_V@' $P || continue
        grep -qE "^CUSTM_PQ=$1$CR?\$" $P && grep -qE "^AP_VER=@AP_RADIO_RE@$CR?\$" $P && continue
        rm -f $P.new
        cp -p $P $P.new &&
        while IFS= read -r l || [ -n "$l" ]; do
            e=; case "$l" in *"$CR") e=$CR; l=${l%"$CR"} ;; esac    # keep the file's line endings (\r\n or \n)
            case "$l" in
                CUSTM_PQ=@FW_V@|CUSTM_PQ=@FW_V@-W*) l=CUSTM_PQ=$1 ;;
                CUSTM_MQB=@FW_V@|CUSTM_MQB=@FW_V@-W*) l=CUSTM_MQB=$1 ;;
                AP_VER=@AP_STOCK@|AP_VER=@AP_PKG@) l=AP_VER=@AP_RADIO@ ;;
            esac
            printf '%s%s\n' "$l" "$e"
        done < $P > $P.new &&
        [ "$(grep -c '' $P)" = "$(grep -c '' $P.new)" ] &&
        [ "$(grep -v -e '^CUSTM_' -e '^AP_VER=' $P)" = "$(grep -v -e '^CUSTM_' -e '^AP_VER=' $P.new)" ] &&
        grep -qE "^CUSTM_PQ=$1$CR?\$" $P.new &&
        grep -qE "^AP_VER=@AP_RADIO_RE@$CR?\$" $P.new &&
        { sync; mv $P.new $P; }
        rm -f $P.new
    done
    sync
}
note() { # the note on the stick (best effort: a read-only or full stick changes nothing)
    read UP2 _r < ${R}/proc/uptime
    [ -z "$PKG" ] || { printf '%s== system (read-only report; this file is yours: it names your radio, do not post it publicly)\n%s\nuptime at the end: %s s\n' "$NOTE" "$SYS" "$UP2" > "${PKG%/*}/wcp-install.txt"; } 2>/dev/null
}
# The native screen changes VW's own /opt/hmi on flash (hmiprep apply). The updater
# has just written VW's /opt/hmi again, so an earlier install's record, undo copies, restore marker and temporary file
# describe a file that is gone: removed here, before the free-space check, on every path. Kept only if /opt/hmi still
# has the size the record names (the changed file still there: then the undo is its only way back, and the flash job
# below sees it). Native is ON at every install by default (no card or stick file turns it on), unless one of these
# marks in /pss2/wcpui says otherwise:
#   nativeui-off  the user's way back (card wcp-nativeui-off, or wcp-stockhmi),
#   hmi-bad       a bad native start (hmiprep's verdict: crash, frozen, link not working, wrong SHA-256),
#   rescued       the rescue card wcp-rescue was used,
# each "patch=<SHA-256 of the hmi.patch installed then> ...": it holds (native OFF at this install, the mark kept) while
# this package brings the SAME hmi.patch, so a rescue or reflash of a bad build never puts its changed hmi back; a
# package with another hmi.patch (a new build) clears it and turns native on again. A mark without that word (written by
# earlier versions) counts as another patch; a patch= word whose value is empty, "unknown" or not 64 hex HOLDS (whose
# patch it was is not known). Also OFF for this install only: a pending restore (hmi-restore), and an older build's
# forced stock (stockhmi: turned into nativeui-off for this package's patch, so it holds as before; kept as stockhmi
# when this package's hmi.patch cannot be read). A mark that this package clears is only set aside
# (<mark>.held: hmiprep's apply does not see it) and removed at the very end when the changed hmi really is on flash
# with native on; any other end (install not verified, start line refused, flash job failed, margin) puts it back, so a
# failed install of another build never erases a mark. A .held left by a cut install goes back first.
# An hmi-bad written only because the screen never drew (older builds) is set aside like another patch's mark: a
# start woken with the screen off looks the same.
NATIVE_ON=1; NATIVE_SRC="the default"
# this package's hmi.patch: its line in our manifest (taken out of the package with the busybox above, checked here
# against the manifest's SHA-256 built into this script; no second pass over the package)
NEWPSHA=
if [ -n "$PKG" ] && [ -x "$TBB" ] && [ -f "$T/wcp/MANIFEST.sha256" ] && [ "$(tsha "$T/wcp/MANIFEST.sha256")" = "$P_MAN_SHA" ]; then
    while read -r _h _f; do [ "$_f" = ui/hmi.patch ] && NEWPSHA=$_h; done < "$T/wcp/MANIFEST.sha256"
fi
case "$NEWPSHA" in *[!0-9a-f]*) NEWPSHA= ;; esac; [ ${#NEWPSHA} = 64 ] || NEWPSHA=
N_BLOCK=
[ ! -e ${R}/pss2/wcpui/hmi-restore ] || N_BLOCK="a restore was pending (VW's hmi had to go back)"
if [ -e ${R}/pss2/wcpui/stockhmi ] && [ -n "$NEWPSHA" ]; then
    if echo "patch=$NEWPSHA forced stock from an older build (stockhmi), kept at the version $BUILD install" > ${R}/pss2/wcpui/nativeui-off 2>/dev/null; then rm -f ${R}/pss2/wcpui/stockhmi; sync; fi
    N_BLOCK="${N_BLOCK:+$N_BLOCK; }forced stock (an older build's stockhmi, now nativeui-off)"
elif [ -e ${R}/pss2/wcpui/stockhmi ]; then
    N_BLOCK="${N_BLOCK:+$N_BLOCK; }forced stock (an older build's stockhmi, kept: this package's hmi.patch could not be read)"
fi
N_HELD=
# the end of the marks set aside below ($1 = keep: put back whatever the flash says, e.g. the stock scripts failed)
n_held_end() {
    [ -n "$N_HELD" ] || return 0
    _nfl=; [ "$1" = keep ] || [ ! -x ${R}/opt/wcpui/hmiprep ] || _nfl=$(HMIPREP_ROOT="$R" ${R}/opt/wcpui/hmiprep flash 2>/dev/null)
    if [ -n "$NATIVE_ON" ] && [ "$_nfl" = patched ] && [ -f ${R}/pss2/wcpui/nativeui ]; then
        for _nf in $N_HELD; do rm -f ${R}/pss2/wcpui/$_nf.held 2>/dev/null; done
        say "native screen: the mark(s)$N_HELD removed (the new native screen is on flash)"
    else
        for _nf in $N_HELD; do
            if [ -e ${R}/pss2/wcpui/$_nf ]; then rm -f ${R}/pss2/wcpui/$_nf.held; else mv -f ${R}/pss2/wcpui/$_nf.held ${R}/pss2/wcpui/$_nf; fi 2>/dev/null
        done
        rm -f ${R}/pss2/wcpui/nativeui 2>/dev/null
        say "native screen: the mark(s)$N_HELD put back (the new native screen did not get onto flash: flash ${_nfl:-not read}); a later install decides again"
    fi
    N_HELD=; sync
}
for _nm in nativeui-off:"switched off (wcp-nativeui-off)" hmi-bad:"the last native start was bad (hmi-bad)" rescued:"the rescue card was used (rescued)"; do
    _nf=${_nm%%:*}; _nwhy=${_nm#*:}
    # a mark set aside by an install that was cut (power gone) goes back first
    if [ -e ${R}/pss2/wcpui/$_nf.held ]; then
        if [ -e ${R}/pss2/wcpui/$_nf ]; then rm -f ${R}/pss2/wcpui/$_nf.held; else mv -f ${R}/pss2/wcpui/$_nf.held ${R}/pss2/wcpui/$_nf; fi 2>/dev/null
        sync
    fi
    [ -e ${R}/pss2/wcpui/$_nf ] || continue
    _nw=; read -r _nw _nr < ${R}/pss2/wcpui/$_nf 2>/dev/null
    case "$_nw" in
        patch=*) _nw=${_nw#patch=}
                 case "$_nw" in *[!0-9a-f]*) _nw=bad ;; esac; [ ${#_nw} = 64 ] || _nw=bad ;;   # empty/unknown/malformed
        *) _nw=legacy ;;
    esac
    if [ -z "$NEWPSHA" ]; then
        N_BLOCK="${N_BLOCK:+$N_BLOCK; }$_nwhy (this package's hmi.patch could not be read: the mark kept)"
    elif [ "$_nf" = hmi-bad ] && case "$_nr" in "frozen: no drawing, state "[!T]*|"no hmi process 30 s"*|*"native starts in a row ended before their verdict without the screen ever drawing"*) true ;; *) false ;; esac \
         && mv -f ${R}/pss2/wcpui/$_nf ${R}/pss2/wcpui/$_nf.held 2>/dev/null && [ ! -e ${R}/pss2/wcpui/$_nf ]; then
        sync; N_HELD="$N_HELD $_nf"
        say "native screen: the mark hmi-bad set aside: it was written only because the screen never drew ($_nr), which a start woken with the screen off also does; the native screen is tried again (the mark is removed only once it is on flash)"
    elif [ "$_nw" = bad ]; then
        N_BLOCK="${N_BLOCK:+$N_BLOCK; }$_nwhy (the mark does not say which hmi.patch: kept)"
    elif [ "$_nw" = "$NEWPSHA" ]; then
        N_BLOCK="${N_BLOCK:+$N_BLOCK; }$_nwhy, with this same native screen (hmi.patch ${NEWPSHA%"${NEWPSHA#????????}"})"
    elif mv -f ${R}/pss2/wcpui/$_nf ${R}/pss2/wcpui/$_nf.held 2>/dev/null && [ ! -e ${R}/pss2/wcpui/$_nf ]; then
        sync; N_HELD="$N_HELD $_nf"
        say "native screen: the mark $_nf ($_nwhy) set aside: this package brings another hmi.patch (${NEWPSHA%"${NEWPSHA#????????}"}, the mark had ${_nw%"${_nw#????????}"}), so the new native screen is tried (the mark is removed only once it is on flash)"
    else N_BLOCK="${N_BLOCK:+$N_BLOCK; }$_nwhy (/pss2/wcpui/$_nf could not be set aside)"; fi
done
# a stray wcp-nativeui (an earlier version's card file) on the stick or a card: one line, nothing else (not read)
_nds="$M"; [ -z "$PKG" ] || _nds="$_nds ${PKG%/*}"
while read -r _nd _nmp _nt _nr; do case "$_nt" in vfat|msdos|exfat|fuseblk) _nds="$_nds ${R}$_nmp" ;; esac; done < ${R}/proc/mounts 2>/dev/null
for _nd in $_nds; do [ -f "$_nd/wcp-nativeui" ] && say "native screen: $_nd/wcp-nativeui is no longer used (native is on by default; the way back is wcp-nativeui-off)"; done
if [ -n "$N_BLOCK" ]; then
    say "native screen OFF at this install: $N_BLOCK. On again: a WCPFULL with a new native screen (another hmi.patch)"
    NATIVE_ON=; rm -f ${R}/pss2/wcpui/nativeui 2>/dev/null
fi
N_KEEP=
if [ -f ${R}/opt/wcpui/hmi.rec ]; then   # kept unless /opt/hmi's size is known and is not the record's (a stale record is harmless)
    _nrs=; read -r _nw1 _nw2 _nrs _nrr < ${R}/opt/wcpui/hmi.rec 2>/dev/null; _nrs=${_nrs#size=}
    _nhs=; [ ! -x "$TBB" ] || _nhs=$("$TBB" stat -c %s ${R}/opt/hmi 2>/dev/null)
    [ -n "$_nhs" ] && [ "$_nhs" != "$_nrs" ] || N_KEEP=1
fi
if [ -n "$N_KEEP" ]; then
    say "native screen: /opt/hmi still has the changed file's size after the update: its record and undo copies kept (the flash job below handles it)"
else
    rm -f ${R}/opt/wcpui/hmi.rec ${R}/opt/wcpui/hmi.rec.new ${R}/opt/wcpui/hmi.undo ${R}/opt/wcpui/hmi.undo.new ${R}/pss2/wcpui/hmi.undo \
          ${R}/pss2/wcpui/hmi.undo.new ${R}/pss2/wcpui/hmi-restore ${R}/pss2/wcpui/hmi-restore.new ${R}/pss2/wcpui/hmi-stock 2>/dev/null
fi
rm -f ${R}/opt/hmi.wcp-part 2>/dev/null
# hmiprep's start record begins anew at every install (on every path)
rm -f ${R}/pss2/wcpui/hmi-state ${R}/pss2/wcpui/hmi-state.new 2>/dev/null
# An earlier version's screen add-on files go on every path, before the free-space
# check (the updater has just put VW's launch.sh in place, so nothing loads them any more): its libraries and check.sh
# in /opt/wcpui (hard links to an earlier /opt/wcp/ui: they hold their data until removed) and its markers in
# /pss2/wcpui. The native screen's files there (hmiprep, hmi.patch, hmi.rec, hmi.undo, nativeui, hmi-*, the off
# switches) stay.
_ao=
for _af in ${R}/opt/wcpui/libwcpui.so ${R}/opt/wcpui/libwcpui-hmi.so ${R}/opt/wcpui/check.sh ${R}/pss2/wcpui/enabled \
           ${R}/pss2/wcpui/disabled ${R}/pss2/wcpui/attempt ${R}/pss2/wcpui/why ${R}/pss2/wcpui/start-fails \
           ${R}/pss2/wcpui/draw-fails ${R}/pss2/wcpui/stuck-fails ${R}/pss2/wcpui/planned ${R}/pss2/wcpui/native-ok; do
    [ -e "$_af" ] || continue
    rm -f "$_af" 2>/dev/null
    if [ -e "$_af" ]; then _ao="$_ao ${_af#${R}}(NOT removed)"; else _ao="$_ao ${_af#${R}}"; fi
done
rm -f ${R}/opt/wcpui/*.new 2>/dev/null
[ -z "$_ao" ] || say "the old screen add-on's files removed:$_ao"
sync
[ -z "$NATIVE_ON" ] || say "native screen ON at this install ($NATIVE_SRC): VW's /opt/hmi gets changed on flash after the wireless steps"

if [ "$ST" != 0 ]; then
    say "the radio's after_app_update.sh ended with status $ST: wireless steps skipped (launch.sh and the version mark left as the update file has them; AP_VER @AP_RADIO@)"
    n_held_end keep
    note
    rm -rf "$T"
    marks @FW_V@
    exit $ST
fi

# b. an earlier install's files out (whatever happens next: nothing starts them any more)
rm -rf "$WD"
sync
[ -e "$WD" ] && WHY="could not remove the old /opt/wcp"

# c. free space on the file system that holds /opt (1 KiB blocks, "Available" column)
if [ -z "$WHY" ]; then
    AV=$($TBB df -P -k "${R}/opt" 2>/dev/null | { read -r _h; read -r _f _b _u a _r; echo "$a"; })
    case "$AV" in ''|*[!0-9]*) WHY="free space could not be read"; AV= ;; esac
fi
if [ -z "$WHY" ]; then
    _old=0
    [ "$UI_OLD_KB" -gt 0 ] && [ "$UI_NEW_RAW_B" -gt 0 ] || _old=
    for _of in ${R}/opt/wcpui/hmiprep ${R}/opt/wcpui/hmi.patch; do
        [ -n "$_old" ] || break
        _os=; [ -f "$_of" ] && [ "$($TBB stat -c %h "$_of" 2>/dev/null)" = 1 ] && _os=$($TBB stat -c %s "$_of" 2>/dev/null)
        case "$_os" in ''|*[!0-9]*) _old= ;; *) _old=$((_old + _os)) ;; esac
    done
    if [ -n "$_old" ]; then
        if [ $_old -ge $UI_NEW_RAW_B ]; then _old=$UI_OLD_KB; else _old=$((UI_OLD_KB * _old / UI_NEW_RAW_B)); fi
        say "free on the root file system: $AV KiB; needed: $((PAYLOAD_KB + MARGIN_KB - _old)) KiB (files $PAYLOAD_KB + margin $MARGIN_KB - $_old for the earlier hmiprep and hmi.patch this install replaces)"
    else
        _old=0
        say "free on the root file system: $AV KiB; needed: $((PAYLOAD_KB + MARGIN_KB)) KiB (files $PAYLOAD_KB + margin $MARGIN_KB)"
    fi
    [ "$AV" -ge $((PAYLOAD_KB + MARGIN_KB - _old)) ] || WHY="too little room on the root file system"
    # the updater keeps the boot loader and kernel it wrote (about 3 MiB) until the next flash, which skips them
    if [ -n "$WHY" ] && { [ -f ${R}/sysupdate/system/kernelImage ] || [ -f ${R}/sysupdate/system/u-boot.bin ]; }; then
        WHY="$WHY (this flash also wrote the radio's boot loader or kernel, whose copies take about 3 MiB until the next flash: flash the same package again)"
    fi
fi

# d. our files into /opt/wcp, every one checked; on any failure all of /opt/wcp goes again
if [ -z "$WHY" ]; then
    mkdir -p "$WD" && tar -xvf "$PKG" wcp -C "${R}/opt" > /dev/null 2>&1 || WHY="unpacking wcp/ from the package failed"
    sync
fi
if [ -z "$WHY" ]; then
    SM=$WD/MANIFEST.sha256
    ok=
    if [ -f "$SM" ] && [ "$(tsha "$SM")" = "$P_MAN_SHA" ] && [ "$(grep -c '' "$SM")" = "$P_MAN_LINES" ]; then
        n=0; bad=
        while read -r h f; do
            n=$((n+1))
            case "$f" in ''|/*|*..*) bad=1; break ;; esac
            { [ -f "$WD/$f" ] && [ "$(tsha "$WD/$f")" = "$h" ]; } || { bad=1; break; }
        done < "$SM"
        [ -z "$bad" ] && [ "$n" = "$P_MAN_LINES" ] && ok=1
    fi
    [ -n "$ok" ] || WHY="a file of ours arrived damaged or short"
fi
if [ -z "$WHY" ]; then
    INSTALLED=1
    # the start-up programs in fast/ run straight from flash (linked into RAM by run.sh; the root file system is
    # read-only then, so this is the only chance): executable whatever mode the radio's tar gave them
    # + ui/hmiprep, the four-tool program (rtk-btfw, wcp-racecalm, wcp-eject, hmiprep)
    chmod 755 "$WD/fast/wcpd" "$WD/fast/hostapd" "$WD/fast/wcp-vmf" "$WD/ui/hmiprep" 2>/dev/null
else
    rm -rf "$WD"
    sync
fi
rm -rf "$T"

# f. the native screen's start line. Its two files came with
#    ours (wcp/ui/hmiprep, the four-tool program, and wcp/ui/hmi.patch), so the manifest checked them above like every
#    other file; they get a second name in their own folder /opt/wcpui (hard links) and are checked against the
#    manifest once more there. Then launch.sh's pwr_agent line becomes ONE line: hmiprep go (only with the changed hmi's
#    record /opt/wcpui/hmi.rec, hmiprep executable, in the first 30 s; its own alarm bounds it), then ./pwr_agent in the
#    background in every case (whatever hmiprep answered, also if it is missing, killed or crashed). No LD_PRELOAD, no
#    check.sh line, nothing written under /pss2 by launch.sh. (The line may not contain the text /opt/wcp/: the
#    wireless scripts take every line with it for theirs; it keeps /opt/wcpui/ and pwr_agent: run.sh and the undo key
#    on both.) launch.sh is replaced only if: undoing the change gives back the file of before byte for byte, the
#    radio's own shell accepts both files (sh -n: read, run nothing), exactly one stock pwr_agent line was there, the
#    two wireless lines are still there unchanged, and a byte-exact copy of the file of before is in
#    /opt/wcpui/launch.sh.before; sync before the swap. Any failure here leaves the wireless install and its two lines as
#    they are, without the start line (so no native screen: VW's own hmi, wireless works); the reason goes into
#    wcp-install.txt. Any line of ours already in launch.sh (only possible without the updater's own launch.sh, e.g.
#    this script run twice; also an earlier version's add-on line and check.sh line) is taken out first.
UD=${R}/opt/wcpui
US=${R}/pss2/wcpui
UF=${R}/opt/launch.sh
U_STOCK='./pwr_agent -o -v &'
U_GATE='[ -f /opt/wcpui/hmi.rec ] && [ -x /opt/wcpui/hmiprep ] && read wcph_up wcph_x < /proc/uptime && [ "${wcph_up%%.*}" -lt 30 ] && { /opt/wcpui/hmiprep go </dev/null >/dev/null 2>&1 || :; }; ./pwr_agent -o -v &'
U_FILES="hmiprep hmi.patch"
# the shell launch.sh runs under (the radio's /bin/sh; R: tests only)
U_SH=${R}/bin/sh; [ -x "$U_SH" ] || U_SH=sh
u_endnl() { _l=x; while IFS= read -r _l; do :; done < "$1"; [ -z "$_l" ]; }       # ends with a line end
u_same() { [ "$(grep -c '' "$1")" = "$(grep -c '' "$2")" ] && [ "$(cat "$1")" = "$(cat "$2")" ] && u_endnl "$1" && u_endnl "$2"; }
u_without() { # $1 without our screen lines: the pwr_agent line as the radio has it, any other /opt/wcpui/ line (an earlier version's check.sh) gone
    while IFS= read -r l || [ -n "$l" ]; do
        case "$l" in
            *'/opt/wcpui/'*'pwr_agent'*) printf '%s\n' "$U_STOCK" ;;
            *'/opt/wcpui/'*) ;;
            *) printf '%s\n' "$l" ;;
        esac
    done < "$1"
}
u_with() { # $1 (no screen line) with it
    while IFS= read -r l || [ -n "$l" ]; do
        if [ "$l" = "$U_STOCK" ]; then printf '%s\n' "$U_GATE"; else printf '%s\n' "$l"; fi
    done < "$1"
}
u_hash() { _h=; while read -r h f; do [ "$f" = "ui/$1" ] && _h=$h; done < "$WD/MANIFEST.sha256"; echo "$_h"; }
u_sha() { s=$("$WD/busybox" sha256sum "$1" 2>/dev/null) && echo "${s%% *}"; }
UWHY=
ui_steps() {
    UWHY="the wireless steps above did not complete"; [ -n "$VERIFIED" ] && [ -x "$WD/busybox" ] || return 1
    # 1. the files, from the checked ones in /opt/wcp/ui, each checked against the manifest again where it lands
    UWHY="could not make /opt/wcpui"; mkdir -p "$UD" || return 1
    for n in $U_FILES; do
        h=$(u_hash $n)
        UWHY="ui/$n is not in the manifest"; [ ${#h} = 64 ] || return 1
        # (flash space) a second name for the checked file (hard link: no second copy of the data on flash; the
        # old file is replaced by the mv below, never written in place); a plain copy only if the link fails
        UWHY="could not copy $n into /opt/wcpui"; rm -f "$UD/$n.new"
        ln "$WD/ui/$n" "$UD/$n.new" 2>/dev/null || cat "$WD/ui/$n" > "$UD/$n.new" || return 1
        UWHY="$n arrived damaged in /opt/wcpui"; [ "$(u_sha "$UD/$n.new")" = "$h" ] || return 1
        UWHY="could not put $n in place"; chmod 755 "$UD/$n.new" && { sync; mv "$UD/$n.new" "$UD/$n"; } || return 1
    done
    sync
    # 2. launch.sh (the update file's, with the two wireless lines; an older line of ours of any build taken out first)
    UWHY="no /opt/launch.sh"; [ -f "$UF" ] || return 1
    rm -f "$UF.wcpui-base" "$UF.wcpui-new" "$UF.wcpui-back"
    if grep -q '/opt/wcpui/' "$UF"; then u_without "$UF" > "$UF.wcpui-base"; else cat "$UF" > "$UF.wcpui-base"; fi
    UWHY="launch.sh does not start with #!/bin/sh"; head -n 1 "$UF.wcpui-base" | grep -q '^#!/bin/sh' || return 1
    UWHY="launch.sh does not end with a line end"; u_endnl "$UF.wcpui-base" || return 1
    UWHY="launch.sh still names /opt/wcpui/"; ! grep -q '/opt/wcpui/' "$UF.wcpui-base" || return 1
    UWHY="launch.sh has not exactly one line './pwr_agent -o -v &'"
    [ "$(grep -c '^\./pwr_agent -o -v &$' "$UF.wcpui-base")" = 1 ] && [ "$(grep -c 'pwr_agent' "$UF.wcpui-base")" = 1 ] || return 1
    UWHY="launch.sh has not exactly the two wireless lines"; [ "$(grep -c '/opt/wcp/' "$UF.wcpui-base")" = 2 ] || return 1
    UWHY="the start line names /opt/wcp/ (the wireless tag)"; case "$U_GATE" in */opt/wcp/*) return 1 ;; esac
    UWHY="could not write the new launch.sh"; cp -p "$UF" "$UF.wcpui-new" && u_with "$UF.wcpui-base" > "$UF.wcpui-new" || return 1
    UWHY="the new launch.sh is not as planned"
    [ "$(grep -c '/opt/wcpui/' "$UF.wcpui-new")" = 1 ] &&
    [ "$(grep -c '' "$UF.wcpui-new")" = "$(grep -c '' "$UF.wcpui-base")" ] &&
    [ "$(grep -c 'pwr_agent' "$UF.wcpui-new")" = 1 ] &&
    [ "$(grep '/opt/wcp/' "$UF.wcpui-new")" = "$(grep '/opt/wcp/' "$UF.wcpui-base")" ] || return 1
    UWHY="undoing the change does not give back the launch.sh of before"
    u_without "$UF.wcpui-new" > "$UF.wcpui-back" && u_same "$UF.wcpui-back" "$UF.wcpui-base" || return 1
    UWHY="the radio's shell does not accept the launch.sh of before (sh -n)"; $U_SH -n "$UF.wcpui-base" || return 1
    UWHY="the radio's shell does not accept the new launch.sh (sh -n)"; $U_SH -n "$UF.wcpui-new" || return 1
    UWHY="could not keep a copy of the launch.sh of before"
    cat "$UF.wcpui-base" > "$UD/launch.sh.before" && u_same "$UD/launch.sh.before" "$UF.wcpui-base" || return 1
    UWHY="could not put the new launch.sh in place"; { sync; mv "$UF.wcpui-new" "$UF"; } || return 1
    sync
    UWHY=
}
# the start line out (only if a line of ours is there, also an older build's add-on line and check.sh line; never
# touches the wireless lines)
ui_off() {
    if [ -f "$UF" ] && grep -q '/opt/wcpui/' "$UF"; then
        rm -f "$UF.wcpui-new"
        cp -p "$UF" "$UF.wcpui-new" &&
        u_without "$UF" > "$UF.wcpui-new" &&
        ! grep -q '/opt/wcpui/' "$UF.wcpui-new" &&
        head -n 1 "$UF.wcpui-new" | grep -q '^#!/bin/sh' &&
        [ "$(grep -c '^\./pwr_agent -o -v &$' "$UF.wcpui-new")" = 1 ] &&
        [ "$(grep '/opt/wcp/' "$UF.wcpui-new")" = "$(grep '/opt/wcp/' "$UF")" ] &&
        { sync; mv "$UF.wcpui-new" "$UF"; }
        rm -f "$UF.wcpui-new"
    fi
    rm -f "$UD"/*.new 2>/dev/null
    sync
}
ui_off > /dev/null 2>&1
# /pss2/wcpui/nativeui is not cleared by an install: native_steps below writes it when native is on.
# Earlier versions had off switches for parts of the native screen and the Bonjour fix, set by card files
# (wcp-list-off, wcp-ndisc-off, wcp-mark-off, wcp-skip113-off, wcp-linkadd-off, wcp-linkfb-off, wcp-linkcable-off,
# wcp-linkwatch-off, wcp-linkpick-off, wcp-linklog-off, wcp-bjstock): what they left in /pss2 is removed here. Two
# remain as off switches, cleared by every install (every flash starts with the defaults): pagehookoff
# (wcp-pagehook-off) and vwkbdoff (wcp-vwkbd-off).
for _lo in wcpui/listoff wcpui/list wcpui/ndiscoff wcpui/markoff wcpui/skip113off wcpui/linkaddoff wcpui/linkfboff wcpui/linkcbloff \
           wcpui/linkwatchoff wcpui/linkpickoff wcpui/linklogoff wcp/bjstock wcpui/pagehookoff wcpui/vwkbdoff; do
    [ -e ${R}/pss2/$_lo ] || continue
    _low="a removed switch: the default always"
    case $_lo in *pagehookoff|*vwkbdoff) _low="an off switch: on again, the default" ;; esac
    if rm -f ${R}/pss2/$_lo; then sync; say "cleared by this install: /pss2/$_lo ($_low)"
    else say "/pss2/$_lo could not be removed"; fi
done
# the settings files mirrored from a card (/pss2/wcp/opts) and the 20 MHz fallback mark (ap-narrow) start anew
# with every flash: the first card look after it stores the card's files again (they count from the next start).
# The turn directions' word stays: without it the cluster is empty until a card is read.
_oc=
for _of in ${R}/pss2/wcp/opts/*; do
    [ -f "$_of" ] && [ "${_of##*/}" != wcp-navtest.txt ] || continue
    _oc="$_oc ${_of##*/}"; rm -f "$_of" 2>/dev/null
done
[ -z "$_oc" ] || { sync; say "the stored card settings (/pss2/wcp/opts) cleared by this install:$_oc (the card in the slot is read again at the first start)"; }
[ ! -e ${R}/pss2/wcp/ap-narrow ] || { rm -f ${R}/pss2/wcp/ap-narrow; sync; say "the 20 MHz fallback mark (ap-narrow) cleared: the next start tries 80 MHz again"; }
[ ! -e ${R}/pss2/wcp/ap-nocp ] || { rm -f ${R}/pss2/wcp/ap-nocp; sync; say "the CarPlay profile fallback mark (ap-nocp) cleared: the next start tries it again"; }
# the settings page is ON by default: every install clears its off switch (card wcp-settingspage-off,
# /pss2/wcpui/settingspage-off) and an earlier version's opt-in file. Its store /pss2/wcp/settings stays; printed so the report shows it.
rm -f ${R}/pss2/wcpui/settingspage 2>/dev/null
if [ -e ${R}/pss2/wcpui/settingspage-off ]; then
    if rm -f ${R}/pss2/wcpui/settingspage-off; then sync; say "native screen: the settings page switched ON again by this install (the default; a card with wcp-settingspage-off turns it off)"
    else say "native screen: /pss2/wcpui/settingspage-off could not be removed (the page stays off)"; fi
fi
if [ -f ${R}/pss2/wcp/settings ]; then say "settings page store (/pss2/wcp/settings, used only with the page on): $("$TBB" head -c 512 ${R}/pss2/wcp/settings 2>/dev/null | "$TBB" tr '\n' ' ')"; fi

# the native screen: VW's /opt/hmi changed ON FLASH by hmiprep (only after ui_steps put hmiprep, hmi.patch
# and the start line with "hmiprep go" in place; never without that line). hmiprep apply install: the stock file's
# SHA-256 checked, the undo data made and PROVEN (the changed file + undo = VW's file again), kept twice
# (/opt/wcpui/hmi.undo, /pss2/wcpui/hmi.undo), the changed file written as /opt/hmi.wcp-part, fsync, read back = the
# patch's result line, the record /opt/wcpui/hmi.rec, then the rename over /opt/hmi and sync; any error: /opt/hmi
# untouched. Time limit N_LIM s (killed: the .part removed). Afterwards the margin for VW's later updates must
# still hold (df >= MARGIN_KB), else VW's hmi goes back (hmiprep apply with the switch off) and native stays off.
N_LIM=180
N_DONE=; N_TRIED=
n_df() { "$WD/busybox" df -P -k "${R}/opt" 2>/dev/null | { read -r _h; read -r _f _b _u a _r; echo "$a"; }; }
n_apply() { HMIPREP_ROOT="$R" "$WD/busybox" timeout -s KILL $N_LIM "$UD/hmiprep" apply install 2>&1 | "$WD/busybox" tail -n 1; }
n_flash() { HMIPREP_ROOT="$R" "$UD/hmiprep" flash 2>/dev/null; }
native_steps() {
    if [ -z "$NATIVE_ON" ]; then
        N_DONE=1
        if case "$(n_flash)" in patched*) true ;; *) false ;; esac; then   # (only with N_KEEP: the changed file survived the update) back to VW's
            rm -f ${R}/pss2/wcpui/nativeui; _na=$(n_apply)
            say "native screen off at this install: the changed hmi still on flash -> VW's hmi put back: $_na; flash now: $(n_flash)"
        fi
        rm -f ${R}/pss2/wcpui/nativeui 2>/dev/null; sync
        return 0
    fi
    N_TRIED=1
    if [ ! -x "$UD/hmiprep" ] || [ ! -f "$UD/hmi.patch" ]; then say "native screen: NOT changed: hmiprep or hmi.patch missing in /opt/wcpui"; return 1; fi
    mkdir -p "$US" && : > "$US/nativeui" || { say "native screen: NOT changed: /pss2/wcpui/nativeui could not be written"; return 1; }
    sync
    _nb=$(n_df); read _nu0 _r < ${R}/proc/uptime
    _na=$(n_apply)
    read _nu1 _r < ${R}/proc/uptime
    rm -f ${R}/opt/hmi.wcp-part 2>/dev/null; sync
    _naf=$(n_df); _nfl=$(n_flash)
    say "native screen: flash job ${_nu0}-${_nu1} s (uptime): $_na; flash now: $_nfl; free on root before $_nb KiB, after $_naf KiB (margin $MARGIN_KB)"
    if [ "$_nfl" = patched ]; then
        case "$_naf" in ''|*[!0-9]*) _naf=0 ;; esac
        if [ "$_naf" -ge $MARGIN_KB ]; then
            N_DONE=1
            say "native screen ON: VW's /opt/hmi is CHANGED on flash (undo kept twice); the first start after this flash already runs it. Way back: a bad start turns it off and the start after it puts VW's hmi back by itself (hmi-bad: a reflash of this build keeps it off, a WCPFULL with another hmi.patch tries again); card wcp-nativeui-off (from the next start, the same rule); the rescue card wcp-rescue; or flash VW's @FW_V@ update"
            return 0
        fi
        rm -f "$US/nativeui"; sync
        _na=$(n_apply)
        say "native screen NOT kept: flash would stay below the margin of $MARGIN_KB KiB (free $_naf KiB): VW's hmi put back: $_na; flash now: $(n_flash)"
    else
        say "native screen: VW's /opt/hmi NOT changed (stays VW's file): ${_na:-the flash job gave no answer (time limit $N_LIM s?)}"
    fi
    rm -f "$US/nativeui" ${R}/opt/hmi.wcp-part 2>/dev/null
    case "$(n_flash)" in patched*) ;; *) rm -f ${R}/opt/wcpui/hmi.rec 2>/dev/null ;; esac
    sync
    N_DONE=1
    return 1
}

# e. the install steps (as a function: run only when told below)
wcp_steps() {
@WCPTEST8_INSTALL_STEPS@
}
# For files unpacked and checked just now. Without them, and with no /opt/wcp left, the steps find no manifest and
# only take any line of ours out of launch.sh (the updater has just put the update file's own launch.sh there, so
# normally there is none); their messages about the missing files are not shown.
if [ -n "$INSTALLED" ]; then
    wcp_steps
elif [ ! -e "$WD" ]; then
    wcp_steps > /dev/null 2>&1
fi
if [ -n "$VERIFIED" ]; then
    say "installed: /opt/wcp and the two launch.sh lines; version mark @FW_V@ (version $BUILD on the Software update page)"
    # normal mode never turns itself off; the fail-safe counter of an earlier version is removed
    if [ -f ${R}/pss2/wcp/normal-starts ]; then
        rm -f ${R}/pss2/wcp/normal-starts && say "normal mode's old fail-safe counter removed (normal mode never turns itself off)"
    fi
    # normal mode is the default: /pss2/wcp/mode absent or "normal" = on, "off" = off. Earlier versions wrote
    # nothing for off (an absent file was off), so an absent file is settled here from the radio's own summary: its last
    # line about the mode an OFF by the user (wcp-off card, the screen's Wireless off) -> "off" is written (it stays
    # off; the screen's Turn on brings it back); anything else (never switched off, on again, the old fail-safe) ->
    # "normal".
    if [ ! -e ${R}/pss2/wcp/mode ]; then
        _ml=
        [ -f ${R}/pss2/wcp/log/summary.txt ] && while IFS= read -r _l; do
            case "$_l" in
            *"normal mode turned itself OFF"*|*"normal mode OFF"*|*"wireless OFF from the screen"*|*"normal mode ON"*|*"wireless ON"*|*"Wireless on from the screen"*) _ml=$_l ;;
            esac
        done < ${R}/pss2/wcp/log/summary.txt
        _mv=normal
        case "$_ml" in *"normal mode turned itself OFF"*) ;; *"normal mode OFF"*|*"wireless OFF from the screen"*) _mv=off ;; esac
        if mkdir -p ${R}/pss2/wcp 2>/dev/null && echo $_mv > ${R}/pss2/wcp/mode 2>/dev/null; then
            sync
            if [ $_mv = off ]; then say "normal mode: OFF kept (it was switched off before this flash: ${_ml%% *}); the screen's Wireless > Turn on turns it on"
            else say "normal mode: ON (the default; /pss2/wcp/mode written)"; fi
        else say "normal mode: /pss2/wcp/mode could not be written (on all the same: the default)"; fi
    else
        _mv=; read -r _mv _r < ${R}/pss2/wcp/mode 2>/dev/null
        say "normal mode: $([ "$_mv" = off ] && echo "OFF (switched off; the screen's Wireless > Turn on turns it on)" || echo ON)"
    fi
    # the record of checked files (run.sh's cheap checks, see vrec_ok there): every file of ours was just
    # checked in full against the manifest where it lies (step d), so its line (the manifest's hash, size,
    # modification time, inode) goes into /pss2/wcp/verified now, and the first start after this flash already
    # needs no full SHA-256. An older record goes first; no record (a file not stat'able) = the first start checks in full.
    rm -f ${R}/pss2/wcp/verified ${R}/pss2/wcp/verified.new
    # the hmi start record (run.sh's log of hmi's graphics) begins anew with this flash
    rm -f ${R}/pss2/wcp/hmi ${R}/pss2/wcp/hmi.new
    if mkdir -p ${R}/pss2/wcp 2>/dev/null && [ -f "$WD/MANIFEST.sha256" ]; then
        _vn=0; _vb=
        while read -r h f; do
            case "$f" in fast/*|ui/hmiprep) ;; *) continue ;; esac   # (+ ui/hmiprep, run.sh checks it as a fast/ file)
            _st=$("$WD/busybox" stat -c '%s %Y %i' "$WD/$f" 2>/dev/null) || { _vb=1; break; }   # (our checked busybox, installed)
            echo "$h $_st $f"; _vn=$((_vn + 1))
        done < "$WD/MANIFEST.sha256" > ${R}/pss2/wcp/verified.new
        if [ -z "$_vb" ] && [ $_vn -gt 0 ] && mv ${R}/pss2/wcp/verified.new ${R}/pss2/wcp/verified; then
            sync; say "record of the checked files for the starts' quick checks: $_vn file(s) in /pss2/wcp/verified"
        else
            rm -f ${R}/pss2/wcp/verified.new; say "no record of the checked files (the first start checks them in full)"
        fi
    fi
else
    [ -n "$WHY" ] || WHY="the install steps did not confirm the files"
    say "NOT installed: $WHY. The radio stays a plain @FW_V@ (version mark @FW_V@, launch.sh the update file's own)."
fi

if [ -n "$VERIFIED" ]; then
    if ui_steps; then
        say "native screen's start line: in launch.sh (/opt/wcpui: hmiprep, hmi.patch; pwr_agent starts right after it in every case)"
        native_steps
    else
        ui_off
        say "native screen's start line: NOT installed: $UWHY. Wireless CarPlay is installed all the same (VW's own screen, no native screen)."
    fi
    rm -f "$UF.wcpui-base" "$UF.wcpui-new" "$UF.wcpui-back"
fi
# native off, or the steps above did not get that far: VW's hmi on flash, no switch left that waits for it
if [ -z "$N_DONE" ]; then
    [ -z "$NATIVE_ON" ] || [ -n "$N_TRIED" ] || say "native screen: VW's /opt/hmi NOT changed (the wireless or start-line steps did not complete): native screen off"
    rm -f ${R}/pss2/wcpui/nativeui ${R}/opt/hmi.wcp-part 2>/dev/null
    [ -n "$N_KEEP" ] || rm -f ${R}/opt/wcpui/hmi.rec 2>/dev/null
    sync
fi
# the marks set aside above: removed only when the new changed hmi is on flash with native on; else back
n_held_end
note
# Version mark and AP_VER (marks(), above)
V=@FW_V@     # always plain: our build shows on System information's build row
marks $V
sync
exit 0
