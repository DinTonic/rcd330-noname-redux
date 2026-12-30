#!/bin/sh
# WCPFULL: wireless CarPlay on every start (normal mode, the default). See docs/carplay.md.
#
# launch.sh's second line (L2) starts this script once per start: the WATCHER. In its first moments it binds the
# dual-mode CarPlay plug-in (boot.sh bind, before the radio starts its CarPlay programs, about 5 s after power-on), then
# it stays: every 1-10 s it reads /proc/mounts and the USB devices with shell built-ins only. With the dongle on USB it
# runs this same script as "run.sh normal" (the handler below: dongle, Bluetooth, Wi-Fi access point, the translator,
# no time limit) and waits for it. An SD card is looked at only when a card appears or its mount line changes; its
# settings files are mirrored into /pss2/wcp/opts (they count from the next start) and its one-shot words act once.
# Normal mode is the default. Off: a card with wcp-off or the screen's Turn off (/pss2/wcp/mode "off"). Nothing of ours
# ever restarts the radio.
#
# State on the radio's root file system (/opt/wcp/state, removed by a WCPFULL reflash): last-boot (the id of the boot
# whose watcher started last) and history.txt (one short line per event, at most about 8 KiB, the newest kept; the next
# WCPFULL flash prints it into wcp-install.txt). The root is READ-ONLY while the radio runs (rcS remounts it so before
# launch.sh), so every write there is one short window: remount read-write, write, sync, remount read-only (only if it
# was read-only), the state read back from /proc/mounts. One window per start, never in the watching loop; after it,
# history lines go to /pss2/wcp/log/summary.txt.
#
# Not at shutdown: the radio's inittab runs "rcS stop" at shutdown, which mounts a NEW /tmp and runs launch.sh (so
# this script) again. A second watcher never starts in a boot; it stops at once when any of these holds:
#   - started 120 s or more after power-on, or uptime or boot id unreadable (launch.sh runs at about 10 s);
#   - /opt/wcp/state/last-boot already holds this boot's id (this boot's watcher has started: on the root file
#     system, which the new /tmp does not hide);
#   - another run.sh process is alive (the first watcher, or its handler; read from /proc/*/cmdline, no fork);
#   - the lock folder /tmp/wcp-watch cannot be made (the radio's /tmp, a few bytes, kept until power-off).
# And the running watcher stops, writing nothing, when its lock folder is gone: the shutdown's new /tmp hides it.
# Settings files on a card (mirrored, see nmcardfiles): wcp-ap.txt, wcp-audio.txt, wcp-video.txt, wcp-standby.txt,
# wcp-country.txt, wcp-country-wait.txt, wcp-earlydongle-off. A card word that is no longer used gets one log line.
# Standby (car switched off): the CarPlay session is kept for the grace time (Keep connected), then Wi-Fi and Bluetooth
# go off until the radio wakes. See the "standby" part below.
# Card writes: the logs stay in our RAM disk and are copied to any SD card (wcp-logs/NNN), never during a session.
# R, STEP, ROUNDS, TICK, CDSTEP, WSTEP, WPOLLS, WCP_STANDBY_GRACE, WCP_REPLUG_MAX, WNMOK, WNMCAP, WNMCAPN,
# WNMTRIM, WNMKEEP, WARCH, WRACE, WCPWAIT, WCPAPP, WEJOIN, WEOWN, WEARLYMAX are only used to test this script off the
# radio.
# On flash (/opt/wcp) are only this script, boot.sh, busybox, the plug-in, fast/ with the start-up programs
# uncompressed (checked and linked into our own RAM disk, /tmp/wcp/bin, at the start) and
# wifi.tar.gz with the Wi-Fi driver, unpacked into the same folder in the background. The eject, the Bluetooth
# firmware loader, wcp-racecalm and wcp-btloop are names of ui/hmiprep, one program for the small tools (src/wcp-multi),
# linked into RAM under their own names. Logs, flags and sockets are in the same RAM disk.
M=${R}/opt/wcp
B=$M/busybox
T=${R}/tmp/wcp
X=$T/bin
S=$M/state
H=$S/history.txt
LB=$S/last-boot
LK=${R}/tmp/wcp-watch
# ---- normal mode (docs/how-it-works.md): wireless CarPlay on every start with the dongle in, no time limit,
# logs on any SD card. ON by default: /pss2/wcp/mode absent or "normal" = on, "off" = off (a card with
# wcp-off, or the screen's Turn off; the screen's Turn on writes "normal"). No card file turns it on, and nothing of ours
# ever turns it off by itself (no fail-safe). Its state is on /pss2 (the
# radio's settings flash, read-write, mounted "sync"; kept by a WCPFULL reflash, inert without our files): never on the
# read-only root while it runs.
P2=${R}/pss2/wcp
NMF=$P2/mode            # "off" = off; absent or anything else = on (the watcher writes "normal" where it is absent)
NMO=$P2/opts            # the settings files, mirrored from the last SD card looked at (nmcardfiles)
NML=$P2/log             # summary.txt (one short line per event, at most 16 KiB) and crash-1..3.txt
APW=$P2/ap-password     # the access point's password (made once at random)
# the settings files a card may carry (mirrored into $NMO; each at most 4 KiB). Every other switch of earlier versions
# is gone: its default is what runs (see NMGONE).
NMOPTS="wcp-video.txt wcp-audio.txt wcp-standby.txt wcp-country.txt wcp-country-wait.txt wcp-ap.txt"
NMOPTS="$NMOPTS wcp-earlydongle-off"   # no early dongle start: the dongle starts in the handler
NMOPTS="$NMOPTS wcp-carname-off wcp-namelive-off"   # (kept switches read from $C, mirrored like the rest)
# card words that are no longer read (cards made for earlier versions): a card
# that still has one gets one log line per look ("no longer used"), nothing else; nothing renames or deletes them.
# the words that make a card a settings card: the settings files and the switches still acted on
NMOWN="$NMOPTS wcp-off wcp-rescue wcp-nativeui-off wcp-stockhmi wcp-resetsettings wcp-settingspage wcp-settingspage-off"
NMOWN="$NMOWN wcp-pagehook wcp-pagehook-off wcp-vwkbd wcp-vwkbd-off wcp-carname.txt wcp-oldname wcp-oldname-off wcp-noracecalm"
NMOWN="$NMOWN wcp-btloopfix wcp-btloopfix-off wcp-nobtloop"
NMGONE="wcp-normal wcp-test wcp-test.armed wcp-minutes.txt wcp-once wcp-listen wcp-nokey wcp-airplay.txt wcp-faststart"
NMGONE="$NMGONE wcp-nativeui wcp-nativehmi wcp-ssh-key.pub wcp-nofeed wcp-hostapd-debug wcp-noboost wcp-nokeep wcp-bench"
NMGONE="$NMGONE wcp-noearly wcp-nologpage wcp-btdrop wcp-nobtdrop wcp-noscreenfps wcp-noskipenc wcp-nobtnice wcp-noquickack"
NMGONE="$NMGONE wcp-nodeeplog wcp-nohitchlog wcp-nobtspy wcp-nocpwatch wcp-nocpwrap wcp-slowsteps wcp-btvisible"
NMGONE="$NMGONE wcp-alwaysvisible wcp-connectwait wcp-nonetwatch wcp-noneigh wcp-notouchfast wcp-touchshadow"
NMGONE="$NMGONE wcp-nonativepop wcp-cablestock wcp-stockdisconnect wcp-nomarkguard wcp-noname42 wcp-listpages"
NMGONE="$NMGONE wcp-bjstock wcp-bjstock-off wcp-list wcp-list-off wcp-ndisc wcp-ndisc-off wcp-mark wcp-mark-off"
NMGONE="$NMGONE wcp-skip113-on wcp-skip113-off wcp-linkadd wcp-linkadd-off wcp-linkfb wcp-linkfb-off wcp-linkcable"
NMGONE="$NMGONE wcp-linkcable-off wcp-linkwatch wcp-linkwatch-off wcp-linkpick wcp-linkpick-off wcp-linklog wcp-linklog-off"
# the radio's own Bluetooth program (bt) runs at nice 19 while a wireless session runs (btnice in the card
# handler); the values it had are kept in this file meanwhile, so a handler that ended without putting them back (killed)
# is caught by the watcher (btfix) and the next handler. One line: "<pid> <tid>:<nice> ...".
BTNF=${R}/tmp/wcp/btnice.saved
BTRN=${WRENICE:-$B renice}
# btfix: the saved values put back (if the file is there and bt is still that pid); prints one line saying what it did
btfix() {
    [ -f $BTNF ] || return 1
    _l=; { read -r _l < $BTNF; } 2>/dev/null; rm -f $BTNF
    set -- $_l; _p=$1; [ $# -ge 1 ] && shift
    case "$_p" in ''|*[!0-9]*) echo "bt priority file unreadable ('$_l'): removed"; return 0 ;; esac
    _c=; { read -r _c < ${R}/proc/$_p/comm; } 2>/dev/null
    [ "$_c" = bt ] || { echo "bt (pid $_p) is gone: nothing to put back"; return 0; }
    _d0=0; for _e in "$@"; do [ "${_e%%:*}" = "$_p" ] && _d0=${_e#*:}; done
    _k=0
    for _t in ${R}/proc/$_p/task/[0-9]*; do
        _i=${_t##*/}; _n=$_d0
        for _e in "$@"; do [ "${_e%%:*}" = "$_i" ] && _n=${_e#*:}; done
        $BTRN $_n -p $_i >/dev/null 2>&1 && _k=$((_k + 1))
    done
    echo "bt (pid $_p) back to its own priority, $_k thread(s)"
}
# on unless /pss2/wcp/mode says "off" (absent = on: the default)
nmon() { _m=; [ -f $NMF ] && { read -r _m < $NMF; } 2>/dev/null; [ "$_m" != off ]; }
# off / on stored: "off" or "normal" in /pss2/wcp/mode (.new, renamed; /pss2 is mounted sync); 0 = it reads so
nmset() { mkdir -p $P2 2>/dev/null; echo "$1" > $NMF.new 2>/dev/null && mv -f $NMF.new $NMF 2>/dev/null; sync; rm -f $NMF.new 2>/dev/null; _m=; { read -r _m < $NMF; } 2>/dev/null; [ "$_m" = "$1" ]; }
plog() {
    mkdir -p $NML 2>/dev/null || return 0
    _p="$ID8 up=$(upt) $*"
    [ ${#_p} -le 300 ] || _p=$(printf '%s' "$_p" | $B head -c 300)
    echo "$_p" >> $NML/summary.txt 2>/dev/null
    set -- $($B ls -ln $NML/summary.txt 2>/dev/null)
    case "$5" in ''|*[!0-9]*) return 0 ;; esac
    [ "$5" -gt 16384 ] || return 0
    $B tail -c 12288 $NML/summary.txt 2>/dev/null | $B tail -n +2 > $NML/summary.new 2>/dev/null && [ -s $NML/summary.new ] && mv $NML/summary.new $NML/summary.txt
    rm -f $NML/summary.new
}
# ---- did hmi (the radio's screen program) come up in this start? A known failure (the splash hang): hmi alive but
# stuck before its first picture. Read only: /proc/interrupts. Car logs, first sample at 34-39 s: every start with
# the screen running had the GPU line (41, no name; 13-474 interrupts; it appears once hmi opens the GPU) and the
# display's (imx-ipuv3, 38) at 12-333; the splash hang (and one start woken with the screen off, TEMP_ON only at
# 63 s) had no GPU line and the display at 2. So: the GPU line with a count, or the display at 20 or more (backup), or
# /tmp/wcp-hmi-up (the emulator's test kit: no GPU there).
# /pss2/wcp/hmi = "<state> <boot> up=<s> <how>": start (the watcher's start), up (graphics seen), stuck (none by HMIT s;
# taken back to up as soon as they come, however late). Logged only: nothing follows from a stuck start (a radio woken
# with the screen off shows nothing either); the way back from a screen that stays dark is the card wcp-rescue.
HMIF=$P2/hmi
HMIT=${WHMIT:-18}
HMID=; HMIST=; HMIWHY=
hmigfx() {
    [ -f ${R}/tmp/wcp-hmi-up ] && { HMIWHY="/tmp/wcp-hmi-up"; return 0; }
    _hg=; _hd=
    while read -r _i _n _r; do
        case "$_i" in 41:) _hg=$_n ;; 38:) _hd=$_n ;; esac
    done < ${R}/proc/interrupts 2>/dev/null
    [ "$_hg" -gt 0 ] 2>/dev/null && { HMIWHY="GPU interrupts $_hg"; return 0; }
    [ "$_hd" -ge 20 ] 2>/dev/null && { HMIWHY="display interrupts $_hd"; return 0; }
    return 1
}
# (no sync call: /pss2 is mounted "sync" on the radio, so the record is on flash when mv returns)
hmiset() { mkdir -p $P2 2>/dev/null; echo "$1 $ID8 up=$(upt) $2" > $HMIF.new 2>/dev/null && mv $HMIF.new $HMIF 2>/dev/null; }
# (read only) a slow start: what every program is doing, into $NML/hmi-slow.txt (log page: radio/hmi-slow.txt; the
# newest ~16 KiB kept). The core's split (idle and iowait apart), then per process: pid name state CPU-ticks wait
# point; hmi's threads one by one.
HMISN=0
hmisnap() {
    mkdir -p $NML 2>/dev/null || return 0
    HMISN=$((HMISN + 1))
    {
        _cl=; { read -r _cl < ${R}/proc/stat; } 2>/dev/null; _la=; { read -r _la < ${R}/proc/loadavg; } 2>/dev/null
        echo "== $ID8 up=$(upt) slow start, look $HMISN: $_cl | load $_la"
        _hp=
        for _d in ${R}/proc/[0-9]*; do
            _s=; { read -r _s < $_d/stat; } 2>/dev/null; [ -n "$_s" ] || continue
            set -- $_s; [ $# -ge 15 ] || continue
            _w=; { read -r _w < $_d/wchan || :; } 2>/dev/null
            [ "$2" = "(hmi)" ] && _hp=$_d
            echo "$1 $2 $3 $((${14} + ${15})) ${_w:--}"
        done
        if [ -n "$_hp" ]; then
            echo "-- hmi's threads: tid state CPU-ticks wait point"
            for _d in $_hp/task/[0-9]*; do
                _s=; { read -r _s < $_d/stat; } 2>/dev/null; set -- $_s; [ $# -ge 15 ] || continue
                _w=; { read -r _w < $_d/wchan || :; } 2>/dev/null
                echo "$1 $3 $((${14} + ${15})) ${_w:--}"
            done
        fi
    } >> $NML/hmi-slow.txt 2>/dev/null
    set -- $($B ls -ln $NML/hmi-slow.txt 2>/dev/null)
    case "$5" in ''|*[!0-9]*) return 0 ;; esac
    [ "$5" -gt 24576 ] || return 0
    $B tail -c 16384 $NML/hmi-slow.txt 2>/dev/null | $B tail -n +2 > $NML/hmi-slow.new 2>/dev/null && [ -s $NML/hmi-slow.new ] && mv $NML/hmi-slow.new $NML/hmi-slow.txt
    rm -f $NML/hmi-slow.new
}
# one look (the watcher's background loop: every second until HMIT s, then every 3 s until they are seen, however late)
hmiw() {
    [ -z "$HMID" ] || return 0
    _hu=; read _hu _r < ${R}/proc/uptime; _hu=${_hu%%.*}
    case "$_hu" in ''|*[!0-9]*) return 0 ;; esac
    if hmigfx; then
        HMID=up; hmiset up "$HMIWHY"
        [ -z "$HMIST" ] || hmisnap
        cpusnap
        plog "hmi's graphics started (seen at up=$(upt): $HMIWHY)$([ -n "$HMIST" ] && echo "; after the stuck mark: a slow start, taken back"); the core idle since the watcher's start: $([ $((CPT - CPT0)) -gt 0 ] 2>/dev/null && echo "$(( (CPI - CPI0) * 100 / (CPT - CPT0) )) %" || echo "?")"
    elif [ -n "$HMIST" ] && [ $HMISN = 1 ] && [ "$_hu" -ge $((HMIT + 15)) ]; then
        hmisnap   # (a second look while it still waits)
    elif [ -z "$HMIST" ] && [ "$_hu" -ge $HMIT ]; then
        HMIST=1; hmiset stuck "no GPU line, display interrupts under 20"
        hmisnap
        plog "no sign of hmi's graphics by $HMIT s (no GPU line, display interrupts under 20): marked stuck (logged only; the screen may be off)"
    fi
}
# the core's time since boot from /proc/stat's cpu line (built-ins): CPT all of it, CPI idle + iowait, in ticks;
# the watcher's start keeps CPT0/CPI0, so the hmi record says how busy the core was until hmi's graphics
CPT=0; CPI=0
cpusnap() {
    _cl=; { read -r _cl < ${R}/proc/stat; } 2>/dev/null
    set -- $_cl; [ $# -ge 6 ] && shift || { CPT=0; CPI=0; return 0; }
    CPT=0; for _x in "$@"; do case "$_x" in ''|*[!0-9]*) ;; *) CPT=$((CPT + _x)) ;; esac; done
    CPI=$(( ${4:-0} + ${5:-0} ))
}
cpusnap; CPT0=$CPT; CPI0=$CPI
# (read only) the radio's own Bluetooth paired-device list (the splash hang came with no paired devices)
btplist() {
    _bf=${R}/pss2/app_data/bt_paired_devs_list
    # (size, time and how many bytes are not zero: nothing of its contents; which values mean "no phone" needs car logs)
    if [ -f $_bf ]; then set -- $($B ls -ln $_bf 2>/dev/null); echo "${5:-?} bytes, $($B tr -d '\000' < $_bf 2>/dev/null | $B wc -c) not zero"; else echo "absent"; fi
}
# the dongle on USB (built-ins only): Realtek 0bda, its driver CD (1a2b) or the Wi-Fi + Bluetooth device (c8xx/b8xx)
nmdongle() {
    for _d in ${R}/sys/bus/usb/devices/*; do
        [ -f "$_d/idVendor" ] || continue
        _v=; _p=; { read _v < "$_d/idVendor"; read _p < "$_d/idProduct"; } 2>/dev/null
        [ "$_v" = 0bda ] || continue
        case "$_p" in 1a2b|c8??|b8??) return 0 ;; esac
    done
    return 1
}
# (the radio mounts the SD card with "sync", every card write is already on the card when it returns)
# a system-wide sync after writing into folder $1 only where it is needed: not for our RAM disk, not on a file system
# mounted with "sync"; elsewhere (a card mounted without it) a sync. Built-ins only.
csync() {
    case "$1" in $T|$T/*) return 0 ;; esac
    _cs=; _cm=; _cd="${1#${R}}/"
    while read -r _dv _mp _ct _co _cr; do
        case "$_cd" in "$_mp"/*) [ ${#_mp} -gt ${#_cm} ] && { _cm=$_mp; _cs=$_co; } ;; esac
    done < ${R}/proc/mounts 2>/dev/null
    case ",$_cs," in *,sync,*) return 0 ;; esac
    sync
}
# a line in a card's wcp-status.txt (at most 16 KiB, synced)
nmstat() {
    _o=; [ -f "$1/wcp-status.txt" ] && _o=$(cat "$1/wcp-status.txt" 2>/dev/null)
    [ $(( ${#_o} + ${#2} + 2 )) -le 16384 ] || return 0
    printf '%s\n' "$2" >> "$1/wcp-status.txt" 2>/dev/null; csync "$1"
}
# a card ($1 mount point, $2 its options) looked at: wcp-off (normal mode off, acts once: renamed .done) and the
# settings files. The settings are MIRRORED: a file on this card is stored in $NMO (when it differs), a file not on it is
# dropped from $NMO, so only what the last card looked at carries counts (from the next start; else a wcp-ap.txt
# stored from an older card would still set channel 44 although the card in the slot has none). A card that is
# read-only to us changes nothing here. 0 = wcp-off was handled; the mirror's result in NMSET (for the cards line).
nmcardfiles() {
    _cd=${R}$1; NMSET=
    if [ -f "$_cd/wcp-off" ]; then
        case ",$2," in *,rw,*) ;; *) mount -o remount,rw "$1" 2>/dev/null ;; esac
        if ! nmon; then
            mv "$_cd/wcp-off" "$_cd/wcp-off.done" 2>/dev/null
            nmstat "$_cd" "$ID8 up=$(upt): wcp-off (now wcp-off.done): wireless CarPlay was already off. On again: the screen's Wireless > Turn on"
        elif nmset off; then
            mv "$_cd/wcp-off" "$_cd/wcp-off.done" 2>/dev/null
            NMOFF=1
            plog "normal mode OFF: wcp-off on the card"
            nmstat "$_cd" "$ID8 up=$(upt): normal mode OFF (wcp-off, now wcp-off.done): wireless CarPlay stops now and stays off at the next starts. On again: the screen's Wireless > Turn on"
        else
            nmstat "$_cd" "$ID8 up=$(upt): wcp-off: /pss2/wcp/mode could NOT be written: nothing changed"
        fi
        _nmo=0
    else _nmo=1; fi
    [ -d $P2 ] || return $_nmo
    # (a card mounted before its files can be read, or an empty one, changes nothing: the watcher looks again ~20 s later)
    # only a card that carries at least one word this build still acts on (NMOWN: a settings file or a
    # kept switch) is a settings card: our own files (wcp-logs, wcp-status.txt, old test-mode logs such as wcp-wifi.txt),
    # spent switches (*.done, *.used) and removed words do not count, so an empty card, a log-only card or a
    # music/nav card changes nothing
    # words that are no longer read: one line per look, nothing else
    _ngl=; for _f in $NMGONE; do [ -e "$_cd/$_f" ] && _ngl="$_ngl $_f"; done
    [ -z "$_ngl" ] || plog "card $1: no longer used:$_ngl"
    _nown=
    for _f in $NMOWN; do [ -e "$_cd/$_f" ] && { _nown=1; break; }; done
    [ -n "$_nown" ] || return $_nmo
    mkdir -p $NMO 2>/dev/null
    _nsf=; _nsd=   # not _st: the watcher runs this in its own shell and its card re-look used _st (divide by zero)
    for _f in $NMOPTS; do
        if [ -f "$_cd/$_f" ]; then
            _n=$($B wc -c < "$_cd/$_f" 2>/dev/null); _n=${_n##* }
            case "$_n" in ''|*[!0-9]*) continue ;; esac
            [ "$_n" -le 4096 ] || { _nsf="$_nsf $_f(over 4 KiB: not taken)"; continue; }
            [ -f "$NMO/$_f" ] && [ "$(cat "$_cd/$_f" 2>/dev/null)" = "$(cat "$NMO/$_f" 2>/dev/null)" ] && continue   # (our busybox has no cmp)
            cat "$_cd/$_f" > "$NMO/$_f.new" 2>/dev/null && mv -f "$NMO/$_f.new" "$NMO/$_f" 2>/dev/null && _nsf="$_nsf $_f"
            rm -f "$NMO/$_f.new" 2>/dev/null
        elif [ -f "$NMO/$_f" ]; then
            rm -f "$NMO/$_f" 2>/dev/null && _nsd="$_nsd $_f"
        fi
    done
    # anything else in $NMO (an older build's switches) goes too (a settings card only, above)
    for _f in $NMO/*; do
        [ -f "$_f" ] || continue
        case " $NMOPTS " in *" ${_f##*/} "*) ;; *) rm -f "$_f" 2>/dev/null && _nsd="$_nsd ${_f##*/}" ;; esac
    done
    if [ -n "$_nsf$_nsd" ]; then
        sync
        NMSET="settings from the next start: stored${_nsf:- nothing new}; dropped${_nsd:- nothing}"
        plog "card $1: $NMSET"
        nmstat "$_cd" "$ID8 up=$(upt): $NMSET"
        setstate   # the settings page sees the card's settings (sources) at once
    fi
    return $_nmo
}
# ---- /pss2/wcpui: the native screen's state (older installs also left the removed screen add-on's markers there). uiinst: our
# start line (/opt/wcpui/... pwr_agent) is in launch.sh: then run.sh keeps the screen's files (sys-state, requests).
UI=${R}/pss2/wcpui
# the answer kept once known in this process (launch.sh changes only with a flash, which restarts the radio)
UIIC=
uiinst() {
    [ -z "$UIIC" ] || { [ "$UIIC" = y ]; return; }
    if $B grep -q '/opt/wcpui/.*pwr_agent' ${R}/opt/launch.sh 2>/dev/null; then UIIC=y; else UIIC=n; fi
    [ "$UIIC" = y ]
}
# one line: the start line there or not (for the logs)
uistate() { if uiinst; then echo "start line in launch.sh"; else echo "no start line in launch.sh (VW's own screen only)"; fi; }
# for the card logs: every file of /pss2/wcpui with its first line (all are one short line), then the native screen's
# state line, whole history and this start's log
uifiles() {
    _upv=; read _upv _r < ${R}/proc/uptime
    echo "$ID8 up=${_upv:-?} native screen: $(uistate)"
    [ -d $UI ] || { echo "(no /pss2/wcpui)"; return 0; }
    for _uf in $UI/*; do [ -f "$_uf" ] || continue; case "$_uf" in */hmi-history|*/hmi.undo) continue ;; esac; _uv=; { read -r _uv < "$_uf"; } 2>/dev/null; echo "${_uf##*/}: $_uv"; done
    { [ -f $UI/nativeui ] || [ -f $UI/hmi-history ]; } || return 0
    echo "-- native screen: $(hmistate)"
    [ -f $UI/hmi-history ] && { echo "-- hmi-history:"; cat $UI/hmi-history; }
    [ -f ${R}/tmp/wcp-hmiprep.log ] && { echo "-- /tmp/wcp-hmiprep.log:"; $B tail -c 16384 ${R}/tmp/wcp-hmiprep.log; }
    return 0
}
# ---- the native screen = VW's own /opt/hmi CHANGED ON FLASH (hmiprep apply; undo kept twice).
# State on /pss2/wcpui: nativeui (on: written by the WCPFULL install), stockhmi (forced stock, an older
# install's), hmi-restore (VW's hmi must go back), hmi-state, hmi-history; on /opt/wcpui: hmi.rec (the changed file's
# record), hmi.undo. The install turns it ON by default (no card file needed). The way
# back: a card with wcp-nativeui-off (wcp-stockhmi does the same), acting once (renamed .done first; only a file that
# could be renamed acts): nativeui removed, so the next start finds VW's hmi wanted while the changed file is on flash,
# runs VW's hmi rebuilt in RAM (hmiprep go), never the changed one, and puts VW's file back; and /pss2/wcpui/nativeui-off
# ("patch=<SHA-256 of the installed hmi.patch> ...") keeps the install of the SAME build from changing VW's hmi again.
# A WCPFULL whose hmi.patch differs (a new build) clears it and turns native on again (full_after.sh); hmi-bad (a bad
# native start, hmiprep) and rescued (the rescue card) carry the same patch= word and the same rule.
# the installed hmi.patch's SHA-256 (empty: none)
# never an empty word: the file itself, else its line in our manifest, else "unknown" (the install keeps such a mark)
psha() {
    _ps=$($B sha256sum ${R}/opt/wcpui/hmi.patch 2>/dev/null); _ps=${_ps%% *}; case "$_ps" in *[!0-9a-f]*) _ps= ;; esac; [ ${#_ps} = 64 ] || _ps=
    [ -n "$_ps" ] || { while read -r _ph _pf; do [ "$_pf" = ui/hmi.patch ] && _ps=$_ph; done < $M/MANIFEST.sha256; } 2>/dev/null
    case "$_ps" in *[!0-9a-f]*) _ps= ;; esac; [ ${#_ps} = 64 ] || _ps=unknown; echo "$_ps"
}
hmion() { [ -f $UI/nativeui ] && [ ! -e $UI/stockhmi ]; }
# one line: switch, flash, restore, this start (hmiprep status; without the program: the files)
hmistate() {
    if [ -x ${R}/opt/wcpui/hmiprep ]; then ${R}/opt/wcpui/hmiprep status 2>/dev/null && return 0; fi
    _hv=; { read -r _hv < $UI/hmi-state; } 2>/dev/null
    echo "native screen $([ -f $UI/nativeui ] && echo ON || echo off)$([ -e $UI/stockhmi ] && echo ', FORCED STOCK')$([ -e $UI/hmi-restore ] && echo ', restore PENDING'); state: ${_hv:-none}; hmiprep not installed"
}
# what an off switch means for the flash: the next start puts VW's file back (only when the changed hmi is on flash)
hmioffnext() { [ -f ${R}/opt/wcpui/hmi.rec ] && echo "the next start runs VW's hmi rebuilt in RAM and puts VW's file back onto the flash" || echo "VW's hmi is on flash"; }
# is the current start line in launch.sh (hmiprep go, then pwr_agent in every case)?
hmiline38() { $B grep -q '/opt/wcpui/hmiprep go </dev/null >/dev/null 2>&1 || :; }; ./pwr_agent -o -v &$' ${R}/opt/launch.sh 2>/dev/null; }
hmicardfiles() {
    _hcd=${R}$1
    [ -f "$_hcd/wcp-stockhmi" ] || [ -f "$_hcd/wcp-nativeui-off" ] || return 1
    case ",$2," in *,rw,*) ;; *) mount -o remount,rw "$1" 2>/dev/null ;; esac
    _hx=wcp-nativeui-off; [ -f "$_hcd/$_hx" ] || _hx=wcp-stockhmi
    _hy=; [ $_hx = wcp-nativeui-off ] && [ -f "$_hcd/wcp-stockhmi" ] && _hy=wcp-stockhmi   # (both there: both act as one)
    if mv "$_hcd/$_hx" "$_hcd/$_hx.done" 2>/dev/null && [ ! -e "$_hcd/$_hx" ]; then
        [ -z "$_hy" ] || mv "$_hcd/$_hy" "$_hcd/$_hy.done" 2>/dev/null
        mkdir -p $UI 2>/dev/null
        rm -f $UI/nativeui 2>/dev/null
        echo "patch=$(psha) native screen off by the card ($_hx, boot $ID8 up=$(upt))" > $UI/nativeui-off.new 2>/dev/null && mv -f $UI/nativeui-off.new $UI/nativeui-off 2>/dev/null; sync
        if [ ! -e $UI/nativeui ] && [ -f $UI/nativeui-off ]; then _hm="native screen OFF from the next start ($_hx, now .done): $(hmioffnext); VW's own screen (no buttons of ours). A reflash of this build keeps it off; a WCPFULL with a new native screen (another hmi.patch) turns it on again"
        else _hm="native screen could NOT be switched off: /pss2/wcpui/nativeui not removed or nativeui-off not written"; fi
    else _hm="$_hx could not be renamed (card read-only or write-locked?): nothing changed"; fi
    hist "$_hm; now: $(hmistate)"
    nmstat "$_hcd" "$ID8 up=$(upt): $_hm. Now: $(hmistate)"
    return 0
}
# wcp-rescue on a card ($1 mount point, $2 its options): arms VW's updater for the next start, exactly as
# Setup held 5-6 s > Update software does: /sysupdate/update_info.ini ([Package] CURRENT_LANG=0, PACK_NAME = the
# std_plus_pss-6.5inch*.tar on a USB stick (every vfat/msdos/exfat/fuseblk mount of /proc/mounts but this
# card, top level and one folder down; the radio mounts media under /tmp/race/mount/...), else the WCPFULL name (the
# rescue then expects the WCPFULL stick, file name unchanged); PACK_STATUS=NEW; [Version] BT_VER and BAP_VER as the
# radio's own file has them, a line left out when the radio's file has none) and /sysupdate/flag.ini
# (FLAG_UPDATE_HOST), each written as .new, fsync (sync), renamed. Then the next start (the two knobs) runs only vmf,
# hal_init, vgw and sysupdate (rcS): no launch.sh, no hmi; the updater installs from the stick. Acts once (renamed .used
# first). Also turns the native screen off (/pss2/wcpui/nativeui removed) and leaves /pss2/wcpui/rescued
# ("patch=<SHA-256 of the installed hmi.patch> ..."): an install of the same build keeps VW's hmi; a WCPFULL with
# another hmi.patch clears it. Never restarts the radio, writes nothing else.
RESCUE_PACK=std_plus_pss-6.5inch_5624_VW_PQ_ROW_WCPFULL.tar
rescuecardfiles() {
    _rcd=${R}$1
    [ -f "$_rcd/wcp-rescue" ] || return 1
    case ",$2," in *,rw,*) ;; *) mount -o remount,rw "$1" 2>/dev/null ;; esac
    _rm=
    if mv "$_rcd/wcp-rescue" "$_rcd/wcp-rescue.used" 2>/dev/null && [ ! -e "$_rcd/wcp-rescue" ]; then
        _rds=; while read -r _rdv _rmp _rt _rr; do
            case "$_rt" in vfat|msdos|exfat|fuseblk) [ "$_rmp" = "$1" ] || _rds="$_rds ${R}$_rmp" ;; esac
        done < ${R}/proc/mounts 2>/dev/null
        _rp=; for _rd in $_rds ${R}/sysupdate/mntPoint ${R}/mnt/* ${R}/media/*; do
            for _rf in "$_rd"/std_plus_pss-6.5inch*.tar "$_rd"/*/std_plus_pss-6.5inch*.tar; do
                [ -f "$_rf" ] && { _rp=${_rf##*/}; break 2; }
            done
        done
        _rpn=${_rp:-$RESCUE_PACK}
        _rbt=; _rbap=
        [ -r ${R}/sysupdate/update_info.ini ] && while IFS= read -r _rl || [ -n "$_rl" ]; do
            _rl=${_rl%"$(printf '\r')"}; case "$_rl" in BT_VER=*) _rbt=${_rl#BT_VER=} ;; BAP_VER=*) _rbap=${_rl#BAP_VER=} ;; esac
        done < ${R}/sysupdate/update_info.ini
        _rv=; [ -z "$_rbt" ] || _rv="${_rv}BT_VER=$_rbt
"; [ -z "$_rbap" ] || _rv="${_rv}BAP_VER=$_rbap
"
        mkdir -p $UI 2>/dev/null; rm -f $UI/nativeui 2>/dev/null
        echo "patch=$(psha) rescue card used (wcp-rescue, boot $ID8 up=$(upt))" > $UI/rescued.new 2>/dev/null && mv $UI/rescued.new $UI/rescued 2>/dev/null; sync
        if wopen; then
            mkdir -p ${R}/sysupdate 2>/dev/null
            printf '[Package]\nCURRENT_LANG=0\nPACK_NAME=%s\nPACK_STATUS=NEW\n[Version]\n%s' "$_rpn" "$_rv" > ${R}/sysupdate/update_info.ini.new 2>/dev/null &&
            printf 'FLAG_UPDATE_HOST' > ${R}/sysupdate/flag.ini.new 2>/dev/null && sync &&
            mv ${R}/sysupdate/update_info.ini.new ${R}/sysupdate/update_info.ini && sync &&
            mv ${R}/sysupdate/flag.ini.new ${R}/sysupdate/flag.ini && sync
            if [ "$(cat ${R}/sysupdate/flag.ini 2>/dev/null)" = FLAG_UPDATE_HOST ] && $B grep -q "^PACK_NAME=$_rpn\$" ${R}/sysupdate/update_info.ini 2>/dev/null; then
                _rm="rescue armed: restart with the knobs; the radio starts the VW updater with the USB stick, no screen program needed (package $_rpn$([ -z "$_rp" ] && echo ': no update file found on a USB stick now: the rescue expects the WCPFULL stick, file name unchanged; put it in before the restart')). Native screen off (rescued: a reflash of this build keeps VW's hmi; a WCPFULL with another hmi.patch turns it on again)"
            else
                rm -f ${R}/sysupdate/update_info.ini.new ${R}/sysupdate/flag.ini.new 2>/dev/null
                _rm="rescue NOT armed: /sysupdate/flag.ini or update_info.ini could not be written"
            fi
            wclose || _rm="$_rm; warning: $WERR"
        else _rm="rescue NOT armed: $WERR"; fi
    else _rm="wcp-rescue could not be renamed (card read-only or write-locked?): nothing changed"; fi
    hist "$_rm"
    nmstat "$_rcd" "$ID8 up=$(upt): $_rm"
    echo "$_rm" > "$_rcd/wcp-rescue.txt" 2>/dev/null; sync
    return 0
}
# wcp-oldname / wcp-oldname-off on a card ($1 mount point, $2 its options): act once from any card (renamed
# .done), write or remove /pss2/wcp/oldname (the earlier fixed names from the next start; the escape if a known iPhone
# does not reconnect after the rename). Off wins when both are there. A WCPFULL flash keeps the choice.
namecardfiles() {
    _ncd=${R}$1
    [ -f "$_ncd/wcp-oldname" ] || [ -f "$_ncd/wcp-oldname-off" ] || return 1
    case ",$2," in *,rw,*) ;; *) mount -o remount,rw "$1" 2>/dev/null ;; esac
    _nm=
    if [ -f "$_ncd/wcp-oldname-off" ]; then
        [ -f "$_ncd/wcp-oldname" ] && mv "$_ncd/wcp-oldname" "$_ncd/wcp-oldname.done" 2>/dev/null
        if mv "$_ncd/wcp-oldname-off" "$_ncd/wcp-oldname-off.done" 2>/dev/null && [ ! -e "$_ncd/wcp-oldname-off" ]; then
            rm -f $OLDF 2>/dev/null; sync
            if [ ! -e $OLDF ]; then _nm="names: this radio's own again from the next start (wcp-oldname-off, now .done)"
            else _nm="names: /pss2/wcp/oldname could NOT be removed"; fi
        else _nm="wcp-oldname-off could not be renamed (card read-only or write-locked?): nothing changed"; fi
    elif mv "$_ncd/wcp-oldname" "$_ncd/wcp-oldname.done" 2>/dev/null && [ ! -e "$_ncd/wcp-oldname" ]; then
        mkdir -p $P2 2>/dev/null
        echo "old names by the card (wcp-oldname, boot $ID8 up=$(upt))" > $OLDF 2>/dev/null; sync
        if [ -f $OLDF ]; then _nm="names: the old ones (Bluetooth RCD330 AIR, Wi-Fi RCD330-TEST) from the next start (wcp-oldname, now .done). A card with wcp-oldname-off goes back to this radio's own"
        else _nm="names: /pss2/wcp/oldname could NOT be written"; fi
    else _nm="wcp-oldname could not be renamed (card read-only or write-locked?): nothing changed"; fi
    hist "$_nm"
    nmstat "$_ncd" "$ID8 up=$(upt): $_nm"
    return 0
}
# ---- the radio's own Bluetooth re-init loop: wcp-btloop (src/wcp-btloop, a name of ui/hmiprep) watches /opt/bt in
# every normal-mode start and, after a failed chip set-up, changes one instruction in RAM so bt stops retrying.
# BTLDEF: the default when /pss2/wcp/btloopfix says neither on nor off. Card wcp-btloopfix-off stores off,
# wcp-btloopfix removes it (renamed .done; off wins); wcp-nobtloop: the tool stays off while that card is in.
BTLDEF=on
BTLF=$P2/btloopfix
btlstate() { _bv=; { read -r _bv _r < $BTLF; } 2>/dev/null; case "$_bv" in on|off) echo "$_bv (stored)" ;; *) echo "$BTLDEF (default)" ;; esac; }
btlcardfiles() {
    _bcd=${R}$1
    [ -f "$_bcd/wcp-btloopfix" ] || [ -f "$_bcd/wcp-btloopfix-off" ] || return 1
    case ",$2," in *,rw,*) ;; *) mount -o remount,rw "$1" 2>/dev/null ;; esac
    _bm=
    if [ -f "$_bcd/wcp-btloopfix-off" ]; then
        [ -f "$_bcd/wcp-btloopfix" ] && mv "$_bcd/wcp-btloopfix" "$_bcd/wcp-btloopfix.done" 2>/dev/null
        if mv "$_bcd/wcp-btloopfix-off" "$_bcd/wcp-btloopfix-off.done" 2>/dev/null && [ ! -e "$_bcd/wcp-btloopfix-off" ]; then
            mkdir -p $P2 2>/dev/null
            echo "off by the card (wcp-btloopfix-off, boot $ID8 up=$(upt))" > $BTLF 2>/dev/null; sync
            _bv=; { read -r _bv _r < $BTLF; } 2>/dev/null
            if [ "$_bv" = off ]; then _bm="Bluetooth loop fix OFF (wcp-btloopfix-off, now .done): watch only, the radio's Bluetooth program stays as VW made it (a word changed in this start goes back within seconds). A card with wcp-btloopfix turns it on again"
            else _bm="Bluetooth loop fix: /pss2/wcp/btloopfix could NOT be written"; fi
        else _bm="wcp-btloopfix-off could not be renamed (card read-only or write-locked?): nothing changed"; fi
    elif mv "$_bcd/wcp-btloopfix" "$_bcd/wcp-btloopfix.done" 2>/dev/null && [ ! -e "$_bcd/wcp-btloopfix" ]; then
        rm -f $BTLF 2>/dev/null; sync
        if [ ! -e $BTLF ]; then _bm="Bluetooth loop fix: the default again, $BTLDEF (wcp-btloopfix, now .done)"
        else _bm="Bluetooth loop fix: /pss2/wcp/btloopfix could NOT be removed"; fi
    else _bm="wcp-btloopfix could not be renamed (card read-only or write-locked?): nothing changed"; fi
    hist "$_bm"
    nmstat "$_bcd" "$ID8 up=$(upt): $_bm"
    return 0
}
# the start's Bluetooth loop line in wcp-status.txt, once per start and card folder: when the fix is off, or when this
# start had more than the "bt found" event (a failed round, a write, a verdict)
btlstat() {
    _bl=; [ -f $P2/btloop-history ] && _bl=$($B grep "^$ID8 " $P2/btloop-history 2>/dev/null | $B tail -n 2 | tr '\n' '|')
    case "$(btlstate)" in off*) ;; *) [ "$($B grep -c "^$ID8 " $P2/btloop-history 2>/dev/null)" -gt 1 ] 2>/dev/null || return 0 ;; esac
    nmstat "$1" "$ID8 up=$(upt): Bluetooth loop fix: $(btlstate)${_bl:+ | $_bl}"
}
# the native screen's page hook and VW's keyboard for the car name, each ON by default and not yet proven on
# the car: the off file /pss2/wcpui/<file> is written by the card wcp-<name>-off and removed by wcp-<name> (act once
# from any card, renamed .done; off wins when both are there); every WCPFULL flash clears them (full_after.sh). The link
# reads them every 2 s. (The link fixes' card switches wcp-linkadd/-linkfb/-linkcable/-linkwatch/-linkpick/
# -linklog(-off) are not read: those fixes always run.) Lines: name:file:what.
LINKSW="pagehook:pagehookoff:the_draw_hook_(page_texts_in_VW's_first_frame;_off_=_the_link's_own_rounds_only)
vwkbd:vwkbdoff:VW's_keyboard_for_the_car_name_(the_settings_page's_Car_name_row)"
linkcardfiles() {
    _kcd=${R}$1; _kany=
    for _ks in $LINKSW; do
        _kn=${_ks%%:*}; _kr=${_ks#*:}; _kf=${_kr%%:*}
        [ -f "$_kcd/wcp-$_kn" ] || [ -f "$_kcd/wcp-$_kn-off" ] || continue
        _kw=$(echo "${_kr#*:}" | tr _ ' ')
        [ -n "$_kany" ] || { case ",$2," in *,rw,*) ;; *) mount -o remount,rw "$1" 2>/dev/null ;; esac; _kany=1; }
        if [ -f "$_kcd/wcp-$_kn-off" ]; then
            [ -f "$_kcd/wcp-$_kn" ] && mv "$_kcd/wcp-$_kn" "$_kcd/wcp-$_kn.done" 2>/dev/null
            if mv "$_kcd/wcp-$_kn-off" "$_kcd/wcp-$_kn-off.done" 2>/dev/null && [ ! -e "$_kcd/wcp-$_kn-off" ]; then
                mkdir -p $UI 2>/dev/null
                echo "off by the card (wcp-$_kn-off, boot $ID8 up=$(upt))" > $UI/$_kf 2>/dev/null; sync
                if [ -f $UI/$_kf ]; then _km="native screen: $_kw OFF (as before that fix; wcp-$_kn-off, now .done). A card with wcp-$_kn turns it on again; a WCPFULL flash too"
                else _km="native screen: /pss2/wcpui/$_kf could NOT be written"; fi
            else _km="wcp-$_kn-off could not be renamed (card read-only or write-locked?): nothing changed"; fi
        elif mv "$_kcd/wcp-$_kn" "$_kcd/wcp-$_kn.done" 2>/dev/null && [ ! -e "$_kcd/wcp-$_kn" ]; then
            rm -f $UI/$_kf 2>/dev/null; sync
            if [ ! -e $UI/$_kf ]; then _km="native screen: $_kw on (the default; wcp-$_kn, now .done)"
            else _km="native screen: /pss2/wcpui/$_kf could NOT be removed"; fi
        else _km="wcp-$_kn could not be renamed (card read-only or write-locked?): nothing changed"; fi
        hist "$_km"
        nmstat "$_kcd" "$ID8 up=$(upt): $_km"
    done
    [ -n "$_kany" ]
}
# ---- the native settings page: ON by default; off switch
# /pss2/wcpui/settingspage-off (card wcp-settingspage-off; wcp-settingspage turns it on again; counts from the next start;
# every WCPFULL flash removes the off switch). Its store
# /pss2/wcp/settings (v=1 and key=value lines: standby=0|60|120|300, channel=auto|36|40|44|48, logpage=on|off; a key not
# there = the default). The card wins per key: the settings files mirrored from the last card looked at ($NMO:
# wcp-standby.txt, a ch36/ch40/ch44/ch48 word in wcp-ap.txt). Applied with the switch on: at the handler's start (setmat:
# the existing card file formats written into $C, RAM only) and at the next dongle_up after a change (setapply: channel,
# standby grace and keep; the log page at once, setlog). The
# page's request (request-set, one line "set <seq> <key>=<value>" or "reset <seq>") is validated with built-ins (fixed
# case patterns), all or nothing, at most 20 stored per 10 minutes; the answer and the values go to settings-state. Card
# wcp-resetsettings deletes the store (any mode). Nothing here touches the mode, the password, the phones or the cable
# path. Channel "auto" = 44 first (the default); a fixed one goes first with the same fallbacks (ap_tries).
SETF=$P2/settings
SETS=${R}/tmp/run/wcp/settings-state
RQS=${R}/tmp/run/wcp/request-set
SGON=1; [ -e $UI/settingspage-off ] && SGON=; rm -f $UI/settingspage 2>/dev/null   # (the opt-in file of earlier versions is removed)
SGACK=; SGPEND=; SGN=0; SGT0=0; SGH=; SGST=
setload() { # the store into _sgS _sgC _sgL (empty: the default); _sgbad = lines not taken
    _sgS=; _sgC=; _sgL=; _sgbad=0
    [ -f $SETF ] || return 0
    while IFS= read -r _sx || [ -n "$_sx" ]; do
        _sx=${_sx%"$(printf '\r')"}
        case "$_sx" in
            v=1|'') ;;
            standby=0|standby=60|standby=120|standby=300) _sgS=${_sx#*=} ;;
            channel=auto|channel=36|channel=40|channel=44|channel=48) _sgC=${_sx#*=} ;;
            logpage=on|logpage=off) _sgL=${_sx#*=} ;;
            *) _sgbad=$((_sgbad + 1)) ;;
        esac
    done < $SETF
    return 0
}
setsave() { # _sgS _sgC _sgL into the store (.new, then renamed); 0 = written
    [ -d $P2 ] || return 1
    if { echo v=1; [ -z "$_sgS" ] || echo "standby=$_sgS"; [ -z "$_sgC" ] || echo "channel=$_sgC"; [ -z "$_sgL" ] || echo "logpage=$_sgL"; } > $SETF.new 2>/dev/null && mv -f $SETF.new $SETF 2>/dev/null; then sync; return 0; fi
    rm -f $SETF.new 2>/dev/null; return 1
}
setcard() { # the card's word per key (the settings files mirrored from the last card, $NMO): _sgcS _sgcC (empty: not set)
    _sgcS=; _sgcC=; _sgcL=
    if [ -f $NMO/wcp-standby.txt ]; then
        _sx=; { read -r _sx < $NMO/wcp-standby.txt; } 2>/dev/null; _sx=${_sx%"$(printf '\r')"}
        case "$_sx" in ''|*[!0-9]*) _sgcS=${WCP_STANDBY_GRACE:-120} ;; *) if [ ${#_sx} -le 4 ] && [ "$_sx" -le 3600 ]; then _sgcS=$_sx; else _sgcS=${WCP_STANDBY_GRACE:-120}; fi ;; esac
    fi
    if [ -f $NMO/wcp-ap.txt ]; then
        while IFS= read -r _sx || [ -n "$_sx" ]; do
            _sx=${_sx%"$(printf '\r')"}
            case "$_sx" in ch36|ch40|ch44|ch48) _sgcC=${_sx#ch} ;; esac
        done < $NMO/wcp-ap.txt
    fi
    return 0
}
setstate() { # settings-state for the page (whole file, renamed): mode, the last answer, each key with its source
    SGST=1
    [ -n "$SGON" ] || return 0
    [ -d ${SETS%/*} ] || return 0   # (the page on by default; no folder yet = no screen of ours to read it)
    setload; setcard
    _sm=normal; nmon || _sm=off
    _s1="${WCP_STANDBY_GRACE:-120} src=default"; [ -z "$_sgS" ] || _s1="$_sgS src=screen"; [ -z "$_sgcS" ] || _s1="$_sgcS src=card"
    _s2="auto src=default"; [ -z "$_sgC" ] || _s2="$_sgC src=screen"; [ -z "$_sgcC" ] || _s2="$_sgcC src=card"
    _s3="on src=default"; [ -z "$_sgL" ] || _s3="$_sgL src=screen"
    { echo v=1; echo "mode=$_sm"; [ -z "$SGACK" ] || echo "ack=$SGACK"; echo "standby=$_s1"; echo "channel=$_s2"; echo "logpage=$_s3"; } > $SETS.new 2>/dev/null && mv -f $SETS.new $SETS 2>/dev/null
    return 0
}
setsay() { if [ -n "$SGH" ]; then say "== $(upt) $*"; else plog "$*"; fi; }
setlog() { # (handler) the log page as stored now, at once ($C/wcp-nologpage: the handler's own flag, RAM only)
    [ -n "$SGH" ] && [ -n "$SGON" ] || return 0
    setload
    if [ "$_sgL" = off ]; then
        : > $C/wcp-nologpage 2>/dev/null; LSOFF=1; ls_stop "log page off from the settings page"
    elif [ -f $C/wcp-nologpage ]; then
        rm -f $C/wcp-nologpage; LSOFF=; ls_start
    fi
    return 0
}
# the car name typed on VW's keyboard (the settings page's Car name row): request-set's carname=<lowercase hex of
# the UTF-8 name> ('' = back to the default name), stored in $P2/carname (.new, renamed, sync); wcpd reads it every 2 s
# (Bluetooth name at once, CarPlay name at the next connection). Card fallback: wcp-carname.txt (cncardfile).
cnhexok() { # $1 = hex of 0..40 bytes, no control bytes
    case "$1" in *[!0-9a-f]*) return 1 ;; esac
    [ $((${#1} % 2)) = 0 ] && [ ${#1} -le 80 ] || return 1
    _cx=$1
    while [ -n "$_cx" ]; do case "${_cx%"${_cx#??}"}" in [01]?|7f) return 1 ;; esac; _cx=${_cx#??}; done
    return 0
}
cnsave() { # $1 = checked hex ('' = delete: the default name); $2 = who (log); 0 = stored
    [ -d $P2 ] || return 1
    if [ -z "$1" ]; then
        rm -f $P2/carname $P2/carname.new 2>/dev/null; sync
        [ ! -e $P2/carname ] || return 1
        setsay "car name: back to the default name ($2)"; return 0
    fi
    _cx=$1; _co=
    while [ -n "$_cx" ]; do _co="$_co\\$(printf %03o $((0x${_cx%"${_cx#??}"})))"; _cx=${_cx#??}; done
    if printf "$_co" > $P2/carname.new 2>/dev/null && mv -f $P2/carname.new $P2/carname 2>/dev/null; then
        sync; setsay "car name stored ($2)"; return 0
    fi
    rm -f $P2/carname.new 2>/dev/null; return 1
}
cncardfile() { # wcp-carname.txt on a card (any mode): its first line = the car name (empty: the default); act once (.done).
    # Stored as written (at most 255 bytes); wcpd cleans it (control characters out, 40 bytes on whole characters)
    _cnd=${R}$1
    [ -f "$_cnd/wcp-carname.txt" ] || return 1
    case ",$2," in *,rw,*) ;; *) mount -o remount,rw "$1" 2>/dev/null ;; esac
    _cnl=; { IFS= read -r _cnl < "$_cnd/wcp-carname.txt"; } 2>/dev/null; _cnl=${_cnl%"$(printf '\r')"}
    if [ ${#_cnl} -gt 255 ]; then _cnm="car name: wcp-carname.txt refused (first line longer than 255 bytes): nothing changed"
    elif ! [ -d $P2 ]; then _cnm="car name: no /pss2/wcp: nothing changed"
    elif mv "$_cnd/wcp-carname.txt" "$_cnd/wcp-carname.txt.done" 2>/dev/null && [ ! -e "$_cnd/wcp-carname.txt" ]; then
        if [ -z "$_cnl" ]; then
            rm -f $P2/carname $P2/carname.new 2>/dev/null; sync
            if [ ! -e $P2/carname ]; then _cnm="car name: back to the default name (empty wcp-carname.txt, now .done)"
            else _cnm="car name: /pss2/wcp/carname could NOT be removed"; fi
        elif printf '%s' "$_cnl" > $P2/carname.new 2>/dev/null && mv -f $P2/carname.new $P2/carname 2>/dev/null; then
            sync; _cnm="car name: '$_cnl' from wcp-carname.txt (now .done): Bluetooth within seconds, CarPlay at the next connection"
        else rm -f $P2/carname.new 2>/dev/null; _cnm="car name: /pss2/wcp/carname could NOT be written"; fi
    else _cnm="wcp-carname.txt could not be renamed (card read-only or write-locked?): nothing changed"; fi
    hist "$_cnm"; nmstat "$_cnd" "$ID8 up=$(upt): $_cnm"
    return 0
}
setread() { # the page's request; 1 = none there
    [ -n "$SGST" ] || setstate
    [ -f $RQS ] || return 1
    _sl=; { read -r _sl < $RQS; } 2>/dev/null; rm -f $RQS
    _sl=${_sl%"$(printf '\r')"}
    _sa=rejected; _sq=0; _sw=; _sk=
    case "$_sl" in *[!A-Za-z0-9=._\ -]*) _sl= ;; esac
    [ ${#_sl} -le 255 ] || _sl=
    if [ -z "$SGON" ]; then _sw="the settings page is off (wcp-settingspage-off)"
    elif [ -n "$_sl" ]; then
        set -- $_sl
        case "$2" in ''|*[!0-9]*) ;; *) [ ${#2} -le 6 ] && _sq=$2 ;; esac
        _sk=$1
        _su=; read _su _sr < ${R}/proc/uptime; _su=${_su%%.*}; case "$_su" in ''|*[!0-9]*) _su=0 ;; esac   # (upti is defined after the watcher)
        [ $((_su - SGT0)) -lt 600 ] 2>/dev/null || { SGT0=$_su; SGN=0; }
        setload; _so="$_sgS|$_sgC|$_sgL"; _sgN=; _sgNs=
        case "$1" in
            set) _sa=ok; { [ $# -ge 3 ] && [ $# -le 6 ]; } || _sa=rejected; [ $# -ge 2 ] && shift 2
                 for _sp; do
                     case "$_sp" in
                         standby=0|standby=60|standby=120|standby=300) _sgS=${_sp#*=} ;;
                         channel=auto|channel=36|channel=40|channel=44|channel=48) _sgC=${_sp#*=} ;;
                         logpage=on|logpage=off) _sgL=${_sp#*=} ;;
                         carname=*) _sgN=${_sp#carname=}; cnhexok "$_sgN" && _sgNs=1 || _sa=rejected ;;
                         *) _sa=rejected ;;
                     esac
                 done ;;
            reset) [ $# = 2 ] && { _sgS=; _sgC=; _sgL=; _sa=ok; } ;;
        esac
        if [ $_sa = ok ] && [ $SGN -ge 20 ]; then _sa=cap; _sw="more than 20 changes in 10 minutes"
        elif [ $_sa = ok ]; then
            SGN=$((SGN + 1))
            if [ "$_sk" = reset ]; then rm -f $SETF $SETF.new 2>/dev/null; sync; [ ! -e $SETF ] || _sa=nowrite
            else setsave || _sa=nowrite; fi
            [ $_sa != ok ] || [ -z "$_sgNs" ] || cnsave "$_sgN" "settings page" || _sa=nowrite   # the car name
            if [ $_sa = ok ] && [ "$_sgS|$_sgC|$_sgL" != "$_so" ]; then
                [ "$_sgS|$_sgC" = "${_so%|*}" ] || { SGPEND=1; _sw="channel and Keep connected at the next Restart, Turn on or start"; }
                setlog
            fi
        fi
    fi
    SGACK="$_sq $_sa"
    setstate
    setsay "settings page: '$_sl': $_sa${_sw:+ ($_sw)}"
    return 0
}
setmat() { # (handler's start, after the stored files went into $C) the stored keys the card did not set, as card files in $C
    SGH=1
    if [ -z "$SGON" ]; then
        setstate; return 0
    fi
    setload; setcard
    [ -n "$_sgcS" ] || [ -z "$_sgS" ] || echo "$_sgS" > $C/wcp-standby.txt 2>/dev/null
    [ -n "$_sgcC" ] || case "$_sgC" in 36|40|44|48) printf '\nch%s\n' "$_sgC" >> $C/wcp-ap.txt 2>/dev/null ;; esac   # (only without a card word)
    rm -f $C/wcp-nologpage 2>/dev/null; [ "$_sgL" != off ] || : > $C/wcp-nologpage 2>/dev/null   # (the handler's own flag; no card word)
    _sx=absent; [ -f $SETF ] && _sx=present
    say "== settings this start (card wins, then the settings page, then the default): store standby=${_sgS:-default} channel=${_sgC:-auto} logpage=${_sgL:-on}; card standby=${_sgcS:--} channel=${_sgcC:--}; file $_sx, $_sgbad bad lines"
    setstate
}
setapply() { # (top of dongle_up) a stored change of channel / Keep connected since the last start: now (else nothing)
    [ -n "$SGPEND" ] || return 0
    SGPEND=
    [ -n "$SGON" ] || return 0
    setload; setcard
    if [ -z "$_sgcC" ]; then
        _sx=44; case "$_sgC" in 36|40|44|48) _sx=$_sgC ;; esac
        [ "$_sx" = "$CH5" ] || { CH5=$_sx; APMODE=; say "  settings: Wi-Fi channel $CH5 first from now (settings page)"; }
    fi
    if [ -z "$_sgcS" ]; then
        _sx=${_sgS:-${WCP_STANDBY_GRACE:-120}}
        [ "$_sx" = "$GRACE" ] || { GRACE=$_sx; KEEP=$GRACE; say "  settings: Keep connected $GRACE s from now (settings page)"; }
    fi
    return 0
}
spcardfiles() { # wcp-settingspage / wcp-settingspage-off / wcp-resetsettings on a card: act once (renamed .done)
    _spd=${R}$1
    [ -f "$_spd/wcp-settingspage" ] || [ -f "$_spd/wcp-settingspage-off" ] || [ -f "$_spd/wcp-resetsettings" ] || return 1
    case ",$2," in *,rw,*) ;; *) mount -o remount,rw "$1" 2>/dev/null ;; esac
    _spm=
    if [ -f "$_spd/wcp-resetsettings" ]; then
        if mv "$_spd/wcp-resetsettings" "$_spd/wcp-resetsettings.done" 2>/dev/null && [ ! -e "$_spd/wcp-resetsettings" ]; then
            rm -f $SETF $SETF.new 2>/dev/null; sync
            if [ ! -e $SETF ]; then _spm="settings page: stored settings deleted (wcp-resetsettings, now .done): the defaults from the next start"; SGPEND=1; setstate
            else _spm="settings page: /pss2/wcp/settings could NOT be deleted"; fi
        else _spm="wcp-resetsettings could not be renamed (card read-only or write-locked?): nothing changed"; fi
        hist "$_spm"; nmstat "$_spd" "$ID8 up=$(upt): $_spm"
    fi
    if [ -f "$_spd/wcp-settingspage-off" ]; then
        [ -f "$_spd/wcp-settingspage" ] && mv "$_spd/wcp-settingspage" "$_spd/wcp-settingspage.done" 2>/dev/null
        if mv "$_spd/wcp-settingspage-off" "$_spd/wcp-settingspage-off.done" 2>/dev/null && [ ! -e "$_spd/wcp-settingspage-off" ]; then
            mkdir -p $UI 2>/dev/null
            echo "settings page off by the card (wcp-settingspage-off, boot $ID8 up=$(upt))" > $UI/settingspage-off 2>/dev/null; sync
            if [ -f $UI/settingspage-off ]; then _spm="native screen: the settings page OFF from the next start (wcp-settingspage-off, now .done). A card with wcp-settingspage or a WCPFULL flash turns it on again"
            else _spm="native screen: /pss2/wcpui/settingspage-off could NOT be written"; fi
        else _spm="wcp-settingspage-off could not be renamed (card read-only or write-locked?): nothing changed"; fi
        hist "$_spm"; nmstat "$_spd" "$ID8 up=$(upt): $_spm"
    elif [ -f "$_spd/wcp-settingspage" ]; then
        if mv "$_spd/wcp-settingspage" "$_spd/wcp-settingspage.done" 2>/dev/null && [ ! -e "$_spd/wcp-settingspage" ]; then
            rm -f $UI/settingspage-off 2>/dev/null; sync
            if [ ! -e $UI/settingspage-off ]; then _spm="native screen: the settings page ON from the next start (the default; wcp-settingspage, now .done)"
            else _spm="native screen: /pss2/wcpui/settingspage-off could NOT be removed"; fi
        else _spm="wcp-settingspage could not be renamed (card read-only or write-locked?): nothing changed"; fi
        hist "$_spm"; nmstat "$_spd" "$ID8 up=$(upt): $_spm"
    fi
    return 0
}
# the start's native-screen line in wcp-status.txt, once per start and card folder (normal mode)
hmistat() {
    { [ -f $UI/nativeui ] || [ -f $UI/hmi-history ]; } || return 0
    _hl=; [ -f $UI/hmi-history ] && _hl=$($B grep "^$ID8 " $UI/hmi-history 2>/dev/null | $B tail -n 2 | tr '\n' '|')
    nmstat "$1" "$ID8 up=$(upt): $(hmistate)${_hl:+ | $_hl}"
    # VW's hmi could not be rebuilt in this start: said plainly, with the way out
    _hri=$($B grep "^$ID8 .*restore impossible" $UI/hmi-history 2>/dev/null | $B tail -n 1)
    [ -z "$_hri" ] || nmstat "$1" "!! NATIVE SCREEN: RESTORE IMPOSSIBLE in this start: the changed hmi runs; VW's own hmi could not be rebuilt (${_hri#*start: restore impossible: }). Tried again at every start. Way out: flash VW's 5624 update or the WCPFULL stick (Setup held 5-6 s > Update software; if the screen stays black: a card with an empty file wcp-rescue, then the two knobs)"
}
ID=$(cat ${R}/proc/sys/kernel/random/boot_id 2>/dev/null)
# a boot id as the logs show it: its first 8 characters, or what else the text is
bid() { case "$1" in '') echo "empty" ;; *[!0-9a-f-]*) echo "not-an-id(${#1}b)" ;; *) echo "${1%%-*}" ;; esac; }
mk() { if [ "$1" = - ]; then echo none; else bid "$1"; fi; }
ID8=$(bid "$ID")
upt() { _u=; read _u _r < ${R}/proc/uptime; echo "${_u:-?}"; }
# ---- per-radio names: Bluetooth/iAP2/AirPlay and Wi-Fi "RCD 330 Air XXXX" (Wi-Fi: ssidset).
# XXXX = the first 4 hex characters (upper case) of SHA-256("rcd330-air " + the CPU's Serial line of /proc/cpuinfo),
# stored once in /pss2/wcp/car-code (later starts only read that file); no usable serial (none, all zeros): 4 random hex
# characters (the kernel's random uuid), stored the same way. The serial itself is never logged. /pss2/wcp/oldname
# (card wcp-oldname, once from any card; wcp-oldname-off removes it; a flash keeps it): the earlier fixed names (RCD330 AIR,
# RCD330-TEST).
CARF=$P2/car-code
CARCODE=; CARSRC=; CARNAME=; CARNAMESRC=; SSID=; SSIDSRC=; SSIDLOG=; OLDNAME=
carcode() {
    _cc=; _cs=; { read -r _cc _cs < $CARF; } 2>/dev/null
    case "$_cs" in serial|random) _cs="$_cs, stored" ;; *) _cs=stored ;; esac
    case "$_cc" in [0-9A-F][0-9A-F][0-9A-F][0-9A-F]) CARCODE=$_cc; CARSRC=$_cs; return 0 ;; esac
    _sn=; _h=; CARSRC=
    [ -r ${R}/proc/cpuinfo ] && while read -r _k _c _v; do [ "$_k" = Serial ] && _sn=$_v; done < ${R}/proc/cpuinfo
    case "$_sn" in *[!0]*) _h=$(printf 'rcd330-air %s' "$_sn" | $B sha256sum 2>/dev/null); _h=${_h%% *}; CARSRC=serial ;; esac
    _sn=
    case "$_h" in [0-9a-f][0-9a-f][0-9a-f][0-9a-f]*) ;; *) _h=; { read -r _h < ${R}/proc/sys/kernel/random/uuid; } 2>/dev/null; _h=${_h%%-*}; CARSRC=random ;; esac
    _h=$(printf '%.4s' "$_h" | $B tr 'a-f' 'A-F')
    case "$_h" in [0-9A-F][0-9A-F][0-9A-F][0-9A-F]) ;; *) CARCODE=; CARSRC=none; return 1 ;; esac
    CARCODE=$_h
    # (stored only where a WCPFULL install made /pss2/wcp: no new folder on a plain start)
    [ -d $P2 ] || { CARSRC="$CARSRC, not stored (no /pss2/wcp)"; return 0; }
    { printf '%s %s\n' "$CARCODE" "$CARSRC" > $CARF.new && mv -f $CARF.new $CARF && sync; } 2>/dev/null || CARSRC="$CARSRC, not stored"
    return 0
}
OLDF=$P2/oldname
carnames() { # CARNAMESRC: where these default names come from
    OLDNAME=; [ -f $OLDF ] && OLDNAME=1
    if [ -n "$OLDNAME" ] || [ -z "$CARCODE" ]; then CARNAME="RCD330 AIR"; SSID=RCD330-TEST
        CARNAMESRC="old names: $([ -n "$OLDNAME" ] && echo wcp-oldname || echo 'no car code')"
    else CARNAME="RCD 330 Air $CARCODE"; SSID=$CARNAME; CARNAMESRC="car code $CARCODE: $CARSRC"; fi
    SSIDSRC=$CARNAMESRC
}
carcode; carnames
# ---- the car's own name for Bluetooth + CarPlay, set in our Settings page and kept in
# $P2/carname (UTF-8; separate from the radio's own Bluetooth name, which is never read). wcpd reads it (carname.rs):
# the dongle's Bluetooth name follows it live, the CarPlay name at the next connection; missing, empty or not UTF-8 =
# the names above. The Wi-Fi name (SSID) follows it at the next start of the dongle's programs (ssidset).
# wcp-oldname or card wcp-carname-off: not used; card wcp-namelive-off: a Bluetooth rename waits until no iPhone is
# connected. carname_env: its ap.env lines (in wenv).
# carnow: CARNOW = the stored name (the screen shows a new name at once, also while wcpd does not run), else the
# name wcpd uses now (its /tmp/run/wcp/carname), else CARNAME (wcpd not started since the start); CARNOWSRC says which.
carname_env() {
    [ -n "$OLDNAME" ] || [ -f "$C/wcp-carname-off" ] || echo "WCP_NAME_FILE=$P2/carname"
    [ -f "$C/wcp-namelive-off" ] && echo WCP_NAME_LIVE=0
    return 0
}
CARNOW=; CARNOWSRC=
carnow() {
    CARNOW=; CARNOWSRC="stored car name"
    [ -n "$OLDNAME" ] || [ -f "$C/wcp-carname-off" ] || { read -r CARNOW < $P2/carname; } 2>/dev/null
    [ -n "$CARNOW" ] || { CARNOWSRC="wcpd's name now"; read -r CARNOW < ${R}/tmp/run/wcp/carname; } 2>/dev/null
    [ -n "$CARNOW" ] || { CARNOW=$CARNAME; CARNOWSRC="default ($CARNAMESRC)"; }
}
# the car name as a Wi-Fi name: A-Z a-z 0-9, space and - kept, every other character dropped, spaces joined, none at
# the ends, at most 32 bytes; nothing left = $2
ssidof() {
    _si=$1; _so=; _sp=; _tb=$(printf '\t')
    while [ -n "$_si" ]; do
        _sr=${_si#?}; [ "$_sr" != "$_si" ] || break; _sc=${_si%"$_sr"}; _si=$_sr
        case "$_sc" in
            [ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-])
                _sn="$_so${_sp:+ }$_sc"; [ ${#_sn} -le 32 ] || break; _so=$_sn; _sp= ;;
            ' '|"$_tb") [ -z "$_so" ] || _sp=1 ;;
        esac
    done
    echo "${_so:-$2}"
}
# SSID from the stored car name (same gate as carname_env; longer than 255 bytes = the default). Called only where hostapd and wcpd both start next (the
# start, dongle_up), so both get the same name and no running session is touched. $1 = log: say a change.
ssidset() {
    [ -z "$OLDNAME" ] || return 0
    _ssx=$SSID; _ssw=; _ssd=$CARNAME; [ -n "$CARCODE" ] || _ssd=RCD330-TEST
    [ -f "$C/wcp-carname-off" ] || { IFS= read -r _ssw < $P2/carname; } 2>/dev/null
    [ ${#_ssw} -le 255 ] || _ssw=
    SSID=$(ssidof "$_ssw" "$_ssd")
    SSIDSRC="stored car name"; [ "$SSID" != "$_ssd" ] || SSIDSRC="default ($CARNAMESRC)"
    [ "${1:-}" != log ] || [ "$SSID" = "$_ssx" ] || say "  Wi-Fi name now $SSID (from the car name)"
    return 0
}
# Free RAM: MemFree + Cached from /proc/meminfo, in KiB (this kernel has no MemAvailable). Unreadable counts as 0.
memfree() {
    _mf=; _mc=
    [ -r ${R}/proc/meminfo ] && while read _k _v _r; do case "$_k" in MemFree:) _mf=$_v ;; Cached:) _mc=$_v ;; esac; done < ${R}/proc/meminfo
    case "$_mf" in ''|*[!0-9]*) echo 0; return ;; esac
    case "$_mc" in ''|*[!0-9]*) echo 0; return ;; esac
    echo $((_mf + _mc))
}
# ---- write windows on the root file system (see the top). rootopt: rw or ro of the LAST "/" line of /proc/mounts
# (the radio lists "rootfs / rootfs rw" first, then its UBIFS root), "-" if none.
rootopt() { _o=-; while read _d _mp _t _op _r; do [ "$_mp" = / ] && _o=${_op%%,*}; done < ${R}/proc/mounts; echo "$_o"; }
WBY=     # set while the root file system is read-write because of us (cleared only when it is read-only again)
WERR=
# ONE lock for every write window on the root, hmiprep's flash jobs included (it takes the same file):
# fd 7 on /tmp/wcp-rootrw.lock, taken and released by "hmiprep lockfd" (our busybox has no flock); a bounded wait
# (10 s), then this window is not opened (logged as any failed window). Without hmiprep or the file: no lock.
WLK=; WLD=0
[ -x ${R}/opt/wcpui/hmiprep ] && { [ -e ${R}/tmp/wcp-rootrw.lock ] || (: > ${R}/tmp/wcp-rootrw.lock) 2>/dev/null; } && [ -f ${R}/tmp/wcp-rootrw.lock ] && [ -w ${R}/tmp/wcp-rootrw.lock ] && exec 7>>${R}/tmp/wcp-rootrw.lock && WLK=1
wunlock() { WLD=$((WLD - 1)); [ $WLD -gt 0 ] && return 0; WLD=0; [ -z "$WLK" ] || ${R}/opt/wcpui/hmiprep lockfd 7 u < /dev/null > /dev/null 2>&1; return 0; }
wopen() {
    WERR=
    if [ -n "$WLK" ] && [ "$WLD" = 0 ]; then
        ${R}/opt/wcpui/hmiprep lockfd 7 10000 < /dev/null > /dev/null 2>&1 || { WERR="the root write lock stayed taken by a flash job for 10 s"; return 1; }
    fi
    WLD=$((WLD + 1))
    [ "$(rootopt)" = rw ] && return 0
    _e=$(mount -o remount,rw / 2>&1)
    [ "$(rootopt)" = rw ] || { WERR="the root file system could not be made writable ($_e)"; wunlock; return 1; }
    WBY=1
}
wclose() {
    sync
    if [ -n "$WBY" ] && [ "$WLD" -le 1 ]; then
        _e=$(mount -o remount,ro / 2>&1)
        [ "$(rootopt)" = ro ] || { WERR="the root file system stayed writable ($_e)"; wunlock; return 1; }
        WBY=
    fi
    wunlock
}
# History: hline makes this boot's next line (at most 300 bytes; also kept in RAM, HB, for wcp-status.txt), hwrite
# appends it to history.txt inside an open window and keeps the file at about 8 KiB (the newest lines), hist does both
# in a window of its own.
HB=${WHB:-}
hline() {
    _l="$ID8 up=${HUP:-$(upt)} $*"
    [ ${#_l} -le 300 ] || _l=$(printf '%s' "$_l" | $B head -c 300)
    HB="$HB$_l
"
}
hwrite() {
    mkdir -p $S 2>/dev/null
    echo "$_l" >> $H 2>/dev/null || return 1
    set -- $($B ls -ln $H 2>/dev/null)
    case "$5" in ''|*[!0-9]*) return 0 ;; esac
    [ "$5" -gt 8192 ] || return 0
    $B tail -c 6144 $H 2>/dev/null | $B tail -n +2 > $H.new 2>/dev/null && [ -s $H.new ] && mv $H.new $H
    rm -f $H.new
}
hist() {
    hline "$@"
    if wopen; then
        hwrite
        wclose || hline "warning: $WERR"
        WWIN=$(upt)
    else
        HB="$HB  (not written: $WERR)
"
    fi
}
# The two lines after_install.sh adds to launch.sh, exactly (counted in the logs):
L1='[ -f /pss2/wcp/bind-next-boot ] && [ -f /opt/wcp/boot.sh ] && /bin/sh /opt/wcp/boot.sh </dev/null >/dev/null 2>&1 &'
L2='[ -f /opt/wcp/run.sh ] && /bin/sh /opt/wcp/run.sh </dev/null >/dev/null 2>&1 &'
# the version mark System information shows (CUSTM_PQ of /pss1/stdplus.ini, e.g. 5624; older builds wrote <software>-Wnnn)
# /pss2/wcp (pairing keys, SSH keys; it has been seen deleted on a radio): present or not, files up to 2 levels, top names
pss2w() {
    [ -d ${R}/pss2/wcp ] || { echo "missing"; return; }
    _n=0; _t=; for _f in ${R}/pss2/wcp/* ${R}/pss2/wcp/*/*; do [ -f "$_f" ] && _n=$((_n+1)); done
    for _f in ${R}/pss2/wcp/*; do [ -e "$_f" ] && _t="$_t ${_f##*/}"; done
    echo "present, $_n files (${_t# })"
}
mark() { _v=; [ -r ${R}/pss1/stdplus.ini ] && while IFS= read -r _x; do case "$_x" in CUSTM_PQ=*) _v=${_x#CUSTM_PQ=} ;; esac; done < ${R}/pss1/stdplus.ini; _v=${_v%"$(printf '\r')"}; echo "${_v:-?}"; }
lines() { echo "L1 x$($B grep -cxF "$L1" ${R}/opt/launch.sh 2>/dev/null) L2 x$($B grep -cxF "$L2" ${R}/opt/launch.sh 2>/dev/null)"; }
# ---- our screen (the native link; docs/carplay.md "Wireless on/off from the screen") and this script talk
# through two small files in /tmp/run/wcp. sys-state: written here (whole, by rename, only when a value changed):
#   wireless=on|off  adapter=yes|no (the dongle on USB)  cable=carplay|android|other|none (what is on the cable; android
#   and other read from the USB IDs, never tried on the car)  btbusy=1|0 (the radio's own Bluetooth busy, wcp-bt.txt)
#   bt=on|off (our Bluetooth: wcpd runs)  wifi=<band · channel>|off  version=<X.Y.Z[-beta.N] · date>  logs=car.local|off
#   pending=restart (only after Wireless on in a start without our plug-in: it starts at the next start)
#   paused=disconnect (wireless=off for this start only, after Disconnect tapped during a wireless session)
# request: written by our screen (request.new, renamed), one line: wireless-on, wireless-off, wireless-restart or
# wireless-pause (as wireless-off, but /pss2/wcp/mode stays: Wireless on, the wake or the next start end it); read
# and deleted here within about 2 s (each tick of the handler, each look of the watcher). Built-ins only while nothing
# changes. Wireless never touches the stock cable path: a cable always wins (the plug-in and carplayd decide that).
RQ=${R}/tmp/run/wcp/request
SYSF=${R}/tmp/run/wcp/sys-state
SYSL=
VERS=
# the version and build date from /opt/wcp/build-info (build.py), e.g. "1.1.0-beta.3 · 2026-12-20"; else the version mark
vers() {
    _vb=; _vd=
    [ -f $M/build-info ] && while read -r _k _v; do case "$_k" in version) _vb=$_v ;; date) _vd=$_v ;; esac; done < $M/build-info
    [ -n "$_vb" ] || _vb=$(mark)
    VERS="$_vb${_vd:+ · $_vd}"
}
# the USB devices, with built-ins: ADAPTER (our dongle: Realtek 0bda, as nmdongle), UCAB (android: a phone in Android
# accessory mode, Google 18d1:2d00-2d05; other: another phone maker's device; empty: none of these)
usbscan() {
    ADAPTER=no; UCAB=
    for _d in ${R}/sys/bus/usb/devices/*; do
        [ -f "$_d/idVendor" ] || continue
        _v=; _p=; { read _v < "$_d/idVendor"; read _p < "$_d/idProduct"; } 2>/dev/null
        case "$_v:$_p" in
            0bda:1a2b|0bda:c8??|0bda:b8??) ADAPTER=yes ;;
            18d1:2d0[0-5]) UCAB=android ;;
            05ac:*|18d1:*|04e8:*|22b8:*|2717:*|12d1:*|0fce:*|2a70:*|1004:*|0e8d:*|19d2:*|2d95:*|22d9:*) [ -n "$UCAB" ] || UCAB=other ;;
        esac
    done
}
# cable CarPlay: usb0 with a link (the same test as the plug-in's and wcpd's)
usb0up() { _o=; { read -r _o < ${R}/sys/class/net/usb0/operstate; } 2>/dev/null; case "$_o" in ''|unknown|down|lowerlayerdown|notpresent) return 1 ;; esac; return 0; }
# $1 wireless, $2 bt, $3 wifi, $4 logs, $5 more lines (each starting with a newline)
sysw() {
    [ -d ${R}/tmp/run/wcp ] || return 0
    usbscan
    _cb=none; if usb0up; then _cb=carplay; elif [ -n "$UCAB" ]; then _cb=$UCAB; fi
    _bz=; { read -r _bz < ${R}/tmp/wcp/btbusy; } 2>/dev/null; [ "$_bz" = 1 ] || _bz=0
    carnow
    _sy="wireless=$1
adapter=$ADAPTER
cable=$_cb
btbusy=$_bz
bt=$2
wifi=$3
version=$VERS
carname=$CARNOW
logs=$4$5"
    # where our start is (only with wireless on and the adapter there): adapter (seen, our start not begun),
    # starting, ready (the access point and wcpd up), failed (with why)
    [ "$1" = on ] && [ $ADAPTER = yes ] && [ -n "$START" ] && { _sy="$_sy
start=$START"; [ "$START" = failed ] && _sy="$_sy
startwhy=$STARTWHY"; }
    [ "$_sy" = "$SYSL" ] && return 0
    printf '%s\n' "$_sy" > $SYSF.new 2>/dev/null && mv -f $SYSF.new $SYSF 2>/dev/null && SYSL=$_sy
}
START=; STARTWHY=
# Waits: sleep processes (1.20.2, the radio's shell) or the shell's built-in sleep (BusyBox 1.36: the rehearsal's).
# No FIFO waits (a timed read on a FIFO): under the radio's shell the first timed read on a FIFO never returned
# (the watcher's loop stopped, screen requests went unanswered).
SLB=
case "$(command -v sleep 2>/dev/null)" in */*|'') ;; *) SLB=1 ;; esac
WNL='
'
fsleep() { # $1 = seconds
    [ -z "$SLB" ] || { sleep $1; return 0; }
    sleep $1
}
# a sleep of $1 s that looks for a request from the screen every 250 ms and has $2 act on it at once (else the
# Wireless switch answers only after ~5 s). Only with our screen ($2 given) and our busybox's
# usleep; every second while a wireless session runs (CarPlay covers the screen then); else a plain sleep.
# With the built-in sleep (RSQ=1): one look per second at all times (the rehearsal's 1.36). RSQ= : the
# 250 ms looks again (WRSQ= empty: the rehearsal's check of that path). The radio's 1.20.2: 250 ms usleep looks.
RSQ=${WRSQ-1}
rsleep() {
    if [ -z "$2" ] || [ -z "$RSU$SLB" ]; then fsleep $1; return 0; fi
    _q=$(( $1 * 4 ))
    while [ $_q -gt 0 ]; do
        { [ -f $RQ ] || [ -f $RQF ] || [ -f $RQS ]; } && { $2; return 0; }
        [ -z "${PW:-}" ] || ! pchg || return 0   # a standby or a wake: the caller's power_tick at once   # (the settings page's too)   # (acted on at once; the caller's loop goes on from here; Forget too)
        if [ -n "$SLB" ] && [ $_q -ge 4 ] && { [ -n "$RSQ" ] || [ -e $T/wireless-session ]; }; then fsleep 1; _q=$((_q - 4))
        elif [ -e $T/wireless-session ] && [ $_q -ge 4 ]; then sleep 1; _q=$((_q - 4))
        elif [ -n "$RSU" ]; then $B usleep 250000; _q=$((_q - 1))
        else fsleep 1; _q=$((_q - 4)); fi
    done
}
RSU=; $B usleep 1 2>/dev/null && RSU=1
# 0 = the standby watcher's state differs from the one this script acts on (built-ins only)
pchg() { [ -f $T/power ] || return 1; _pk=; while IFS='=' read _pk _pv; do [ "$_pk" = state ] || continue; case "$_pv:${PSTATE:-}" in awake:standby|standby:awake) return 0 ;; esac; done < $T/power; return 1; }
# a request from the screen into RQW (0 = one was there; it is deleted)

reqread() {
    [ -f $RQ ] || return 1
    RQW=; { read -r RQW < $RQ; } 2>/dev/null; rm -f $RQ
    RQW=${RQW%"$(printf '\r')"}
    return 0
}
# /tmp/run/wcp: a link into our RAM disk when it is mounted, else a plain folder (the radio's /tmp; a few small files)
uidir() {
    [ -e ${R}/tmp/run/wcp ] && return 0
    mkdir -p ${R}/tmp/run 2>/dev/null
    _tm=; while read _d _mp _t _r; do [ "$_mp" = "$T" ] && [ "$_t" = tmpfs ] && _tm=1; done < ${R}/proc/mounts
    if [ -n "$_tm" ]; then mkdir -p $T/run && { [ -e ${R}/tmp/run/wcp ] || ln -s $T/run ${R}/tmp/run/wcp 2>/dev/null; }; fi   # (the early handler may have made it)
    [ -e ${R}/tmp/run/wcp ] || mkdir -p ${R}/tmp/run/wcp 2>/dev/null
}

# ---- bounded calls, pid ownership, the screen's Forget while wcpd is not running
# ownpid <pid> <word>: 0 only while the process <pid> is there and its command line holds <word>. Read from the real
# /proc (our pids are real processes, also in the rehearsal). A pid of ours that ended and was
# taken by another program (pids wrap after about 40 min on the car) is never killed. An ended child of this shell
# that is not reaped yet (a zombie: empty command line) is ours too: its pid cannot be taken before it is reaped.
# ownlive <pid> <word>: the same without the zombie rule (running, and ours)
# The radio's shell reads a /proc command line only up to its first NUL, so a plain read sees argv[0] only
# (in car logs nicelog never listed "sh /opt/wcp/run.sh", which ours()'s grep/tr found). Taking "--power-watch",
# "udhcpd", "--logserve" and "run.sh" (all after the first NUL) as "not ours" would make gone() wait for ever on the
# live standby watcher (no screen request, replug or log copy after the first seconds of the main loop), and
# udhcpd/the log page would never be stopped. So: the built-in read first (enough when the
# word is in argv[0], and for a shell that drops the NULs), else the whole line through our busybox's tr (one fork;
# only at kill time and when cended's name check misses, never per tick).
ownlive() {
    case "$1" in ''|*[!0-9]*) return 1 ;; esac
    _oc=; { IFS= read -r _oc < /proc/$1/cmdline; } 2>/dev/null
    case "$_oc" in *"$2"*) return 0 ;; '') return 1 ;; esac
    _oc=$( { $B tr '\0' ' ' < /proc/$1/cmdline; } 2>/dev/null )
    case "$_oc" in *"$2"*) return 0 ;; esac
    return 1
}
# zgone <pid>: 0 when <pid> does not run: no such process, or a zombie. Only then is "wait <pid>" safe: a wait
# on a running child of this shell blocks until it ends (a freeze). Built-ins only (/proc/<pid>/stat: no NULs).
zgone() {
    case "$1" in ''|*[!0-9]*) return 0 ;; esac
    kill -0 "$1" 2>/dev/null || return 0
    _zs=; { read -r _zs < /proc/$1/stat; } 2>/dev/null
    _zs=${_zs##*) }
    case "$_zs" in ''|Z*|X*) return 0 ;; esac
    return 1
}
# cended <pid> <name> <word>: 0 when our child <pid> has ended, for gone()'s per-tick look. Ended: not running
# (zgone; CWT=1: "wait" may reap it), or running but another program by now (the shell reaped ours and the pid was
# reused: its /proc/<pid>/comm is not <name> and its command line does not hold <word>; CWT empty: never waited for).
# 1 while it runs. Per tick only built-ins (comm matches); the tr look only when the name differs.
cended() {
    CWT=
    if zgone "$1"; then CWT=1; return 0; fi
    _cn=; { read -r _cn < /proc/$1/comm; } 2>/dev/null
    [ "$_cn" = "$2" ] && return 1
    ownlive "$1" "$3" && return 1
    return 0
}
ownpid() {
    case "$1" in ''|*[!0-9]*) return 1 ;; esac
    ownlive "$1" "$2" && return 0
    [ -z "$_oc" ] || return 1
    _oz=; { read -r _oz < /proc/$1/stat; } 2>/dev/null
    _oz=${_oz##*) }
    case "$_oz" in "Z $$ "*) return 0 ;; esac
    return 1
}
# ownkid <pid> <word>: as ownpid, and a child of this shell (field 4 of /proc/<pid>/stat): for our own subshells, whose
# command line is this script's (the watcher's and the handler's too)
ownkid() {
    ownpid "$1" "$2" || return 1
    _os=; { read -r _os < /proc/$1/stat; } 2>/dev/null
    _os=${_os##*) }; set -- $_os
    [ "${2:-}" = "$$" ]
}
# tlim <s> <program> [args]: the program in the background, looked at every 20 ms for 0.1 s, then every 100 ms (our
# busybox's usleep; 1 s without it); after <s> s KILL, if that pid is still the program. Not waited for if it does not
# end even then (stuck in a vanished dongle's driver: the caller goes on). Status: the program's own, or 124. TLIMW:
# empty, or what happened. The output goes where the caller sends it: a file, never $(...) (a stuck program would hold
# the pipe). (Without a limit, one hang = no answer to the screen, no replug, no standby.)
tlim() {
    _tls=$1; shift; TLIMW=
    "$@" &
    _tlp=$!; _tlq=0; _tlm=$((_tls * 100))
    while kill -0 $_tlp 2>/dev/null; do
        if [ $_tlq -ge $_tlm ]; then
            if ownpid $_tlp "${1##*/}"; then kill -9 $_tlp 2>/dev/null; TLIMW="${1##*/} still running after $_tls s: killed"
            else TLIMW="${1##*/} still running after $_tls s, but pid $_tlp is no longer it: not killed"; fi
            $B usleep 300000 2>/dev/null || sleep 1
            if kill -0 $_tlp 2>/dev/null; then TLIMW="$TLIMW; it did not end: not waited for"; else wait $_tlp 2>/dev/null; fi
            return 124
        fi
        if [ -z "$RSU" ]; then sleep 1; _tlq=$((_tlq + 100))
        elif [ $_tlq -lt 10 ]; then $B usleep 20000; _tlq=$((_tlq + 2))
        else $B usleep 100000; _tlq=$((_tlq + 10)); fi
    done
    wait $_tlp 2>/dev/null
}
# wcpdup: 0 while the wcpd of the wireless side runs (its command line names ap.env; the log page, the standby
# watcher and the load log are wcpd too, with other words). A /proc look, not $BT: a handler that ended may have
# left one.
# (ap.env comes after the first NUL, which the radio's read never reaches; our busybox's grep -l does, as in
# fsup and ours(); "ap[.]env" so grep's own command line does not match; the name, comm, must be wcpd)
wcpdup() {
    for _f in $($B grep -l "wcp/ap[.]env" /proc/[0-9]*/cmdline 2>/dev/null); do
        _wd=${_f%/cmdline}; _oc=; { read -r _oc < $_wd/comm; } 2>/dev/null
        [ "$_oc" = wcpd ] && return 0
    done
    return 1
}
# wforget <AA:BB:CC:DD:EE:FF>: (Forget is never delayed and works while wireless is off; else a Forget tapped while
# off would wait in our screen until the next Turn on) the screen's Forget, done here
# while wcpd is not running: the same file changes as wcpd's own Forget (wcpd --forget-files: bt-keys, phones,
# last-phone; paired-iphones stays, as with wcpd's Forget), then that phone's line out of the screen's ui-state.
# wcpd: $X/wcpd when the handler has it, else /opt/wcp/fast/wcpd once its SHA-256 matches the install manifest.
# 10 s at most. WFR: one line for the logs (no address).
RQF=${R}/tmp/run/wcp/request-forget
# fgread: our screen's Forget request (its own file, so a Wireless tap right after it cannot overwrite it; read before
# the Wireless requests, so Forget then Turn on runs in that order). 0 = one was there (FGA: its address; deleted)
fgread() {
    [ -f $RQF ] || return 1
    FGA=; { read -r FGA < $RQF; } 2>/dev/null; rm -f $RQF
    FGA=${FGA%"$(printf '\r')"}; FGA=${FGA#forget }
    return 0
}
wforget() {
    WFR=
    case "$1" in
        [0-9A-Fa-f][0-9A-Fa-f]:[0-9A-Fa-f][0-9A-Fa-f]:[0-9A-Fa-f][0-9A-Fa-f]:[0-9A-Fa-f][0-9A-Fa-f]:[0-9A-Fa-f][0-9A-Fa-f]:[0-9A-Fa-f][0-9A-Fa-f]) ;;
        *) WFR="not a Bluetooth address (${#1} characters): ignored"; return 1 ;;
    esac
    if wcpdup; then WFR="wcpd is running (the screen sends Forget to it): not done here"; return 1; fi
    _wb=$X/wcpd
    if [ ! -x $_wb ]; then
        _wb=$M/fast/wcpd; _mh=
        [ -f $M/MANIFEST.sha256 ] && while read -r _h _f; do [ "$_f" = fast/wcpd ] && _mh=$_h; done < $M/MANIFEST.sha256
        _g=; [ -x $_wb ] && _g=$($B sha256sum $_wb 2>/dev/null); _g=${_g%% *}
        if [ ${#_mh} != 64 ] || [ "$_g" != "$_mh" ]; then WFR="$_wb missing or not as installed: not done"; return 1; fi
    fi
    _wo=${R}/tmp/wcp-forget.out
    tlim 10 $_wb --forget-files ${R}/pss2/wcp "$1" > $_wo 2>&1; _wr=$?
    WFR=; { read -r WFR < $_wo; } 2>/dev/null; rm -f $_wo; WFR=${WFR#\[*\] }   # (wcpd's own time stamp off)
    WFR="${WFR:-no answer} (exit $_wr${TLIMW:+; $TLIMW})"
    [ $_wr = 0 ] || return 1
    _wu=${R}/tmp/run/wcp/ui-state
    if [ -f $_wu ]; then
        $B grep -v -i "^phone=$1|" $_wu > $_wu.new 2>/dev/null; mv -f $_wu.new $_wu 2>/dev/null
    fi
    return 0
}

# ---- the radio's own CarPlay start race (seen on the car: CarPlay never started, cable or wireless).
# At its start the radio's carplay_App connects ONCE to carplayd's IPC port (TCP 3722, 127.0.0.1); if carplayd does
# not listen yet, carplay_App never tries again and carplayd never gets CarPlayCreate: no CarPlay until the next
# start. Normally carplayd wins by 40-85 ms (emulator); our start-up work (unpacking, checks) ran between the two and
# the core was saturated. So:
#  - the race poller (racew, started by the watcher at every start before about 90 s of uptime, built-ins and one grep
#    per look, every 250 ms) writes $RACEF once the race is decided: "connected" (any TCP line with port 3722 that is
#    not the listener: the connection is there or was; a closed one stays in TIME_WAIT for 60 s), "create" (our
#    device plug-in saw CarPlayCreate) or "timeout" (25 s of uptime).
#    No lower priority for our start (holding the handler at nice 19 until the decision does not work: on the car
#    the release missed the handler, so our start crawled until ~25-29 s; with the start in order, wcpbind cp, the race
#    is gone at its cause). The poller only decides and logs; our start runs at normal priority from its first moment.
#  - the safety net (cpwatch; always on, no card switch): if carplay_App lost the
#    race anyway (carplayd listening on 3722 for 5 s and more, carplay_App running for CPWAIT (20) s, no connection
#    to 3722 ever seen, no CarPlayCreate, carplayd without the device plug-in mapped, no cable CarPlay (usb0 link)),
#    carplay_App alone is stopped and started again the way start_carplay.sh starts it (its own environment and
#    folder, read from /proc before the stop), at most twice per start. Never the radio, carplayd, hmi or pwr_agent.
#    pwr_agent starts its programs with system("./x &") and never kills or restarts them (build notes), so nothing
#    else starts carplay_App again; the new carplay_App connects to carplayd and tells the HMI it is ready again.
RACEF=${R}/tmp/wcp-race
RACEL=${R}/tmp/wcp-race.log
CPWAIT=${WCPWAIT:-20}
rup() { RU=; read RU _r < ${R}/proc/uptime; RU=${RU%.*}${RU#*.}; case "$RU" in ''|*[!0-9]*) RU=0 ;; esac; }   # 1/100 s
rsec() { echo "$((RU / 100)).$((RU % 100 / 10))$((RU % 10))"; }
rlog() { rup; echo "up=$(rsec) $*" >> $RACEL 2>/dev/null; }
# 0 = the race is decided by a connection (RHOW connected) or CarPlayCreate (RHOW create)
# (shell built-ins only for /proc/net/tcp: no process started per look; RLSN = carplayd listens, as a side result;
# $1 = full: also our plug-in's log, CarPlayCreate's line, one grep, only once a second)
rconn() {
    RLSN=
    # every line with port 3722 is a connection made, except the listener (0A) and SYN_SENT (02):
    # carplay_App's connect while carplayd does not listen yet shows for a moment as SYN_SENT; taken for "connected",
    # it ended the poller and so the safety net, and CarPlay never started (emulator, cpdelay=5, 2 of 14 runs).
    # ESTABLISHED alone is not enough: a connection that is already closing (TIME_WAIT 06, CLOSE_WAIT 08, ...) was
    # made too, and in the emulator carplayd dies right after Device Activate (its own mutex assertion), so the
    # connection after a safety-net restart is ESTABLISHED for under 0.3 s and the 1 s look misses it (emulator,
    # cpdelay=5: 6 of 6 runs). A refused connect never leaves a line behind (no TIME_WAIT without a handshake).
    while read -r _sl _la _ra _st _rr; do
        case "$_st" in 02) continue ;; esac
        case "$_la" in *:0E8A) [ "$_st" = 0A ] && { RLSN=1; continue; }; RHOW=connected; return 0 ;; esac
        case "$_ra" in *:0E8A) RHOW=connected; return 0 ;; esac
    done < ${R}/proc/net/tcp 2>/dev/null
    [ "$1" = full ] && [ -f ${R}/tmp/wcp/devplugin.log ] && $B grep -q 'from CarPlayCreate' ${R}/tmp/wcp/devplugin.log 2>/dev/null && { RHOW=create; return 0; }
    return 1
}
# the poller's own CPU so far (its processes included), clock ticks (1/100 s)
rcpu() { _cs=; { read -r _cs < /proc/self/stat; } 2>/dev/null; set -- ${_cs##*) }; RCPU=$(( ${12:-0} + ${13:-0} + ${14:-0} + ${15:-0} )); }
# a live process by its name ($1): its pid in RPID
rpid() {
    RPID=
    for _d in ${R}/proc/[0-9]*; do
        _c=; { read -r _c < $_d/comm; } 2>/dev/null; [ "$_c" = "$1" ] || continue
        _s=; { read -r _s < $_d/stat; } 2>/dev/null
        case "${_s##*) }" in Z*|X*) continue ;; esac
        RPID=${_d##*/}; return 0
    done
    return 1
}
# carplay_App stopped and started again as start_carplay.sh starts it ($1 = its pid)
cprestart() {
    _cp=$1; _ef=${R}/tmp/wcp-cpa.env
    $B tr '\0' '\n' < ${R}/proc/$_cp/environ > $_ef 2>/dev/null
    _cw=$($B readlink ${R}/proc/$_cp/cwd 2>/dev/null); [ -d "${R}$_cw" ] || _cw=/opt
    kill $_cp 2>/dev/null
    _i=0; while [ $_i -lt 12 ]; do rpid carplay_App || break; [ "$RPID" = "$_cp" ] || break; $B usleep 250000 2>/dev/null || sleep 1; _i=$((_i + 1)); done
    rpid carplay_App && [ "$RPID" = "$_cp" ] && { kill -9 $_cp 2>/dev/null; sleep 1; }
    if rpid carplay_App; then rlog "cpwatch: another carplay_App (pid $RPID) is running already: not started again"; return 0; fi
    ( cd "${R}$_cw" 2>/dev/null || cd ${R}/opt
      if [ -s $_ef ]; then   # exactly its old environment (env -i + the saved lines)
          set --; while IFS= read -r _l; do case "$_l" in [A-Za-z_]*=*) set -- "$@" "$_l" ;; esac; done < $_ef
          exec $B env -i "$@" ${WCPAPP:-./carplay_App}
      fi
      [ -f ./sourceme.sh ] && . ./sourceme.sh
      exec ${WCPAPP:-./carplay_App} ) < /dev/null > /dev/null 2>&1 &
    rlog "cpwatch: carplay_App started again (pid $!, folder $_cw, $($B grep -c '' $_ef 2>/dev/null) environment lines)"
}
racew() { # (off the radio it also ends on ${R}/tmp/wcp-race.stop: tests)
    : > $RACEL
    # with the radio's CarPlay start in order (boot.sh, wcpbind cp: carplay_App starts only once carplayd
    # listens) the race is gone at its cause: decided already when carplayd listens ("listen")
    CPWR=; $B grep -q WCPCPS-WAIT-1 ${R}/opt/start_carplay.sh 2>/dev/null && CPWR=1
    rup; rlog "race poller started (pid $$): carplay_App's connection to carplayd (TCP 3722)$([ -n "$CPWR" ] && echo ", carplayd listening (CarPlay start in order: on)") or CarPlayCreate, until 25 s of uptime; safety net on"
    _dec=; _cpa=; _cpa0=0; _ls0=0; _rs=0; _last=; _lk=0; _miss=
    while :; do
        rup; _lk=$((_lk + 1))
        # (every 250 ms only the connection; the plug-in's log and the safety net's bookkeeping once a second)
        _full=; [ $((_lk % 4)) = 1 ] || [ -n "$_dec" ] && _full=full
        if rconn $_full; then
            if [ -z "$_dec" ]; then
                _dec=$RHOW; echo "$RHOW up=$(rsec)" > $RACEF.tmp && mv $RACEF.tmp $RACEF; rcpu
                rlog "race decided: $RHOW (the poller's own CPU so far: $RCPU tick(s) of 10 ms, $_lk look(s))"
            fi
            [ $_rs = 0 ] || rlog "cpwatch: carplay_App is connected to carplayd now (after $_rs restart(s)): $RHOW"
            [ -z "$CPWR" ] || rlog "start in order: $($B grep 'cpwait:' ${R}/tmp/wcp/wcpbind.log 2>/dev/null | $B tail -n 1)"
            break
        fi
        if [ -z "$_dec" ] && [ -n "$CPWR" ] && [ -n "$RLSN" ]; then
            _dec=listen; echo "listen up=$(rsec)" > $RACEF.tmp && mv $RACEF.tmp $RACEF; rcpu
            rlog "race decided: listen (carplayd listens; carplay_App starts after it: start in order) (the poller's own CPU so far: $RCPU tick(s) of 10 ms, $_lk look(s))"
        fi
        if [ -z "$_dec" ] && [ $RU -ge 2500 ]; then
            _dec=timeout; echo "timeout up=$(rsec)" > $RACEF.tmp && mv $RACEF.tmp $RACEF; rcpu
            rlog "race not decided by 25 s of uptime: timeout (the poller's own CPU so far: $RCPU tick(s) of 10 ms, $_lk look(s))"
        fi
        if [ -n "$_full" ]; then   # the safety net
        if rpid carplay_App; then
            [ "$RPID" = "$_cpa" ] || { _cpa=$RPID; _cpa0=$RU; rlog "carplay_App seen (pid $RPID)"; }
        else _cpa=; fi
        if [ -n "$RLSN" ]; then [ $_ls0 != 0 ] || { _ls0=$RU; rlog "carplayd listens on TCP 3722"; }; else _ls0=0; fi
        # start in order, but its wait ended before carplayd listened (3 s): the first carplay_App started
        # without carplayd, so it has missed it for sure; restarted 1 s after carplayd listens, not 20 s after its start
        _nd=$((CPWAIT * 100)); _nl=500
        if [ -n "$CPWR" ] && [ $_rs = 0 ]; then
            [ -n "$_miss" ] || ! $B grep -q "cpwait: carplayd NOT listening" ${R}/tmp/wcp/wcpbind.log 2>/dev/null || {
                _miss=1; rlog "start in order: its wait ended before carplayd listened: carplay_App missed carplayd; restarted 1 s after carplayd listens"; }
            [ -z "$_miss" ] || { _nd=0; _nl=100; }
        fi
        if [ -n "$_cpa" ] && [ $_ls0 != 0 ] && [ $((RU - _cpa0)) -ge $_nd ] && [ $((RU - _ls0)) -ge $_nl ]; then
            _w=
            rpid carplayd && $B grep -q CarPlayPlatformDevice ${R}/proc/$RPID/maps 2>/dev/null && _w="carplayd has the device plug-in mapped (CarPlay was created)"
            [ -n "$_w" ] || ! usb0up || _w="cable CarPlay (usb0 has a link)"
            [ -n "$_w" ] || [ $_rs -lt 2 ] || _w="restarted twice already"
            # never a restart of a radio program before hmi's graphics are seen (it cannot help then): waits
            [ -n "$_w" ] || hmigfx || _w="hmi shows no graphics yet: no restart of radio programs before that"
            if [ -n "$_w" ]; then
                [ "$_w" = "$_last" ] || rlog "cpwatch: carplay_App (pid $_cpa) has no connection to carplayd after $(( (RU - _cpa0) / 100 )) s, but not restarted: $_w"
                _last=$_w
                case "$_w" in *mapped*|*twice*|*off*) break ;; esac
            else
                _rs=$((_rs + 1))
                rlog "cpwatch: carplay_App (pid $_cpa) has no connection to carplayd's TCP 3722 after $(( (RU - _cpa0) / 100 )) s (carplayd listening for $(( (RU - _ls0) / 100 )) s): restart $_rs of at most 2"
                [ -n "$NM" ] && plog "cpwatch: carplay_App missed carplayd at the start: restarted ($_rs)"
                cprestart $_cpa
                _cpa=
            fi
        fi
        fi
        [ -z "$R" ] || [ ! -f ${R}/tmp/wcp-race.stop ] || { rlog "race poller stopped (off the radio)"; break; }
        [ $RU -lt 9000 ] || { rcpu; rlog "(the poller's own CPU in all: $RCPU tick(s) of 10 ms)"; rlog "race poller ends at 90 s of uptime ($([ $_rs = 0 ] && echo "no restart" || echo "$_rs restart(s)"); no connection seen)"; break; }
        # (looks every 250 ms until the decision, then every second)
        if [ -z "$_dec" ]; then $B usleep 250000 2>/dev/null || sleep 1; else sleep 1; fi
    done
}
# ---- the start-up checks, defined before the watcher so the early dongle start (below) runs exactly the
# handler's checks without reading the handler's part of this file (the comments that explain them are in the
# handler's "our programs" part)
ticks() { read _u _r < ${R}/proc/uptime; echo "${_u%.*}${_u#*.}"; }   # 1/100 s
tk() { read _u _r < ${R}/proc/uptime; TK=${_u%.*}${_u#*.}; }        # the same into TK, without a subshell
mhash() { _mh=; while read -r h f; do [ "$f" = "$1" ] && _mh=$h; done < $M/MANIFEST.sha256; }   # _mh: $1's hash
# one fast/ file ($1): checked against the manifest and linked into $X, once; status 1 = it does not match (WHYX)
# (the per-start SHA-256 of our flash files costs ~2.3 s (modules) + ~5.4 s (wcpd, hostapd,
# Bluetooth files) of CPU on the car, during the radio's own start). The rule stays: nothing of ours is used unless it
# checks out. But a file's full SHA-256 is computed once (the install writes the record after its own full check;
# else the first start that needs the file), and the result kept in $VREC (/pss2/wcp/verified: the manifest's hash,
# size, modification time and inode per file). At later starts a file counts as checked when its record has the
# manifest's current hash and its size, time and inode are still the same (one stat call for all files). The files
# live on the radio's read-only root file system (UBIFS, mounted without no_chk_data_crc: car logs), which checks a
# CRC of every data node it reads, so a flipped bit on flash makes the read fail rather than hand over other bytes;
# a replaced or rewritten file gets a new inode or time. Anything that does not match the record: the full SHA-256
# again, and nothing of ours runs if that fails. The archives the same way; their contents are covered by the
# decompressor's own check (gzip CRC32 + length, xz CRC32), and checked against the archive's manifest in full
# whenever the archive itself was checked in full.
VREC=$P2/verified
# size, modification time and inode of our flash files (fast/ and the archives), one stat call, into $T/stat.now
vstat() { $B stat -c '%s %Y %i %n' $M/fast/* $M/ui/hmiprep $M/*.tar.gz > $T/stat.now 2>/dev/null; return 0; }   # (a missing name: the rest still listed; + ui/hmiprep)
vcur() { _vs=; [ -f $T/stat.now ] && while read -r _vqa _vqb _vqc _vqn; do [ "$_vqn" = "$M/$1" ] && { _vs="$_vqa $_vqb $_vqc"; break; }; done < $T/stat.now; }
# 0 = $1 (a name in the manifest) has a record with the manifest's hash ($2) and the same size, time and inode as now
vrec_ok() {
    vcur "$1"; [ -n "$_vs" ] && [ -f $VREC ] || return 1
    while read -r _vqh _vqa _vqb _vqc _vqn; do [ "$_vqn" = "$1" ] && [ "$_vqh" = "$2" ] && [ "$_vqa $_vqb $_vqc" = "$_vs" ] && return 0; done < $VREC
    return 1
}
vkey() { case "$1" in */*) VK="${1%%/*}_${1#*/}" ;; *) VK=$1 ;; esac; }
# a file just checked in full ($1 name, $2 hash): its record line, one file per name (the background jobs run at once)
vnew() { vcur "$1"; [ -n "$_vs" ] || return 0; vkey "$1"; mkdir -p $T/vrec 2>/dev/null; echo "$2 $_vs $1" > "$T/vrec/$VK" 2>/dev/null; return 0; }
# the new record lines into $VREC (with the old lines still listed in the manifest with the same hash); one writer:
# this script's main line only (uitick, the end)
vsave() {
    _any=; for _v in $T/vrec/*; do [ -f "$_v" ] && { _any=1; break; }; done; [ -n "$_any" ] || return 0
    mkdir -p $P2 2>/dev/null
    _nn=0; for _v in $T/vrec/*; do [ -f "$_v" ] && _nn=$((_nn + 1)); done
    { cat $T/vrec/* 2>/dev/null
      [ -f $VREC ] && while read -r _vqh _vqa _vqb _vqc _vqn; do vkey "$_vqn"; [ -f "$T/vrec/$VK" ] && continue; mhash "$_vqn"; [ "$_mh" = "$_vqh" ] && echo "$_vqh $_vqa $_vqb $_vqc $_vqn"; done < $VREC
      :
    } > $VREC.new 2>/dev/null && mv $VREC.new $VREC 2>/dev/null && { for _v in $T/vrec/*; do rm -f "$_v"; done; sync; say "  $(upt) $_nn file(s) checked in full this start: their record kept in $VREC (cheap checks from the next start)"; }
}
fcheck() {
    { [ -e "$X/$1" ] || [ -L "$X/$1" ]; } && return 0
    case "$1" in ''|*/*|*..*|MANIFEST.sha256) WHYX="bad name: fast/$1"; return 1 ;; esac
    case "$1" in rtk-btfw|wcp-eject|wcp-racecalm) _ff=ui/hmiprep ;; *) _ff=fast/$1 ;; esac   # the four-tool program
    mhash "$_ff"
    [ ${#_mh} = 64 ] || { WHYX="$M/MANIFEST.sha256 does not list $_ff"; return 1; }
    if vrec_ok "$_ff" "$_mh"; then FCR=$((FCR + 1))
    else
        _g=$($B sha256sum "$M/$_ff" 2>/dev/null); _g=${_g%% *}
        [ "$_g" = "$_mh" ] || { WHYX="$M/$_ff is missing or damaged (SHA-256 '$_g', expected $_mh)"; return 1; }
        FCS=$((FCS + 1)); vnew "$_ff" "$_mh"
    fi
    case "$1" in *.ko|*.bin) ;; *) [ -x "$M/$_ff" ] || { WHYX="$M/$_ff is not executable"; return 1; } ;; esac
    ln -s "$M/$_ff" "$X/$1" || { WHYX="cannot link $_ff into $X as $1"; return 1; }
}
# a module checked in the foreground just before insmod; the time is added up for the log
FXN=0; FXMS=0; FCR=0; FCS=0
fx() { tk; _f0=$TK; fcheck "$1"; _fr=$?; tk; FXMS=$((FXMS + (TK - _f0) * 10)); FXN=$((FXN + 1)); return $_fr; }
# background checks: $1 = the job (bt, ap), then its files in that order; the result in $T/fast-$1.ok or .bad
fast_bg() {
    _jn=$1; shift; tk; _j0=$TK; _w=; _k=0; FCR=0; FCS=0
    for _f in "$@"; do fcheck "$_f" || { _w=$WHYX; break; }; _k=$((_k + 1)); done
    tk
    if [ -z "$_w" ]; then echo "$_k file(s) ($*) in $(( (TK - _j0) * 10 )) ms ($FCR by the stored record, $FCS by a full SHA-256; ended up=$(upt))" > $T/fast-$_jn.tmp && mv $T/fast-$_jn.tmp $T/fast-$_jn.ok
    else echo "$_w (after $(( (TK - _j0) * 10 )) ms, ended up=$(upt))" > $T/fast-$_jn.tmp && mv $T/fast-$_jn.tmp $T/fast-$_jn.bad; fi
}
fast_start() { _jn=$1; fast_bg "$@" & eval "FBP_$_jn=$!"; }
# a background job of ours ($1, its pid) waited for, at most WARCH (60) s (or $3 s), then killed with its tar ($2: the
# file with its pid, or -). A watchdog subshell, so the wait itself needs no polling (our busybox has no sleep; its sleep is
# stopped with it: nothing of ours stays behind)
bgwait() { # (BGRC: its exit status, if waited for here)
    BGRC=; [ -n "$1" ] && kill -0 $1 2>/dev/null || return 0
    ( _sp=; trap 'kill $_sp 2>/dev/null; exit 0' TERM
      _i=0; while [ $_i -lt ${3:-${WARCH:-60}} ] && kill -0 $1 2>/dev/null; do sleep 1 & _sp=$!; wait $_sp; _i=$((_i+1)); done
      kill -0 $1 2>/dev/null && { _tp=; [ "$2" = - ] || { read -r _tp < $2; } 2>/dev/null; kill -9 $1 $_tp; } ) > /dev/null 2>&1 &
    _wd=$!
    wait $1 2>/dev/null; BGRC=$?
    kill $_wd 2>/dev/null   # (not waited for: it ends at once, or after its sleep second at the latest)
}
# $1 = bt or ap, $2 = what needs it: its background check waited for, its result logged once; status 1 = a file of it
# does not match (WHYX)
fneed() {
    if [ ! -f $T/fast-$1.ok ] && [ ! -f $T/fast-$1.bad ]; then
        tk; _n0=$TK; eval "_fp=\${FBP_$1:-}"
        bgwait "$_fp" -
        [ -f $T/fast-$1.ok ] || [ -f $T/fast-$1.bad ] || echo "no result within ${WARCH:-60} s (checking stopped)" > $T/fast-$1.bad
        tk; say "  $(upt) waited for the check of the start-up programs ($2): $(( (TK - _n0) * 10 )) ms"
    fi
    eval "_fn=\${FBN_$1:-}"
    if [ -z "$_fn" ]; then
        eval "FBN_$1=1"
        if [ -f $T/fast-$1.ok ]; then say "== $(upt) start-up programs checked in the background and linked into RAM ($1): $(cat $T/fast-$1.ok)"
        else say "== $(upt) start-up programs ($1): $(cat $T/fast-$1.bad)"; fi
    fi
    [ -f $T/fast-$1.ok ] && return 0
    WHYX=$(cat $T/fast-$1.bad); return 1
}
# $1 = wifi: $M/wifi.tar.gz checked against the install manifest, unpacked into $T/xa-$1, every
# file checked against the manifest inside it, then moved into $X. The result in $T/$1.ok or $T/$1.bad (with the
# reason), each with the time taken (arch_note logs it). Runs in the background (arch_start).
arch_bg() {
    _an=$1; _af=$(archname $1); _A=$M/$_af; _xd=$T/xa-$1; tk; _a0=$TK; _w=; _n=0; _mv=; _cheap=
    mhash $_af
    [ ${#_mh} = 64 ] || _w="$M/MANIFEST.sha256 does not list $_af"
    if [ -z "$_w" ]; then
        if vrec_ok $_af $_mh; then _cheap=1
        else _g=$($B sha256sum $_A 2>/dev/null); _g=${_g%% *}; [ "$_g" = "$_mh" ] && vnew $_af $_mh || _w="$_A is missing or damaged (SHA-256 '$_g', expected $_mh)"; fi
    fi
    [ -n "$_w" ] || mkdir $_xd || _w="cannot make $_xd"
    if [ -z "$_w" ]; then
        # decompressed first (gunzip / unxz check the archive's own CRC32 and fail on a damaged one), then the
        # plain tar unpacked
        case $_af in *.gz) $UNI $B gunzip -c $_A > $_xd.tar 2> $T/$_an.err & ;; *) $UNI $B unxz -c $_A > $_xd.tar 2> $T/$_an.err & ;; esac
        echo $! > $T/$_an.tarpid
        wait $! || _w="unpacking failed (the archive's own check): $(cat $T/$_an.err)"
        if [ -z "$_w" ]; then
            $UNI $B tar -xf $_xd.tar -C $_xd > $T/$_an.err 2>&1 &
            echo $! > $T/$_an.tarpid
            wait $! || _w="unpacking failed: $(cat $T/$_an.err)"
        fi
        rm -f $T/$_an.tarpid $_xd.tar
    fi
    [ -n "$_w" ] || [ -s $_xd/MANIFEST.sha256 ] || _w="no manifest in the archive"
    if [ -z "$_w" ]; then
        while read -r h f; do
            case "$f" in ''|/*|*/*|*..*|MANIFEST.sha256) _w="bad name in the archive's manifest"; break ;; esac
            if [ -z "$_cheap" ]; then
                _g=$($B sha256sum "$_xd/$f" 2>/dev/null); _g=${_g%% *}
                [ "$_g" = "$h" ] || { _w="$f came out of the archive damaged or is missing"; break; }
            else [ -f "$_xd/$f" ] || { _w="$f is not in the archive"; break; }; fi
            { [ -e "$X/$f" ] || [ -L "$X/$f" ]; } && { _w="$f is in the archive and already in $X"; break; }
            _n=$((_n+1))
        done < $_xd/MANIFEST.sha256
    fi
    [ -n "$_w" ] || [ $_n -ge 1 ] || _w="the archive's manifest lists no file"
    if [ -z "$_w" ]; then
        while read -r h f; do
            mv "$_xd/$f" "$X/$f" || { _w="cannot move $f into $X"; break; }
            _mv="$_mv $f"
        done < $_xd/MANIFEST.sha256
    fi
    if [ -n "$_w" ]; then
        for f in $_mv; do rm -f "$X/$f"; done
    else
        mv $_xd/MANIFEST.sha256 $X/MANIFEST-$_an.sha256 2>/dev/null
    fi
    rm -rf $_xd $T/$_an.err $T/$_an.tarpid
    tk; _ms=$(( (TK - _a0) * 10 ))
    if [ -z "$_w" ]; then
        echo "$_n file(s), all checked, in $_ms ms$([ -n "$_cheap" ] && echo " (the archive by its stored record, its contents by its own CRC32)" || echo " (in full: SHA-256 of the archive and of each file)"); ended up=$(upt)" > $T/$_an.tmp && mv $T/$_an.tmp $T/$_an.ok
    else
        echo "$_w (after $_ms ms, ended up=$(upt))" > $T/$_an.tmp && mv $T/$_an.tmp $T/$_an.bad
    fi
}
archname() { case $1 in wifi) echo wifi.tar.gz ;; *) echo $1.tar.xz ;; esac; }   # (the Wi-Fi driver as gzip)
ccread() {
    _c=; { IFS= read -r _c < "$C/wcp-country.txt"; } 2>/dev/null
    _c=${_c%"$(printf '\r')"}
    while :; do case "$_c" in ' '*|'	'*) _c=${_c#?} ;; *' '|*'	') _c=${_c%?} ;; *) break ;; esac; done
    case "$_c" in
        [A-Za-z][A-Za-z]) CC=$(echo "$_c" | $B tr a-z A-Z); CCWHY="from wcp-country.txt" ;;
        *) CCWHY="wcp-country.txt is not two letters: the default" ;;
    esac
}
children() { # pids whose parent is one of $*
    for s in ${R}/proc/[0-9]*/stat; do
        [ -r "$s" ] || continue; read p c st pp rest 2>/dev/null < $s || continue
        for q in "$@"; do [ "$pp" = "$q" ] && echo $p; done
    done
}
# every descendant of the pids $* (up to 5 levels: subshells, pipelines, their programs)
edesc() { _dl=; _df="$*"; _dn=0; while [ -n "$_df" ] && [ $_dn -lt 5 ]; do _df=$(children $_df); _dl="$_dl $_df"; _dn=$((_dn + 1)); done; echo $_dl; }
# (H0) where the handler's first seconds go: h0 <label> keeps "label=uptime" in H0S (its log is emptied before
# the test's start, so the stamps before it are printed then, in one line); h0s <label> = a line now. h0cpu: the
# CPU ticks of /proc/stat (cpusnap: all, idle + iowait), with the busy share since the sample before.
H0S=
h0() { _hu=; read _hu _hx < ${R}/proc/uptime; H0S="$H0S $1=${_hu:-?}"; }
h0s() { _hu=; read _hu _hx < ${R}/proc/uptime; say "== H0 ${_hu:-?} $*"; }
h0cpu() { cpusnap; H0C="$H0C $1=$CPT/$CPI"; [ -z "$H0CT" ] || H0C="$H0C (busy $(( (CPT - H0CT - CPI + H0CI) * 100 / (CPT - H0CT + (CPT == H0CT)) ))% since the last)"; H0CT=$CPT; H0CI=$CPI; }   # (cpusnap: all ticks/idle+iowait)
H0C=; H0CT=; H0CI=
# ---- the early dongle start: "run.sh early", started by the watcher in the
# background right after its root write window, in normal mode with the dongle on USB (not with
# wcp-earlydongle-off stored). It loads the drivers, brings wlan0 up and loads the Bluetooth
# firmware while the handler sets itself up; the handler then finds them ready. Every file is checked exactly as the
# handler checks it (fcheck, arch_bg above: the same functions, in its own folder /tmp/wcp/early, so nothing of the
# handler's is touched). One path per module: an atomic claim (mkdir early/c-<module>) right before each insmod; the
# handler claims the same way before its own and never loads a module the early start claimed. Anything that does not
# check out or fails: it stops and the handler does the rest. Never more than 60 s (a watchdog), never a
# priority change, nothing written outside /tmp/wcp/early.
TE=$T/early
ewr() { _eu=; read _eu _ex < ${R}/proc/uptime; EU=${_eu:-?}; echo "$1 $EU" > $TE/$2.new 2>/dev/null && mv $TE/$2.new $TE/$2 2>/dev/null; }
elog() { _eu=; read _eu _ex < ${R}/proc/uptime; echo "${_eu:-?} $*" >> $TE/log 2>/dev/null; }
eend() { elog "end: $1"; ewr "$1" done; [ -z "$EWD" ] || kill $EWD 2>/dev/null; exit 0; }
# $1 = module: checked (not 8821cu: its archive was), claimed, loaded; status 1 = stop (EWHY)
emod() {
    case $1 in 8821cu) ;; *) fcheck $1.ko || { EWHY="stopped: $WHYX"; return 1; } ;; esac
    mkdir $TE/c-$1 2>/dev/null || { EWHY="stopped: $1 already taken by the handler"; return 1; }
    elog "insmod $1"
    if [ $1 = 8821cu ]; then
        tlim 30 insmod $X/$1.ko rtw_country_code=$CC rtw_power_mgnt=0 rtw_ips_mode=0 rtw_enusbss=0 rtw_vht_enable=2$RXAGG > $TE/ins.out 2>&1; _r=$?
        if [ $_r != 0 ] && [ $_r != 124 ]; then elog "8821cu: result $_r $(cat $TE/ins.out 2>/dev/null); again without the power options"; tlim 30 insmod $X/$1.ko rtw_country_code=$CC > $TE/ins.out 2>&1; _r=$?; fi
        rm -f $X/$1.ko
    else
        tlim 30 insmod $X/$1.ko > $TE/ins.out 2>&1; _r=$?
    fi
    elog "  result $_r $(cat $TE/ins.out 2>/dev/null)${TLIMW:+ ($TLIMW)}"; rm -f $TE/ins.out
    ewr $_r r-$1
    [ $_r = 0 ] || { EWHY="stopped: insmod $1 result $_r"; return 1; }
}
# its unpacking stopped (the subshell and its gunzip/tar, only if they are still ours)
ekarch() {
    kill -0 $EAP 2>/dev/null || return 0
    _tp=; { read -r _tp < $TE/wifi.tarpid; } 2>/dev/null
    { ownpid "$_tp" gunzip || ownpid "$_tp" tar; } || _tp=
    kill -9 $EAP $(edesc $EAP) $_tp 2>/dev/null
}
emain() {
    EWD=; EAP=
    # the watcher made the folder (so a handler always sees it); one early start per folder (early/run)
    [ -d $TE ] && mkdir $TE/run 2>/dev/null || exit 0
    echo $$ > $TE/pid
    _u=; read _u _r < ${R}/proc/uptime; _u=${_u%%.*}
    case "$_u" in ''|*[!0-9]*) eend "stopped: uptime unreadable" ;; esac
    [ "$_u" -lt 120 ] || eend "stopped: uptime $_u s (not < 120)"
    _m=; while read _d _mp _t _r; do [ "$_mp" = "$T" ] && [ "$_t" = tmpfs ] && _m=1; done < ${R}/proc/mounts
    [ -n "$_m" ] || eend "stopped: no RAM disk of ours"
    elog "early dongle start (pid $$)"
    # the watchdog: after WEARLYMAX (60) s this start and every child of it are stopped, whatever they do
    ( _i=0; while [ $_i -lt ${WEARLYMAX:-60} ] && [ ! -f $TE/done ]; do sleep 1; _i=$((_i + 1)); done
      [ -f $TE/done ] && exit 0
      _me=; read _me _r < /proc/self/stat
      _k=; for _c in $(edesc $$); do [ "$_c" = "$_me" ] || _k="$_k $_c"; done
      kill -9 $$ $_k 2>/dev/null
      elog "watchdog: stopped after ${WEARLYMAX:-60} s"; ewr "stopped: the watchdog after ${WEARLYMAX:-60} s" done ) < /dev/null > /dev/null 2>&1 &
    EWD=$!
    [ -f $M/MANIFEST.sha256 ] || eend "stopped: no $M/MANIFEST.sha256"
    # the settings the handler uses for the driver and the early up, from the same stored files (its card folder is a
    # copy of them); the handler compares them with its own before it uses anything of this
    C=$NMO; CC=GB; CCWHY=default; [ -f "$C/wcp-country.txt" ] && ccread
    RXAGG=; EAPEARLY=1   # (wcp-ap.txt's nobatch / noearlyup / apparallel are not read: the defaults always)
    EPASS=; { read -r EPASS < $APW; } 2>/dev/null; EPASS=${EPASS%"$(printf '\r')"}
    { [ ${#EPASS} -ge 8 ] && [ ${#EPASS} -le 63 ]; } || EAPEARLY=
    echo "$CC|$RXAGG" > $TE/params
    elog "settings: country $CC ($CCWHY), early up ${EAPEARLY:-no}"
    # our own folder: everything the shared checks write goes under /tmp/wcp/early
    T=$TE; X=$TE/bin
    mkdir $X || eend "stopped: cannot make $X"
    vstat
    arch_bg wifi & EAP=$!
    for m in cfg80211 bluetooth rfcomm btusb; do emod $m || { ekarch; eend "$EWHY"; }; done
    tk; _w0=$TK
    while kill -0 $EAP 2>/dev/null && [ $((TK - _w0)) -lt 4000 ]; do $B usleep 200000 2>/dev/null || sleep 1; tk; done
    kill -0 $EAP 2>/dev/null && { ekarch; eend "stopped: wifi.tar.gz not unpacked within 40 s"; }
    wait $EAP 2>/dev/null
    [ -f $T/wifi.ok ] || eend "stopped: wifi.tar.gz: $(cat $T/wifi.bad 2>/dev/null)"
    elog "wifi.tar.gz: $(cat $T/wifi.ok)"
    emod 8821cu || eend "$EWHY"
    _i=0; while { [ ! -e ${R}/sys/class/net/wlan0 ] || [ ! -e ${R}/sys/class/bluetooth/hci0 ]; } && [ $_i -lt 50 ]; do $B usleep 200000 2>/dev/null || sleep 1; _i=$((_i + 1)); done
    { [ -e ${R}/sys/class/net/wlan0 ] && [ -e ${R}/sys/class/bluetooth/hci0 ]; } || eend "stopped: wlan0 $([ -e ${R}/sys/class/net/wlan0 ] && echo yes || echo no), hci0 $([ -e ${R}/sys/class/bluetooth/hci0 ] && echo yes || echo no) after 10 s"
    _ix=; { read _ix < ${R}/sys/class/net/wlan0/ifindex; } 2>/dev/null; echo "yy:$_ix" > $TE/dongle
    if [ -n "$EAPEARLY" ]; then
        elog "wlan0 up early"
        tlim 15 $B ifconfig wlan0 up > $TE/earlyup.out 2>&1; _r=$?
        ewr "$_r" earlyup.done; elog "  wlan0 up: exit $_r $($B head -c 200 $TE/earlyup.out 2>/dev/null)${TLIMW:+ ($TLIMW)}"
    fi
    for _f in rtk-btfw rtl8821c_fw.bin rtl8821c_config.bin; do fcheck $_f || eend "stopped before the Bluetooth firmware: $WHYX"; done
    elog "Bluetooth firmware"
    tlim 30 $X/rtk-btfw hci0 $X/rtl8821c_fw.bin $X/rtl8821c_config.bin > $TE/btfw.out 2>&1; _r=$?
    ewr "$_r" btfw; elog "  exit $_r${TLIMW:+ ($TLIMW)}: $($B head -c 300 $TE/btfw.out 2>/dev/null | $B tr '\n' ' ')"
    eend ok
}
# the watcher, right after its root write window: the early dongle start in the background, only in normal mode with the
# dongle on USB now (none = nothing: a later dongle takes the handler's path), not with
# wcp-earlydongle-off stored (the way back: the handler alone starts the dongle)
estart() {
    [ -n "$NM" ] || return 0
    [ -f $NMO/wcp-earlydongle-off ] && { ESTW="off (wcp-earlydongle-off)"; return 0; }
    nmon && nmdongle || return 0
    _m=; while read _d _mp _t _r; do [ "$_mp" = "$T" ] && [ "$_t" = tmpfs ] && _m=1; done < ${R}/proc/mounts
    [ -n "$_m" ] || return 0
    # the folder here, before the handler can start: it then always waits for the early start (or stops it)
    mkdir $TE 2>/dev/null || return 0
    sh $M/run.sh early < /dev/null > /dev/null 2>&1 &
    ESTW="started up=$(upt) (pid $!)"
}
ESTW=
[ "$1" != early ] || { emain; exit 0; }   # (never on into the watcher below)
if [ "$1" != normal ]; then
    # ================= the watcher (started by launch.sh's L2) =================
    U=; read U _r < ${R}/proc/uptime
    case "${U%%.*}" in ''|*[!0-9]*) exit 0 ;; esac
    [ "${U%%.*}" -lt 120 ] || exit 0
    [ -n "$ID" ] || exit 0
    LBV=; [ -f $LB ] && { read -r LBV < $LB; } 2>/dev/null
    [ "$LBV" = "$ID" ] && exit 0
    # another run.sh alive (shell built-ins only: a fork of this shell would show this script's command line too)
    for _f in ${R}/proc/[0-9]*/cmdline; do
        [ "$_f" = "${R}/proc/$$/cmdline" ] && continue
        _c=; { IFS= read -r _c < "$_f"; } 2>/dev/null
        case "$_c" in *opt/wcp/run.sh*) exit 0 ;; esac
    done
    mkdir $LK 2>/dev/null || exit 0
    # This boot's start: the plug-in bound first (boot.sh, before the radio starts carplayd, about 5 s later), then one
    # write window on the root file system: the history lines, last-boot, the end of the window.
    BIND=; MSG=; U0=$(upt); R0=$(rootopt)
    # the previous start's hmi record (/pss2/wcp/hmi, see hmiw): logged only
    _hp=; _hi=; _hr=; { read -r _hp _hi _hr < $HMIF; } 2>/dev/null
    # (only where /pss2/wcp is in use, as on every radio with WCPFULL installed: the test kit's plain starts keep none)
    if [ ! -d $P2 ]; then HMID=off
    elif [ "$_hi" = "$ID8" ]; then HMID=seen
    else hmiset start "watcher pid $$"; HMILOG=1   # (its log lines after the bind: the bind comes first)
    fi
    # normal mode: the bind, every start (no fail-safe counter; normal mode never turns itself off; on unless
    # /pss2/wcp/mode says off)
    NM=; NMOFF=; NMRAN=
    if nmon; then
        NM=1; BIND=1
        sh $M/boot.sh bind < /dev/null > /dev/null 2>&1
        _t0b=$(upt)
        MSG="normal mode: plug-in bound"
        plog "start: $(mark), normal mode, plug-in bound: $($B grep -q WCPDEV-WRAPPER-1 ${R}/opt/lib/libCarPlayPlatformDevice.so 2>/dev/null && echo yes || echo no)"
    else
        MSG="normal mode is off (/pss2/wcp/mode: off; on again with the screen's Wireless > Turn on): nothing bound"
    fi
    # the default written down where /pss2/wcp is in use and the mode file is absent (the native link reads it)
    [ -d $P2 ] && [ ! -e $NMF ] && { nmset normal || plog "start: /pss2/wcp/mode could not be written (normal mode on all the same: the default)"; }
    rm -f $P2/normal-starts 2>/dev/null   # (an older build's fail-safe counter)
    if [ -n "${HMILOG:-}" ]; then
        plog "radio's paired-device list: $(btplist); previous start's hmi: ${_hp:-no record}${_hi:+ ($_hi $_hr)}"
    fi
    HUP=$U0; hline "start: $(mark); watcher pid $$; launch.sh $(lines); free RAM $(memfree) KiB; root $R0; /pss2/wcp $(pss2w)"; HUP=
    if wopen; then
        hwrite
        echo "$ID" > $LB 2>/dev/null
        if [ -n "$MSG" ]; then HUP=$U0; hline "$MSG"; HUP=; hwrite; fi
        if [ -n "$BIND" ]; then
            _t=; [ -f ${R}/tmp/wcp-boot.trace ] && while IFS= read -r _x; do _t=$_x; done < ${R}/tmp/wcp-boot.trace
            hline "bind: plug-in bound: $($B grep -q WCPDEV-WRAPPER-1 ${R}/opt/lib/libCarPlayPlatformDevice.so 2>/dev/null && echo yes || echo no); boot.sh's last trace line: ${_t:-none}"; hwrite
        fi
        wclose || hline "warning: $WERR"
    else
        hline "warning: $WERR; nothing written"
    fi
    # the window is over (closed, or never opened): its stamp (the start stamps)
    WWIN=$(upt)
    estart   # the early dongle start (after the window, in the background)
    WU=$U
    # normal mode: after this start's window, no more root-file-system writes (history lines go to /pss2/wcp/log)
    [ -z "$NM" ] || hist() { hline "$@"; plog "$*"; }
    # the race poller and the safety net (see racew above): every start, in the background, at most until 90 s
    # (off the radio, R set: only with WRACE=1, the rehearsal's own checks)
    # hmi's graphics watched once a second in the background (the handler runs inside this loop for the whole drive)
    { [ -z "$R" ] || [ "${WHMIW:-}" = 1 ]; } && ( while [ -z "$HMID" ]; do hmiw; [ -n "$HMID" ] && break; if [ -z "$HMIST" ]; then sleep 1; else sleep 3; fi; done ) < /dev/null > /dev/null 2>&1 &
    rup; [ $RU -lt 9000 ] && [ ! -f $RACEF ] && { [ -z "$R" ] || [ "${WRACE:-}" = 1 ]; } && { racew < /dev/null > /dev/null 2>&1 & }
    # the SD card's watcher (the radio's race_daemon, ~5 % CPU while a card is in) polls once a second instead of
    # ten times: wcp-racecalm (src/wcp-racecalm) changes its running copies only, after checking every word around the
    # change; normal mode, once per start, in the background (wcp-racecalm itself still honours a card file
    # wcp-noracecalm: its card scan also times its own start, so it stays in the program)
    # wcp-racecalm is a name of ui/hmiprep (wcp-multi, src/wcp-multi): run through a link of that name in RAM
    # (our RAM disk, or the radio's /tmp without one)
    _rcl=$T/wcp-racecalm; [ -d $T ] || _rcl=${R}/tmp/wcp-racecalm
    [ -n "$NM" ] && [ -z "$R" ] && [ -x $M/ui/hmiprep ] && ln -sf $M/ui/hmiprep $_rcl 2>/dev/null && { _rc=$($_rcl --wait 30 --state $T/racecalm.done 2>&1); plog "race_daemon: $(echo $_rc)"; } < /dev/null > /dev/null 2>&1 &
    # the radio's own Bluetooth re-init loop (see btlcardfiles): wcp-btloop, a name of ui/hmiprep linked in RAM like
    # wcp-racecalm; normal mode, once per start (its lock), in the background (nice 10; looks for bt up to 600 s of
    # uptime, then watches it until it ends).
    _bll=$T/wcp-btloop; _blg=$T/btloop.log; [ -d $T ] || { _bll=${R}/tmp/wcp-btloop; _blg=${R}/tmp/wcp-btloop.log; }
    [ -n "$NM" ] && [ -z "$R" ] && [ -x $M/ui/hmiprep ] && ln -sf $M/ui/hmiprep $_bll 2>/dev/null && ( exec $_bll --default $BTLDEF --switch $BTLF --log $_blg --summary $NML/summary.txt --hist $P2/btloop-history --state $P2/btloop-state --lock ${R}/tmp/wcp-btloop.lock ) < /dev/null > /dev/null 2>&1 &
    # no power-mode logger (a VMF group-12 listener from ~7 s was a suspect of the splash hang)
    # The cards (cable CarPlay audio cuts every ~10 s with a card in were seen and are under investigation): a
    # card's files are looked at only at the watcher's start, when the SD card lines of /proc/mounts change (device,
    # mount point, options: a card put in, taken out, remounted), and once more 2 steps (about 20 s) after such a
    # change (the radio may mount the card before its files can be read). In between only /proc/mounts (RAM) is read,
    # with built-ins: nothing on the card is touched while idle. So a new file on a card that stays in is not seen: take
    # the card out, wait 20 s, put it back in.
    NP=0; SEEN=-; CHG=0; RL=; LASTO=" none"
    # our screen installed: sys-state and its requests here too (a start with wireless off, or after
    # the handler ended); every 2 s
    UIW=; WPEND=
    if uiinst; then UIW=1; uidir; vers; fi
    wsstart() { # START for the watcher's sys-state: adapter until the handler runs, failed after a stopped start
        START=; STARTWHY=
        if nmon && [ -n "$NM" ]; then
            if [ -f $T/start-failed ]; then START=failed; { read -r STARTWHY < $T/start-failed; } 2>/dev/null
            elif [ -z "$NMRAN" ]; then START=adapter; fi
        fi
    }
    wui() {
        _wl=off; nmon && _wl=on
        wsstart
        sysw $_wl off off off "$WPEND"
        # Forget while no handler runs (wireless off, or the handler ended): done here at once
        if fgread; then
            if wforget "$FGA"; then plog "Forget from the screen (no wireless running): phone removed: $WFR"
            else plog "Forget from the screen (no wireless running): NOT done: $WFR"; fi
        fi
        setread   # the settings page's request (stored; applied by the next handler)
        reqread || return 0
        case "$RQW" in
            wireless-off)
                if nmon; then if nmset off; then plog "wireless OFF from the screen (no wireless running in this start); off from the next start too"; else plog "wireless OFF from the screen: /pss2/wcp/mode could NOT be written"; fi; fi
                [ -n "$NMRAN" ] || NM=
                WPEND= ;;
            wireless-on)
                nmset normal
                if ! nmon; then plog "Wireless on from the screen: /pss2/wcp/mode could NOT be written"
                elif $B grep -q WCPDEV-WRAPPER-1 ${R}/opt/lib/libCarPlayPlatformDevice.so 2>/dev/null; then
                    # our plug-in is bound in this start: the handler starts with the dongle (as normal mode does)
                    NM=1; NMRAN=; WPEND=; hist() { hline "$@"; plog "$*"; }
                    plog "wireless ON from the screen: starts now (with the dongle)"
                else
                    WPEND="
pending=restart"
                    plog "wireless ON from the screen: from the next start (our plug-in is not in place in this start)"
                fi ;;
            wireless-restart)
                # (a handler that ended in normal mode is started again on Restart / Wireless on)
                # the same as Wireless on while normal mode is on and our plug-in is bound in this start
                if nmon && [ -n "$NM" ] && $B grep -q WCPDEV-WRAPPER-1 ${R}/opt/lib/libCarPlayPlatformDevice.so 2>/dev/null; then
                    NMRAN=; WPEND=
                    plog "wireless RESTART from the screen with no handler running: it starts again now (with the dongle)"
                else
                    plog "request from the screen 'wireless-restart' ignored (wireless is $(nmon && echo "on, but not running in this start" || echo off))"
                fi ;;
            *) plog "request from the screen '$RQW' ignored (wireless is not running in this start)" ;;
        esac
        SYSL=
        _wl=off; nmon && _wl=on
        wsstart
        sysw $_wl off off off "$WPEND"
    }
    mcards() { _s=; while read _dv _mp _t _o _r; do case "$_dv" in /dev/mmcblk*) _s="$_s|$_dv $_mp $_o" ;; esac; done < ${R}/proc/mounts; }
    nmafter() { # after the handler (shared by the early start)
        # the radio's Bluetooth back to its own priority if the handler ended without doing it (killed)
        _bf=$(btfix) && hist "after the handler: $_bf"
        nmon || NM=
        mcards; SEEN=$_s
        [ -z "$UIW" ] || { uidir; SYSL=; }
    }
    while :; do
        [ -d $LK ] || exit 0
        [ -n "$WPOLLS" ] && [ $NP -ge $WPOLLS ] && exit 0
        [ -z "$UIW" ] || wui
        # normal mode: the dongle's start once it is on USB (the handler runs until wcp-off or the screen's Turn off)
        if [ -n "$NM" ]; then
            if [ -z "$NMRAN" ] && nmon && nmdongle; then
                NMRAN=1
                # stamps for the gap between the bind and the start of the wireless side (seen on the car: 6.0 -> 10.1 s)
                WTS="bind done up=$_t0b; root write window closed up=${WWIN:-?}; early dongle start ${ESTW:-not started}; handler called up=$(upt)" WHB=$HB WU=$WU sh $M/run.sh normal < /dev/null > /dev/null 2>&1
                nmafter
            fi
        fi
        LOOK=
        if mcards; [ "$_s" != "$SEEN" ]; then SEEN=$_s; LOOK=change; RL=
        elif [ -n "$RL" ] && [ $NP -ge $RL ]; then LOOK=again; RL=
        fi
        if [ -n "$LOOK" ]; then
            O=
            while read dev mp type opts rest; do
                case "$dev" in /dev/mmcblk*) ;; *) continue ;; esac
                O="$O $mp"
                rescuecardfiles "$mp" "$opts" && O="$O(rescue: see wcp-rescue.txt)"   # VW's updater at the next start
                hmicardfiles "$mp" "$opts" && O="$O(native screen: $(hmion && echo on || echo off))"   # (VW's hmi changed on flash)
                namecardfiles "$mp" "$opts" && O="$O(names: $([ -f $OLDF ] && echo old || echo own))"
                btlcardfiles "$mp" "$opts" && O="$O(Bluetooth loop fix: $(btlstate))"   # wcp-btloopfix / -off
                linkcardfiles "$mp" "$opts" && O="$O(link switches: $(cd $UI 2>/dev/null && ls pagehookoff vwkbdoff 2>/dev/null | tr '\n' ' '))"
                spcardfiles "$mp" "$opts" && O="$O(settings page: $([ -e $UI/settingspage-off ] && echo off || echo on))"
                cncardfile "$mp" "$opts" && O="$O(car name card)"   # wcp-carname.txt
                # wcp-off, and the settings files mirrored into /pss2/wcp/opts (from the next start)
                nmcardfiles "$mp" "$opts" && O="$O(normal mode $(nmon && echo on || echo off))"
                [ -z "$NMSET" ] || O="$O(settings changed)"
            done < ${R}/proc/mounts
            O=${O:- none}
            # one history line per look whose answer differs from the last one (at most 20 per boot)
            if [ "$O" != "$LASTO" ] && [ $CHG -lt 20 ]; then CHG=$((CHG+1)); hist "cards:$O"; fi
            LASTO=$O
            if [ $LOOK = change ] && [ -n "$SEEN" ]; then
                # look again ~20 s later (2 steps of 10 s, or 10 of 2 s; the radio may mount the card before its
                # files can be read)
                # the poll step from WPST (set below, numbers only): _st is also set by functions this shell runs
                # (nmcardfiles' file list, rconn's socket state), which would make this line "divide by zero"
                RL=$((NP+${WRELOOK:-$((20 / ${WPST:-10}))}))
            fi
        fi
        NP=$((NP+1)); [ -n "$WPOLLS" ] && [ $NP -ge $WPOLLS ] && exit 0
        # every 2 s for the first 60 s of uptime (the radio mounts the card at ~24-27 s),
        # then every 10 s; reading /proc/mounts (RAM) only, nothing on the card
        _st=10; _u=; read _u _r < ${R}/proc/uptime; _u=${_u%%.*}
        case "$_u" in ''|*[!0-9]*) ;; *) [ $_u -lt 60 ] && _st=2 ;; esac
        # normal mode, dongle not seen yet in the first 60 s: every 1 s (the start begins up to 1 s sooner)
        case "$_u" in ''|*[!0-9]*) ;; *) [ -n "$NM" ] && [ -z "$NMRAN" ] && [ $_u -lt 60 ] && _st=1 ;; esac
        # our screen: its requests read within about 2 s
        [ -z "$UIW" ] || [ $_st -le 2 ] || _st=2
        WPST=$_st
        if [ -n "$UIW" ] && [ -z "$WSTEP" ]; then rsleep $_st wui; else sleep ${WSTEP:-$_st}; fi
    done
fi
# ================= the handler: "run.sh normal" (from the watcher, the dongle on USB) =================
NM=1
HSTART=$(upt)
h0 handler; h0cpu handler   # (H0)
# no lower priority for our start (nice 19 until the race poller's decision does not work: on the car the
# release missed the handler, which crawled until ~25-29 s); only said where the radio's CarPlay start stands
rup
LOWMSG="the radio's CarPlay start: $(cat $RACEF 2>/dev/null || echo "not decided yet (up=$(rsec))"): our start at normal priority"
racelog() { [ -f $RACEL ] && while IFS= read -r _x; do say "   race: $_x"; done < $RACEL; }
# the nice of every thread of ours (a command line with "wcp/"), so a priority left low would show:
# pid/name: each thread's nice
nicelog() {
    _nw=$1; _nl=
    for _f in ${R}/proc/[0-9]*/cmdline; do
        _c=; { IFS= read -r _c < "$_f"; } 2>/dev/null
        case "$_c" in *wcp/*) ;; *) continue ;; esac
        _p=${_f%/cmdline}; _n=; _cm=
        for _t in $_p/task/[0-9]*; do
            _s=; { read -r _s < $_t/stat; } 2>/dev/null; [ -n "$_s" ] || continue
            [ -n "$_cm" ] || { _cm=${_s#*(}; _cm=${_cm%%)*}; }
            set -- ${_s##*) }; _n="$_n${_n:+,}${17:-?}"
        done
        [ -n "$_n" ] && _nl="$_nl ${_p##*/}/$_cm:$_n"
    done
    say "== $(upt) nice of our programs ($_nw; pid/name: each thread's nice):${_nl:- none}"
}
# the sys-state now, with where our start is (START): starting while the start or a restart runs (STARTING),
# ready once wcpd runs, failed when it does not after the start (standby with Wi-Fi off: starting, the wake starts it)
syswrite() {
    _wl=on; [ -z "$WLOFF" ] || _wl=off
    _bo=off; [ -n "$BT" ] && [ -z "$BTGONE" ] && _bo=on
    _wf=off; [ -n "$DHCP" ] && case "$APMODE" in g) _wf="2.4 GHz · channel $CHANNEL" ;; *) _wf="5 GHz · channel $CHANNEL" ;; esac
    _lg=off; [ -n "$LS" ] && _lg=car.local
    [ -z "$WLOFF" ] || { _bo=off; _wf=off; _lg=off; }   # (off: all of it stops now)
    if [ "$START" = failed ] && [ -f $T/start-failed ]; then :
    elif [ -n "$STARTING" ] || [ -n "$DOWN" ]; then START=starting
    # the dongle seen gone or changed: starting while wcpd still runs (never "ready"); with
    # the dongle off USB usbscan says adapter=no and the screen says "not plugged in"
    elif [ -n "$DGONE" ]; then START=starting
    elif [ $_bo = on ]; then START=ready
    # (seen on the car: "Bluetooth of the adapter did not start" for 3 s while the dongle came back from a USB
    # reset) the replug check stopped wcpd for a dongle that went or changed and starts it again once the dongle is
    # back: starting (neutral), not failed. No age limit (a limit of 30 s from the stop made a dongle out
    # longer show "could not start" for 3-5 s after it came back): RPEND is cleared by dongle_up and the restart
    # cap, so "failed" comes only from a real start failure; a dongle that stays out is "not plugged in" (adapter=no)
    elif [ -n "$RPEND" ]; then START=starting
    # (replug() does nothing after the restart cap, Restart and Wireless on do) after the cap: Restart
    elif [ -n "$RCAPPED" ]; then START=failed; STARTWHY="Adapter Bluetooth did not start. Tap Wireless: Turn off, then Turn on."
    # a dongle whose start was not tried yet (Turn on or a start without it, a pull
    # while off or paused, then plugged in): starting, not failed; "failed" only after a start that did not get wcpd up
    elif [ -z "$DUP" ] && [ -n "$PASS" ]; then START=starting
    else START=failed; STARTWHY="Bluetooth of the adapter did not start. Unplug it, wait 5 s, plug it in again."; fi
    # while our start runs (STARTING, DOWN or the replug window) the Bluetooth and Wi-Fi fields never keep a
    # stale "on" (seen in car logs: bt=on with start=starting): bt=starting, wifi=off (both screens' shared parser,
    # panel.h, shows any wifi value but "off" as on; with wifi=off and start=starting they say "Starting")
    [ "$START" != starting ] || [ -n "$WLOFF" ] || { _bo=starting; _wf=off; }
    # the dongle seen gone or changed (dearly) before the replug check stopped wcpd: nothing of it is on
    [ -z "$DGONE" ] || { _bo=off; _wf=off; }
    sysw $_wl $_bo "$_wf" $_lg "${WLPAUSE:+
paused=disconnect}"
}
# the screen shows "starting" from this script's first moment (our screen's starting screen), "ready" once
# wcpd runs after the start sequence
STARTING=1; START=starting; rm -f ${R}/tmp/wcp/start-failed
uiinst && { vers; syswrite; }
h0 syswrite
CARD=; CARDOPTS=
# no root-file-system writes while it runs; its history lines go to /pss2/wcp/log/summary.txt instead
hist() { hline "$@"; plog "$*"; }
U=${WU:-?}          # the watcher's start (uptime)
# the "card" folder is in our RAM disk, with the stored settings files; the logs go to any SD card (nmcard)
C=$T/card; mkdir -p $C 2>/dev/null
for _f in $NMO/*; do [ -f "$_f" ] && cat "$_f" > "$C/${_f##*/}" 2>/dev/null; done
h0 cardfiles
L=$C/wcp-result.txt
# SYNC empty: lines are not synced one by one (the log is in RAM and copied to a card later)
SYNC=
say() { echo "$*" >> "$L"; [ -z "$SYNC" ] || sync; }
# wcp-status.txt (in $C, RAM; copylogs puts it onto the card): at most 16 KiB, then nothing more is added
status() {
    _o=; [ -f "$C/wcp-status.txt" ] && _o=$(cat "$C/wcp-status.txt" 2>/dev/null)
    [ $(( ${#_o} + ${#1} + 2 )) -le 16384 ] || return 0
    printf '%s\n' "$1" >> "$C/wcp-status.txt" 2>/dev/null
}
# whether the dual-mode plug-in is bound now (the same check as BOUND below), and our processes still alive (any command
# line with "wcp/" in it; this run.sh and its own subshell are listed too)
bound() { $B grep -q WCPDEV-WRAPPER-1 ${R}/opt/lib/libCarPlayPlatformDevice.so 2>/dev/null && echo yes || echo no; }
ours() { for _f in $($B grep -l 'wcp[/]' ${R}/proc/[0-9]*/cmdline 2>/dev/null); do _p=${_f%/cmdline}; echo "${_p##*/}:$($B tr '\0' ' ' < $_f 2>/dev/null)"; done | $B tr '\n' ';'; }
endnote() { say "-- at run.sh's end ($1): plug-in bound: $(bound); our processes: $(ours)"; hist "handler end: $1"; }
TRF=${R}/tmp/wcp-boot.trace      # boot.sh's trace in the radio's /tmp (at most 2 KiB)
# Our own RAM disk at /tmp/wcp (at most 24 MiB; RAM is only taken for what is in it): the radio's own /tmp is a 5 MB
# RAM disk shared with its programs, too small for our unpacked programs and logs. Mounted by whichever of boot.sh
# and run.sh comes first, exactly once: only the one that CREATES the folder mounts on it (mkdir is atomic), so
# nothing is ever mounted over files already there; the other waits until /proc/mounts shows it. "Mounted" is only
# ever read from /proc/mounts, never from mount's exit status. It stays mounted until power-off.
ismnt() { while read _d _mp _t _r; do [ "$_mp" = "$T" ] && [ "$_t" = tmpfs ] && return 0; done < ${R}/proc/mounts; return 1; }
ramdisk() {
    ismnt && return 0
    if mkdir $T 2>/dev/null; then
        mount -t tmpfs -o size=24m,mode=0755 wcp $T 2>/dev/null
        ismnt && return 0
        rmdir $T 2>/dev/null
        return 1
    fi
    _n=0; while [ $_n -lt 5 ]; do sleep 1; ismnt && return 0; _n=$((_n+1)); done
    return 1
}
# Free RAM first: MemFree + Cached from /proc/meminfo, in KiB (this kernel has no MemAvailable). Our RAM disk may
# grow to 24 MiB (programs about 8 MiB, the rest logs); below 24 + 64 MiB = 90112 KiB free nothing of ours is mounted,
# bound or unpacked, so the radio keeps its memory and cable CarPlay stays the stock one. Unreadable counts as too
# little.
MINRAM=90112
NORAM=
h0 logdirs
MEM0=$(memfree)
if ! ismnt && [ "$MEM0" -lt $MINRAM ]; then
    NORAM="too little free RAM: $MEM0 KiB (MemFree + Cached), needed $MINRAM KiB; our RAM disk was not mounted"
elif ! ramdisk; then
    NORAM="our RAM disk could not be mounted at /tmp/wcp (mount -t tmpfs; /tmp/wcp there already: $([ -e $T ] && echo yes || echo no); free RAM $MEM0 KiB)"
fi
if [ -n "$NORAM" ]; then
    # nothing of ours runs (the radio and cable CarPlay are as always)
    hist "handler stopped: $NORAM: nothing was started"
    exit 0
fi
# longer log history: our RAM disk may grow to 48 MiB (logs up to about 16 MiB, programs about 8 MiB) when 48 + 64
# MiB are free (the same 64 MiB margin as MINRAM); else it stays at 24 MiB (the logs are then cut sooner: low space)
h0 ramdisk
RDMSG="RAM disk: 24 MiB cap (free RAM $MEM0 KiB, 48 MiB needs ${MINRAM48:=114688} KiB)"
if [ "$MEM0" -ge $MINRAM48 ]; then
    mount -o remount,size=48m $T 2>/dev/null
    _rs=; while read _d _mp _t _o _r; do [ "$_mp" = "$T" ] && _rs=$_o; done < ${R}/proc/mounts
    case ",$_rs," in *,size=49152k,*) RDMSG="RAM disk: 48 MiB cap (free RAM $MEM0 KiB)" ;; *) RDMSG="RAM disk: could not grow to 48 MiB (now: $_rs); 24 MiB cap" ;; esac
fi
# the stored password (made once at random, 12 letters and digits)
PASS=; { read -r PASS < $APW; } 2>/dev/null; PASS=${PASS%"$(printf '\r')"}
PASSFROM="stored in /pss2/wcp/ap-password"
if [ ${#PASS} -lt 8 ] || [ ${#PASS} -gt 63 ]; then
    PASS=$($B tr -dc 'A-Za-z0-9' < ${R}/dev/urandom 2>/dev/null | $B head -c 12 2>/dev/null)
    case "$PASS" in *[!A-Za-z0-9]*) PASS= ;; esac
    [ ${#PASS} = 12 ] || PASS=
    PASSFROM="made at random and stored in /pss2/wcp/ap-password"
    [ -n "$PASS" ] && { mkdir -p $P2; echo "$PASS" > $APW; sync; }
fi
h0 password
# The translator needs the dual-mode plug-in in place of the stock one (bound by boot.sh this start).
BOUND=no; $B grep -q WCPDEV-WRAPPER-1 ${R}/opt/lib/libCarPlayPlatformDevice.so 2>/dev/null && BOUND=yes
WHY=
[ $BOUND = no ] && { hist "normal mode: the plug-in is not bound in this start: nothing runs"; exit 0; }
h0 bound
usb() { # (read with built-ins)
    for d in ${R}/sys/bus/usb/devices/*; do
        [ -f "$d/idVendor" ] || continue
        _v=; _p=; _s=; _sp=; { read _v < "$d/idVendor"; read _p < "$d/idProduct"; } 2>/dev/null
        [ -f "$d/speed" ] && { { read _s < "$d/speed"; } 2>/dev/null; _sp=" $_s Mb/s"; }
        say "usb $_v:$_p$_sp"
    done
}
# Copies the RAM logs to the card (also while the test runs, in case the radio is switched off).
# Log files on the card (docs/install.md "What to bring back"):
#   wcp-result.txt     this script: steps, versions, USB, network, final copies of everything
#   wcp-boot.txt       boot.sh: wcpbind result and status                 (from /tmp/wcp/boot.log)
#   wcp-bind.txt       wcpbind's own log                                   (from /tmp/wcp/wcpbind.log)
#   wcp-plugin.txt     the dual-mode plug-in inside carplayd               (from /tmp/wcp/devplugin.log)
#   wcp-pairing.txt    wcpd: Bluetooth, iAP2, Wi-Fi handover, translator   (from /tmp/wcp/wcpd.log)
#   wcp-translate.txt  translator: requests, streams, packet log            (from /tmp/wcp/translate.log)
#   wcp-vmf.txt        translator's radio side: every VMF message (wcpd, 1 MiB + .1)  (from /tmp/wcp/vmf.log, .1)
#   wcp-wifi.txt       hostapd                                              (from /tmp/wcp/hostapd.log)
#   wcp-power.txt      the standby watcher: every power mode message        (from /tmp/wcp/power.log)
#   wcp-load.txt       the radio's load every 10 s, the whole test, also without a dongle (from /tmp/wcp/load.log)
#   wcp-dhcp.txt       the access point's address server (busybox udhcpd)   (from /tmp/wcp/udhcpd.log)
#   wcp-screen.txt     the plug-in inside carplayd: video frames handed to the screen per 2 s, cable and
#                      wireless alike (from /tmp/wcp/screen.log)
#   wcp-threads.txt    every thread of bt, media, devicemanager, race_daemon, carplayd, carplay_App, hmi, iap2d at
#                      the main loop's start and at the end: scheduling policy, real-time priority, CPU ticks (threads.log)
# At the test's start, about 30 s in, then every 60 s and at the end (one sync per copy); wcp-result.txt is this
# script's log, kept in RAM.
CPN=
cpflush() { [ -z "$CPN" ] || { [ "$L" = "$T/result.log" ] && echo "$CPN" >> "$L"; CPN=; }; }
# The copies run at nice 19 (behind CarPlay's picture, sound and touch), and a log that only grew since the last
# copy gets only its new end appended (else every 60 s the whole 400 KiB translator log is rewritten on the
# card, which is mounted "sync"). Whole copies: a log that shrank (rotated), a missing card file, every 5th copy, and
# "copylogs all" (the test's end). Without our busybox's nice/wc/tail -c (older install): whole copies.
NI=; $B nice -n 19 true 2>/dev/null && NI="$B nice -n 19"
CPAPP=; _w=$(echo abc | $B wc -c 2>/dev/null); [ "$(echo abcd | $B tail -c +3 2>/dev/null)" = cd ] && [ "${_w##* }" = 4 ] && CPAPP=1
CPK=0; VMF1=
CPLIST="result:result boot:boot bind:wcpbind plugin:devplugin pairing:wcpd translate:translate wifi:hostapd power:power load:load vmf:vmf dhcp:udhcpd threads:threads irq:irq screen:screen bt:bt"
# the CPU monitor of wireless sessions (smon). The copied sizes are kept per RAM log name (CPSZ_<name>)
CPLIST="$CPLIST cpu:cpu"
CPLIST="$CPLIST native:native"   # the native screen's start line and the link's stats
CPLIST="$CPLIST btloop:btloop"   # wcp-btloop's log (the radio's own Bluetooth: the watch, any change, the verdict)
# a file's inode number (busybox ls -i pads it with leading blanks: "   5711 name", so ${x%% *} would be empty)
inode() { set -- $($B ls -i "$1" 2>/dev/null); echo "$1"; }
# carplayd (the radio's own CarPlay program: it decodes our screen frames) at nice -5, all its threads, while a
# wireless session runs; back to each thread's own value when it ends. Measured: at 99-100 % CPU while scrolling our
# screen thread waited on carplayd (block 21-32 %). Not real-time (a stuck real-time program could freeze the radio).
# Cable CarPlay: never (only with our wireless-session flag).
CPB=; CPBN=${WCPBOOST:--5}; CPBL=; SAGO=
CPRN=${WRENICE:-$B renice}
# threads changed after a failed multi-id renice: $1 asked, $2 its error output (one line per refused id; none = 1)
# (always run inside $(...): its IFS/set -f stay there)
rnfail() { _rn=0; set -f; IFS='
'; for _rx in $2; do [ -n "$_rx" ] && _rn=$((_rn + 1)); done
    [ $_rn -gt 0 ] || _rn=1; _rn=$(($1 - _rn)); [ $_rn -ge 0 ] || _rn=0; echo $_rn; }
cpbpid() { for _d in ${R}/proc/[0-9]*; do _c=; read -r _c < $_d/comm 2>/dev/null; [ "$_c" = carplayd ] && { echo ${_d##*/}; return 0; }; done; return 1; }
cpboost() { # $1 = on|off
    [ -n "$CPBN" ] || return 0
    if [ $1 = on ]; then
        [ -z "$CPB" ] || return 0
        _p=$(cpbpid) || { CPB=none; say "== $(upt) carplayd not found: no priority boost"; return 0; }
        CPB=$_p; CPBL=; _k=0; _er=; _ids=
        for _t in ${R}/proc/$_p/task/[0-9]*; do
            _i=${_t##*/}; _s=; read -r _s < $_t/stat 2>/dev/null; set -- ${_s#*) }
            [ $# -ge 17 ] || continue
            CPBL="$CPBL $_i:${17}"; _ids="$_ids $_i"; _k=$((_k + 1))
        done
        # one renice for all threads (not one fork per thread); each refused thread prints one line
        [ -z "$_ids" ] || _er=$($CPRN $CPBN -p $_ids 2>&1) || { _k=$(rnfail $_k "$_er"); _er=$(echo $_er); }
        say "== $(upt) wireless session: carplayd (pid $_p) at nice $CPBN, $_k thread(s)$([ -n "$_er" ] && echo "; refused: $_er")"
    else
        [ -n "$CPB" ] || return 0
        _p=$CPB; CPB=; [ "$_p" = none ] && return 0
        [ -d ${R}/proc/$_p ] || { say "== $(upt) wireless session ended: carplayd (pid $_p) is gone, nothing to put back"; return 0; }
        # (a thread started during the session: the main thread's own value)
        _k=0; _d0=0; for _e in $CPBL; do [ "${_e%%:*}" = "$_p" ] && _d0=${_e#*:}; done
        for _t in ${R}/proc/$_p/task/[0-9]*; do
            _i=${_t##*/}; _n=$_d0
            for _e in $CPBL; do [ "${_e%%:*}" = "$_i" ] && _n=${_e#*:}; done
            $CPRN $_n -p $_i >/dev/null 2>&1 && _k=$((_k + 1))
        done
        say "== $(upt) wireless session ended: carplayd (pid $_p) back to its own priority, $_k thread(s)"
    fi
}
# the radio's own Bluetooth program (bt) at the lowest priority, nice 19 (WBTNICE), all its threads, while a
# wireless session runs (seen on the car: every ~15-18 s bt took 20-25 % of
# the single core for ~2 s with the core at 100 %, and the sound crackled; wireless CarPlay does not use the radio's
# Bluetooth, calls go over Wi-Fi). Only while our session flag is there, wcpd runs and usb0 has no link (a cable
# session never runs with it lowered); found by name at each session's start (its pid differs per start). Put back
# (each thread its own value; a thread started meanwhile: the main thread's) at the session's end, when wcpd stops or
# ends, when the dongle goes, at standby's switch-off, at the test's end and when this script exits; the values are in
# $BTNF meanwhile (btfix, also run by the watcher after the handler).
BTN=; BTNV=${WBTNICE:-19}; BTMP=
btnpid() { for _d in ${R}/proc/[0-9]*; do _c=; read -r _c < $_d/comm 2>/dev/null; [ "$_c" = bt ] && { echo ${_d##*/}; return 0; }; done; return 1; }
# usb0 (the radio's own USB gadget link) with a link: a cable CarPlay session (unknown/down = none)
wired() { _o=; { read -r _o < ${R}/sys/class/net/usb0/operstate; } 2>/dev/null; case "$_o" in ''|unknown|down|lowerlayerdown|notpresent) return 1 ;; esac; return 0; }
btnice() { # $1 = on|off, $2 = why (off)
    if [ $1 = on ]; then
        [ -n "$BTNV" ] && [ -z "$BTN" ] || return 0
        _p=$(btnpid) || { BTN=none; say "== $(upt) wireless session: the radio's Bluetooth program (bt) not found: not lowered"; return 0; }
        BTN=$_p; _es=; _k=0; _er=
        for _t in ${R}/proc/$_p/task/[0-9]*; do
            _s=; read -r _s < $_t/stat 2>/dev/null; set -- ${_s##*) }
            [ $# -ge 17 ] || continue
            _es="$_es ${_t##*/}:${17}"
        done
        # (first the values, then the change: a kill at any point leaves what to put back)
        echo "$_p$_es" > $BTNF
        # one renice for all threads (not one fork per thread); each refused thread prints one line
        _ids=; for _e in $_es; do _ids="$_ids ${_e%%:*}"; _k=$((_k + 1)); done
        [ -z "$_ids" ] || _er=$($BTRN $BTNV -p $_ids 2>&1) || { _k=$(rnfail $_k "$_er"); _er=$(echo $_er); }
        say "== $(upt) wireless session: the radio's Bluetooth (bt, pid $_p) at nice $BTNV, $_k thread(s)$([ -n "$_er" ] && echo "; refused: $_er")"
    else
        [ -n "$BTN" ] || return 0
        _p=$BTN; BTN=
        [ "$_p" = none ] && return 0
        _m=$(btfix) || _m="nothing to put back (its saved values are gone)"
        say "== $(upt) ${2:-wireless session ended}: the radio's Bluetooth: $_m"
    fi
}
# the session monitor (for the sound crackling every ~15 s and the picture
# stalls): once a second while a wireless session runs, in its own process (the main loop's 2 s tick stays as it is).
# Each second: the whole CPU (busy, irq and softirq time: the first line of /proc/stat) and the CPU of the radio's
# Bluetooth program (bt). A line in cpu.log (wcp-cpu.txt) only for a second in which bt used more than WBTMIN (10) % or
# the core was busy WSAT (95) % or more, with the threads runnable at that moment (/proc/loadavg); after such a line,
# one more for the next second: carplayd's and wcpd's CPU and the 3 busiest threads of bt, carplayd and wcpd (each
# thread's stat; once per burst: only at a burst's first busy second, a burst being busy seconds less than
# WBURST (10) s apart: not again and again while the radio is already slow, the thread table walk costing CPU then).
# The radio's kernel (3.0.35, no SCHEDSTATS, no SCHED_DEBUG, no delay accounting)
# cannot say how long a thread waited for the CPU: busy 100 % with many runnable threads is the sign. A summary at the
# session's end (bursts of bt, their spacing, seconds at full load). A quiet second: 3 small /proc reads with built-ins
# and a 1 s sleep.
SMP=
DEEP=1
SMF=$T/smon.on
# a thread table of the pids in $* into _tt: "<pid>/<tid>=<utime+stime>" each (built-ins only)
smthreads() {
    _tt=
    for _q in "$@"; do
        for _th in ${R}/proc/$_q/task/[0-9]*; do
            _y=; { read -r _y < $_th/stat; } 2>/dev/null; [ -n "$_y" ] || continue
            set -- ${_y##*) }
            _tt="$_tt $_q/${_th##*/}=$(( ${12:-0} + ${13:-0} ))"
        done
    done
}
# a process's utime+stime into _pc (0 if it is gone); its name has no blank (bt, carplayd, wcpd: found by it), so
# the fields are read by position, without splitting the whole line
smcpu() { _pc=0; _ps=-; _a=; { read -r _a _a _ps _a _a _a _a _a _a _a _a _a _a _ut _sy _a < ${R}/proc/$1/stat; } 2>/dev/null && _pc=$((_ut + _sy)); }
smon() { # $1 = this script's pid, $2 = bt's pid (or -), $3 = carplayd's (or -), $4 = wcpd's (or -)
    _pp=$1; _bp=$2; _cp=$3; _wp=$4; _ml=$T/cpu.log
    _c0=; _t0=; _run=; _nb=0; _ns=0; _mx=0; _ivs=; _ni=0; _lb=; _sat=0; _lines=0; _tl=-99999; _det=; _hb=0
    tk; _s0=$TK
    # the 1 s wait: sleep
    _wt=sleep
    echo "== up=$(upt) wireless session: CPU every second (bt pid $_bp, carplayd $_cp, wcpd $_wp; wait: $_wt); a line when bt > ${WBTMIN:-10} % or the core >= ${WSAT:-95} % busy: cpu = busy (irq, softirq), bt (its state), run = runnable threads/all; then the next second: carplayd, wcpd, the busiest threads (pid/tid/name:CPU in 1/100 s)" >> $_ml
    while [ -f $SMF ] && kill -0 $_pp 2>/dev/null; do
        read -r _x _u1 _n1 _y1 _i1 _w1 _q1 _s1 _r < ${R}/proc/stat
        _tot=$((_u1 + _n1 + _y1 + _i1 + _w1 + _q1 + _s1)); _idl=$((_i1 + _w1))
        _bc=0; _st=-
        if [ "$_bp" != - ]; then smcpu $_bp; _bc=$_pc; _st=$_ps; [ "$_ps" != - ] || { _bp=-; echo "up=$(upt) bt is gone" >> $_ml; }; fi
        read _u _r < ${R}/proc/uptime; _t=${_u%.*}${_u#*.}
        if [ -n "$_c0" ]; then
            _dt=$((_t - _t0)); [ $_dt -gt 0 ] || _dt=100
            _dtot=$((_tot - _tot0)); [ $_dtot -gt 0 ] || _dtot=1
            _busy=$(( (_dtot - (_idl - _idl0)) * 100 / _dtot ))
            _pb=$(( (_bc - _bc0) * 100 / _dt ))
            # the second after a line: carplayd, wcpd and the busiest threads over it
            if [ -n "$_det" ]; then
                _dl=
                [ "$_cp" = - ] || { smcpu $_cp; _dl="carplayd $(( (_pc - _cc0) * 100 / _dt ))%"; }
                [ "$_wp" = - ] || { smcpu $_wp; _dl="$_dl wcpd $(( (_pc - _wc0) * 100 / _dt ))%"; }
                if [ -n "$_thpids" ]; then
                    _t1=$_tt; smthreads $_thpids; _t2=$_tt; _top=
                    for _k in 1 2 3; do
                        _bn=; _bv=0
                        for _e in $_t2; do
                            _id=${_e%=*}; _v=${_e##*=}; _o=
                            for _f in $_t1; do [ "${_f%=*}" = "$_id" ] && { _o=${_f##*=}; break; }; done
                            [ -n "$_o" ] || continue
                            case "$_top " in *" $_id/"*) continue ;; esac
                            [ $((_v - _o)) -gt $_bv ] && { _bv=$((_v - _o)); _bn=$_id; }
                        done
                        [ -n "$_bn" ] || continue
                        _nm=; { read -r _nm < ${R}/proc/${_bn%/*}/task/${_bn#*/}/comm; } 2>/dev/null; _nm=${_nm%% *}
                        _top="$_top $_bn/${_nm:-?}:$_bv"
                    done
                    _dl="$_dl; busiest:${_top:- none}"
                fi
                echo "  up=$_u next second: cpu $_busy% bt $_pb% $_dl" >> $_ml
                _det=; _thpids=
            fi
            _hit=
            if [ "$_bp" != - ] && [ $_pb -gt ${WBTMIN:-10} ]; then
                _hit=1
                if [ -z "$_run" ]; then
                    _run=1; _nb=$((_nb + 1))
                    [ -n "$_lb" ] && { _ivs="$_ivs $(( (_t - _lb) / 100 ))"; _ni=$((_ni + 1)); }
                    _lb=$_t
                fi
                _ns=$((_ns + 1)); [ $_pb -gt $_mx ] && _mx=$_pb
            else
                _run=
            fi
            [ $_busy -ge ${WSAT:-95} ] && { _hit=1; _sat=$((_sat + 1)); }
            if [ -n "$_hit" ]; then
                _lines=$((_lines + 1)); _la=; { read -r _x _x _x _la _r < ${R}/proc/loadavg; } 2>/dev/null
                echo "up=$_u cpu $_busy% (irq $(( (_q1 - _q0) * 100 / _dtot )) sirq $(( (_s1 - _s0q) * 100 / _dtot ))) bt $_pb% ($_st) run $_la" >> $_ml
                # (the next second in detail; the threads only at a burst's first busy second)
                _det=1; _cc0=0; _wc0=0; _thpids=
                [ "$_cp" = - ] || { smcpu $_cp; _cc0=$_pc; }
                [ "$_wp" = - ] || { smcpu $_wp; _wc0=$_pc; }
                if [ $((_t - _tl)) -ge $(( ${WBURST:-10} * 100 )) ]; then
                    _hb=$((_hb + 1)); for _x in $_bp $_cp $_wp; do [ "$_x" = - ] || _thpids="$_thpids $_x"; done
                    [ -z "$_thpids" ] || smthreads $_thpids
                fi
                _tl=$_t
            fi
        fi
        _c0=1; _t0=$_t; _tot0=$_tot; _idl0=$_idl; _q0=$_q1; _s0q=$_s1; _bc0=$_bc
        sleep 1
    done
    _md=-
    if [ $_ni -gt 0 ]; then _k=0; for _x in $(printf '%s\n' $_ivs | $B sort -n); do _k=$((_k + 1)); [ $_k = $(( (_ni + 1) / 2 )) ] && _md=$_x; done; fi
    tk
    _sm="CPU in this session ($(( (TK - _s0) / 100 )) s sampled): bt over ${WBTMIN:-10} % in $_ns second(s), $_nb burst(s), median time between burst starts $_md s ($_ni interval(s)), busiest second $_mx %; the core >= ${WSAT:-95} % busy in $_sat second(s); $_lines line(s); $_hb busy burst(s) with the thread detail"
    echo "== up=$(upt) session end: $_sm" >> $_ml
    echo "== $(upt) $_sm (wcp-cpu.txt)" >> "$L"
}
smon_on() { # at a session's start (sesstick): the pids looked up once
    [ -n "$DEEP" ] && [ -z "$SMP" ] || return 0
    _b=$(btnpid) || _b=-; _c=$(cpbpid) || _c=-; _w=-; [ -n "$BT" ] && kill -0 $BT 2>/dev/null && _w=$BT
    : > $SMF; smon $$ $_b $_c $_w < /dev/null > /dev/null 2>&1 & SMP=$!
}
smon_off() { # its summary written (it sees the flag go within its second), waited for at most 3 s
    [ -n "$SMP" ] || return 0   # (called every tick: nothing forked unless it runs)
    rm -f $SMF
    _n=0; while kill -0 $SMP 2>/dev/null && [ $_n -lt 3 ]; do sleep 1; _n=$((_n + 1)); done
    kill $SMP 2>/dev/null; wait $SMP 2>/dev/null; SMP=
}
# the radio's own Bluetooth from the test's start, with or without a session (seen on the car: on some starts, always
# after a normal switch-off, never after a restart with the knobs, the radio's bt used 15-25 % in bursts every ~15 s,
# the core hit 100 % and wireless CarPlay's sound crackled). Every 5 s in its own process: bt's CPU, the whole core's,
# and the bytes on bt's serial line to its Bluetooth chip (port 4 of /proc/tty/driver/IMX-uart, if readable); one line
# each in bt.log (wcp-bt.txt). "Busy": bt over 10 % in 3 or more of the last 12 samples (1 minute); "quiet" again:
# none in the last 24 (2 minutes). Each change: a line in the result log and in wcp-status.txt. Summary at the end.
BTWP=
BTWF=$T/btw.on
# port 4's tx/rx byte counters into _ux/_ur (- if not readable)
btuart() {
    _ux=-; _ur=-
    { while read -r _a _r; do
        [ "$_a" = 4: ] || continue
        for _w in $_r; do case "$_w" in tx:*) _ux=${_w#tx:} ;; rx:*) _ur=${_w#rx:} ;; esac; done
        break
    done < ${R}/proc/tty/driver/IMX-uart; } 2>/dev/null
}
btw() { # $1 = this script's pid
    # btw_stop's USR1 ends the 5 s wait at once (the wait builtin returns on a trapped signal; a plain sleep
    # would hold the test's end up to 5 s more: the rehearsal's 21 s TERM check under BusyBox 1.20.2)
    trap 'rm -f $BTWF' USR1
    _pp=$1; _bl=$T/bt.log; _bp=-; _h=; _st=quiet; _nbz=0; _bzs=0; _first=; _mx=0; _ns=0
    _b=$(btnpid) && _bp=$_b
    btuart
    echo 0 > $T/btbusy
    echo "== up=$(upt) the radio's Bluetooth (bt pid $_bp) every 5 s: bt % of the core, the core busy %, bytes on bt's serial line since the last line (tx to the chip, rx from it; - = not readable); busy = bt over 10 % in 3 of the last 12 lines" >> $_bl
    _bc0=; _ux0=$_ux; _ur0=$_ur; _tot0=; _idl0=; _t0=
    while [ -f $BTWF ] && kill -0 $_pp 2>/dev/null; do
        read -r _x _u1 _n1 _y1 _i1 _w1 _q1 _s1 _r < ${R}/proc/stat
        _tot=$((_u1 + _n1 + _y1 + _i1 + _w1 + _q1 + _s1)); _idl=$((_i1 + _w1))
        [ "$_bp" != - ] && [ -d ${R}/proc/$_bp ] || { _bp=-; _b=$(btnpid) && { _bp=$_b; _bc0=; }; }
        _bc=0; [ "$_bp" = - ] || { smcpu $_bp; _bc=$_pc; }
        btuart
        read _u _r < ${R}/proc/uptime; _t=${_u%.*}${_u#*.}
        if [ -n "$_t0" ]; then
            _dt=$((_t - _t0)); [ $_dt -gt 0 ] || _dt=$(( ${WBTWS:-5} * 100 ))
            _dtot=$((_tot - _tot0)); [ $_dtot -gt 0 ] || _dtot=1
            _busy=$(( (_dtot - (_idl - _idl0)) * 100 / _dtot ))
            _pb=0; [ -n "$_bc0" ] && _pb=$(( (_bc - _bc0) * 100 / _dt ))
            _dx=-; _dr=-
            case "$_ux$_ux0" in *[!0-9]*|'') ;; *) _dx=$((_ux - _ux0)) ;; esac
            case "$_ur$_ur0" in *[!0-9]*|'') ;; *) _dr=$((_ur - _ur0)) ;; esac
            echo "up=$_u bt $_pb% cpu $_busy% uart tx $_dx rx $_dr" >> $_bl
            _ns=$((_ns + 1)); [ $_pb -gt $_mx ] && _mx=$_pb
            if [ $_pb -gt 10 ]; then _h="${_h}1"; _bzs=$((_bzs + 1)); else _h="${_h}0"; fi
            [ ${#_h} -le 24 ] || _h=${_h#?}
            # ones in the last 12 and in all (up to 24)
            _k=0; _a=0; _w=$_h; _i=${#_h}
            while [ -n "$_w" ]; do
                case "$_w" in 1*) _a=$((_a + 1)); [ $_i -le 12 ] && _k=$((_k + 1)) ;; esac
                _w=${_w#?}; _i=$((_i - 1))
            done
            if [ $_st = quiet ] && [ $_k -ge 3 ]; then
                _st=busy; _nbz=$((_nbz + 1)); [ -n "$_first" ] || _first=$_u; echo 1 > $T/btbusy
                _since="since up=${_u%.*} s"; [ ${_u%.*} -le 120 ] 2>/dev/null && _since="from the start (up=${_u%.*} s)"
                echo "== up=$_u radio Bluetooth BUSY: bt over 10 % in $_k of the last 12 samples" >> $_bl
                echo "== $(upt) the radio's own Bluetooth is BUSY $_since (bt over 10 % in $_k of the last 12 five-second samples; wcp-bt.txt): wireless CarPlay's sound may crackle; a restart with the two knobs cleared it on the car" >> "$L"
                status "$ID8 up=$(upt): the radio's own Bluetooth is busy $_since: wireless CarPlay sound may crackle; a restart with the two knobs clears it"
            elif [ $_st = busy ] && [ ${#_h} -ge 24 ] && [ $_a = 0 ]; then
                _st=quiet; echo 0 > $T/btbusy
                echo "== up=$_u radio Bluetooth quiet again (none over 10 % in 2 minutes)" >> $_bl
                echo "== $(upt) the radio's own Bluetooth is quiet again (none of the last 24 samples over 10 %)" >> "$L"
                status "$ID8 up=$(upt): the radio's own Bluetooth is quiet again"
            fi
        fi
        _t0=$_t; _tot0=$_tot; _idl0=$_idl; _bc0=$_bc; _ux0=$_ux; _ur0=$_ur
        sleep ${WBTWS:-5} & _sp=$!   # (WBTWS: the rehearsal's shorter step)
        wait $_sp 2>/dev/null; kill $_sp 2>/dev/null
    done
    _sm="the radio's own Bluetooth over the test ($_ns samples of 5 s): over 10 % in $_bzs, busiest $_mx %; busy $_nbz time(s)$([ -n "$_first" ] && echo ", first at up=$_first"), state at the end: $_st"
    echo "== up=$(upt) end: $_sm" >> $_bl
    echo "== $(upt) $_sm (wcp-bt.txt)" >> "$L"
}
btw_start() {
    [ -z "$BTWP" ] || return 0
    : > $BTWF; btw $$ < /dev/null > /dev/null 2>&1 & BTWP=$!
    say "== the radio's own Bluetooth watched every 5 s from now on (pid $BTWP; wcp-bt.txt; a line here when it gets busy)"
}
btw_stop() { # its summary written (USR1 wakes it at once; else it sees the flag go within 5 s), waited for at most 7 s
    [ -n "$BTWP" ] || return 0
    rm -f $BTWF; kill -USR1 $BTWP 2>/dev/null
    _n=0; while kill -0 $BTWP 2>/dev/null && [ $_n -lt 7 ]; do sleep 1; _n=$((_n + 1)); done
    kill $BTWP 2>/dev/null; wait $BTWP 2>/dev/null; BTWP=
}
# how the radio's previous start ended (seen on the car: the radio's Bluetooth was busy after every normal switch-off,
# never after a restart with the knobs): /pss2/wcp/lastpower says "standby" from the standby watcher's standby until
# the next wake or start, else "awake". Read at the test's start, then set to awake.
lastpower() {
    [ -d $P2 ] || return 0
    _lp=; { read -r _lp < $P2/lastpower; } 2>/dev/null
    case "$_lp" in
        standby*) say "== previous start ended in standby ($_lp): a normal switch-off (the radio's Bluetooth was busy after these on the car)" ;;
        awake*) say "== previous start ended while awake ($_lp): a restart with the knobs, a power cut or a crash (the radio's Bluetooth was quiet after knob restarts on the car)" ;;
        *) say "== previous start's end: not known (no /pss2/wcp/lastpower yet)" ;;
    esac
    echo "awake (start up=$(upt), id $ID8)" > $P2/lastpower 2>/dev/null
}
lpset() { [ -d $P2 ] && echo "$1 (up=$(upt), id $ID8)" > $P2/lastpower 2>/dev/null; return 0; }
# a wireless session of ours for the bt priority: wcpd runs and no cable link (WSWHY: why not)
wsesson() {
    { [ -n "$BT" ] && kill -0 $BT 2>/dev/null; } || { WSWHY="wcpd is not running"; return 1; }
    wired && { WSWHY="a cable link on usb0"; return 1; }
    return 0
}
# the session's priority changes put back at once ($1 = why): wcpd stopping or ending, the dongle going, the end
sessoff() { smon_off; cpboost off; btnice off "$1"; }
# (seen in car logs: a second race_daemon from mid-drive ran at ~5 % through a session, never calmed) at a
# session start: a race_daemon the start's calm did not handle (not in its state file) is named in the log once per
# start, with wcp-racecalm --list (no ptrace, nothing changed); calming it is a separate decision
RCLOOK=
rclook() {
    [ -z "$RCLOOK" ] && [ -f $T/racecalm.done ] && [ -x $T/wcp-racecalm ] || return 0
    _rp=
    for _s in ${R}/proc/[0-9]*/comm; do
        _c=; { read -r _c < $_s; } 2>/dev/null; [ "$_c" = race_daemon ] || continue
        _p=${_s%/comm}; _p=${_p##*/}
        case " $(echo $(cat $T/racecalm.done 2>/dev/null)) " in *" $_p "*) ;; *) _rp="$_rp $_p" ;; esac
    done
    [ -n "$_rp" ] || return 0
    RCLOOK=1
    { _rc=$($T/wcp-racecalm --list 2>&1); plog "race_daemon not calmed by this start's pass:$_rp; --list: $(echo $_rc)"; } < /dev/null > /dev/null 2>&1 &
}
# each tick: the session flag (also for the carplayd boost and the radio's Bluetooth priority; first in the tick)
SFL=
sesstick() { # $1 = seconds since the last call
    # a session that ended (any way: the iPhone gone, the dongle pulled, a cable, standby, wireless off or a
    # restart from the screen): the logs onto the card at once (nice 19), not at the next 30 s copy
    if [ -n "$SFL" ] && [ ! -e $T/wireless-session ]; then
        SFL=
        # ended because the dongle went: the replug check first (its stop copies the logs right after)
        if dearly; then say "== $(upt) wireless session ended with the dongle gone: the logs after the replug check's stop"
        else say "== $(upt) wireless session ended: the logs onto the card now"
             sessoff "wireless session ended"   # priorities back, smon stopped BEFORE the copy
             copylogs; fi
    fi
    if [ -e $T/wireless-session ]; then
        [ -n "$SFL" ] || rclook
        SFL=1; SAGO=0; cpboost on
        if wsesson; then btnice on; smon_on; else btnice off "no wireless session for the radio's Bluetooth priority: $WSWHY"; smon_off; fi
    else [ -z "$SAGO" ] || SAGO=$((SAGO + $1)); smon_off; cpboost off; btnice off "wireless session ended"; fi
}
# the kernel's interrupt counters per source, once per round (30 s) while a wireless CarPlay session runs, plus
# the first round (idle): ~2 interrupts per Wi-Fi packet system-wide were counted, the source unknown. At most 150.
# (less logging in a session) every second round (60 s) in a session; the session's first round always
IRQN=0; IRQS=0
# the native screen in this start (card log wcp-native.txt): hmiprep's line for this boot (changed hmi with the
# link / byte-identical copy / stock), and with the link every main-loop round (at most 30 s) its stats block, read
# from outside hmi (hmiprep peek: /proc/<hmi>/mem; nothing runs in hmi). Its place and length come from the shipped patch's comment
# line "# stats <hex address> <words>" (this script holds no address).
NATIVE=; NSTA=; NSTN=
nativeline() {
    [ -f $UI/hmi-history ] || return 0
    _nl=$($B grep "^$ID8 .*start: " $UI/hmi-history 2>/dev/null | $B tail -n 1)
    case "$_nl" in
        '') return 0 ;;
        *"restore impossible"*) NATIVE=link; _nw="changed hmi: RESTORE IMPOSSIBLE (VW's bytes cannot be rebuilt: flash VW's 5624 update; card wcp-rescue if the screen stays black)"
            say "!! native screen: restore impossible: ${_nl#*start: }" ;;
        *"(patched) from flash although"*) NATIVE=link; _nw="changed hmi (VW's wanted, its RAM copy was late; the next start tries again)" ;;
        *"(patched)"*) NATIVE=link; _nw="changed hmi from flash (link$($B grep -q 'var=left-out' ${R}/opt/wcpui/hmi.rec 2>/dev/null && echo '; Phones list off: wcp-list-off'))" ;;
        *"rebuilt in RAM"*) _nw="VW's hmi rebuilt in RAM from the changed file + undo (VW's own screen, no buttons of ours); VW's file goes back onto the flash" ;;
        *) _nw="VW's hmi (VW's own screen, no buttons of ours)" ;;
    esac
    say "== native screen: $_nw"
    echo "$ID8 up=$(upt) native screen: $_nw | ${_nl#* up=}" >> $T/native.log 2>/dev/null
    [ -n "$NATIVE" ] && [ -f ${R}/opt/wcpui/hmi.patch ] || return 0
    while read -r _a _b _c _d; do [ "$_a $_b" = "# stats" ] && { NSTA=$_c; NSTN=$_d; break; }; done < ${R}/opt/wcpui/hmi.patch
    case "$NSTA:$NSTN" in *[!0-9a-f:]*|:*|*:) NSTA=; echo "link stats: no '# stats' line in hmi.patch" >> $T/native.log; return 0 ;; esac
    echo "link stats fields: magic state ticks presses ours dropped beats beat_fail acts acts_ok acts_lost reqs texts branches frames files view view_n inert_why pview pacts np_shows np_yields np_downs np_presses np_broken np_kind item$([ "$NSTN" -gt 28 ] 2>/dev/null && echo " l_state l_opens l_closes l_close_why l_open_fail l_writes l_rewrites l_restores l_skipped l_window l_selects l_forgets l_pairs l_drags l_taps l_clicks l_pop_wait")$([ "$NSTN" -gt 45 ] 2>/dev/null && echo " l_lay l_lay_back l_lay_fix l_eng l_gate")$([ "$NSTN" -gt 50 ] 2>/dev/null && echo " reqs_back")$([ "$NSTN" -gt 51 ] 2>/dev/null && echo " d_gate d_presses d_wl d_skips d_passes d_pauses d_off")$([ "$NSTN" -gt 58 ] 2>/dev/null && echo " mk_state mk_healed mk_refused mk_pops sk_sets sk_used sk_unused sk_kept sk_olds sk_idles")$([ "$NSTN" -gt 68 ] 2>/dev/null && echo " ph_on ph_runs ph_entries ph_writes ph_stale ph_dropped")" >> $T/native.log 2>/dev/null
}
linkstats() {
    [ -n "$NSTA" ] || return 0
    _p=$($B pidof hmi 2>/dev/null); _p=${_p%% *}
    if [ -z "$_p" ]; then echo "up=$(upt) link stats: no hmi process" >> $T/native.log 2>/dev/null; return 0; fi
    # more than 64 words (hmiprep peek reads at most 64 a call): a second read 256 bytes on
    _n1=$NSTN; [ "$NSTN" -gt 64 ] 2>/dev/null && _n1=64
    _v=$($B timeout 5 ${R}/opt/wcpui/hmiprep peek $_p $NSTA $_n1 2>&1)
    if [ "$NSTN" -gt 64 ] 2>/dev/null; then
        _a2=$(printf '%x' $((0x$NSTA + 256)))
        _v="$_v $($B timeout 5 ${R}/opt/wcpui/hmiprep peek $_p $_a2 $((NSTN - 64)) 2>&1)"
    fi
    echo "up=$(upt) link stats: $_v" >> $T/native.log 2>/dev/null
    linkwatch $_p $_v
    linkring $_p
}
# the link's event ring: 2 + 30 words ("RING", head, events) right after its stats words in hmi (link.ld.in;
# build.sh checks the place), read with the stats each main-loop round; the events since the last round into native.log as
# "+<seconds since the link's start>s:<event>.<value>" (events and values: the legend line; link.h EV_*). A link without
# the ring (an older hmi.patch): no "RING", nothing.
LRH=; LRP=
linkring() {
    _ra=$(printf '%x' $((0x$NSTA + 4 * NSTN)) 2>/dev/null) || return 0
    set -- $($B timeout 5 ${R}/opt/wcpui/hmiprep peek $1 $_ra 32 2>/dev/null)
    [ $# = 32 ] && [ "$1" = 1196312914 ] || return 0
    _rh=$2; shift 2
    case "$_rh" in ''|*[!0-9]*) return 0 ;; esac   # only a number reaches the arithmetic below
    if [ -z "$LRP" ]; then
        LRP=1; LRH=0
        echo "link events legend: 1 state (16*state + why; running: 16*3 + 2*texts ok + list on), 2 screen (1 App-Connect, 2 with a phone), 3 view (1 list, 2 Add phone, 3 Forget?, 4 Wireless, 5 Add phone not possible now), 4 view shown as text (refused pop-up; same numbers), 5 hmi pop-up shown (kind + 1), 6 kinds given up (bits), 7 heartbeat add=, 8 cable phone (1 iPhone, 2 Android), 9 wcpd answers, 10 list state, 11 own pop-up item (link.h pn_item; 0 none), 12 action (0 select 1 forget 2 pair 3 pair-cancel 4 connect 5 wireless-on 6 -off 7 -restart 8 -pause), 13 bar button released (1 Phones, 2 Wireless), 14 frame request: its value stopped following (failures so far; 0 = following again), 15 page change seen by the draw hook (16*screen + its writes), 16 a bar label was not white before our write (1 A-Wireless/P-Phones, 2 P-Wireless), 17 that colour's bytes A R G B (four events after 16), 18 car name keyboard (16*counter + its count; counter 4 our name filled in, 5 VW's own text)" >> $T/native.log 2>/dev/null
    fi
    [ "$_rh" -ge "$LRH" ] 2>/dev/null || LRH=0
    [ $((_rh - LRH)) -le 30 ] || { echo "up=$(upt) link events: $((_rh - LRH - 30)) lost (more than 30 in a round)" >> $T/native.log 2>/dev/null; LRH=$((_rh - 30)); }
    _rl=
    while [ $LRH -lt $_rh ]; do
        eval "_rw=\${$((LRH % 30 + 1))}"
        case "$_rw" in ''|*[!0-9]*) _rw=0 ;; esac
        _rl="$_rl +$((_rw >> 16))s:$((_rw >> 8 & 255)).$((_rw & 255))"
        [ $((_rw >> 8 & 255)) != 18 ] || kbdfill $((_rw >> 4 & 15))
        LRH=$((LRH + 1))
    done
    [ -z "$_rl" ] || echo "up=$(upt) link events:$_rl" >> $T/native.log 2>/dev/null
}
# the car name keyboard's start text (link kbd.c: counter 4 = ours, from carname= in the status file, its first 20
# characters; 5 = VW's own text), into native.log once per change of text or source
KBDLOG=
kbdfill() {
    case "$1" in
        4) carnow; _kf="our car name '$CARNOW' ($CARNOWSRC; at most its first 20 characters)" ;;
        5) _kf="VW's own text (VW opened its keyboard: stock)" ;;
        *) return 0 ;;
    esac
    [ "$KBDLOG" != "$_kf" ] || return 0
    KBDLOG=$_kf; echo "up=$(upt) name out: keyboard prefill: $_kf" >> $T/native.log 2>/dev/null
}
# the link inert or hung in a start hmiprep judged good = our buttons drawn but
# dead, our text slots empty, and nothing noticed it. Judged from the stats words linkstats reads anyway (nothing runs
# in hmi): 1 magic, 2 state, 3 ticks, 14 branches, 19 inert_why. Only after hmiprep's verdict GOOD for this boot (hmi
# alive and drawn 60 s after its start), only with hmi not stopped, never in standby (a look there drops
# the last one: both looks of a verdict come from one awake stretch), and only when two looks in a row (one main-loop
# round apart; only the 5 s minimum between them is enforced, a look sooner than that is skipped) say the same: B the
# link thread never started (state BOOT), G it never saw hmi's graphics (WAIT_GFX although hmiprep saw them), T its texts
# and buttons were never written (RUN with 0 switch writes: hmi's graphics lock does not nest), S it stopped (RUN, ticks
# unchanged; it ticks at least 4 times a second). No verdict for INERT: the link goes inert only for the
# nolink switch or for an older install's add-on screen (reasons 1, 2, 4), and each of those has a working screen. Then once per
# start: a clear line (log, native.log, summary) and
# /tmp/wcp-link-bad with the reason, which hmiprep's watcher counts as a bad start (hmiprep.diff): the next start(s)
# VW's hmi (native off until a WCPFULL with a different hmi.patch: hmi-bad). Nothing else: no restart, wireless and
# the cable untouched.
LWPREV=; LWDONE=; LWPT=0
linkwatch() {   # $1 = hmi's pid, then the stats words
    [ -z "$LWDONE" ] || return 0
    [ "${PSTATE:-}" != standby ] || { LWPREV=; return 0; }   # standby may freeze hmi without a T state
    upti
    [ -z "$LWPREV" ] || [ $((UPI - LWPT)) -ge 5 ] || return 0   # (the link waits for graphics with 1 s steps: no quick second look)
    _lp=$1; shift
    if [ $# -lt 19 ] || [ "$1" != 1263421772 ]; then LWPREV=; return 0; fi   # not readable (no stats, a peek error): never judged
    _lst=$2; _ltk=$3; _lbr=${14}; _liw=${19}
    $B grep -q "^$ID8 .*verdict GOOD" $UI/hmi-history 2>/dev/null || { LWPREV=; return 0; }
    _lhs=; { read -r _x _x _lhs _x < ${R}/proc/$_lp/stat; } 2>/dev/null
    [ "$_lhs" != T ] || { LWPREV=; return 0; }
    _lc=-
    case "$_lst" in
        0) _lc=B ;;
        2) _lc=G ;;
        3) if [ "$_lbr" = 0 ]; then _lc=T
           else case "$LWPREV" in "$_lp $_ltk "*) _lc=S ;; esac; fi ;;
    esac
    _lpv=$LWPREV; LWPREV="$_lp $_ltk $_lc"; LWPT=$UPI
    [ "$_lc" != - ] || return 0
    [ "$_lc" = S ] || case "$_lpv" in "$_lp "*" $_lc") ;; *) return 0 ;; esac   # (S compares two looks already)
    case "$_lc" in
        B) _lw="its thread never started" ;;
        G) _lw="it never saw hmi's graphics (hmiprep did)" ;;
        T) _lw="its texts and buttons were never written (hmi's graphics lock does not nest)" ;;
        S) _lw="it stopped (ticks $_ltk at two looks in a row)" ;;
    esac
    LWDONE=1
    if echo "$_lc $_lw" > ${R}/tmp/wcp-link-bad 2>/dev/null; then
        _lm="native screen: the link in hmi is NOT working in this start: $_lw; our buttons are drawn but do nothing. hmiprep counts this start as bad: native off now; the next start runs VW's hmi rebuilt in RAM (VW's own screen, no buttons of ours) and puts VW's file back onto the flash (native off until a WCPFULL with a different hmi.patch). No restart; wireless is not touched"
    else _lm="native screen: the link in hmi is NOT working in this start: $_lw; /tmp/wcp-link-bad could not be written (hmiprep keeps its good verdict)"; fi
    say "== $(upt) $_lm"; echo "up=$(upt) $_lm" >> $T/native.log 2>/dev/null; plog "$_lm"
}
irqsnap() {
    [ $IRQN -lt 150 ] || return 0
    if [ -e ${R}/tmp/wcp/wireless-session ]; then IRQS=$((IRQS + 1)); else IRQS=0; fi
    [ $IRQN = 0 ] || [ $IRQS = 1 ] || { [ $IRQS -gt 1 ] && [ $((IRQS % 2)) = 1 ]; } || return 0
    [ -r ${R}/proc/interrupts ] || return 0
    IRQN=$((IRQN + 1))
    { echo "== up=$(upt) $([ -e ${R}/tmp/wcp/wireless-session ] && echo "wireless session" || echo "no session")"; cat ${R}/proc/interrupts; } >> $T/irq.log 2>/dev/null
}
CL=$C
CPSKIP=; LDCP=
# (else Wireless › Turn on can act 6.3 s late, behind a 3.8 s card copy, as seen on the car) a request from the screen waiting:
# the copy stops between two logs (CPCUT; each log's copied size is kept, so the next copy goes on where this one
# stopped) and the request is taken at once; the rest 5 s later (the main loop's copy, NEXTC)
CPCUT=; CPFORCE=
# the dongle checked before and between card-copy steps: a copy of several seconds held up the 1 s dongle check
# (seen on the car: 3780 ms, 7160 ms, the session-end copy right after the dongle was pulled). Gone or
# changed (wlan0/hci0 not as the programs were started for; the same sysfs test as the replug check, which also is what
# makes wcpd log "no Wi-Fi dongle: wlan0 is gone") = sys-state at once (adapter from the USB scan, Bluetooth and Wi-Fi
# off: no "Connecting" on either screen) and the copy cut short; the replug check stops wcpd right after.
# Built-ins and two short reads only; never waits.
DGONE=
dearly() {
    [ -n "$DUP" ] || return 1
    dnow
    [ "$DNOW" != "$DHAVE" ] || return 1
    [ -n "$DGONE" ] || { DGONE=1; say "== $(upt) dongle gone or changed (wlan0 $_da, hci0 $_db; was ${DHAVE%%:*}): the screen told at once, the replug check stops wcpd next"; SYSL=; syswrite; }
    return 0
}
# 0 = the standby watcher says awake while this script still counts standby (a wake just came)
pwoke() { [ "${PSTATE:-}" = standby ] && [ -f $T/power ] || return 1; _pk=; while IFS='=' read _pk _pv; do [ "$_pk" = state ] && [ "$_pv" = awake ] && return 0; done < $T/power; return 1; }
cprq() {
    if [ -z "$CPFORCE" ] && pwoke; then
        CPCUT=1; say "== $(upt) card copy cut short: the radio is awake again (the rest with the next copy)"; trimlogs
        return 0
    fi
    if [ -z "$CPFORCE" ] && dearly; then
        CPCUT=1; say "== $(upt) card copy cut short: the dongle went (the rest with the next copy)"; trimlogs
        return 0
    fi
    [ -n "${UIH:-}" ] && [ -z "$CPFORCE" ] && { [ -f $RQ ] || [ -f $RQS ]; } || return 1   # (request-set too)
    CPCUT=1; say "== $(upt) card copy cut short: a request from the screen first (the rest with the next copy, in 5 s)"; trimlogs
    NEXTC=$(( $(uptint) + 5 ))   # (whoever called the copy: the main loop's 60 s copy comes this soon)
    return 0
}
# the RAM disk's logs (inode, size) in _szl, from one "ls -lni", its lines split with built-ins (a
# here-document with a variable would start a process of its own); cpsz NAME: its size into _n and inode into _ci
# (empty: not listed)
cplist() {
    _szl=; _cl=$($B ls -lni $T 2>/dev/null)
    while [ -n "$_cl" ]; do
        _x=${_cl%%"$WNL"*}; case "$_cl" in *"$WNL"*) _cl=${_cl#*"$WNL"} ;; *) _cl= ;; esac
        cplf $_x
    done
}
cplf() {   # (the name is the last field, as uilf)
    for _lf; do :; done
    case "$_lf" in *.log|*.log.1) ;; *) return 0 ;; esac
    case "$1$6" in *[!0-9]*|'') return 0 ;; esac
    _szl="$_szl /$_lf=$1:$6"
}
cpsz() { _n=; _ci=; case "$_szl " in *" /$1="*) _ci=${_szl#*" /$1="}; _ci=${_ci%% *}; _n=${_ci#*:}; _ci=${_ci%%:*} ;; esac; }
copylogs() { # $1 = all (whole copies) or force (also during a session: the car is switching off)
    # the time the last copy took (below), into the log before this copy: the card's copy then equals the log in RAM
    cpflush
    # no card writes at all while a wireless session runs (hitches lined up with
    # the copies on the car): the logs stay in RAM (cut and compressed, trimlogs); copied once it ends (sesstick), and in standby
    if [ -e $T/wireless-session ] && [ "${PSTATE:-}" != standby ] && [ "${1:-}" != force ]; then
        [ -n "$CPSKIP" ] || { CPSKIP=1; say "== $(upt) wireless session running: no card copies until it ends (the logs stay in RAM)"; }
        trimlogs; return 0
    fi
    CPSKIP=; CPCUT=; CPFORCE=; [ "${1:-}" = force ] && CPFORCE=1   # (the car switching off: the whole copy, never cut)
    cprq && return 0   # (the dongle first, before any card write; a request from the screen too)
    # normal mode: onto whichever SD card is in (nmcard sets CL), none = the logs stay in RAM (trimmed)
    nmcard || { trimlogs; return 0; }
    tk; _c0=$TK
    CPK=$((CPK + 1)); _all=$1; [ "$_all" = force ] && _all=; [ $((CPK % 5)) = 0 ] && _all=all; [ -n "$CPAPP" ] || _all=all
    # (normal mode, and any log cut in RAM: only new bytes, so the card keeps what RAM no longer holds; whole
    # only for a new card folder)
    [ -n "$CPAPP" ] && _all=
    # every log's size (and inode) from one listing, not one wc per log (up to 19 process starts per copy); a log
    # missing from it is counted with wc
    _szl=; [ -n "$CPAPP" ] && cplist
    for p in $CPLIST; do
        _f="$T/${p#*:}.log"; _d="$CL/wcp-${p%%:*}.txt"
        [ -f "$_f" ] || continue
        cprq && return 0
        _n=; [ -n "$CPAPP" ] && { cpsz "${p#*:}.log"; [ -n "$_n" ] || { _n=$($B wc -c < "$_f" 2>/dev/null) && _n=${_n##* }; }; }
        eval "_o=\${CPSZ_${p#*:}:-}"
        if [ -z "$_all" ] && [ -n "$_o" ] && [ -n "$_n" ] && [ -f "$_d" ] && [ "$_n" -ge "$_o" ] 2>/dev/null; then
            # (exactly the counted bytes; lines written during the copy come with the next one, not twice)
            [ "$_n" = "$_o" ] || $NI $B tail -c +$((_o + 1)) "$_f" 2>/dev/null | $B head -c $((_n - _o)) >> "$_d" 2>/dev/null
        else
            # (a whole copy counted right before it: the listing is older by the copies before it)
            [ -n "$CPAPP" ] && [ -n "$_ci" ] && { _n=$($B wc -c < "$_f" 2>/dev/null) && _n=${_n##* }; }
            $NI cat "$_f" > "$_d" 2>/dev/null
        fi
        eval "CPSZ_${p#*:}=$_n"
    done
    cprq && return 0
    # the rotated VMF log (1 MiB) only once per rotation and card folder, not every 30 s
    if [ -f $T/vmf.log.1 ]; then
        _ci=; [ -n "$_szl" ] && cpsz vmf.log.1; [ -n "$_ci" ] || _ci=$(inode $T/vmf.log.1)   # (from the listing)
        _v="$CL:$_ci"
        [ "$_v" = "$VMF1" ] && [ -f "$CL/wcp-vmf.txt.1" ] || { cat $T/vmf.log.1 > "$CL/wcp-vmf.txt.1" 2>/dev/null && VMF1=$_v; }
    fi
    # the older parts cut from the logs (compressed in RAM) that the card does not have yet: wcp-<log>.<n>.txt.gz
    for _g in $T/old/*.due; do
        [ -f "$_g" ] || continue
        cprq && return 0
        _gb=${_g%.due}; _gb=${_gb##*/}
        $NI cat "${_g%.due}.log.gz" > "$CL/wcp-${_gb#*-}.${_gb%%-*}.txt.gz" 2>/dev/null && rm -f "$_g"
    done
    # the previous drive's logs kept on the radio (lastdrive): once per card folder, when they are not this start's
    cprq && return 0   # a waiting request first; LDCP is set only past this point
    if [ "$LDCP" != "$CL" ] && [ -f $P2/lastdrive/info.txt ]; then
        LDCP=$CL; _li=; { read -r _x _li < $P2/lastdrive/info.txt; } 2>/dev/null
        if [ "$_li" != "$ID8" ]; then
            for _g in $P2/lastdrive/*; do [ -f "$_g" ] && $NI cat "$_g" > "$CL/prev-${_g##*/}" 2>/dev/null; done
            say "== $(upt) the previous drive's logs (kept on the radio, start $_li) copied to the card as prev-*"
        fi
    fi
    cat $C/wcp-status.txt > "$CL/wcp-status.txt" 2>/dev/null
    trimlogs
    # /pss2/wcpui and the native screen's history at every copy, not only at the folder's start
    uifiles > "$CL/radio-phones.txt" 2>/dev/null
    # no system-wide sync for a card mounted with "sync" (the radio's own mount): its writes are on it already
    csync "$CL"
    # how long the copy took (the card is mounted with "sync": each copy is a burst of card writes; lined up
    # with any audio stutter); logged at the next copy
    tk; _c1=$TK
    case "$_c0$_c1" in *[!0-9]*|'') ;; *) CPN="(card copy at up=${_c0%??}: $(( (_c1 - _c0) * 10 )) ms)" ;; esac
}
# ---- normal mode's logs (any card in = everything, continuously). Our logs stay in RAM, each
# at most 512 KiB (then its last 128 KiB kept: trimlogs, right after a copy, so the card has the rest); copied every
# 30 s, only their new bytes, to wcp-logs/NNN/ on the first SD card in /proc/mounts (one folder per start and per
# card: a card put in later gets what RAM still holds first). All folders together at most 50 MiB (WNMCAP KiB): the
# oldest goes first; a folder of this start that grows past the cap is closed and a new one begun. A card that
# cannot be written (locked) gets nothing. Card out = logs in RAM only.
NCARD=      # the mount point being written (or tried)
NCARDOPTS=
NCHK=0
nmcard() {
    _cd=; _co=
    while read _dv _mp _t _o _r; do case "$_dv" in /dev/mmcblk*) [ -n "$_cd" ] || { _cd=$_mp; _co=$_o; } ;; esac; done < ${R}/proc/mounts
    if [ -z "$_cd" ]; then
        [ -z "$NCARD" ] || say "== $(upt) card $NCARD gone: logs in RAM only"
        NCARD=; CL=; return 1
    fi
    if [ "$_cd" != "$NCARD" ]; then
        NCARD=$_cd; NCARDOPTS=$_co; CL=; NCHK=0
        case ",$_co," in *,rw,*) ;; *) mount -o remount,rw "$_cd" 2>/dev/null ;; esac
        nmfolder || { say "== $(upt) card $_cd: cannot write there (locked?): no logs on it"; return 1; }
        rescuecardfiles "$NCARD" "$NCARDOPTS"  # wcp-rescue: VW's updater at the next start
        hmicardfiles "$NCARD" "$NCARDOPTS"     # wcp-nativeui-off / wcp-stockhmi (VW's hmi back from the next start)
        namecardfiles "$NCARD" "$NCARDOPTS"    # wcp-oldname / wcp-oldname-off
        btlcardfiles "$NCARD" "$NCARDOPTS"     # wcp-btloopfix / wcp-btloopfix-off
        linkcardfiles "$NCARD" "$NCARDOPTS"    # wcp-pagehook / wcp-vwkbd (+ -off)
        spcardfiles "$NCARD" "$NCARDOPTS"      # wcp-settingspage / -off, wcp-resetsettings
        cncardfile "$NCARD" "$NCARDOPTS"       # wcp-carname.txt
        # the card switches (wcp-off; the settings files mirrored for the next start): last, as in the watcher
        # (one-shot words already renamed .done above do not make the card a settings card on one path only)
        nmcardfiles "$_cd" "$_co"
        hmistat "${R}$NCARD"
        btlstat "${R}$NCARD"
    fi
    [ -n "$CL" ] || return 1
    # the cap, every 20th copy (about 10 minutes)
    NCHK=$((NCHK + 1)); [ $((NCHK % ${WNMCAPN:-20})) = 0 ] && nmcap
    return 0
}
nmfolder() { # a new wcp-logs/NNN on the card NCARD: CL
    _w=${R}$NCARD/wcp-logs
    mkdir -p "$_w" 2>/dev/null || return 1
    _max=0; for _d in "$_w"/[0-9][0-9][0-9]; do [ -d "$_d" ] || continue; _x=${_d##*/}; _x=$((1${_x} - 1000)); [ $_x -gt $_max ] && _max=$_x; done
    _new=$((_max + 1)); [ $_new -le 999 ] || _new=1
    _nd=$(printf '%03d' $_new); rm -rf "$_w/$_nd"
    mkdir "$_w/$_nd" 2>/dev/null || return 1
    CL=$_w/$_nd
    # the radio's own short log (/pss2/wcp/log) goes along
    for _f in $NML/*.txt; do [ -f "$_f" ] && cat "$_f" > "$CL/radio-${_f##*/}" 2>/dev/null; done
    # and /pss2/wcpui with the native screen's history: radio-phones.txt
    uifiles > "$CL/radio-phones.txt" 2>/dev/null
    say "== $(upt) card $NCARD: logs go to wcp-logs/$_nd"
    sync
}
nmcap() {
    _w=${R}$NCARD/wcp-logs
    _k=$($B du -sk "$_w" 2>/dev/null); _k=${_k%%[!0-9]*}
    case "$_k" in ''|*[!0-9]*) return 0 ;; esac
    [ "$_k" -gt ${WNMCAP:-51200} ] || return 0
    # the oldest other folder (lowest number, not ours), else (only ours) a new folder for this start
    _old=
    for _d in "$_w"/[0-9][0-9][0-9]; do [ -d "$_d" ] && [ "$_d" != "$CL" ] && { _old=$_d; break; }; done
    if [ -n "$_old" ]; then
        rm -rf "$_old"; say "== $(upt) card logs over $((${WNMCAP:-51200} / 1024)) MiB: the oldest folder ${_old##*/} deleted"
    else
        nmfolder && say "  (the folder of this start passed the cap: a new one begun)"
    fi
    sync
}
# the logs in RAM: translate and wcpd at most 4 MiB (then the last 1 MiB kept), the others 1 MiB (256 KiB kept).
# The part cut off goes compressed (wcpd --gzip, nice 19, in this script's own
# process, never the audio path) into $T/old (NNNNN-<log>.log.gz; the log page shows them, the card gets those it did
# not have, .due). $T/old at most 6 MiB and all our logs together about 16 MiB: the oldest parts go first.
# $1 = KiB kept, $2 = the size that starts a cut (both: every log; the low-space trim: 32 0, no compressing then).
# The card copy carries on from the cut (CPSZ_*).
OLDSEQ=0; TRIMMED=
# an "ls -ln" line's size and name. The name is the LAST field: our busybox prints no date columns
# ("perms links uid gid size name"), so field 9 is never a name on the radio
tlf() { _n=$5; for _b; do :; done; }
trimlogs() {
    _sum=0; _gzd=
    # (one ls for every size: each process start costs; not one wc per log and copy)
    # (its lines taken from the variable with built-ins: a here-document with it would start a process of its own)
    _tl=$($B ls -ln $T 2>/dev/null)
    while [ -n "$_tl" ]; do
        _x=${_tl%%"$WNL"*}; case "$_tl" in *"$WNL"*) _tl=${_tl#*"$WNL"} ;; *) _tl= ;; esac
        tlf $_x
        case "$_b" in *.log) ;; *) continue ;; esac
        _f=$T/$_b
        [ -f "$_f" ] || continue
        case "$_f" in */vmf.log|*/wcpui.log) continue ;; esac   # (wcpui.log: an older install's screen add-on log, never ours to cut)
        case "$_n" in ''|*[!0-9]*) continue ;; esac
        _b=${_b%.log}
        case "$_b" in translate|wcpd) _cap=4194304; _kp=1024 ;; *) _cap=1048576; _kp=256 ;; esac
        _cap=${2:-${WNMTRIM:-$_cap}}; _kp=${1:-${WNMKEEP:-$_kp}}
        if [ "$_n" -le $_cap ] || [ "$_n" -le $((_kp * 1024)) ]; then _sum=$((_sum + _n)); continue; fi
        TRIMMED=1
        _n0=$_n; _cp=
        for p in $CPLIST; do [ "${p#*:}" = "$_b" ] && eval "_cp=\${CPSZ_${p#*:}:-}"; done
        _cut=$((_n0 - _kp * 1024))
        if [ "$_cap" != 0 ] && [ -x $X/wcpd ] && mkdir -p $T/old 2>/dev/null; then
            OLDSEQ=$((OLDSEQ + 1)); _gz=$T/old/$(printf '%05d' $OLDSEQ)-$_b
            if $B head -c $_cut "$_f" 2>/dev/null | $NI $X/wcpd --gzip > $_gz.log.gz 2>/dev/null; then
                _gzd=1
                case "$_cp" in ''|*[!0-9]*) : > $_gz.due ;; *) [ "$_cp" -lt "$_cut" ] && : > $_gz.due ;; esac
            else
                rm -f $_gz.log.gz
            fi
        fi
        $B tail -c $((_kp * 1024)) "$_f" > $T/trim.tmp 2>/dev/null && cat $T/trim.tmp > "$_f"
        rm -f $T/trim.tmp
        _n=$($B wc -c < "$_f" 2>/dev/null); _n=${_n##* }
        case "$_n" in ''|*[!0-9]*) _n=0 ;; esac
        _sum=$((_sum + _n))
        # what was written after the last copy stays due for the next one (never skipped)
        _k=$_n; case "$_cp" in ''|*[!0-9]*) ;; *) [ "$_cp" -lt "$_n0" ] && _k=$((_n - (_n0 - _cp))); [ $_k -ge 0 ] || _k=0 ;; esac
        for p in $CPLIST; do [ "${p#*:}" = "$_b" ] && eval "CPSZ_${p#*:}=$_k"; done
        [ "$_b" = wcpd ] && BTD0=$($B grep -c "discoverable as" $T/wcpd.log 2>/dev/null)
    done
    [ -n "$_gzd" ] || return 0
    _om=$((${WOLDMAX:-16384} - _sum / 1024)); [ $_om -le 6144 ] || _om=6144; [ $_om -ge 512 ] || _om=512
    while :; do
        _ok=$($B du -sk $T/old 2>/dev/null); _ok=${_ok%%[!0-9]*}
        case "$_ok" in ''|*[!0-9]*) break ;; esac
        [ "$_ok" -gt $_om ] || break
        set -- $T/old/*.log.gz; [ -f "$1" ] || break
        rm -f "$1" "${1%.log.gz}.due"
    done
}
# the last drive's logs, kept on the radio: at standby, once the wireless session is over (or there was none),
# once per standby. The ends of our logs, compressed (most useful first), at most 1 MiB in all, made in RAM first; then
# /pss2/wcp/lastdrive is replaced, only if at least 3 MiB of /pss2 (the radio's settings flash) stay free. The log page
# shows them as "previous drive"; a card gets them (prev-*) in the next start.
LDDONE=
lastdrive() {
    [ -z "$LDDONE" ] && [ -x $X/wcpd ] && [ -d $P2 ] || return 0
    LDDONE=1
    _ld=$T/ld.new; rm -rf $_ld; mkdir -p $_ld 2>/dev/null || return 0
    { echo "id $ID8"; echo "build $(mark)"; echo "written up=$(upt), standby, normal mode"; } > $_ld/info.txt
    _sum=0; _lst=
    for _e in translate:1536 wcpd:1024 result:512 vmf:512 hostapd:256 screen:256 cpu:256 bt:128 load:256 power:64 devplugin:128 udhcpd:32 irq:64 wcpbind:32 boot:16; do
        _lf=$T/${_e%%:*}.log; [ -s $_lf ] || continue
        _gz=$_ld/${_e%%:*}.log.gz
        $B tail -c $((${_e#*:} * 1024)) $_lf 2>/dev/null | $NI $X/wcpd --gzip > $_gz 2>/dev/null || { rm -f $_gz; continue; }
        _z=$($B wc -c < $_gz 2>/dev/null); _z=${_z##* }
        case "$_z" in ''|*[!0-9]*) rm -f $_gz; continue ;; esac
        if [ $((_sum + _z)) -gt ${WLDMAX:-1048576} ]; then rm -f $_gz; continue; fi
        _sum=$((_sum + _z)); _lst="$_lst ${_e%%:*}"
    done
    _av=$($B df -k ${R}/pss2 2>/dev/null | { read _h; read _fs _to _us _a _r; echo "${_a:-0}"; })
    _od=0; [ -d $P2/lastdrive ] && { _od=$($B du -sk $P2/lastdrive 2>/dev/null); _od=${_od%%[!0-9]*}; }
    _nw=$($B du -sk $_ld 2>/dev/null); _nw=${_nw%%[!0-9]*}
    case "$_av:$_od:$_nw" in *[!0-9:]*|:*|*::*|*:) say "== $(upt) last drive's logs: /pss2 space not readable: not kept"; rm -rf $_ld; return 0 ;; esac
    if [ $((_av + _od - _nw)) -ge ${WLDFREE:-3072} ]; then
        rm -rf $P2/lastdrive; mkdir $P2/lastdrive 2>/dev/null && cp $_ld/* $P2/lastdrive/ 2>/dev/null; sync
        say "== $(upt) last drive's logs kept on the radio (/pss2/wcp/lastdrive, $_nw KiB:$_lst); /pss2 had $_av KiB free"
        plog "last drive's logs kept ($_nw KiB)"
    else
        say "== $(upt) last drive's logs NOT kept: /pss2 would have less than ${WLDFREE:-3072} KiB free ($_av KiB free, $_nw KiB needed)"
    fi
    rm -rf $_ld
}
# a crash snapshot on the radio's flash (/pss2/wcp/log/crash-1.txt newest, 3 kept, about 28 KiB each): $1 = why
snap() {
    mkdir -p $NML 2>/dev/null || return 0
    rm -f $NML/crash-3.txt; [ -f $NML/crash-2.txt ] && mv $NML/crash-2.txt $NML/crash-3.txt
    [ -f $NML/crash-1.txt ] && mv $NML/crash-1.txt $NML/crash-2.txt
    {
        echo "== $ID8 up=$(upt) $1 ($(mark))"
        echo "== wcpd (last 16 KiB)"; $B tail -c 16384 $T/wcpd.log 2>/dev/null
        echo "== translator (last 8 KiB)"; $B tail -c 8192 $T/translate.log 2>/dev/null
        echo "== Wi-Fi (last 4 KiB)"; $B tail -c 4096 $T/hostapd.log 2>/dev/null
    } > $NML/crash-1.txt 2>/dev/null
    sync
    plog "$1 (snapshot in /pss2/wcp/log/crash-1.txt)"
}
# every thread of the radio's programs that may matter for cable CarPlay audio (seen on the car: cuts every ~10 s with a
# card in; bt alternates ~24 % / ~0 % per 10 s in the load log), read with built-ins from /proc: pid, tid, state,
# scheduling policy (0 normal, 1 FIFO, 2 RR: real time), real-time priority, nice, priority, CPU ticks (10 ms) used
# so far, name. Two tables (the main loop's start and the test's end): the difference shows which thread used the CPU.
threads() {
    _lb=$1
    {
        echo "== $_lb, uptime $(cat ${R}/proc/uptime)"
        echo "pid tid state policy rt_prio nice prio utime stime name"
        for _f in ${R}/proc/[0-9]*/stat; do
            _l=; { read -r _l < $_f; } 2>/dev/null
            _c=${_l#*(}; _c=${_c%)*}
            case "$_c" in bt|media|devicemanager|race_daemon|carplayd|carplay_App|hmi|iap2d|mfid) ;; *) continue ;; esac
            _p=${_f%/stat}; _p=${_p##*/}
            for _t in ${R}/proc/$_p/task/[0-9]*/stat; do
                _x=; { read -r _x < $_t; } 2>/dev/null; [ -n "$_x" ] || continue
                _n=${_x#*(}; _n=${_n%)*}; _i=${_t%/stat}; _i=${_i##*/}
                set -- ${_x##*) }
                # from field 3 (state) on: utime 14, stime 15, priority 18, nice 19, rt_priority 40, policy 41
                echo "$_p $_i $1 ${39:-?} ${38:-?} ${17:-?} ${16:-?} ${12:-?} ${13:-?} $_n"
            done
        done
    } >> $T/threads.log 2>/dev/null
}
uptint() { _u=$(upt); _u=${_u%%.*}; case "$_u" in ''|*[!0-9]*) echo 0 ;; *) echo "$_u" ;; esac; }
# the same into UPI, without a subshell; dfree: the free KiB of $1's file system (df's 4th field of its 2nd line,
# as "df | { read; read ... }" gave it) into FREE, with one process
upti() { _u=; read _u _r < ${R}/proc/uptime; _u=${_u%%.*}; case "$_u" in ''|*[!0-9]*) UPI=0 ;; *) UPI=$_u ;; esac; }
dfree() { FREE=; _df=$($B df -k $1 2>/dev/null); case "$_df" in *"$WNL"*) _df=${_df#*"$WNL"} ;; *) _df= ;; esac; _df=${_df%%"$WNL"*}; set -- $_df; FREE=${4:-0}; }
h0 functions
TB0=${U%%.*}; case "$TB0" in ''|*[!0-9]*) TB0=$(uptint) ;; esac
NOW=$(uptint); [ $((NOW - TB0)) -le 120 ] || TB0=$NOW
# normal mode: no end (about 3 years of uptime); only wcp-off or the screen's Turn off ends it
ENDT=$((TB0 + 100000000))
# this script's own log of the test: in RAM, on the card as wcp-result.txt (copylogs)
L=$T/result.log
SYNC=
: > "$L"
rm -f $T/vmf.log $T/vmf.log.1
# where the start's first seconds went (the watcher's stamps; this handler's own start: HSTART)
[ -z "$WTS" ] || say "== start stamps: $WTS; handler started up=$HSTART; test started up=$(upt)"
h0 teststart; h0cpu teststart; say "== H0 preamble stamps:$H0S; CPU ticks (all/idle):$H0C"
say "== WCPFULL normal mode, plug-in in place: $BOUND"
say "== $LOWMSG"
SDNICE="the handler's start (at up=$(upt))"   # (the pass itself after the first frame, startdiag)
# does this shell's read of a /proc command line stop at the first NUL? (ownlive; see the freeze there.) One line
# per start, also on the radio's flash, so the next drive settles it even without a card
_rc=; { IFS= read -r _rc < /proc/$$/cmdline; } 2>/dev/null
case "$_rc" in *run.sh*) SHRD="keeps the whole command line" ;; *) SHRD="stops at the first NUL (got '$_rc')" ;; esac
say "== shell read of a /proc cmdline: $SHRD"
plog "shell read of a /proc cmdline: $SHRD"
say "== $RDMSG"
h0s "before setmat"
setmat   # the settings page's stored values (normal mode, page on): into $C before the settings files are read
# ---- our programs (docs/developing.md "Flash budget"). The start-up programs are plain files on flash in fast/.
# Each goes into our RAM disk ($X, as a link) only once it has matched the install-time manifest, so $X never
# holds an unchecked file and every $X/... below runs a checked one. (Checking all 14 before anything
# else took 5.9 s of the start on the car.) Each is checked just before it is needed: the modules one by one as they are loaded
# (fx, in the foreground); the Bluetooth files, wcp-vmf and wcpd ("bt") and hostapd ("ap") in the background from the
# test's first second (fast_bg), waited for before wcpd and the access point start (fneed). One that does not match:
# logged, and nothing more of ours starts (startfail; the modules loaded until then stay loaded, as after a failed
# archive). The archive: wifi.tar.gz (gzip; only 8821cu.ko, unpacked in the background from the
# test's first second, so the driver does not wait for the rest). Its SHA-256 must be the one the manifest lists and
# the file in it must match the manifest inside it, else it is not used (no Wi-Fi driver); the rest runs. No SSH.
# (flash space) rtk-btfw, wcp-eject and wcp-racecalm are names of ONE program on flash, ui/hmiprep (wcp-multi,
# src/wcp-multi: it picks the tool by the name it runs under; hmiprep for any other name). fcheck checks ui/hmiprep
# against the manifest like a fast/ file and links it into $X under the tool's name ($X/rtk-btfw, $X/wcp-eject).
arch_start() { eval "_ap=\${ARP_$1:-}"; [ -n "$_ap" ] && return 0; arch_bg $1 & eval "ARP_$1=$!"; }
arch_note() { # the archive's ($1) result into the log, once
    eval "_ar=\${ARN_$1:-}"; [ -z "$_ar" ] || return 0
    _wo="no Wi-Fi driver (8821cu); Bluetooth and the rest run"
    if [ -f $T/$1.ok ]; then
        eval "ARN_$1=1"; say "== $(upt) $(archname $1) unpacked into RAM ($X) in the background: $(cat $T/$1.ok 2>/dev/null)"
    elif [ -f $T/$1.bad ]; then
        eval "ARN_$1=1"; say "== $(upt) $(archname $1) NOT unpacked: $(cat $T/$1.bad 2>/dev/null). Without it: $_wo"
    fi
}
arch_stop() { # $1 = wifi: its background unpacking (and its tar) killed; $2 = why, into $T/$1.bad unless it has a result
    eval "_ap=\${ARP_$1:-}"
    if [ -n "$_ap" ] && kill -0 $_ap 2>/dev/null; then
        _tp=; { read -r _tp < $T/$1.tarpid; } 2>/dev/null
        # only our own unpacking (a subshell of this script) and its unxz/gunzip/tar
        { ownpid "$_tp" unxz || ownpid "$_tp" gunzip || ownpid "$_tp" tar; } || _tp=
        _ak=$_ap; ownkid $_ak run.sh || _ak=
        [ -z "$_ak$_tp" ] || kill -9 $_ak $_tp 2>/dev/null; [ -z "$_ak" ] || wait $_ak 2>/dev/null
    fi
    [ -z "$_ap" ] || [ -f $T/$1.ok ] || [ -f $T/$1.bad ] || { rm -rf $T/xa-$1 $T/xa-$1.tar $T/$1.tmp $T/$1.tarpid; echo "$2" > $T/$1.bad; }
}
arch_wait() { # $1 = wifi, $2 = what needs it: started if not yet, waited for up to WARCH (60) s; 0 = its files are in $X
    arch_start $1
    if [ ! -f $T/$1.ok ] && [ ! -f $T/$1.bad ]; then
        tk; _w0=$TK; eval "_ap=\${ARP_$1:-}"
        bgwait "$_ap" $T/$1.tarpid
        arch_stop $1 "no result within ${WARCH:-60} s (unpacking stopped)"
        tk; say "  $(upt) waited for $(archname $1) ($2): $(( (TK - _w0) * 10 )) ms"
    fi
    arch_note $1
    [ -f $T/$1.ok ]
}
# what runs in the background stopped ($1 = why: the end, a stop at the start)
bg_stop() {
    arch_stop wifi "stopped ($1)"
    for _j in bt ap; do eval "_fp=\${FBP_$_j:-}"; [ -n "$_fp" ] && kill -0 $_fp 2>/dev/null && ownkid $_fp run.sh && { kill -9 $_fp 2>/dev/null; wait $_fp 2>/dev/null; }; done   # (ownkid)
}
# ---- the early dongle start's results in the handler (see emain above). EJ: this handler is the first of the
# start to reach its modules while the early start's folder is there (mkdir early/joined): only it uses the Wi-Fi up and
# the Bluetooth firmware of the early start; the module claims count for every handler (one insmod per module).
EJ=
# the early start ended (or stopped here after WEJOIN, 30 s), its log into ours
ejoin() {
    [ -d $TE ] && mkdir $TE/joined 2>/dev/null || return 0
    EJ=1; tk; _j0=$TK; _i=0
    while [ ! -f $TE/done ] && [ $_i -lt $(( ${WEJOIN:-30} * 5 )) ]; do
        [ $_i -lt 25 ] || [ -d $TE/run ] || break   # (never began within 5 s: not waited for longer)
        $B usleep 200000 2>/dev/null || sleep 1; _i=$((_i + 1))
    done
    [ -f $TE/done ] || estop
    tk; say "== $(upt) early dongle start: waited here $(( (TK - _j0) * 10 )) ms; its end: $(cat $TE/done 2>/dev/null)"
    [ -f $TE/log ] && while IFS= read -r _x; do say "   early: $_x"; done < $TE/log
    # the files it checked in full (SHA-256 = the manifest's): their record lines kept as if checked here (only the
    # handler writes /pss2/wcp/verified; without this the early start would hash them in full on every start)
    _en=0; for _v in $TE/vrec/*; do [ -f "$_v" ] || continue; mkdir -p $T/vrec 2>/dev/null; [ -f "$T/vrec/${_v##*/}" ] || { cp "$_v" "$T/vrec/${_v##*/}" 2>/dev/null && _en=$((_en + 1)); }; done
    [ $_en = 0 ] || say "   early: $_en file(s) it checked in full: their record lines kept"
    _ep=; { read -r _ep < $TE/params; } 2>/dev/null
    [ -z "$_ep" ] || [ "$_ep" = "$CC|$RXAGG" ] || say "   early: WARNING: its driver settings '$_ep' differ from this handler's '$CC|$RXAGG' (the driver keeps the early ones)"
}
# the early start still running after the wait: it and its children stopped (only if the pid is still a run.sh)
estop() {
    _ep=; { read -r _ep < $TE/pid; } 2>/dev/null
    if ownpid "$_ep" run.sh; then
        _ek=$(edesc $_ep)
        kill -9 $_ep $_ek 2>/dev/null
    fi
    # its archive's gunzip/tar (an orphan once its shell is gone), only if still ours
    _tp=; { read -r _tp < $TE/wifi.tarpid; } 2>/dev/null
    { ownpid "$_tp" gunzip || ownpid "$_tp" tar; } && kill -9 $_tp 2>/dev/null
    [ -f $TE/done ] || { echo "stopped by the handler after ${WEJOIN:-30} s (or it never began) up=$(upt)" > $TE/done.new && mv $TE/done.new $TE/done; }
}
# $1 = module: 0 = the early start has it (claimed before this handler): its result in _r (124 when none came in
# WEOWN (35) s: its insmod's own limit is 30 s),
# logged; 1 = this handler has it now (claimed here, or no early start this boot): today's lines
eown() {
    [ -d $TE ] || return 1
    # claimed here (h-<module>: by a handler, also by an earlier one in this boot): the handler's own lines, as without an early start
    mkdir $TE/c-$1 2>/dev/null && { : > $TE/h-$1; return 1; }
    [ -f $TE/h-$1 ] && return 1
    # the early start's claim: its result (it writes r-<module> before its end; ended without one = stopped in its insmod)
    _i=0; while [ ! -f $TE/r-$1 ] && [ ! -f $TE/done ] && [ $_i -lt $(( ${WEOWN:-35} * 5 )) ]; do $B usleep 200000 2>/dev/null || sleep 1; _i=$((_i + 1)); done
    _r=; _ru=; { read -r _r _ru < $TE/r-$1; } 2>/dev/null
    if [ -n "$_r" ]; then say "loading $1: done by the early start at up=$_ru: result $_r"
    elif [ -f $TE/done ]; then _r=124; say "loading $1: the early start was stopped during its insmod ($(cat $TE/done 2>/dev/null)): not loaded here (no more modules)"
    else _r=124; say "loading $1: claimed by the early start, but no result within ${WEOWN:-35} s: not loaded here (no more modules)"; fi
    return 0
}
# the dongle now the one the early start brought up (wlan0's interface number, hci0 there)
esame() {
    [ -e ${R}/sys/class/net/wlan0 ] && [ -e ${R}/sys/class/bluetooth/hci0 ] || return 1
    _ix=; { read _ix < ${R}/sys/class/net/wlan0/ifindex; } 2>/dev/null; _ed=; { read -r _ed < $TE/dongle; } 2>/dev/null
    [ -n "$_ed" ] && [ "yy:$_ix" = "$_ed" ]
}
# 0 = wlan0 was brought up early by the early start (this handler starts no early up of its own)
eupuse() {
    [ -n "$EJ" ] && [ -f $TE/earlyup.done ] && esame || return 1
    _er=; _eu=; read -r _er _eu < $TE/earlyup.done
    [ "$_er" = 0 ] || return 1
    say "== $(upt) wlan0 up early: done by the early start (exit $_er at up=$_eu)"
}
# 0 = the Bluetooth firmware was loaded by the early start (exit 0, the same dongle)
ebtuse() {
    [ -n "$EJ" ] && [ -f $TE/btfw ] && esame || return 1
    _er=; _eu=; read -r _er _eu < $TE/btfw
    [ "$_er" = 0 ] || return 1
    say "== $(upt) Bluetooth firmware: loaded by the early start at up=$_eu (exit 0)"
}
# 0 = the early start still unpacks (or has loaded) the Wi-Fi driver: prep starts no unpacking of its own
ewifi() { [ -d $TE ] && { [ -d $TE/c-8821cu ] || [ ! -f $TE/done ]; }; }
# $X made, the Wi-Fi driver's archive and the background checks started; status 1 = WHYX
prep() {
    [ -f $M/MANIFEST.sha256 ] || { WHYX="no $M/MANIFEST.sha256"; return 1; }
    NX=0; while read -r h f; do case "$f" in fast/*) NX=$((NX+1)) ;; esac; done < $M/MANIFEST.sha256
    mhash fast/wcpd; [ ${#_mh} = 64 ] || { WHYX="no fast/wcpd on flash (MANIFEST.sha256 lists $NX fast/ files)"; return 1; }
    rm -rf $X $T/xa-* $T/vrec; rm -f $T/wifi.ok $T/wifi.bad $T/fast-*
    mkdir $X || { WHYX="cannot make $X"; return 1; }
    vstat
    ewifi || arch_start wifi   # not while the early dongle start unpacks it (arch_wait starts it when needed)
    fast_start bt rtk-btfw rtl8821c_fw.bin rtl8821c_config.bin wcp-vmf wcpd
    fast_start ap hostapd
}
# the radio's Apple chip program (mfid): state, wait channel and CPU ticks of each thread ($1 = when). Seen on the
# car once: mfid stuck in D (waiting in the kernel) before our start, the radio's CarPlay 57 s late; unexplained.
MFP=
mfidnote() {
    _mw=$1
    [ -n "$MFP" ] && [ -d ${R}/proc/$MFP ] || { MFP=; for _d in ${R}/proc/[0-9]*; do _c=; { read -r _c < $_d/comm; } 2>/dev/null; [ "$_c" = mfid ] || continue; _s=; { read -r _s < $_d/stat; } 2>/dev/null; set -- ${_s##*) }; [ "$1" = Z ] && continue; MFP=${_d##*/}; break; done; }
    [ -n "$MFP" ] || { say "== $(upt) mfid ($_mw): not running"; return 0; }
    _ml=
    for _t in ${R}/proc/$MFP/task/[0-9]*; do
        _s=; { read -r _s < $_t/stat; } 2>/dev/null; [ -n "$_s" ] || continue
        _wc=; { read -r _wc < $_t/wchan; } 2>/dev/null
        set -- ${_s##*) }
        _ml="$_ml ${_t##*/}:${1:-?}:${_wc:-?}:$((${12:-0} + ${13:-0}))"
    done
    say "== $(upt) mfid ($_mw): pid $MFP, threads (tid:state:wait channel:CPU ticks):${_ml:- none}"
}
WHYX=
# normal mode: unpacked at nice 10, behind the radio's own start (measured: unpack 6.7 s under the start's load, 3.6 s idle)
UNI=   # (no lower priority for the unpacking: at nice 10 it took 17 s instead of 7 s while the radio boots)
MEM1=$(memfree)
say "== free RAM before unpacking: $MEM1 KiB (MemFree + Cached; at least $MINRAM needed)"
T0=$(ticks)
if [ "$MEM1" -lt $MINRAM ]; then
    say "== programs NOT unpacked: too little free RAM. Nothing of ours runs in this test (the radio and cable CarPlay are as always)."
    endnote "programs not unpacked"
    cpflush; say "== DONE"
    copylogs
    case ",$CARDOPTS," in *,ro,*) mount -o remount,ro "$CARD" 2>/dev/null ;; esac
    exit 0
elif prep; then
    T1=$(ticks)
    say "== free RAM after unpacking: $(memfree) KiB"
    say "== programs: $NX start-up files on flash (fast/), each checked against the manifest just before it is needed (by the stored record when it matches, $($B grep -c '' $VREC 2>/dev/null || echo 0) record lines in $VREC); wifi.tar.gz (the Wi-Fi driver) unpacks in the background (pid $ARP_wifi), the start-up programs are checked in the background (pids $FBP_bt, $FBP_ap); $(( (T1 - T0) * 10 )) ms; RAM disk: $($B df -k $T 2>/dev/null | { read _h; read _f _t u a _r; echo "${u:-?} KiB used, ${a:-?} KiB free"; })"
else
    say "== programs NOT unpacked: $WHYX. Nothing of ours runs in this test."
    bg_stop "not started"
    rm -rf $X
    endnote "programs not unpacked"
    cpflush; say "== DONE"
    copylogs
    case ",$CARDOPTS," in *,ro,*) mount -o remount,ro "$CARD" 2>/dev/null ;; esac
    exit 0
fi
h0s "prep done"
hist "test: started; mode translator, plug-in bound: $BOUND, card none; normal mode, dongle seen"
status "$ID8 up=$(upt): normal mode: dongle seen, starting wireless CarPlay (logs on any SD card: wcp-logs/NNN)"
say "version mark (System information): $(mark)"
say "test length: no end (normal mode), from uptime $TB0 s"
[ -n "$WHY" ] && say "$WHY"
h0s "status lines done"
mfidnote "test start"
h0s "mfid note done"
lastpower
h0s "lastpower done"
btw_start
h0s "btw started"
# a bt priority an earlier handler of this start left lowered (killed): back first
_bf=$(btfix) && say "== $(upt) the radio's Bluetooth was still lowered by an earlier run of this script: $_bf"
ssidset
if [ -n "$PASS" ]; then
    say "Wi-Fi $SSID password: $PASS ($PASSFROM)"
else
    say "no Wi-Fi password could be made (random source or tools missing): the access point is not started"
fi
# a start-up file that does not match its manifest line, found when it was about to be used: logged, nothing more
# of ours starts (what was started is stopped; the modules loaded until then stay loaded); the test ends here
startfail() {
    say "== start stopped: $WHYX. Nothing more of ours starts in this test (the modules loaded so far stay loaded; the radio and cable CarPlay are as always)."
    # the screen says so (the watcher keeps saying it after this script ends)
    START=failed; STARTWHY="A file of the wireless part did not check out; reflash the package."
    echo "$STARTWHY" > $T/start-failed 2>/dev/null; syswrite
    status "$ID8 up=$(upt): start stopped: $WHYX"
    [ -z "$BT" ] || stop_wcpd; stop_load; btw_stop; bg_stop "start stopped"   # (wcpd: only once started, after its check)
    rm -rf $X $T/xa-*
    endnote "start stopped"
    cpflush; say "== DONE"
    copylogs
    case ",$CARDOPTS," in *,ro,*) mount -o remount,ro "$CARD" 2>/dev/null ;; esac
    exit 0
}
# ---- load log (docs/install.md "Load log"): the radio's CPU, memory and busiest processes every 10 s, for
# the whole test, with or without the dongle (wcpd --load-log: reads /proc itself, no child processes; writes only
# to /tmp/wcp/load.log, which copylogs puts on the card as wcp-load.txt). Stopped with TERM at the end (summary).
# started once wcpd is checked (ll_start, before Bluetooth), not at the test's first second.
LOADLOG=
ll_start() {
    [ -z "$LOADLOG" ] || return 0
    rm -f $T/load.log
    $X/wcpd --load-log $T/load.log > /dev/null 2>&1 &
    LOADLOG=$!
    say "== load log started (pid $LOADLOG), every 10 s, on the card as wcp-load.txt"
}
stop_load() {
    [ -n "$LOADLOG" ] || return 0
    kill $LOADLOG 2>/dev/null
    n=0
    while kill -0 $LOADLOG 2>/dev/null && [ $n -lt 5 ]; do sleep 1; n=$((n+1)); done
    if kill -0 $LOADLOG 2>/dev/null; then
        kill -9 $LOADLOG 2>/dev/null; say "load log did not stop within 5 s: killed (no summary)"
    else
        say "load log stopped (summary at the end of wcp-load.txt)"
    fi
    wait $LOADLOG 2>/dev/null
    LOADLOG=
}
# wcpd's own small files (sockets, ui-state for the native screen, ap.env) have the fixed path /tmp/run/wcp: a link
# into our RAM disk, so they are not in the radio's /tmp either (a plain folder if the link cannot be made).
mkdir -p $T/run ${R}/tmp/run
# (a plain folder the watcher made before our RAM disk was there becomes the link)
[ -d ${R}/tmp/run/wcp ] && [ ! -L ${R}/tmp/run/wcp ] && rm -rf ${R}/tmp/run/wcp
[ -e ${R}/tmp/run/wcp ] || ln -s $T/run ${R}/tmp/run/wcp 2>/dev/null || mkdir -p ${R}/tmp/run/wcp
# normal mode: the card copies wait until Wi-Fi and Bluetooth are up (each ~0.4-0.8 s on the "sync" card)

# ---- slow diagnostics, run after start-up (they take ~7 s, too long before the dongle start): the radio's CarPlay
# libraries (checksums) and the space the updater's backup could need (read-only sizes of the system folders, for the
# flash budget, docs/developing.md "Flash budget"). Called once, at the test's end (after the main loop).
cpsoft() {
    say "== CarPlay software actually running"
    say "$($B ls -la ${R}/carplay ${R}/carplay/bin ${R}/carplay/libs 2>&1)"
    for p in $($B pidof carplayd carplay_App iap2d 2>/dev/null); do
        say "pid $p: $($B readlink ${R}/proc/$p/exe)"
        for f in $($B grep -oE '/[^ ]*(AirPlay|CarPlay)[^ ]*\.so' ${R}/proc/$p/maps 2>/dev/null | $B sort -u); do
            say "  $f $($B md5sum $f | $B cut -d' ' -f1) pair-verify:$($B grep -c pair-verify $f) HomeKit:$($B grep -c HomeKit $f)"
        done
        say "  plug-in mapped: $($B grep -c 'libCarPlayPlatformDevice\|wcpdev' ${R}/proc/$p/maps 2>/dev/null) $($B grep -o '/[^ ]*CarPlayPlatformDevice[^ ]*' ${R}/proc/$p/maps 2>/dev/null | $B sort -u)"
    done
    for f in ${R}/opt/lib/libAirPlay.so ${R}/carplay/libs/libAirPlay.so; do
        [ -f $f ] && say "$f $($B md5sum $f | $B cut -d' ' -f1) pair-verify:$($B grep -c pair-verify $f)"
    done
}
spacediag() {
    say "== $(upt) space for an update (read-only; KiB per folder, du -sk)"
    # (no busybox timeout here: its watcher process outlives a quick du by the whole limit; du on flash ends by itself)
    for _f in /opt /lib /usr/lib /usr /bin /sbin /etc /carplay /sysupdate /sysupdate/system /pss1 /pss2; do
        [ -e "${R}$_f" ] || continue
        _k=$($B du -sk "${R}$_f" 2>/dev/null); say "  ${_k%%[!0-9]*} KiB $_f"
    done
    say "$($B df -k / 2>&1)"
}
# the start's diagnostics (the bind's trace, versions, mounts, the plug-in's state, the native screen's start line, mfid)
# not in the start: once a wireless session has run 20 s, or 90 s into the test without one (counted in ticks,
# latetick), at the latest at the test's end
LATED=; LTK=0; LSK=0
# the start's own diagnostics, out of the start (else they run between the test's start and the
# Bluetooth firmware): our programs' nice, the USB list, the kernel log, the Wi-Fi driver's country; once, with latediag
startdiag() {
    say "== $(upt) the start's diagnostics (after the first frame, not in the start)"
    [ -z "$SDNICE" ] || say "  (the nice pass below was at $SDNICE, before the first frame)"
    nicelog "diagnostics after the start"
    say "== usb devices"; usb
    say "== kernel log, last 40 lines"; say "$($B timeout -s KILL 3 dmesg 2>/dev/null | $B tail -n 40)"
    wcountry "after loading the driver (logged later)"
}
latediag() { # $1 = why now
    [ -z "$LATED" ] || return 0
    LATED=1
    startdiag
    say "== $(upt) diagnostics ($1; after the start, not in it)"
    say "-- diag: run.sh (watcher) started at up=$U; boot id $(bid "$ID"); /opt/launch.sh: $(lines); root $(rootopt); free RAM $(memfree) KiB (MemFree + Cached); plug-in bound: $(bound); boot.log: $([ -f $T/boot.log ] && echo yes || echo no)"
    say "-- boot.sh trace (/tmp/wcp-boot.trace):"; if [ -f $TRF ]; then say "$(cat $TRF 2>/dev/null)"; else say "(no trace: boot.sh did not run in this boot)"; fi
    say "native screen's start line: $(uistate)"
    mfidnote "diagnostics"
    say "$(cat ${R}/proc/version)"
    say "$(cat ${R}/opt/stdplus.ini 2>/dev/null)"
    say "== space"; say "$($B df 2>&1)"; say "$(cat ${R}/proc/mounts)"
    say "== i2c"; say "$(ls -l ${R}/dev/i2c* 2>&1)"
    say "== plug-in"; say "$(cat $T/boot.log 2>&1)"; say "$($M/plugin/wcpbind status 2>&1)"
    say "network: $(ls ${R}/sys/class/net)"
}
latetick() { # $1 = seconds since the last call
    [ -z "$LATED" ] || return 0
    LTK=$((LTK + $1)); [ -e ${R}/tmp/wcp/wireless-session ] && LSK=$((LSK + $1))
    if [ $LSK -ge ${WLATES:-20} ]; then latediag "a wireless session has run ${WLATES:-20} s"
    elif [ $LTK -ge ${WLATET:-90} ]; then latediag "${WLATET:-90} s into the test"; fi
}
h0s "before the usb list"   # (the usb list itself after the first frame, startdiag)
# ---- the dongle's driver CD (docs/dongles.md): many RTL8821CU dongles first show up as a small CD
# (0bda:1a2b) and become Wi-Fi + Bluetooth only after it is ejected. Looked for here and then every 10 s during the
# test (the main loop below): at most 3 tries per device (its port and device number: a re-plugged CD gets 3 new
# ones), 12 in all. Only reads sysfs to find it; wcp-eject sends the eject to that one device.
CDLIST=   # "<port>#<devnum>=<tries>" per driver CD seen
CDALL=0
CDCAP=
CDHIT=
sdmounts() { _sm=; while read _dv _mp _r; do case "$_dv" in /dev/sd*) _sm="$_sm $_dv $_mp;" ;; esac; done < ${R}/proc/mounts; echo "${_sm:- none}"; }
cdscan() { # $1 = when
    for _d in ${R}/sys/bus/usb/devices/*; do
        [ -f "$_d/idProduct" ] || continue
        _v=; _p=; read _v < "$_d/idVendor"; read _p < "$_d/idProduct"
        [ "$_v:$_p" = 0bda:1a2b ] || continue
        _n=; [ -f "$_d/devnum" ] && read _n < "$_d/devnum"
        _key="${_d##*/}#${_n:-x}"; _t=0; _rest=
        for _e in $CDLIST; do if [ "${_e%=*}" = "$_key" ]; then _t=${_e##*=}; else _rest="$_rest $_e"; fi; done
        [ $_t -lt 3 ] || continue
        if [ $CDALL -ge 12 ]; then
            [ -n "$CDCAP" ] || say "== $(upt) driver CD ($1): ${_d##*/} still a CD, but 12 eject tries in this test already: no more"
            CDCAP=1; continue
        fi
        _t=$((_t+1)); CDALL=$((CDALL+1)); CDLIST="$_rest $_key=$_t"; CDHIT=1
        say "== $(upt) driver CD ($1): ${_d##*/} is 0bda:1a2b (device ${_n:-?}): eject, try $_t of 3"
        # wcp-eject: a name of ui/hmiprep, checked against the manifest and linked into $X
        fcheck wcp-eject || { say "  no eject: $WHYX"; continue; }
        _o=$($B timeout -s KILL 10 $X/wcp-eject "$_d" 2>&1); _rc=$?
        say "  eject exit $_rc $_o; USB disks mounted by the radio:$(sdmounts)"
    done
}
h0s "usb list done"
cdscan "test start"
h0s "cdscan done"
[ -n "$CDHIT" ] && sleep ${STEP:-10}
# ---- Wi-Fi country: the driver's own channel plan (8821cu's rtw_country_code parameter; the radio has no CRDA
# and our cfg80211 no built-in database, so a country set later through cfg80211 never reaches the driver), and the
# access point's country_code + 802.11d (the country element in its beacons). Default GB: a pick, the same as
# mofman's working car setup; GB and the EU countries share the driver's plan 0x26 (channel 36 allowed).
# wcp-country.txt on the card (first line, two letters) changes it.
CC=GB; CCWHY=default
[ -f "$C/wcp-country.txt" ] && ccread
h0s "country read"
say "== Wi-Fi country: $CC ($CCWHY)"
# wcp-ap.txt with the line "open" makes an OPEN access point (no password; only to see
# whether a phone can join at all; never the default).
# hostapd's own lines (interface states: COUNTRY_UPDATE, HT_SCAN, ENABLED) with its time stamps (-t: the clock's
# seconds, the clock at hostapd's start is logged with its uptime), so each step of the access point's start shows
HAPD=-t
# hostapd's wait for the kernel's channel list after setting the country. The radio has no CRDA, so the kernel
# never answers and the stock wait always runs its full 5 s (~5 of the ~8.5 s to the access point). Our hostapd
# takes WCP_COUNTRY_WAIT_MS; the dongle driver keeps its own channel rules, so what follows the wait is the same.
# wcp-country-wait.txt on the card (first line, 0-5000 ms) changes it; 5000 = the stock wait.
CWAIT=300; _w=; { IFS= read -r _w < "$C/wcp-country-wait.txt"; } 2>/dev/null; _w=${_w%"$(printf '\r')"}
case "$_w" in
    '') say "== Wi-Fi country wait: up to $CWAIT ms (wcp-country-wait.txt changes it, 5000 = as before)" ;;
    *[!0-9]*) say "== wcp-country-wait.txt: '$_w' is not a number of milliseconds (0-5000): up to $CWAIT ms" ;;
    *) while case "$_w" in 0?*) true ;; *) false ;; esac; do _w=${_w#0}; done   # leading zeros: not octal
       if [ ${#_w} -le 4 ] && [ "$_w" -le 5000 ]; then CWAIT=$_w; say "== Wi-Fi country wait: up to $CWAIT ms (wcp-country-wait.txt)"
       else say "== wcp-country-wait.txt: '$_w' is more than 5000 ms: up to $CWAIT ms"; fi ;;
esac
# wcp-ap.txt, one word per line: "narrow" = no 80 MHz try (5 GHz 20 MHz); "open" as above; "ch36", "ch40",
# "ch44", "ch48" = the first 5 GHz channel (44 is the default; the settings page writes its choice as one of
# these words); "keepawake" (below). The A/B words of earlier versions (nobatch, uapsd, beacon50, fastwake, nodongle,
# nouapsd, beacon100, nofastwake, dtim1, dongle, noearlyup, apparallel) are no longer read (one log line each): the
# access point is always the fastest one (beacon 25 TU, DTIM 1, U-APSD), with its fallbacks (a refused hostapd tries
# once more without them, an iPhone that never joins drops them), the driver's receive batching (driver patch 13) and
# wlan0 up early, apart from the Bluetooth firmware load.
# The first try is the CarPlay profile (APCP, as the commercial dongles: 20 MHz, no U-APSD, Apple's element with the
# name, maker and model, Interworking in the association answer); "wide" = 80 MHz first instead. An iPhone that never
# joins it turns it off until the next WCPFULL flash ($P2/ap-nocp).
APSEC=wpa2; APNARROW=; RXAGG=; APUAPSD=1; APBEACON=25; APDTIM=1; CH5=44; APCP=1
# (ON by default) keep-awake: in a wireless session wcpd sends the iPhone one
# small IPv6 packet (ICMPv6 echo) every 20 ms while its screen is quiet (none while video flows, none after 60 s of
# quiet), against a late first frame after a quiet spell; "nokeepawake" = off; "keepawake<ms>" (5-1000)
# another interval; "keepawakesilent" packets it does not answer (IPv6 next header 59); "keepawakevo" in the voice
# queue instead of the video one. Three values, so the word order does not matter; WCP_KEEPAWAKE in ap.env for wcpd.
KAMS=20; KASIL=; KAVO=; KAOFF=
# (ON by default) the WMM rules the iPhone follows for normal data, where its video goes: shorter backoff (CWmin 7,
# CWmax 63) and a 3 ms send window, so a frame goes out in one turn on the air; "nowmmvideo" = hostapd's defaults.
APWMM=1
APEARLY=1; APPAR=
if [ -f "$C/wcp-ap.txt" ]; then
    while IFS= read -r _a || [ -n "$_a" ]; do
        _a=${_a%"$(printf '\r')"}
        case "$_a" in
            '') ;;   # (the settings page appends its word after a newline)
            open) APSEC=open; say "== access point OPEN, no password (wcp-ap.txt): a diagnostic, Wi-Fi details for CarPlay will not match" ;;
            narrow) APNARROW="wcp-ap.txt"; say "== access point: no 80 MHz try (wcp-ap.txt narrow): 20 MHz only" ;;
            wide) APCP=; say "== access point: 80 MHz first, no CarPlay profile (wcp-ap.txt wide)" ;;
            nokeepawake) KAOFF=1; say "== keep-awake off (wcp-ap.txt nokeepawake)" ;;
            nowmmvideo) APWMM=; say "== access point: the standard WMM rules for normal data (wcp-ap.txt nowmmvideo)" ;;
            nobatch|uapsd|beacon50|fastwake|nodongle|nouapsd|beacon100|nofastwake|dtim1|dongle|noearlyup|apparallel) say "== wcp-ap.txt: \"$_a\" is no longer used: ignored" ;;
            ch44) CH5=44; say "== access point: 5 GHz channel 44 (wcp-ap.txt ch44: the default, nothing changed)" ;;
            ch36) CH5=36; say "== access point: 5 GHz channel 36 instead of 44, the same 80 MHz block (wcp-ap.txt ch36)" ;;
            ch40|ch48) CH5=${_a#ch}; say "== access point: 5 GHz channel $CH5 first, the same 80 MHz block (wcp-ap.txt $_a; never run on the car)" ;;
            keepawake) KAMS=${KAMS:-20}; say "== keep-awake: a small packet to the iPhone every ${KAMS} ms while its screen is quiet (wcp-ap.txt keepawake)" ;;
            keepawakesilent) KAMS=${KAMS:-20}; KASIL=:silent; say "== keep-awake with packets the iPhone does not answer (wcp-ap.txt keepawakesilent)" ;;
            keepawakevo) KAMS=${KAMS:-20}; KAVO=:vo; say "== keep-awake packets in the voice queue (wcp-ap.txt keepawakevo)" ;;
            keepawake[0-9]*) _k=${_a#keepawake}
                case "$_k" in
                    *[!0-9]*) say "== wcp-ap.txt: \"$_a\" is not known: ignored" ;;
                    *) if [ ${#_k} -le 4 ] && [ "$_k" -ge 5 ] && [ "$_k" -le 1000 ]; then KAMS=$_k; say "== keep-awake every $_k ms (wcp-ap.txt $_a)"
                       else say "== wcp-ap.txt: \"$_a\": keep-awake takes 5 to 1000 ms: ignored"; fi ;;
                esac ;;
            '') ;;
            *) say "== wcp-ap.txt: \"$_a\" is not known (only \"open\", \"narrow\", \"wide\", \"ch36\", \"ch40\", \"ch44\", \"ch48\", \"keepawake\", \"keepawake<ms>\", \"keepawakesilent\", \"keepawakevo\", \"nokeepawake\" or \"nowmmvideo\"): ignored" ;;
        esac
    done < "$C/wcp-ap.txt"
fi
[ -z "$KAOFF" ] || KAMS=
[ -z "$KAMS" ] || say "== keep-awake on: every $KAMS ms while the iPhone's screen is quiet (wcp-ap.txt nokeepawake turns it off)"
[ -z "$APWMM" ] || say "== access point: WMM for normal data: backoff 7-63 slots, 3 ms send window (wcp-ap.txt nowmmvideo turns it off)"
[ -z "$APCP" ] || [ ! -f $P2/ap-nocp ] || { APCP=; say "== access point: no CarPlay profile (an earlier start: the iPhone did not join it; a WCPFULL flash tries it again)"; }
# (wcp-noboost, wcp-nodeeplog, wcp-nobtnice, wcp-noquickack, wcp-nohitchlog, wcp-nobtspy, wcp-nonetwatch and
# wcp-noneigh are not read: carplayd's boost, the per-second CPU monitor, bt at nice 19, TCP quick ACK, the per-hitch log, the bt
# spy, the safety net and the neighbour entries always on, as they run on the car)
if [ -z "$APNARROW" ] && [ -f $P2/ap-narrow ]; then
    APNARROW="an earlier start"; say "== access point: no 80 MHz try (an earlier start fell back to 20 MHz: the iPhone did not join; a WCPFULL flash tries 80 MHz again)"
fi
NOWIFI=
# insmod with a time limit (30 s): out = its output, _r = its status (124: the limit; then no
# more modules, as the ones after it need it)
ins() { tlim 30 insmod "$@" > $T/insmod.out 2>&1; _r=$?; out=$(cat $T/insmod.out 2>/dev/null); rm -f $T/insmod.out; [ -z "$TLIMW" ] || out="$out ($TLIMW)"; }
# (flash space) without the four crypto modules arc4, hmac, sha256_generic and ccm: none of these
# modules imports a symbol of theirs
FCR=0; FCS=0   # the module line below counts the modules only (cdscan's wcp-eject check runs before it)
ejoin   # the early dongle start: its end waited for (at most 30 s), its log
h0s "modules"
for m in cfg80211 bluetooth rfcomm btusb 8821cu; do
    # a module the early start claimed: never loaded here (its result instead; 124 = no more modules, as below)
    if eown $m; then [ $_r != 124 ] || { say "  $(upt) $m: the early start's insmod hit its time limit or gave no result: no more modules"; break; }; continue; fi
    # the Wi-Fi driver is in its own archive (wifi.tar.gz, unpacked in the background from the test's
    # first second): without it Bluetooth still comes up, as when wlan0 is missing. Every other module is checked
    # against the manifest just before it is loaded; one that does not match stops the start (startfail).
    if [ $m = 8821cu ]; then
        [ $FXN = 0 ] || say "  $(upt) the $FXN modules above checked against the manifest just before loading: $FXMS ms in all ($FCR by the stored record, $FCS by a full SHA-256)"
        if ! arch_wait wifi "the Wi-Fi driver 8821cu"; then
            NOWIFI=1; say "skipped 8821cu: wifi.tar.gz is not unpacked (no Wi-Fi; Bluetooth goes on)"; continue
        fi
    else
        fx $m.ko || startfail
    fi
    say "loading $m"
    # the two that touch the dongle (never run with a real one before): the log onto the card first, so a hang or
    # a kernel crash there leaves "loading btusb" / "loading 8821cu" as the last line on the card
    # (not in normal mode: the drivers have loaded cleanly on every car start)
    if [ $m = 8821cu ]; then
        # the dongle's power saving off (rtw_power_mgnt=0: no low-power state, rtw_ips_mode=0: no idle
        # power-off, rtw_enusbss=0: no USB selective suspend), so no wake-up delay; refused = the insmod line without these options
        # rtw_vht_enable=2: in access point mode the driver ignores hostapd's 802.11ac part (seen on the car: 40 MHz) and
        # adds its own 802.11ac elements with 80 MHz on 5 GHz (when hostapd asks for 40 MHz; 20 MHz stays 20)
        # patch 13: received packets wait up to ~3 ms (driver's own: ~1 ms) to share one USB transfer; nobatch = ~1 ms
        ins "$X/$m.ko" rtw_country_code=$CC rtw_power_mgnt=0 rtw_ips_mode=0 rtw_enusbss=0 rtw_vht_enable=2$RXAGG
        say "  result $_r (rtw_country_code=$CC, power saving off, 802.11ac auto$([ -n "$RXAGG" ] && echo ", USB RX batching")) $out"
        if [ $_r != 0 ] && [ $_r != 124 ]; then
            ins "$X/$m.ko" rtw_country_code=$CC; say "  again without the power options: result $_r (rtw_country_code=$CC) $out"
        fi
    else
        ins "$X/$m.ko"; say "  result $_r $out"
    fi
    [ $_r != 124 ] || { say "  $(upt) $m: insmod hit its time limit: no more modules"; break; }
    # (no fixed sleep after each module: insmod returns once the module is in)
done
n=0
while { { [ -z "$NOWIFI" ] && [ ! -e ${R}/sys/class/net/wlan0 ]; } || [ ! -e ${R}/sys/class/bluetooth/hci0 ]; } && [ $n -lt 30 ]; do   # no wlan0 wait without 8821cu
    sleep ${STEP:-1}; n=$((n+1))
done
# wlan0 up right away, in the background: the driver's first interface-up (its firmware and calibration; measured:
# hostapd's first start 3.2 s, a later one 1.3 s) runs while this script logs and checks; hostapd's own up is then
# the quick one. Waited for (at most 6 s) before the Bluetooth firmware load, so the two never run side by side
# (wcp-ap.txt apparallel: not waited for, a test; noearlyup: off).
EUPP=
if eupuse; then :   # the early dongle start did it
elif [ -n "$APEARLY" ] && [ -z "$NOWIFI" ] && [ -e ${R}/sys/class/net/wlan0 ] && [ -n "$PASS" ]; then
    rm -f $T/earlyup.done; EUP0=$(upt)
    ( _r=0; $B ifconfig wlan0 up > $T/earlyup.out 2>&1 || _r=$?; echo "$_r $(upt)" > $T/earlyup.done ) < /dev/null &
    EUPP=$!
    say "== $EUP0 wlan0 up early (the driver's first start, in the background)"
fi
# $1 = where: the early up's end, waited for at most 6 s (once)
eup_wait() {
    [ -n "$EUPP" ] || return 0
    _w0=$(upt); _i=0
    while [ ! -f $T/earlyup.done ] && [ $_i -lt 30 ]; do
        if /bin/busybox usleep 200000 2>/dev/null; then _i=$((_i + 1)); else sleep 1; _i=$((_i + 5)); fi
    done
    _er=; _eu=; [ -f $T/earlyup.done ] && read -r _er _eu < $T/earlyup.done
    if [ -n "$_er" ]; then
        say "  $(upt) wlan0 up early: exit $_er, from up=$EUP0 to up=$_eu; waited here ($1) from up=$_w0 $($B head -c 200 $T/earlyup.out 2>/dev/null)"
    else
        say "  $(upt) wlan0 up early: not done after 6 s ($1): going on"
    fi
    EUPP=
}
say "== network"; say "$(ls ${R}/sys/class/net)"
say "== bluetooth"; say "$(ls ${R}/sys/class/bluetooth 2>&1)"
say "== waited $((n * ${STEP:-1})) s for wlan0 and hci0: wlan0 $([ -e ${R}/sys/class/net/wlan0 ] && echo yes || echo no), hci0 $([ -e ${R}/sys/class/bluetooth/hci0 ] && echo yes || echo no)"
# What the Wi-Fi driver ended up using (read only): its parameter, and with wlan0 its own country and the lines of its
# channel list for channels 36, 44 (the default) and 6 (scan_type 0 = the access point may send there, 1 = listen only).
wcountry() { # $1 = when
    _pp=-; [ -f ${R}/sys/module/8821cu/parameters/rtw_country_code ] && { read -r _pp < ${R}/sys/module/8821cu/parameters/rtw_country_code; } 2>/dev/null
    _pd=${R}/proc/net/rtl8821cu/wlan0
    if [ -d $_pd ]; then
        say "== Wi-Fi country in the driver ($1): parameter '$_pp'; country $($B timeout -s KILL 3 cat $_pd/country_code 2>&1 | $B head -n 2 | $B tr '\n' ' ')"
        say "  $($B timeout -s KILL 3 cat $_pd/chan_plan 2>&1 | $B grep -E 'chplan|^"|ch: *36,|ch: *44,|ch: *6,|total ch' | $B tr '\n' ';')"
    else
        say "== Wi-Fi country in the driver ($1): parameter '$_pp'; no $_pd (no wlan0)"
    fi
}
# the kernel's USB autosuspend off for the dongle (both its Wi-Fi and Bluetooth), where the kernel has it
usbawake() {
    _o=
    for _d in ${R}/sys/bus/usb/devices/*; do
        [ -f "$_d/idVendor" ] || continue
        _v=; _p=; { read _v < "$_d/idVendor"; read _p < "$_d/idProduct"; } 2>/dev/null
        [ "$_v" = 0bda ] || continue
        case "$_p" in 1a2b|c8??|b8??) ;; *) continue ;; esac
        if [ -f "$_d/power/control" ]; then
            echo on > "$_d/power/control" 2>/dev/null; _c=; { read _c < "$_d/power/control"; } 2>/dev/null; _o="$_o ${_d##*/}=$_c"
        else
            _o="$_o ${_d##*/}=no-autosuspend-in-kernel"
        fi
    done
    say "== dongle USB power: ${_o:- no dongle seen} ($1)"
}
usbawake "after loading the driver"
# ---- dongle trip log (docs/dongles.md): a short block after loading the drivers, at each wireless
# session's start and end (the translator's flag file), whenever wlan0 or hci0 goes or comes, and at the test's end:
# every USB device (port=ID/speed in Mb/s/power state; usb1 is the radio's own port, the root hub), wlan0 (operstate),
# hci0, usb0 (the radio's own gadget link: up only in cable CarPlay, i.e. the port in device mode), the kernel's
# last note of a USB role switch (connect_mgr's writes, logged by the radio's kernel), the USB disks the radio has
# mounted (a driver CD?), and the kernel's USB lines since the last block. Read only. The port's power switch is
# not readable on this kernel (no port files in sysfs, no USB debugfs): a power cut shows as the dongle and the
# root hub's devices going (and "USB disconnect" lines).
KLAST=
NL='
'
dtrip() { # $1 = when
    _ul=
    for _d in ${R}/sys/bus/usb/devices/*; do
        [ -f "$_d/idVendor" ] || continue
        _v=; _p=; _s=; _w=
        read _v < "$_d/idVendor"; read _p < "$_d/idProduct"
        [ -f "$_d/speed" ] && read _s < "$_d/speed"
        [ -f "$_d/power/runtime_status" ] && read _w < "$_d/power/runtime_status"
        _ul="$_ul ${_d##*/}=$_v:$_p/${_s:-?}/${_w:-?}"
    done
    _w0=no; [ -e ${R}/sys/class/net/wlan0 ] && { _o=; read _o < ${R}/sys/class/net/wlan0/operstate; _w0="yes (${_o:-?})"; } 2>/dev/null
    _h0=no; [ -e ${R}/sys/class/bluetooth/hci0 ] && _h0=yes
    _u0=no; [ -e ${R}/sys/class/net/usb0 ] && { _o=; read _o < ${R}/sys/class/net/usb0/operstate; _u0="yes (${_o:-?})"; } 2>/dev/null
    _rs=$($B timeout -s KILL 3 dmesg 2>/dev/null | $B grep RoleSwitch | $B tail -n 1)
    say "== dongle ($1) up=$(upt): usb:${_ul:- none}; wlan0 $_w0; hci0 $_h0; usb0 $_u0; last role switch: ${_rs:-none in the kernel log}; USB disks:$(sdmounts)"
    _k=$($B timeout -s KILL 3 dmesg 2>/dev/null | $B grep -E 'usb [0-9]+-[0-9.]+:|USB disconnect|RoleSwitch|[vV][bB][uU][sS]|over-current|hci0' | $B tail -n 12)
    _seen=; [ -n "$KLAST" ] || _seen=1
    case "$_k" in *"$KLAST"*) ;; *) _seen=1 ;; esac
    _kn=0
    while IFS= read -r _x; do
        [ -n "$_x" ] || continue
        [ -n "$_seen" ] && { say "  k: $_x"; _kn=$((_kn+1)); }
        [ "$_x" = "$KLAST" ] && _seen=1
    done <<EOF
$_k
EOF
    [ $_kn -gt 0 ] || say "  k: no new USB lines in the kernel log"
    [ -n "$_k" ] && KLAST=${_k##*"$NL"}
}
dtrip "after loading the drivers"
# the state the main loop compares against (wtick)
SESS=
DST="$([ -e ${R}/sys/class/net/wlan0 ] && echo y || echo n)$([ -e ${R}/sys/class/bluetooth/hci0 ] && echo y || echo n)"
CDACC=0
wtick() { # $1 = seconds since the last call; built-ins only, except when something changed
    if [ -f $T/wireless-session ]; then
        [ -n "$SESS" ] || SESS=1   # no dongle line here: in logs 16 of 16 said nothing new ("dongle came" and "session end" keep it)
    elif [ -n "$SESS" ]; then
        SESS=; dtrip "wireless session end"
    fi
    _a=n; [ -e ${R}/sys/class/net/wlan0 ] && _a=y
    _b=n; [ -e ${R}/sys/class/bluetooth/hci0 ] && _b=y
    if [ "$_a$_b" != "$DST" ]; then
        case "$DST:$_a$_b" in
            # dearly: the screen told before the stops
            y?:n?|?y:?n) dearly; sessoff "the dongle went"; dtrip "dongle LOST: wlan0 ${DST%?}->$_a, hci0 ${DST#?}->$_b" ;;
            *) dtrip "dongle came: wlan0 ${DST%?}->$_a, hci0 ${DST#?}->$_b" ;;
        esac
        DST=$_a$_b
    fi
    replug $1
    CDACC=$((CDACC + $1))
    if [ $CDACC -ge ${CDSTEP:-10} ]; then CDACC=0; cdscan "during the test"; fi
}
# ---- dongle replug (without it, after a replug nothing comes back: hostapd flaps on the new wlan0 and the new
# hci0 has no firmware). The dongle pulled out during the test stops what runs on it: wcpd (a wireless session ends
# cleanly, as at the test's end), hostapd and udhcpd. Once it is back (wlan0 and hci0 both there and the same 1 s
# later; only one of them: after 12 s) the same start as at the test's start runs again (dongle_up): Bluetooth
# firmware, access point, address server, wcpd (which reads its pairing from /pss2/wcp and calls the known phone
# itself). A dongle plugged in only during the test (none at its start) is started the same way. The drivers stay
# loaded (never rmmod); the driver CD (cdscan) and connect_mgr's view of the dongle (wcpcm, by its ID) need nothing
# new. At most WCP_REPLUG_MAX (5) such starts per test, so a flapping dongle cannot loop; none while Wi-Fi and
# Bluetooth are off in standby (the wake-up starts them, power_tick). DHAVE: the dongle the programs were started
# for: wlan0/hci0 there or not, and wlan0's interface number (new after every replug, so a replug faster than one
# tick is seen too). Built-ins only while nothing changes.
DUP=        # the dongle's programs were started (or tried) for the dongle DHAVE describes
RPEND=      # uptime when the replug check stopped wcpd: its start after the dongle is back is still to come (syswrite: starting, up to 30 s)
DHAVE=
RLAST=; RSKIP=
RSEEN=0
RN=0
RMAX=${WCP_REPLUG_MAX:-20}
RCAPPED=
dnow() { # DNOW = wlan0 there, hci0 there (y/n), ":" wlan0's interface number
    _da=n; [ -e ${R}/sys/class/net/wlan0 ] && _da=y
    _db=n; [ -e ${R}/sys/class/bluetooth/hci0 ] && _db=y
    _ix=; [ $_da = y ] && { read _ix < ${R}/sys/class/net/wlan0/ifindex; } 2>/dev/null
    DNOW="$_da$_db:$_ix"
}
replug() { # $1 = seconds since the last call
    dnow
    if [ -n "$DUP" ]; then
        if [ "$DNOW" = "$DHAVE" ]; then [ -z "$DGONE" ] || { DGONE=; SYSL=; syswrite; }; return 0; fi   # back as it was
        DUP=; RLAST=$DNOW; RSEEN=0; upti; RPEND=$UPI
        DGONE=1; SYSL=; syswrite   # the screen told before the ~4 s of stops, not after
        dongle_down "dongle gone or changed (wlan0 $_da, hci0 $_db; was ${DHAVE%%:*})"
        DGONE=; SYSL=; syswrite   # stopped: sys-state from what runs now
        status "$ID8 up=$(upt): dongle gone: Wi-Fi and Bluetooth stopped; plug it back in and they start again by themselves ($((RMAX - RN)) start(s) left in this test)"
        return 0
    fi
    if [ "$DNOW" != "$RLAST" ]; then
        # both there now: one 1 s re-check here instead of further ticks
        case "${RLAST%%:*}:${DNOW%%:*}" in
            yn:yy|ny:yy|nn:yy) _dn=$DNOW; sleep 1; dnow; RLAST=$DNOW; RSEEN=0; [ "$DNOW" = "$_dn" ] || return 0; RSEEN=2 ;;
            *) RLAST=$DNOW; RSEEN=0; return 0 ;;
        esac
    fi
    case "${DNOW%%:*}" in nn) return 0 ;; yy) _need=2 ;; *) _need=12 ;; esac
    RSEEN=$((RSEEN + $1))
    # the dongle is back (another one than at the last start: its wlan0 number changed) but wireless is off or
    # paused from the screen: said once
    if [ $RSEEN -ge $_need ] && [ -n "$WLOFF" ] && [ "$DNOW" != "$DHAVE" ] && [ "$RSKIP" != "$DNOW" ]; then
        RSKIP=$DNOW; _rw="off from the screen (Wireless > Turn on starts it)"; [ -z "$WLPAUSE" ] || _rw="paused by Disconnect (Wireless > Turn on, the wake or the next start ends it)"
        say "== $(upt) dongle there again, but wireless is $_rw: nothing started"
        plog "dongle back while wireless is $_rw: nothing started"
    fi
    [ $RSEEN -ge $_need ] && [ -n "$PASS" ] && [ -z "$DOWN" ] && [ -z "$RCAPPED" ] && [ -z "$WLOFF" ] || return 0
    if [ $RN -ge $RMAX ]; then
        RCAPPED=1; RPEND=
        say "== $(upt) dongle there again, but it was started $RMAX times in this test already: not again (a flapping dongle must not loop)"
        status "$ID8 up=$(upt): dongle there again, but $RMAX starts in this test already: Wi-Fi and Bluetooth stay off until the test ends"
        copylogs
        return 0
    fi
    RN=$((RN + 1)); DGONE=; DUP=1; DHAVE=$DNOW
    dongle_up "dongle there (wlan0 $_da, hci0 $_db): start $RN of $RMAX in this test"
    carnow
    status "$ID8 up=$(upt): dongle back (start $RN of $RMAX): Wi-Fi access point $([ -n "$DHCP" ] && echo "up (channel ${CHANNEL:-?})" || echo "NOT up"), Bluetooth $([ -n "$BT" ] && echo "starting ($CARNOW; a next line says when it is visible)" || echo "NOT on")$([ "$BTFW" = 0 ] || echo ", but its firmware FAILED (exit $BTFW)")"
}

CR=$(printf '\r')
# ---- the log page on the car's Wi-Fi (docs/carplay.md "Logs over Wi-Fi"): wcpd --logserve
# (src/wcpd/src/logserve.rs), its own process at nice 10, on 192.168.43.1:80 only, read-only, fixed files (this start's
# logs in RAM, /pss2/wcp/log, the history, the native screen's records in /pss2/wcpui, the SD card's newest wcp-logs
# folders), one line per download in this log.
# Started with the access point, stopped with it; wcp-nologpage on the card keeps it off.
LS=
LSOFF=
ls_start() {
    [ -z "$LS" ] && [ -n "$DHCP" ] || return 0
    if [ -f "$C/wcp-nologpage" ]; then [ -n "$LSOFF" ] || say "log page: off (wcp-nologpage on the card)"; LSOFF=1; return 0; fi
    [ -x $X/wcpd ] || { say "log page: no wcpd, not started"; return 0; }
    $X/wcpd --logserve "$(mark)" "run=$T" "radio=$NML" "status=$C/wcp-status.txt" "history=$H" "native=$UI" "cards=${R}/proc/mounts" "cardroot=${R}" "old=$T/old" "prev=$P2/lastdrive" >> "$L" 2>&1 &
    LS=$!
    say "log page: http://192.168.43.1/ or http://car.local/ (pid $LS)"
}
ls_stop() { # $1 = why
    [ -n "$LS" ] || return 0
    pown --logserve $LS; pstop 3 $PO
    say "log page: stopped ($1)"
    LS=
}

# ---- Wi-Fi access point
CHANNEL=
APMODE=
APEXT=
# $3 = ext: the country ($CC, 802.11d: a country element in the beacons) and Apple's vendor element in the
# beacons, probe answers and association answers (as mofman's mod sends it: Apple's OUI 00:A0:40, then flags 0x20 plus
# the band, 0x01 = 5 GHz, 0x02 = 2.4 GHz); plain = the minimal settings (the last try, so ext is never worse).
# hostapd waits up to 5 s for the radio's regulatory answer to the country (there is none: no CRDA), then goes on.
# $3 = wide: ext plus 802.11ac 80 MHz on 5 GHz only (channels 36-48, centre 42; [HT40+]; hostapd may scan its neighbours first: the "seen up" stamp shows how long; our hostapd has no noscan); tried
# first unless wcp-ap.txt says narrow; ap_tick falls back to ext when the iPhone got the details but never joins.
# $3 = cp: ext at 20 MHz, the CarPlay profile (APCP): no U-APSD; Apple's element also carries TLVs 1-3 (name, maker,
# model); the association answer also carries Extended Capabilities with Interworking (bit 31), as Apple asks.
apie_tlv() { # $1 = type, $2 = ASCII text (the SSID keeps only A-Z a-z 0-9 space -): the TLV in hex
    _ts=$2; _th=; _tn=0
    while [ -n "$_ts" ] && [ $_tn -lt 32 ]; do _tc=${_ts%"${_ts#?}"}; _ts=${_ts#?}; _th=$_th$(printf %02x "'$_tc"); _tn=$((_tn + 1)); done
    printf '%02x%02x%s' $1 $_tn $_th
}
start_ap() { # $1 = hw_mode, $2 = channel, $3 = wide, cp, ext or plain
    _x=$3; case "$_x" in wide|cp) _x=ext ;; esac
    # the Wi-Fi name sent out, once per change (every try and replug writes it)
    [ "$SSIDLOG" = "$SSID" ] || { SSIDLOG=$SSID; say "== $(upt) name out: Wi-Fi SSID '$SSID' to hostapd ($SSIDSRC)"; }
    {
        echo interface=wlan0
        echo driver=nl80211
        # the control socket wcpd's phone switching uses (DENY_ACL, DEAUTHENTICATE, STA-FIRST/NEXT): without it
        # those requests never reach hostapd. /tmp/run/wcp/hostapd/wlan0 for wcpd. Not in the last
        # resort (plain: the minimal file, in case a line is what this hostapd refuses; no phone switching then)
        [ "$3" = plain ] || echo ctrl_interface=$T/run/hostapd
        echo "ssid=$SSID"
        if [ "$_x" = ext ]; then
            echo country_code=$CC
            echo ieee80211d=1
        fi
        echo hw_mode=$1
        echo channel=$2
        echo ieee80211n=1
        if [ "$3" = wide ]; then
            # (36 and 44 are the lower halves of the 40 MHz pairs 36/40 and 44/48: the second channel above)
            case "$2" in 40|48) echo "ht_capab=[HT40-]" ;; *) echo "ht_capab=[HT40+]" ;; esac   # the secondary 20 MHz: 36/44 above, 40/48 below (one 80 MHz block 36-48, centre 42)
            echo ieee80211ac=1
            echo vht_oper_chwidth=1
            echo vht_oper_centr_freq_seg0_idx=42
        fi
        echo wmm_enabled=1
        [ -z "$APWMM" ] || printf 'wmm_ac_be_cwmin=3\nwmm_ac_be_cwmax=6\nwmm_ac_be_txop_limit=94\n'
        [ -n "$APUAPSD" ] && [ "$3" != cp ] && echo uapsd_advertisement_enabled=1
        [ -n "$APBEACON" ] && echo beacon_int=$APBEACON
        [ -n "$APDTIM" ] && echo dtim_period=$APDTIM
        if [ $APSEC = wpa2 ]; then
            echo wpa=2
            echo wpa_key_mgmt=WPA-PSK
            echo rsn_pairwise=CCMP
            echo "wpa_passphrase=$PASS"
        fi
        if [ "$_x" = ext ]; then
            case $1 in a) _ie=0000020021 ;; *) _ie=0000020022 ;; esac
            _ea=
            if [ "$3" = cp ]; then
                _ie=$_ie$(apie_tlv 1 "$SSID")$(apie_tlv 2 rcd330-wireless-carplay)$(apie_tlv 3 RCD330); _ea=7f0400000080
            fi
            _ie=dd$(printf %02x $((${#_ie} / 2 + 3)))00a040$_ie
            echo vendor_elements=$_ie
            echo assocresp_elements=$_ie$_ea
        fi
    } > $T/hostapd.conf
    _ap0=$(upt); _apc=$(date +%s 2>/dev/null)
    # (normal mode: appended, so trimming the log in place stays safe; only this start's part is looked at)
    _hs=$($B wc -c < $T/hostapd.log 2>/dev/null); _hs=${_hs##* }; case "$_hs" in ''|*[!0-9]*) _hs=0 ;; esac
    rm -rf $T/run/hostapd   # (a socket left by an earlier hostapd would stop the new one)
    WCP_COUNTRY_WAIT_MS=$CWAIT $X/hostapd $HAPD $T/hostapd.conf >> $T/hostapd.log 2>&1 &
    AP=$!
    n=0
    _what="mode $1 channel $2, $([ "$_x" = ext ] && echo "country $CC + Apple element" || echo "the first settings: no country, no Apple element")$([ "$3" = wide ] && echo ", 80 MHz (802.11ac)")$([ "$3" = cp ] && echo ", CarPlay profile (20 MHz, full Apple element, Interworking)")$([ $APSEC = open ] && echo ", OPEN (no password)")$([ -n "$APUAPSD" ] && [ "$3" != cp ] && echo ", WMM power save delivery")$([ -n "$APBEACON" ] && echo ", beacon $APBEACON TU")$([ -n "$APDTIM" ] && echo ", DTIM $APDTIM")"
    # looked at every 0.2 s (1 s would lose up to 1 s of the start), at most 15 s
    while [ $n -lt 75 ] && kill -0 $AP 2>/dev/null; do
        case "$($B tail -c +$((_hs + 1)) $T/hostapd.log)" in
            *AP-ENABLED*) say "access point up: $_what"; say "  hostapd started at up=$_ap0 (clock $_apc), seen up at up=$(upt)"
                $B tail -c +$((_hs + 1)) $T/hostapd.log 2>/dev/null | $B grep -E "wcp: |interface state|AP-ENABLED" | $B head -n 12 | while IFS= read -r _l; do say "  hostapd: $_l"; done
                CHANNEL=$2; APMODE=$1; APEXT=$3; APGONE=; APHS=$_hs; APLINK=; APDT=
                APD0=$($B grep -c "tx 0x5703" $T/wcpd.log 2>/dev/null); APD0=${APD0:-0}; return 0 ;;
        esac
        # (the radio's own busybox has usleep, ours not; without it 1 s, counted as 5 looks)
        if /bin/busybox usleep 200000 2>/dev/null; then n=$((n+1)); else sleep 1; n=$((n+5)); fi
    done
    # (bounded, a hostapd stuck on a vanishing dongle is never waited for)
    _died=; kill -0 $AP 2>/dev/null || _died=1
    pstop 5 $AP
    AP=
    say "access point failed: $_what"
    $B tail -c +$((_hs + 1)) $T/hostapd.log >> "$L"
    # the power save settings: hostapd ended by itself (e.g. refused its settings) = the same try once
    # more without them (later tries go without them too); a hung hostapd is not tried twice
    # (also without dtim1/dongle's DTIM line)
    # (the CarPlay profile refused: the tries after it, unchanged)
    if [ "$3" = cp ]; then APCP=; return 1; fi
    if [ -n "$_died" ] && [ -n "$APUAPSD$APBEACON$APDTIM" ]; then
        _dl=; [ -n "$APDTIM" ] && _dl=" and the DTIM line"
        APUAPSD=; APBEACON=; APDTIM=; say "  trying the same again without WMM power save delivery and the short beacon$_dl"
        start_ap "$@"; return $?
    fi
    return 1
}
# the address server (udhcpd, our busybox 1.36.1): "-a 200" = it waits 200 ms (its default 2000)
# for an ARP answer before it offers an address (car: every slow join got its offer exactly 2.04 s late); DHA empty =
# without it (a udhcpd that refused the option: its "Usage" in the log). Each of its lines gets the uptime in front
# (dhts reads its output; DHCP stays udhcpd's own pid: the subshell writes its pid, then becomes udhcpd by exec)
DHA="-a 200"
dhts() { while IFS= read -r _l; do _du=; read _du _dx < ${R}/proc/uptime; echo "${_du:-?} $_l"; done; }
dhstart() {
    $B grep -q "Usage: udhcpd\|invalid option\|unrecognized option" $T/udhcpd.log 2>/dev/null && [ -n "$DHA" ] && { DHA=; say "  $(upt) udhcpd refused \"-a 200\": started without it"; }
    rm -f $T/udhcpd.wpid
    ( _sp=; read _sp _r < /proc/self/stat; echo "$_sp" > $T/udhcpd.wpid; exec $B udhcpd $DHA -f $T/udhcpd.conf 2>&1 ) < /dev/null | dhts >> $T/udhcpd.log 2>&1 &
    _dr=$!; _i=0
    while [ ! -s $T/udhcpd.wpid ] && [ $_i -lt 20 ]; do $B usleep 50000 2>/dev/null || sleep 1; _i=$((_i + 1)); done
    DHCP=; { read -r DHCP < $T/udhcpd.wpid; } 2>/dev/null
    case "$DHCP" in ''|*[!0-9]*) DHCP=$_dr; say "  $(upt) the address server's own pid not seen within 1 s: its log reader's ($_dr) kept" ;; esac
}
ap_addr() { # the access point's address and the phone's address server
    tlim 5 $B ifconfig wlan0 192.168.43.1 netmask 255.255.255.0 up; [ -z "$TLIMW" ] || say "  ifconfig wlan0 up: $TLIMW"   # (5 s at most)
    # So mDNS announcements can go out as multicast (the kernel has no multicast routing of its own).
    tlim 5 $B route add -net 224.0.0.0 netmask 240.0.0.0 dev wlan0 2>/dev/null
    {
        echo start 192.168.43.10
        echo end 192.168.43.50
        echo interface wlan0
        echo option subnet 255.255.255.0
        echo lease_file $T/leases
        echo pidfile $T/udhcpd.pid
    } > $T/udhcpd.conf
    : > $T/leases
    dhstart; DHGONE=   # (-a 200, time-stamped lines)
    # for wcpd: the access point is up on this channel (its Wi-Fi details waited for this)
    echo "${CHANNEL:-$CH5}" > $T/ap-ready
    say "  $(upt) access point ready for wcpd (channel ${CHANNEL:-$CH5})"
}
# the tries in order (the CarPlay profile, then 80 MHz unless narrow; then the four 20 MHz tries). Channel 44 (the default):
# 80 MHz and 20 MHz on 44 first, each followed by the same on 36 (a hostapd that ended by itself has also dropped the
# fastwake lines, so a refused 44 ends on 36 without them); wcp-ap.txt ch36 = 36 first.
ap_tries() {
    { [ -n "$APCP" ] && start_ap a $CH5 cp; } || { [ -z "$APNARROW" ] && start_ap a $CH5 wide; } || { [ -z "$APNARROW" ] && [ $CH5 != 36 ] && start_ap a 36 wide; } ||
        start_ap a $CH5 ext || { [ $CH5 != 36 ] && start_ap a 36 ext; } || start_ap g 6 ext || start_ap a 36 plain || start_ap g 6 plain
}
# every tick while an access point runs: once a phone joins, the link as the driver sees it (channel, width) goes
# into the log; with 80 MHz, the iPhone given the Wi-Fi details (iAP2 0x5703) but not joined after ${WAPWIDE:-45} s
# = back to 20 MHz (this start and later starts, until the next WCPFULL flash)
# 0 = log $1 may have changed since the last look that used stamp $2 (both in our RAM disk; the stamp is
# touched now, before the look). By modification time, whole seconds: a log not older than the stamp counts as
# changed, and so does everything after the clock went back (the stamp newer than now). So a look can only be
# repeated, never missed; no process started. (Else a tail, and in 80 MHz a grep of wcpd.log, would run every tick
# until a phone joins, i.e. the whole drive when none joins: cable CarPlay with the dongle in.)
lchg() {
    : > $T/.lnow 2>/dev/null
    [ -f "$2" ] && [ -f $T/.lnow ] && [ "$1" -ot "$2" ] && ! [ "$2" -nt $T/.lnow ] && return 1
    : > "$2" 2>/dev/null; return 0
}
ap_tick() { # $1 = seconds since the last call
    [ -n "$AP" ] && [ -z "$APLINK" ] || return 0
    lchg $T/hostapd.log $T/.aplook && case "$($B tail -c +$((${APHS:-0} + 1)) $T/hostapd.log 2>/dev/null)" in
        *AP-STA-CONNECTED*)
            APLINK=1
            _pd=${R}/proc/net/rtl8821cu/wlan0
            say "== $(upt) a phone joined the access point ($APEXT): $($B timeout -s KILL 3 cat $_pd/ap_info 2>/dev/null | $B grep -E "cur_channel=|bwmode=" | $B tr '\n' ';')"
            return 0 ;;
    esac
    case "$APEXT" in wide|cp) ;; *) return 0 ;; esac
    if [ -z "$APDT" ]; then
        lchg $T/wcpd.log $T/.apdlook || return 0
        _n=$($B grep -c "tx 0x5703" $T/wcpd.log 2>/dev/null); [ "${_n:-0}" -gt "${APD0:-0}" ] && APDT=0
        return 0
    fi
    APDT=$((APDT + ${1:-1}))
    [ $APDT -ge ${WAPWIDE:-45} ] || return 0
    if [ "$APEXT" = cp ]; then
        say "== $(upt) Wi-Fi: the iPhone got the Wi-Fi details about $APDT s ago but never joined the CarPlay profile: back to the earlier access point (until the next WCPFULL flash)"
        plog "Wi-Fi CarPlay profile: the iPhone did not join; back to the earlier access point"
        APCP=; { echo "$(upt)" > $P2/ap-nocp 2>/dev/null; sync; }
        ap_down; APMODE=
        ap_up
        return 0
    fi
    say "== $(upt) Wi-Fi: the iPhone got the Wi-Fi details about $APDT s ago but never joined the 80 MHz access point: back to 20 MHz"
    plog "Wi-Fi 80 MHz: the iPhone did not join; back to 20 MHz"
    APNARROW="the iPhone did not join"; { echo "$(upt)" > $P2/ap-narrow 2>/dev/null; sync; }
    # and without the new power save settings, in case they kept it away (this start only)
    [ -z "$APUAPSD$APBEACON$APDTIM" ] || { APUAPSD=; APBEACON=; APDTIM=; say "   also without WMM power save delivery, the short beacon and a DTIM line (this start)"; }
    ap_down; APMODE=
    ap_up
}
ap_down() {
    rm -f $T/ap-ready
    [ -n "$DHCP$AP" ] || return 0
    # the iPhone's last leave into $T/ap-left (uptime), so the next wcpd holds the Wi-Fi details until 12 s after
    # it (sooner failed in car logs). Only this hostapd's part of the log (APHS, as ap_tick). Last station event a
    # join: it leaves now, with the access point. A leave (DISCONNECTED) under 12 s ago: its time (card mode truncates the
    # log at the next ap_up, so wcpd would not see it there).
    _apl=; { read -r _apl _ < ${R}/proc/uptime; } 2>/dev/null; _apf=$_apl; _apl=${_apl%%.*}   # (_apf with decimals)
    _apx=$($B tail -c +$((${APHS:-0} + 1)) $T/hostapd.log 2>/dev/null | $B grep -E 'AP-STA-(DIS)?CONNECTED' | $B tail -n 1)
    case "$_apl" in ''|*[!0-9]*) _apx= ;; esac
    case "$_apx" in
        *AP-STA-CONNECTED*) echo "$_apf" > $T/ap-left 2>/dev/null ;;   # (the exact time, not the whole second)
        *AP-STA-DISCONNECTED*)
            _aps=${_apx%%.*}; _apn=$(date +%s 2>/dev/null)
            case "$_aps:$_apn" in *[!0-9:]*|:*|*:) ;; *)
                _apa=$((_apn - _aps)); [ "$_apa" -lt 0 ] || [ "$_apa" -ge 12 ] || echo "$((_apl - _apa))" > $T/ap-left 2>/dev/null ;;
            esac ;;
    esac
    pown udhcpd $DHCP; _pd=$PO; pown hostapd $AP; pstop 5 $_pd $PO
    [ -e ${R}/sys/class/net/wlan0 ] && { tlim 5 $B ifconfig wlan0 down; [ -z "$TLIMW" ] || say "  ifconfig wlan0 down: $TLIMW"; }   # (5 s at most)
    DHCP=; AP=
}
# $2 if that process is still ours ($1: a word of its command line), else nothing (said in the log): into PO
pown() {
    PO=; [ -n "$2" ] || return 0
    if ownpid "$2" "$1"; then PO=$2; else say "  pid $2 ($1) is not running any more or not ours (pids are reused): not killed"; fi
}
# $1 = seconds to wait after TERM, then the pids: TERM, then KILL; each reaped only once it has ended (a program
# stuck in a vanished device's driver is never waited for, so the test cannot hang on it)
pstop() {
    _w=$1; shift
    [ $# -gt 0 ] || return 0
    kill "$@" 2>/dev/null
    _n=0
    while [ $_n -lt $_w ]; do
        _al=; for _p in "$@"; do kill -0 $_p 2>/dev/null && _al=1; done
        [ -n "$_al" ] || break
        sleep 1; _n=$((_n+1))
    done
    for _p in "$@"; do
        if kill -0 $_p 2>/dev/null; then
            kill -9 $_p 2>/dev/null; sleep 1
            kill -0 $_p 2>/dev/null && { say "  pid $_p did not end even after KILL: left running, not waited for"; continue; }
        fi
        wait $_p 2>/dev/null
    done
}
# the access point and its address server on wlan0 as it is now: the settings that worked before first, then
# the four tries of the test's start
ap_up() {
    [ -e ${R}/sys/class/net/wlan0 ] || { say "  no wlan0: no access point"; return 1; }
    if { [ -n "$APMODE" ] && start_ap $APMODE $CHANNEL $APEXT; } || ap_tries; then
        ap_addr
        say "  $(upt) access point up (channel $CHANNEL), address server pid $DHCP"
        return 0
    fi
    return 1
}

# what talks to the radio's VMF bus (wcpd: its VMF helper, Bluetooth, the HMI messages; the standby watcher)
# starts only once hmi's graphics are seen (hmigfx, as the watcher's record): never while the screen program starts.
# The wait has no end of its own (a start woken with the screen off shows them only when switched on); the logs are
# copied to the card every 20 s meanwhile and the normal-mode fail-safe still clears at 2 minutes. Off the radio only with WHMIW=1 (tests).
HMIOK=
hmiwait() {
    [ -z "$HMIOK" ] || return 0
    { [ -n "$R" ] && [ "${WHMIW:-}" != 1 ]; } && { HMIOK=1; return 0; }
    hmigfx && { HMIOK=1; return 0; }
    say "== $(upt) $1 waits for hmi's graphics (nothing of ours on the radio's VMF bus before the screen runs)"
    _hw=0
    until hmigfx; do
        $B usleep 250000 2>/dev/null || sleep 1
        _hw=$((_hw + 1)); [ $((_hw % 80)) != 0 ] || copylogs
    done
    HMIOK=1; say "== $(upt) hmi's graphics seen ($HMIWHY): $1 starts"
}
# ---- Bluetooth and the translator (or the listen test): wcpd
start_wcpd() {
    hmiwait "wcpd (Bluetooth, the translator)"
    rm -f $NRQ   # a safety-net request of a wcpd that is gone counts no more
    BTVIS=; BTD0=$($B grep -c "discoverable as" $T/wcpd.log 2>/dev/null); BTD0=${BTD0:-0}
    WCP_BENCH=$WBENCH $X/wcpd ${R}/tmp/run/wcp/ap.env >> $T/wcpd.log 2>&1 &
    BT=$!
    BTGONE=
}
# The status file says "visible" only once wcpd itself has logged it (else it could say "Bluetooth on" while
# wcpd has already ended). Checked every tick; one line per wcpd start.
btvis() {
    [ -n "$BT" ] && [ -z "$BTVIS" ] && [ -z "$BTGONE" ] || return 0
    _n=$($B grep -c "discoverable as" $T/wcpd.log 2>/dev/null); _n=${_n:-0}
    [ "$_n" -gt "${BTD0:-0}" ] || return 0
    BTVIS=1; carnow
    say "== $(upt) Bluetooth on: $CARNOW visible (wcpd's log)"
    plog "visible (Bluetooth on)"
    status "$ID8 up=$(upt): Bluetooth on: $CARNOW is visible. Pair from the iPhone: Settings > General > CarPlay > Available Cars"
}
# (log only) wcpd or hostapd ending by itself during the test: one line each, the log onto the card. Nothing is
# restarted (only a replug of the dongle starts them again). (kill -0: the shell reaps its finished children while it runs the round's sleeps)
gone() {
    if [ -n "$BT" ] && [ -z "$BTGONE" ] && ! kill -0 $BT 2>/dev/null; then
        wait $BT 2>/dev/null; BTGONE=$?
        # its session is over: the flag goes and the priorities come back
        rm -f ${R}/tmp/wcp/wireless-session; sessoff "wcpd ended by itself"
        say "== $(cat ${R}/proc/uptime) wcpd ended by itself (exit status $BTGONE): Bluetooth pairing and the translator are off for the rest of the test; its last lines are in wcp-pairing.txt"
        _last=$($B tail -n 1 $T/wcpd.log 2>/dev/null | $B cut -c1-160); carnow
        status "$ID8 up=$(upt): Bluetooth OFF: our program wcpd stopped (exit status $BTGONE), $CARNOW is not visible; its last line: ${_last:-none}; more in wcp-pairing.txt"
        copylogs
        nmrestart "wcpd ended by itself (exit status $BTGONE)"
    fi
    if [ -n "$AP" ] && [ -z "$APGONE" ] && ! kill -0 $AP 2>/dev/null; then
        wait $AP 2>/dev/null; APGONE=$?
        say "== $(cat ${R}/proc/uptime) hostapd (the Wi-Fi access point) ended by itself (exit status $APGONE); its log is in wcp-wifi.txt"
        status "$ID8 up=$(upt): the Wi-Fi access point ended by itself (exit status $APGONE): see wcp-wifi.txt"
        copylogs
        nmrestart "the access point ended by itself (exit status $APGONE)"
    fi
    # the standby watcher and the address server: started again when they
    # ended, at most 5 times each in this run, one line each time. The standby watcher also in standby (the
    # worst case: one that died there never sees the wake, Wi-Fi and Bluetooth stay off for the drive); a new watcher
    # starts as "awake" (pwr_agent sends only changes), so the handler then acts as at a wake (accepted: a missed wake
    # costs the drive's wireless, a false one only starts Wi-Fi and Bluetooth early).
    # (cended, never "wait" on a running pid: that waits for ever on the radio, see ownlive)
    if [ -n "$PW" ] && cended $PW wcpd --power-watch; then
        _pwx=?; [ -z "$CWT" ] || { wait $PW 2>/dev/null; _pwx=$?; }
        if [ ${PWRN:-0} -lt 5 ]; then
            PWRN=$((${PWRN:-0} + 1)); PW=
            say "== $(upt) the standby watcher ended by itself (exit status $_pwx, state $PSTATE): started again ($PWRN of 5)"
            plog "standby watcher ended by itself (state $PSTATE): started again ($PWRN of 5)"
            { echo "  its last lines:"; $B tail -n 8 $T/power.log 2>/dev/null; } >> "$L"   # (pw_start empties its log)
            pw_start
        else
            say "== $(upt) the standby watcher ended by itself (exit status $_pwx): NOT started again (5 times in this run already)"
            plog "standby watcher ended by itself: not started again (5 times already)"; PW=
        fi
    fi
    if [ -n "$DHCP" ] && [ -z "$DHGONE" ] && [ -z "$WLOFF" ] && [ -z "$DOWN" ] && cended $DHCP busybox udhcpd; then
        _dhx=?; [ -z "$CWT" ] || { wait $DHCP 2>/dev/null; _dhx=$?; }   # (DHCP is the first process of its pipeline, not the job: the wait gives 127 at once, never hangs)
        if [ ${DHRN:-0} -lt 5 ] && [ -f $T/udhcpd.conf ]; then
            DHRN=$((${DHRN:-0} + 1))
            dhstart
            say "== $(upt) the address server (udhcpd) ended by itself (exit status $_dhx): started again, pid $DHCP ($DHRN of 5)"
            plog "address server ended by itself: started again ($DHRN of 5)"
        else
            say "== $(upt) the address server (udhcpd) ended by itself (exit status $_dhx): NOT started again"
            plog "address server ended by itself: not started again"; DHGONE=1
        fi
    fi
}
# normal mode (no one to restart the radio): wcpd or hostapd ending by itself stops the dongle's programs and starts
# them again 5 s later (a snapshot onto the radio's flash first), at most RMAX (20) starts per radio start with the
# replugs; not in standby (the wake-up starts them)
nmrestart() {
    snap "$1"
    [ -z "$DOWN" ] && [ -z "$WLOFF" ] || return 0
    if [ $RN -ge $RMAX ]; then
        [ -n "$RCAPPED" ] || say "== $(upt) not restarted: $RMAX starts in this radio start already"
        RCAPPED=1; return 0
    fi
    dongle_down "$1"
    DUP=; sleep 5
    dnow
    case "${DNOW%%:*}" in yy) ;; *) say "  dongle not complete now (${DNOW%%:*}): the replug check starts it"; RLAST=$DNOW; RSEEN=0; return 0 ;; esac
    RN=$((RN + 1)); DGONE=; DUP=1; DHAVE=$DNOW; RLAST=$DNOW
    dongle_up "restart $RN of $RMAX after: $1"
    status "$ID8 up=$(upt): restarted after: $1 (start $RN of $RMAX)"
}
# wcpd ends a running wireless session cleanly on TERM (TEARDOWN to carplayd, then the end messages to the HMI) and
# exits; up to 12 s, then it is killed.
# Disconnect, Turn off, a pull, a restart: wcpd gets its TERM first (its handler only
# sets a flag; it ends the session at once), not after the ~1-2 s of smon/log page stops; stop_wcpd then only waits
WTERM=
wterm() { [ -n "$BT" ] && ownpid $BT wcpd && kill $BT 2>/dev/null && WTERM=1; return 0; }
stop_wcpd() {
    sessoff "wcpd stops"   # (first, before the up to 12 s stop)
    [ -n "$BT" ] || return 0
    # only our wcpd (a pid kept after it ended may belong to another program by now)
    if ! ownpid $BT wcpd; then
        if [ -n "$WTERM" ]; then say "wcpd stopped (its stop signal went at the start of the stop)"
        else say "wcpd (pid $BT) is not running any more or not ours: nothing to stop"; fi; WTERM=
        BT=; rm -f ${R}/tmp/wcp/wireless-session ${R}/tmp/run/wcp/ui-state; return 0
    fi
    kill $BT 2>/dev/null
    n=0
    while kill -0 $BT 2>/dev/null && [ $n -lt 12 ]; do sleep 1; n=$((n+1)); done
    if kill -0 $BT 2>/dev/null && ownpid $BT wcpd; then
        kill -9 $BT 2>/dev/null; say "wcpd did not stop within 12 s: killed"
        sleep 1
    else
        say "wcpd stopped after about $n s"
    fi
    # (never waited for if it is still there after KILL, e.g. stuck in a vanished dongle's driver)
    if kill -0 $BT 2>/dev/null; then say "  wcpd did not end even after KILL: left running, not waited for"; else wait $BT 2>/dev/null; fi
    BT=; WTERM=
    # wcpd's ui-state goes with it: the screen never reads a stopped wcpd's last "connecting"
    rm -f ${R}/tmp/wcp/wireless-session ${R}/tmp/run/wcp/ui-state
}
hci_down() { # Bluetooth off (the adapter stays off until wcpd's next start)
    [ -e ${R}/sys/class/bluetooth/hci0 ] || return 0
    tlim 10 $X/wcpd --hci-down hci0 > $T/hcidown.out 2>&1   # (10 s at most)
    say "  bluetooth: $(cat $T/hcidown.out 2>/dev/null)${TLIMW:+ ($TLIMW)}"; rm -f $T/hcidown.out
}

DHCP=
# wcpd's settings (ap.env), written before each start of wcpd (a restart may get another channel)
GRACE=${WCP_STANDBY_GRACE:-120}
if [ -f "$C/wcp-standby.txt" ]; then
    g=; read g < "$C/wcp-standby.txt"; g=${g%"$CR"}
    case "$g" in ''|*[!0-9]*) say "wcp-standby.txt: '$g' is not a number of seconds; grace stays $GRACE s" ;;
        *) if [ ${#g} -le 4 ] && [ "$g" -le 3600 ]; then GRACE=$g; else say "wcp-standby.txt: $g is more than 3600; grace stays $GRACE s"; fi ;;
    esac
fi
# a running wireless session is kept through a standby for the grace time (Keep connected), as the radio keeps a
# cable session (the CarPlay screen is back at once on switch-on). (The card switches wcp-nokeep, wcp-bench,
# wcp-noearly, wcp-noskipenc, wcp-bjstock, wcp-nobtdrop/wcp-btdrop, wcp-alwaysvisible, wcp-connectwait, wcp-noname42,
# wcp-btvisible and wcp-slowsteps are not read: what they turned off runs on the car, so the defaults
# below always hold.)
KEEP=$GRACE
WBENCH=      # no screen re-wrap speed test at wcpd's start (it took ~0.7 s of the start)
EARLY=8      # the radio's CarPlay page from the end of the iPhone's Bluetooth handshake, up to 8 s ahead
SKIPENC=1    # the screen video plain to the radio once the device plug-in confirms its skip of the decrypt
BJLOCAL=1    # carplayd's own Bonjour record LocalOnly in wireless sessions (off the Wi-Fi)
BTDROP=1     # Bluetooth to the iPhone dropped once the wireless session runs (disableBluetooth, as Apple asks)
ADDONLY=1    # new phones see the car only while Add phone is open
CONNWAIT=0   # page 115's Connect not waited for
NAME42=1     # (stock routes) the phone's name through the radio's own message (42:2)
BTQUIET=1    # the dongle's Bluetooth not scanning during a wireless session
VSTEP=100    # the radio side's CarPlay start messages 100 ms apart (wcpd's own default 300 ms)
carnow
say "== names: Bluetooth '$CARNOW', Wi-Fi $SSID (car code ${CARCODE:-none}: ${CARSRC:-?})$([ -n "$OLDNAME" ] && echo '; wcp-oldname: the old names (wcp-oldname-off ends it)'); Bluetooth name: $CARNOWSRC, default '$CARNAME'"
nativeline
say "== native screen: Disconnect in a wireless session pauses wireless, phone mark and page 113 skip: on (used only with the changed hmi, link)"
wenv() {
    {
        echo WCP_HCI=hci0
        echo "WCP_NAME=$CARNAME"
        carname_env
        echo WCP_IFACE=wlan0
        echo "WCP_SSID=$SSID"
        echo "WCP_PSK=$PASS"
        echo WCP_CHANNEL=${CHANNEL:-$CH5}
        # the translator does not use the old hook socket: no 1 s wait for it
        echo WCP_HOOK_WAIT=0
        echo WCP_DISCOVERABLE_SECS=600
        {
            # The translator (docs/translator.md): iPhone over Wi-Fi <-> the radio's own CarPlay, which it
            # starts with VMF messages through wcp-vmf (§7a). Its VMF log goes straight to the card.
            echo WCP_TRANSLATE=1
            echo WCP_TRANSLATE_LOG=$T/translate.log
            # the Wi-Fi details wait for the access point (wcpd may start before it is up)
            echo WCP_AP_READY=$T/ap-ready
            # the 12 s rule: the Wi-Fi details also wait until 12 s after the iPhone left our access point (hostapd's
            # log; ap_down's $T/ap-left when it took the access point down with the iPhone joined)
            echo WCP_AP_LEFT=$T/ap-left
            echo WCP_HOSTAPD_LOG=$T/hostapd.log
            echo WCP_RADIO_HOOK=vmf
            echo WCP_VMF_HELPER=$X/wcp-vmf
            # (the card only for wcp-audio.txt; the VMF log goes into RAM and onto the card with the other logs)
            echo "WCP_CARD_DIR=$C"
            # Sound: opus is the default: over Wi-Fi the iPhone wants AAC/Opus, the
            # radio plays PCM only, so wcpd decodes. A wcp-audio.txt on the card (e.g. "pcm") still decides.
            [ -f "$C/wcp-audio.txt" ] || echo WCP_AUDIO=opus
            echo WCP_VMF_LOG=$T/vmf.log
            # standby: the session ends, none starts until the radio wakes (the watcher below writes the file)
            echo WCP_POWER_FILE=$T/power
            # seconds a running session is kept through a standby (0: ended at once, wcp-nokeep)
            echo WCP_STANDBY_KEEP=$KEEP
            echo WCP_EARLY_SECS=$EARLY
            echo WCP_SKIPENC=$SKIPENC
            echo WCP_BJLOCAL=$BJLOCAL
            echo WCP_VMF_STEP_MS=$VSTEP
            # Bluetooth dropped after disableBluetooth
            echo WCP_BTDROP=1
            # (stock routes) TCP quick ACK, the per-hitch log, the bt spy, the quiet Bluetooth, new
            # phones only via Add phone, the 42:2 name, the safety net and the neighbour entries: wcpd's defaults (on)
            # keep-awake, only when a wcp-ap.txt word turned it on: <ms>[:silent][:vo]
            [ -z "$KAMS" ] || echo "WCP_KEEPAWAKE=$KAMS$KASIL$KAVO"
            [ -z "$NRDONE" ] || echo WCP_NET_RENEWED=1
            [ -z "$NFAST" ] || echo "WCP_NET_FIRE=$NFAST"
        }
    } > ${R}/tmp/run/wcp/ap.env
}
BT=
WANTBT=
# translator mode: before the access point, so Bluetooth and the iPhone's iAP2 setup run while hostapd starts
# (~3 s sooner); wcpd holds the Wi-Fi details until $T/ap-ready (ap_addr) says the access point is up
# $1 = fw: only the Bluetooth firmware (the access point next, then bt_first again for wcpd)
BTFWD=
bt_first() {
    if [ -z "$PASS" ]; then
        [ "${1:-}" = fw ] || say "== no Wi-Fi password, pairing skipped"
    elif [ -e ${R}/sys/class/bluetooth/hci0 ]; then
        [ -n "$BTFWD" ] || ! ebtuse || BTFWD=1   # the early dongle start loaded it (exit 0, the same dongle)
        if [ -z "$BTFWD" ]; then
            [ -n "$APPAR" ] || eup_wait "before the Bluetooth firmware"
            say "== $(upt) Bluetooth firmware"
            tlim 30 $X/rtk-btfw hci0 $X/rtl8821c_fw.bin $X/rtl8821c_config.bin >> "$L" 2>&1   # (30 s at most, as dongle_up)
            say "  $(upt) exit $?${TLIMW:+ ($TLIMW)}"
            BTFWD=1
        fi
        [ "${1:-}" != fw ] || return 0
        mkdir -p ${R}/pss2/wcp
        wenv
        : > $T/wcpd.log
        WANTBT=1
        start_wcpd
    else
        say "== no hci0, pairing skipped"
    fi
}
AP=
APGONE=
BTGONE=
# normal mode: no card copy before the access point and wcpd are up (~2.5 s on a "sync" card; RAM keeps it all)
# the start-up programs checked in the background since the test's start: waited for here (wcpd, the Bluetooth
# files, wcp-vmf, hostapd); one that does not match stops the start. Then the load log in the background.
syswrite
fneed bt "Bluetooth and wcpd" || startfail

fneed ap "the access point" || startfail
ll_start
rm -f $T/ap-ready
bt_first
if [ -z "$PASS" ]; then
    say "== no Wi-Fi password, access point skipped"
elif [ -e ${R}/sys/class/net/wlan0 ]; then
    eup_wait "before hostapd"
    say "== $(upt) access point"
    if ap_tries; then
        ap_addr
        wcountry "access point up"
    fi
else
    say "== no wlan0, access point skipped"
fi
[ -z "$DHCP" ] || ls_start

# ---- standby (docs/install.md "Standby"): a watcher (wcpd --power-watch, its own
# wcp-vmf on VMF group 12) keeps $T/power: "state=standby" when the radio's power manager reports standby (car
# off), "state=awake" otherwise. wcpd (translator) ends a running CarPlay session at once and starts none while in
# standby. This script keeps Wi-Fi and Bluetooth up for the grace time (WCP_STANDBY_GRACE, default 120 s, or
# the first line of wcp-standby.txt on the card: 0 to 3600), so the iPhone can come back if the car is switched on
# again; after it, both go off; if the radio wakes later within the test's time, they come back.
# Whether Linux keeps running in standby at all (or the radio's VIP cuts the power) is unknown: car only.
PW=
PSTATE=awake
SBFOR=0; SB0=0
DOWN=
# seconds in standby for the log: by the clock (the loop's tick count reads low: "about 0 s" for 4 s)
sbsecs() { _d=$(( $(uptint) - SB0 )); [ $_d -gt $SBFOR ] 2>/dev/null && echo $_d || echo $SBFOR; }
# wcpd, Bluetooth and the access point off (the standby's switch-off; also before a short standby's restart)
sb_off() {
    DOWN=1
    ls_stop "standby"
    stop_wcpd
    hci_down
    [ -n "$AP" ] && { say "== Wi-Fi log until now"; cat $T/hostapd.log >> "$L" 2>/dev/null; }
    ap_down
    DUP=; DGONE=
}
power_tick() { # $1 = seconds since the last call
    [ -n "$PW" ] || return 0
    # (_ps, not st: st is the main loop's round length; overwriting it would end
    # every round after one tick with the standby watcher)
    _ps=; _pu=; _pmo=
    [ -f $T/power ] && while IFS='=' read k v; do [ "$k" = state ] && _ps=$v; [ "$k" = up ] && _pu=$v; [ "$k" = mode ] && _pmo=$v; done < $T/power
    # the file is rewritten only when the state changes: a new up= while it says awake, as this
    # script does, is a standby that came and went between two ticks (seen on the car: one missed behind a 3.2 s card copy);
    # mode "-" = the watcher's own first write at its start, not a change
    if [ "$_ps" = awake ] && [ $PSTATE = awake ] && [ -n "$PUP" ] && [ -n "$_pu" ] && [ "$_pu" != "$PUP" ] && [ "${_pmo:--}" != - ]; then
        say "== $(upt) a standby and a wake came between two looks (the standby watcher's state changed at up=$_pu): handled as a wake"
        if [ -n "$BT" ] && [ -z "$DOWN" ] && { [ -n "$SESS" ] || [ -f $T/wireless-session ] || { [ -n "$SAGO" ] && [ "$SAGO" -le 6 ]; }; }; then WAKE0=$(uptint); WAKED=0; fi
        PWAKEU=$(uptint)
    fi
    [ -z "$_pu" ] || PUP=$_pu
    if [ "$_ps" = standby ] && [ $PSTATE = awake ]; then
        PSTATE=standby; SBFOR=0; SB0=$(uptint); lpset standby
        # was a wireless session running? Then a wake within the grace time restarts the dongle side: the
        # iPhone keeps its Bluetooth link and never starts a new session by itself (seen on the car: a 3 s off/on, no CarPlay)
        # (wcpd takes the flag away when the session ends, which can be just before this tick)
        SBSESS=; { [ -n "$SESS" ] || [ -f $T/wireless-session ] || { [ -n "$SAGO" ] && [ "$SAGO" -le 6 ]; }; } && SBSESS=1
        if [ -n "$SBSESS" ] && [ "$KEEP" -gt 0 ] 2>/dev/null; then
            say "== $(cat ${R}/proc/uptime) standby: the radio went to standby (car switched off?). The wireless CarPlay session is kept (as with a cable) and Wi-Fi and Bluetooth stay on for $GRACE s"
        else
            say "== $(cat ${R}/proc/uptime) standby: the radio went to standby (car switched off?). A wireless CarPlay session ends; Wi-Fi and Bluetooth stay on for $GRACE s"
        fi
        copylogs; PMAGO=0
    elif [ "$_ps" = awake ] && [ $PSTATE = standby ]; then
        PSTATE=awake; lpset awake; LDDONE=; PWAKEU=$(uptint)
        [ -n "$WLPAUSE" ] && WLPWAKE=1   # a Disconnect pause ends with the wake (the next drive); uitick starts it
        if [ -n "$DOWN" ]; then
            say "== $(cat ${R}/proc/uptime) awake again after about $(sbsecs) s: Wi-Fi and Bluetooth come back"
            DOWN=
            # the same start as after a replug, for the dongle as it is now (none there: the replug check
            # starts it once it comes)
            dnow
            if [ "${DNOW%%:*}" != nn ]; then
                DGONE=; DUP=1; DHAVE=$DNOW; RLAST=$DNOW
                dongle_up "awake again"
                [ -n "$BT" ] && say "wcpd started again (pid $BT)"
            fi
        elif [ -n "$SBSESS" ] && [ -n "$BT" ]; then
            # no restart here: wcpd keeps the session through the standby (KEEP) or calls the iPhone again at
            # once on the wake (wcpd's own power watch). Only if no session has come WCHK s after the wake does
            # wake_tick restart Wi-Fi and Bluetooth (the way seen working in the car)
            WAKE0=$(uptint); WAKED=0
            if [ -f ${R}/tmp/wcp/wireless-session ]; then
                say "== $(cat ${R}/proc/uptime) awake again after about $(sbsecs) s (within the grace time): the wireless session was kept (step 1); if it is gone within ${WCHK:-10} s, wcpd calls the iPhone again (step 2), then Wi-Fi and Bluetooth restart (step 3)"
            else
                say "== $(cat ${R}/proc/uptime) awake again after about $(sbsecs) s (within the grace time): the session ended in the standby; wcpd calls the iPhone again (step 2); no session within ${WCHK:-10} s: Wi-Fi and Bluetooth restart (step 3)"
            fi
        else
            say "== $(cat ${R}/proc/uptime) awake again after about $(sbsecs) s (within the grace time): nothing was switched off"
        fi
        SBSESS=
        copylogs
    elif [ $PSTATE = standby ] && [ -z "$DOWN" ]; then
        SBFOR=$((SBFOR+$1))
        if [ $SBFOR -ge $GRACE ]; then
            say "== $(cat ${R}/proc/uptime) still in standby after $GRACE s: Wi-Fi access point and Bluetooth off"
            sb_off
            copylogs
        fi
    elif [ $PSTATE = standby ]; then
        SBFOR=$((SBFOR+$1))
    fi
}

# any power mode other than RUN (3) new in the standby watcher's log (power.log: TEMP_ON as the key is turned
# off, STANDBY, OFF_USER, ...): the logs onto the card at once, at most once per 10 s. Seen on the car: the radio went
# from RUN to TEMP_ON (still "awake" for the state file) and lost power; the card missed its last ~30 s. Built-ins
# only (power.log has a few lines per drive).
PLN=0; PMAGO=99; PWAKEU=; PUP=
pmtick() { # $1 = seconds since the last call
    PMAGO=$((PMAGO + $1))
    [ -n "$PW" ] && [ -f $T/power.log ] || return 0
    _pn=0; _pm=
    while IFS= read -r _x; do
        _pn=$((_pn + 1))
        [ $_pn -gt $PLN ] || continue
        case "$_x" in *"12:1 mode 3 "*) ;; *"12:1 mode "*) _pm=${_x#*12:1 mode }; _pm=${_pm%%)*}; _pm="$_pm)" ;; esac
    done < $T/power.log
    # (a new power.log, e.g. the watcher started again: read from its start)
    [ $_pn -ge $PLN ] && PLN=$_pn || { PLN=0; return 0; }
    [ -n "$_pm" ] && [ $PMAGO -ge 10 ] || return 0
    PMAGO=0
    # the mode lines that come with a wake (TEMP_ON as the radio wakes): no forced copy then (it held
    # the iPhone's resume and hid a standby); within 10 s of a wake, or while the wake is not taken yet
    if pwoke || { [ -n "$PWAKEU" ] && [ $(( $(uptint) - PWAKEU )) -lt 10 ]; }; then say "== $(upt) power mode $_pm with a wake: no forced card copy"; return 0; fi
    say "== $(upt) power mode $_pm: the logs onto the card now (the car may be switching off)"
    copylogs force
}

# after a wake with a session before the standby: a session there (the kept one or a new one) by WCHK s after
# the wake -> said once, done; none -> a restart of Wi-Fi and Bluetooth (step 3). Each tick.
WAKE0=
wake_tick() {
    [ -n "$WAKE0" ] || return 0
    [ "$PSTATE" = awake ] || { WAKE0=; return 0; }
    # (counted in ticks, as the grace time: the uptime alone can stand still where it is faked)
    WAKED=$((WAKED + ${1:-1})); _d=$(( $(uptint) - WAKE0 )); [ $_d -gt $WAKED ] 2>/dev/null || _d=$WAKED
    if [ -f ${R}/tmp/wcp/wireless-session ]; then
        say "== $(cat ${R}/proc/uptime) wireless session there $_d s after the wake (no restart needed)"
        WAKE0=
    elif [ $_d -ge ${WCHK:-10} ]; then
        WAKE0=
        say "== $(cat ${R}/proc/uptime) no wireless session $_d s after the wake: Wi-Fi and Bluetooth restarted so the iPhone is called again (step 3: restart both)"
        sb_off
        dnow
        if [ "${DNOW%%:*}" != nn ]; then
            DGONE=; DUP=1; DHAVE=$DNOW; RLAST=$DNOW
            dongle_up "no session after the wake"
            [ -n "$BT" ] && say "wcpd started again (pid $BT)"
        fi
        DOWN=
    fi
}

# The test runs its full time also without the dongle (nothing to pair then): the load log measures the radio as it
# is used (FM, USB music, cable CarPlay).
pw_start() {
    [ -z "$PW" ] || return 0
    hmiwait "the standby watcher (VMF)"
    if [ -x $X/wcp-vmf ]; then
        : > $T/power.log; $X/wcpd --power-watch $T/power $X/wcp-vmf >> $T/power.log 2>&1 &
        PW=$!
        say "== standby watcher started (pid $PW); grace time $GRACE s"
    else
        say "== no wcp-vmf: standby cannot be seen in this test"
    fi
}
# the dongle's start after a replug, a late plug-in or a wake-up from standby (see replug above). Bounded: the
# firmware loader 30 s, each access point try 15 s; never twice at once (DUP, set by the callers).
dongle_up() { # $1 = why
    setapply   # a stored channel / Keep connected change (nothing unless one is pending)
    ssidset log   # a new car name's Wi-Fi name (nothing runs now)
    RPEND=
    # any start but the safety net's own restart is a new attempt for it (wenv: WCP_NET_RENEWED)
    [ -n "$NRKEEP" ] || NRDONE=; NRKEEP=
    [ -z "$WLOFF" ] || { say "== $(upt) $1: wireless is off (from the screen): nothing started"; DUP=; return 0; }
    say "== $(upt) $1: Bluetooth firmware, access point, wcpd"
    STARTING=1; syswrite   # (the screen shows "starting" at once)
    BTFW=0
    if [ -e ${R}/sys/class/bluetooth/hci0 ]; then
        # (into a file, not $(...): busybox timeout's watcher keeps a pipe open until its whole limit is over)
        # one more try 2 s later if it fails (a fresh controller may not be ready yet; on a patched one it does nothing)
        for _try in 1 2; do
            $B timeout -s KILL 30 $X/rtk-btfw hci0 $X/rtl8821c_fw.bin $X/rtl8821c_config.bin > $T/btfw.out 2>&1; _rc=$?
            say "  $(upt) Bluetooth firmware (try $_try): exit $_rc"; $B head -c 2000 $T/btfw.out >> "$L" 2>/dev/null; rm -f $T/btfw.out
            [ $_rc = 0 ] && break
            [ $_try = 2 ] || sleep 2
        done
        BTFW=$_rc
        [ $_rc = 0 ] || say "  Bluetooth firmware FAILED (exit $_rc): wcpd starts anyway, but the iPhone will probably not find the radio"
    fi
    # wcpd before the access point, as at the cold start (bt_first): ap_down removed
    # $T/ap-ready, so wcpd holds the Wi-Fi details until ap_up writes the real channel there
    if [ -e ${R}/sys/class/bluetooth/hci0 ]; then
        [ -n "$WANTBT" ] || { mkdir -p ${R}/pss2/wcp; WANTBT=1; }
        wenv
        start_wcpd; NFAST=   # the resume's short safety-net wait went to this wcpd only
        say "  $(upt) wcpd started (pid $BT)"
    else
        say "  no hci0: no Bluetooth, no wcpd"
    fi
    if ap_up; then
        ls_start
    fi
    # a dongle seen only now: the standby watcher, the end of the test stops it all, quicker looks
    if [ -z "$DONGLE" ] && [ -n "$BT$DHCP" ]; then DONGLE=1; pw_start; TICK=2; fi
    STARTING=; syswrite
}
dongle_down() { # $1 = why
    wterm
    sessoff "$1"
    say "== $(upt) $1: wcpd and the access point stop (the drivers stay loaded)"
    ls_stop "dongle gone"
    stop_wcpd
    [ -n "$AP" ] && { say "== Wi-Fi log until now (its last 60 lines)"; $B tail -n 60 $T/hostapd.log >> "$L" 2>/dev/null; }
    ap_down
    say "  $(upt) stopped"
}
# ---- Wireless on/off and restart from the screen (requests, see sysw at the top), the sys-state each tick.
# Wireless off: the same stop as the standby's (wcpd, Bluetooth, the access point, the log page), this script
# carries on (the screen keeps its status; the logs go onto the card at once), and normal mode is off from the next
# start too (as wcp-off). Wireless on: normal mode on again and the dongle's start (now, or at the wake, or once the
# dongle is plugged in). Restart: the dongle's stop and start, without the knobs.
WLOFF=; WLPAUSE=; WLPWAKE=
# wl_off pause: Disconnect tapped during a wireless session (our screen took the tap from the radio, whose own
# Disconnect may cut the USB port's power): the same stops, the dongle keeps power, but only for this start (the mode
# file stays); Wireless on, the wake (power_tick) or the next start end it
wl_off() { # $1 = pause or empty
    [ -z "$WLOFF" ] || { say "  wireless is off already"; return 0; }
    WLOFF=1; [ "$1" = pause ] && WLPAUSE=1; syswrite   # (wireless=off on the screen at once, before the stops)
    if [ -n "$WLPAUSE" ]; then
        plog "wireless PAUSED (Disconnect on the screen during a wireless session): stopped until Wireless on, the wake or the next start"
        say "== $(upt) wireless PAUSED (Disconnect on the screen): wcpd, Bluetooth and the access point stop; the dongle keeps power; this script carries on"
    else
    nmset off || plog "wireless OFF from the screen: /pss2/wcp/mode could NOT be written (on again at the next start)"
    plog "wireless OFF from the screen: stopped; off from the next start too (Wireless on turns it on)"
    say "== $(upt) wireless OFF from the screen: wcpd, Bluetooth and the access point stop; this script carries on"
    fi
    wterm
    sessoff "wireless off"
    ls_stop "wireless off"
    stop_wcpd
    hci_down
    ap_down
    DUP=; DGONE=
    if [ -n "$WLPAUSE" ]; then status "$ID8 up=$(upt): wireless CarPlay PAUSED (Disconnect on the screen; back with Wireless on, the wake or the next start)"
    else status "$ID8 up=$(upt): wireless CarPlay OFF from the screen (also at the next starts; Wireless on turns it on again)"; fi
    syswrite
    copylogs
}
wl_on() { # $1 = why
    [ -n "$WLOFF" ] || { say "  wireless is on already"; return 0; }
    # (seen on the car: after Disconnect then Wireless on the iPhone joined our Wi-Fi but opened no CarPlay, 3 of
    # 3 times; only the safety net's Off then On helped, ~40 s) a resume from the pause: wcpd's safety net fires after
    # 8 s, not 20 (one restart; WCP_NET_FIRE for this start of wcpd only)
    [ -z "$WLPAUSE" ] || NFAST=8
    WLOFF=; WLPAUSE=
    nmset normal || plog "wireless ON: /pss2/wcp/mode could NOT be written"
    plog "wireless ON ($1)"
    say "== $(upt) wireless ON ($1)"
    if [ "$PSTATE" = standby ]; then DOWN=1; say "  in standby: it starts at the wake"; return 0; fi
    dnow
    case "${DNOW%%:*}" in
        nn) RLAST=$DNOW; RSEEN=0; say "  no dongle now: it starts once the dongle is plugged in" ;;
        *) DGONE=; DUP=1; DHAVE=$DNOW; RLAST=$DNOW; DOWN=; dongle_up "wireless on ($1)" ;;
    esac
    status "$ID8 up=$(upt): wireless CarPlay ON again ($1)"
}
wl_restart() { # $1 = auto: wcpd's safety net asked (nwtick), else from the screen
    _wr="restart from the screen"; [ "$1" = auto ] && _wr="automatic restart (wcpd's safety net)"
    [ -z "$WLOFF" ] || { say "  wireless is off: not restarted (Wireless on starts it)"; return 0; }
    [ -z "$DOWN" ] || { say "  in standby with Wi-Fi and Bluetooth off: not restarted (the wake starts them)"; return 0; }
    STARTING=1; syswrite   # ("starting" on the screen at once, before the stops)
    dongle_down "$_wr"; DUP=; DGONE=
    # the same as Off then On, which reconnected on the car where a softer restart did not: Bluetooth off
    # too, and Wi-Fi gone long enough (8 s) for the iPhone to drop the session it had (Bluetooth kept up and
    # Wi-Fi down only ~2.4 s: the iPhone joined again but never opened CarPlay)
    hci_down
    say "  $(upt) Wi-Fi and Bluetooth off: 8 s before the start (as Off then On)"
    sleep 8
    dnow
    case "${DNOW%%:*}" in
        nn) STARTING=; RLAST=$DNOW; RSEEN=0; say "  no dongle now: it starts once the dongle is plugged in" ;;
        *) DGONE=; DUP=1; DHAVE=$DNOW; RLAST=$DNOW
           # the new wcpd learns that this was the safety net's one restart (WCP_NET_RENEWED=1)
           [ "$1" = auto ] && { NRDONE=1; NRKEEP=1; }
           dongle_up "$_wr" ;;
    esac
    if [ "$1" = auto ]; then status "$ID8 up=$(upt): Wi-Fi and Bluetooth restarted by themselves (the iPhone joined but did not open CarPlay)"
    else status "$ID8 up=$(upt): wireless restarted from the screen"; fi
}
# wcpd's safety net (src/wcpd/src/netwatch.rs): the iPhone took the Wi-Fi details, is on our access point, but opened
# no CarPlay connection for 20 s. wcpd writes its own request file (not the screen's): one line "wireless-renew <why>".
# Done here as the screen's Restart (Off, 8 s, On), not while wireless is off or paused, in standby, with a cable
# iPhone or a running wireless session, and at most NRMAX times without a session in between (wcpd itself asks once
# per attempt: the new wcpd gets WCP_NET_RENEWED=1 and shows "did not answer" instead of asking again). Built-ins
# only while there is no request.
NRQ=${R}/tmp/run/wcp/wcpd-request
NFAST=; NRDONE=; NRKEEP=; NRN=0; NRMAX=${WCP_NETRENEW_MAX:-3}
nwtick() {
    [ -e ${R}/tmp/wcp/wireless-session ] && NRN=0   # (the cap counts restarts without a session in between)
    [ -f $NRQ ] || return 0
    _nr=; { read -r _nr < $NRQ; } 2>/dev/null; rm -f $NRQ
    _nr=${_nr%"$CR"}
    case "$_nr" in
        wireless-renew*) ;;
        *) say "== $(upt) request from wcpd '$_nr': not known, ignored"; return 0 ;;
    esac
    say "== $(upt) wcpd's safety net asks for an automatic Off then On:${_nr#wireless-renew}"
    _nn=
    if [ -n "$WLOFF" ]; then _nn="wireless is off or paused from the screen"
    elif [ -n "$DOWN" ] || [ "$PSTATE" = standby ]; then _nn="standby"
    elif usb0up; then _nn="a cable iPhone is connected"
    elif [ -e ${R}/tmp/wcp/wireless-session ]; then _nn="a wireless session is running"
    elif [ $NRN -ge $NRMAX ]; then _nn="$NRMAX automatic restarts in this start already"; fi
    if [ -n "$_nn" ]; then say "  not done: $_nn"; return 0; fi
    NRN=$((NRN + 1))
    plog "automatic Off then On ($NRN in this start): the iPhone joined Wi-Fi but did not open CarPlay"
    wl_restart auto
}
UIH=; uiinst && UIH=1
vers
uitick() {
    vsave

    if [ -n "$WLPWAKE" ]; then WLPWAKE=; [ -n "$WLPAUSE" ] && wl_on "the wake after a Disconnect pause"; SYSL=; fi
    # our screen's Forget when wcpd did not answer: done here only while wcpd is not running (off, paused, ...)
    if fgread; then
        say "== $(upt) Forget from the screen (wcpd did not answer it)"
        if wforget "$FGA"; then say "  phone removed: $WFR"; plog "Forget from the screen while wcpd was not running: phone removed: $WFR"
        else say "  NOT done: $WFR"; plog "Forget from the screen while wcpd was not running: NOT done: $WFR"; fi
    fi
    setread   # the settings page's request
    if reqread; then
        say "== $(upt) request from the screen: $RQW"
        case "$RQW" in
            wireless-off) wl_off ;;
            wireless-pause) wl_off pause ;;
            wireless-on) wl_on "from the screen" ;;
            wireless-restart) wl_restart ;;
            wireless-renew) say "  (wcpd's own request, not the screen's: ignored here)" ;;
            *) say "  not a known request: ignored" ;;
        esac
        SYSL=
    fi
    syswrite
}
DONGLE=; [ -n "$BT$DHCP" ] && DONGLE=1
if [ -n "$DONGLE" ]; then
    pw_start; carnow
    say "pair your iPhone with $CARNOW now (normal mode: no end)"
    status "$ID8 up=$(upt): dongle: Wi-Fi access point $([ -n "$DHCP" ] && echo "up (channel ${CHANNEL:-?})" || echo "NOT up"), Bluetooth $([ -n "$BT" ] && echo "starting ($CARNOW; a next line says when it is visible)" || echo "NOT on"); normal mode (no end)"
    TICK=${TICK:-2}
else
    status "$ID8 up=$(upt): no dongle seen (no wlan0, no hci0): nothing to pair; normal mode runs on (a dongle plugged in now is started by itself)"
    say "== no Wi-Fi access point and no Bluetooth (no dongle?): nothing to pair; normal mode runs on (a dongle plugged in now is started by itself)"
    # little to watch between the copies: one sleep per 10 s (the driver CD, wlan0/hci0: built-ins only; fewer
    # processes started while the load is measured)
    TICK=${TICK:-10}
    # the screen's requests within about 2 s
    [ -z "$UIH" ] || TICK=2
fi
STARTING=; uitick
# the dongle the programs were started for (tried with a password and a dongle there), for the replug check
dnow; RLAST=$DNOW
[ -n "$PASS" ] && [ "${DNOW%%:*}" != nn ] && { DGONE=; DUP=1; DHAVE=$DNOW; }
threads "the main loop's start"
say "== radio CarPlay start so far (the race poller's log, $RACEL):"; racelog
n=0
# normal mode: logs onto the card every 30 s; the CarPlay session's start and end into the radio's short log
NMEVERY=30
SESS=
NSESS=
nmsess() { # (NSESS, its own: sharing wtick's SESS gives no "started" line and a wrong length)
    if [ -e ${R}/tmp/wcp/wireless-session ]; then
        [ -n "$NSESS" ] || { NSESS=$(uptint); plog "wireless CarPlay session started"; }
    elif [ -n "$NSESS" ]; then
        plog "wireless CarPlay session ended after $(( $(uptint) - NSESS )) s"; NSESS=
    fi
}
LOWSAID=
# Rounds of at most 30 s (STEP) until the test's end time (ENDT, uptime); the logs go onto the card at NEXTC (uptime):
# 30 s after the test's start, then every 60 s. ROUNDS (tests only) fixes the number of rounds instead (copies then
# after the 1st round and every 2nd).
NEXTC=$((TB0 + 30)); [ $NEXTC -gt $(uptint) ] || NEXTC=$(( $(uptint) + 1 ))
# whatever ends this script from here (exit, TERM, HUP, INT): the session's priority changes put back
trap 'sessoff "this script ends"' EXIT
trap 'exit 1' TERM HUP INT
while [ $n -lt ${ROUNDS:-100000} ]; do
    st=${STEP:-30}
    if [ -z "$ROUNDS" ]; then
        upti; now=$UPI; rem=$((ENDT - now)); [ $rem -gt 0 ] || break   # (upti, no subshell)
        [ $rem -lt $st ] && st=$rem
        nc=$((NEXTC - now)); [ $nc -ge 1 ] || nc=1
        [ $nc -lt $st ] && st=$nc
    fi
    tk=$TICK; [ $tk -le $st ] || tk=$st
    s=0
    while [ $s -lt $st ]; do
        # the dongle out after the replug check's stop: a look every second for a minute, so it starts soon when back
        RPTK=$tk; if [ -n "$RPEND" ]; then upti; [ $((UPI - RPEND)) -ge 60 ] || RPTK=1; fi
        if [ -n "$UIH" ]; then rsleep $RPTK uitick; else fsleep $RPTK; fi; s=$((s+RPTK))

        sesstick $RPTK
        power_tick $RPTK
        pmtick $RPTK
        wake_tick $RPTK
        wtick $RPTK
        gone; btvis; ap_tick $RPTK
        nmsess
        sesstick 0
        latetick $RPTK
        nwtick
        # the last drive's logs at standby, once the session is over
        [ "$PSTATE" = standby ] && [ -z "$LDDONE" ] && [ ! -e $T/wireless-session ] && lastdrive
        uitick
    done
    gone
    irqsnap
    linkstats
    [ -n "$LS" ] && [ -f "$C/wcp-nologpage" ] && { ls_stop "the log page off (settings page)"; LSOFF=1; }
    # wcp-off on the card being written (a card put in later: nmcard looks at its switches at once)
    [ -n "$NCARD" ] && [ -f "${R}$NCARD/wcp-off" ] && nmcardfiles "$NCARD" "$NCARDOPTS"
    if [ -n "$NMOFF" ]; then say "== $(upt) wcp-off: normal mode ends"; status "$ID8 up=$(upt): normal mode OFF (wcp-off): stopping"; break; fi
    # the logs onto the card about 30 s in, then every 60 s (the end copies them again)
    if [ -z "$ROUNDS" ]; then
        upti; [ $UPI -ge $NEXTC ] && { copylogs; upti; NEXTC=$((UPI + ${NMEVERY:-60})); [ -z "$CPCUT" ] || NEXTC=$((UPI + 5)); }
    else
        [ $((n % 2)) = 0 ] && copylogs
    fi
    # The radio's /tmp is a 5 MB RAM disk shared with its own programs (we keep nothing there but one link), and
    # ours holds the logs: stop early if either runs low
    low=
    for d in ${R}/tmp $T; do
        dfree $d; free=$FREE   # (one process per folder)
        case "$free" in ''|*[!0-9]*) free=0 ;; esac
        [ "$free" -lt 1024 ] && low="$d has only ${free} KiB free"
    done
    if [ -n "$low" ]; then
        # normal mode never stops for log space: every log of ours down to its last 32 KiB (said once per start)
        trimlogs 32 0
        [ -n "$LOWSAID" ] || { LOWSAID=1; say "== $low: our logs in RAM trimmed to 32 KiB each (normal mode carries on)"; plog "low space: $low"; }
    fi
    n=$((n+1))
done
say "== $(cat ${R}/proc/uptime) end of the test"
# how this script waited: the shell's built-in sleep, or sleep processes
if [ -n "$SLB" ]; then _wm="the shell's own sleep (built in: no process per wait)"
else _wm="sleep processes (no FIFO waits, they hung on the car)"; fi
say "== waits: $_wm; screen requests looked at every $([ -n "$RSQ" ] && [ -n "$SLB" ] && echo "1 s" || echo "250 ms (usleep) outside sessions")"
dtrip "end of the test"
threads "the end of the test"
sessoff "end of the test"   # (first, before the up to 12 s wcpd stop)
if [ -n "$DONGLE" ]; then
    ls_stop "end of the test"
    stop_wcpd
    hci_down
    if [ -n "$PW" ]; then
        if ownpid $PW --power-watch; then kill $PW 2>/dev/null; sleep 1; ownpid $PW --power-watch && kill -9 $PW 2>/dev/null; zgone $PW && wait $PW 2>/dev/null
        else say "standby watcher (pid $PW) not running any more or not ours: not killed"; fi
        say "standby watcher stopped (last state: $PSTATE)"
    fi
    rm -f ${R}/tmp/wcp/wireless-session
fi
sessoff "end of the test"   # (again: nothing to do unless something came back meanwhile)
latediag "the end of the test"
# the slow diagnostics (cpsoft, spacediag) at the test's end, after our CarPlay stopped (while it is still on they
# take the core to 100 % for ~20 s), so they never compete with start-up or a session
cpsoft
spacediag
stop_load
btw_stop
copylogs all
if [ -n "$DONGLE" ]; then
    say "== pairing log"; cat $T/wcpd.log >> "$L" 2>/dev/null
    say "== address log"; cat $T/udhcpd.log >> "$L" 2>/dev/null
    ap_down
    rm -f $T/translate.log $T/wcpd.log
fi
vsave
say "== radio CarPlay start (the race poller's log at the end)"; racelog
say "== plug-in log at the end"; cat $T/devplugin.log >> "$L" 2>/dev/null
# The unpacked programs go again (about 8 MiB of RAM back; nothing of them runs any more, the kernel modules stay
# loaded). The RAM disk itself stays mounted until power-off: the plug-in bound this boot keeps the stock file's
# alias, its flag and its log there for as long as the radio's CarPlay runs (cable CarPlay included).
say "== RAM: radio's /tmp $($B df -k ${R}/tmp 2>/dev/null | { read _h; read _f _t u a _r; echo "${u:-?} KiB used, ${a:-?} free"; }); ours ($T) $($B df -k $T 2>/dev/null | { read _h; read _f _t u a _r; echo "${u:-?} KiB used, ${a:-?} free"; })"
# the background unpacking stopped if it still runs (a very short test), its result logged
bg_stop "the end of the test"; arch_note wifi
rm -rf $X $T/xa-*
say "== kernel log"; dmesg >> "$L"
say "native screen's start line at the end: $(uistate)"
endnote "the end"
cpflush; say "== DONE"
copylogs all
plog "normal mode stopped ($([ -n "$NMOFF" ] && echo "wcp-off" || echo "end of the loop"))"
status "$ID8 up=$(upt): normal mode stopped; logs on the card. Wireless CarPlay is off until the screen's Wireless > Turn on"
copylogs all
exit 0
