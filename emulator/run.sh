#!/bin/bash
# Runs the whole radio in the emulator natively on the Mac (after emulator/build.sh).
# Console on this terminal (type into the radio's shell), screen on VNC 127.0.0.1:5900, VIP control
# port 127.0.0.1:4444, QEMU monitor on /tmp/mon.sock (emulator/tools/screenshot.py works with it), QMP on
# /tmp/qmp.sock (emulator/tools/tap.py; another path with --qmp <sock>).
#
#   emulator/run.sh                          # plain boot
#   emulator/run.sh --usb-host 0bda:c820     # + give the Mac's USB device 0bda:c820 to the radio
#   emulator/run.sh --dry-run                # print the QEMU command lines only
#   emulator/run.sh --keep-vip-state         # keep the VIP's saved settings from the last boot
#   emulator/run.sh --incoming --keep-vip-state   # both QEMUs wait paused for a saved state
#                                  (emulator/emu-fast.py snap restore does this and loads the state)
#   emulator/run.sh --tb-size <MiB>          # TCG translation cache size (measurements only)
#
# The VIP's QEMU (rh850) gets a monitor socket too: /tmp/rcd330-vipmon.sock (RCD330_VIP_MONITOR), for snapshots.
#
# A second emulator beside this one: RCD330_EMU_INSTANCE=2 (emulator/instance.sh): native dir
# ~/rcd330-native-emu-i2 (emu-fast.py makes it, an APFS clone), sockets /tmp/rcd330-i2-{mon,qmp,vipmon}.sock (an override
# must keep "rcd330-i2-" in its name; a --cmd-sock too), VNC 127.0.0.1:5901, VIP port 4445, no --usb-host.
#
# --usb-host may be repeated; the device may also be plugged in after the start (QEMU attaches it when it
# appears). Other options go to upstream tools/run_rcd330.sh (e.g. --sd <img>, --usb <img>).
# Stop: Ctrl-C in this terminal (ends both QEMUs; Ctrl-A X does not work, the console is not muxed),
# or "quit" on the monitor socket.
set -euo pipefail
. "$(dirname "$0")/instance.sh"
bash "$(dirname "$0")/check-upstream.sh" --warn >&2 || :   # a newer emulator upstream: a warning, never a stop
if [ "$RCD330_INST" = 1 ]; then
W=${RCD330_NATIVE_DIR:-$HOME/rcd330-native-emu}
R=$W/src/rcd330-fw
MON=${RCD330_MONITOR:-/tmp/mon.sock}
QMP=${RCD330_QMP:-/tmp/qmp.sock}
VIPMON=${RCD330_VIP_MONITOR:-/tmp/rcd330-vipmon.sock}
PORTS="5900 4444"
else
W=${RCD330_NATIVE_DIR:-$HOME/rcd330-native-emu-i$RCD330_INST}
R=$W/src/rcd330-fw
MON=${RCD330_MONITOR:-/tmp/rcd330-i$RCD330_INST-mon.sock}
QMP=${RCD330_QMP:-/tmp/rcd330-i$RCD330_INST-qmp.sock}
VIPMON=${RCD330_VIP_MONITOR:-/tmp/rcd330-i$RCD330_INST-vipmon.sock}
export QEMU_VNC_PORT=$((5899 + RCD330_INST)) QEMU_VIP_PORT=$((4443 + RCD330_INST))
PORTS="$QEMU_VNC_PORT $QEMU_VIP_PORT"
[ "$(cd "$W" 2>/dev/null && pwd -P)" != "$(cd "$HOME/rcd330-native-emu" 2>/dev/null && pwd -P)" ] || {
    echo "instance $RCD330_INST must not use instance 1's native dir ($W)" >&2; exit 1; }
fi
# (instance >= 2) its sockets must carry its mark: that is how the instance's QEMUs are told apart (emulator/instance.sh)
inst_sock() {
    [ "$RCD330_INST" = 1 ] || case "$1" in */rcd330-i$RCD330_INST-*) ;; *)
        echo "instance $RCD330_INST: socket $1 must be named /tmp/rcd330-i$RCD330_INST-..." >&2; exit 1 ;; esac
}
inst_sock "$MON"; inst_sock "$QMP"; inst_sock "$VIPMON"
# RCD330_EMU_FW: the update to run, 5614 (the default) or 5624 (its own cache folder, emulator/build.sh)
case "${RCD330_EMU_FW:=5614}" in 5614|5624) ;; *) echo "RCD330_EMU_FW: 5614 or 5624 (got: $RCD330_EMU_FW)" >&2; exit 1 ;; esac
FW=$R/original-fw/std_plus_pss-6.5inch_${RCD330_EMU_FW}_VW_PQ_ROW.tar
[ -e "$FW" ] || { echo "no $FW (RCD330_EMU_FW=$RCD330_EMU_FW emulator/build.sh)" >&2; exit 1; }
[ -x "$R/qemu/build/qemu-system-arm" ] || { echo "run emulator/build.sh first" >&2; exit 1; }

EXTRA=""
NHOST=0
ARGS=()
DRY=0
KEEPVIP=0
VIPEXTRA=""
while [ $# -gt 0 ]; do
    case "$1" in
    --usb-host)
        [ "$RCD330_INST" = 1 ] || { echo "instance $RCD330_INST: no --usb-host (USB passthrough only on instance 1)" >&2; exit 1; }
        [[ "${2:-}" =~ ^([0-9a-fA-F]{4}):([0-9a-fA-F]{4})$ ]] || { echo "--usb-host needs VID:PID (hex), e.g. 0bda:c820" >&2; exit 1; }
        # never a device on the never-list (your own USB stick etc.): one vid:pid per line in
        # tests/desk-test/usb-never.local (gitignored, '#' starts a comment), the same list the desk test uses
        _uid=$(printf %s "$2" | tr A-F a-f); _unl=$(dirname "$0")/../tests/desk-test/usb-never.local
        if [ -f "$_unl" ] && sed 's/#.*//' "$_unl" | tr 'A-F' 'a-f' | tr -s ' \t' '\n\n' | grep -qx "$_uid"; then
            echo "--usb-host $2: refused, it is on the never-list (tests/desk-test/usb-never.local)" >&2; exit 1; fi
        EXTRA="$EXTRA -device usb-host,vendorid=0x${BASH_REMATCH[1]},productid=0x${BASH_REMATCH[2]},bus=usb-bus.0,id=hostusb$NHOST"
        NHOST=$((NHOST + 1))
        shift 2 ;;
    --dry-run) DRY=1; ARGS+=("$1"); shift ;;
    --keep-vip-state) KEEPVIP=1; shift ;;
    --incoming)   # both QEMUs start paused and wait for a saved state (QEMU's migrate_incoming), see emu-fast.py
        EXTRA="$EXTRA -S -incoming defer"; VIPEXTRA="-S -incoming defer"; shift ;;
    --tb-size)
        [[ "${2:-}" =~ ^[0-9]+$ ]] || { echo "--tb-size needs MiB" >&2; exit 1; }
        EXTRA="$EXTRA -accel tcg,tb-size=$2"; shift 2 ;;
    --qmp) QMP=${2:?--qmp needs a socket path}; inst_sock "$QMP"; shift 2 ;;
    --qmp=*) QMP=${1#*=}; inst_sock "$QMP"; shift ;;
    --cmd-sock|--cmd-sock=*)   # passed on as before; instance >= 2: the path must carry the instance's mark
        if [ "$RCD330_INST" != 1 ]; then
            if [ "$1" = --cmd-sock ]; then inst_sock "${2:-}"; else inst_sock "${1#*=}"; fi
        fi
        ARGS+=("$1"); shift ;;
    *) ARGS+=("$1"); shift ;;
    esac
done

# instance >= 2: both QEMUs get "-name rcd330-iN" (how its processes are found, emulator/instance.sh)
[ "$RCD330_INST" = 1 ] || { EXTRA="$EXTRA -name rcd330-i$RCD330_INST"; VIPEXTRA="$VIPEXTRA -name rcd330-i$RCD330_INST"; }
if [ "$DRY" = 0 ]; then
    # One emulator at a time (the Docker one included), and the ports must be free.
    if command -v docker >/dev/null && docker ps --format '{{.Names}}' 2>/dev/null | grep -qx rcd330-emu; then
        echo "the Docker emulator (rcd330-emu) is running; stop it first" >&2; exit 1
    fi
    # (macOS cuts process names to 15 characters: "qemu-system-rh8", so -x qemu-system-rh850 never matches)
    # (only this instance's QEMUs count: emulator/instance.sh; with no other instance running that is every qemu-system-*)
    if rcd330_qemu_running; then
        echo "another qemu-system-arm/rh850 is already running" >&2; exit 1
    fi
    for p in $PORTS; do
        if lsof -nP -iTCP:$p -sTCP:LISTEN >/dev/null 2>&1; then echo "TCP port $p is in use" >&2; exit 1; fi
    done
fi

cd "$R"
# (not in --dry-run: a running emulator's sockets must stay; deleting the path cuts it off from its monitor)
# Checked again here, right before the rm.
if [ "$DRY" = 0 ]; then
    rcd330_qemu_running && { echo "a qemu-system-* is running; not touching $MON / $QMP" >&2; exit 1; }
    rm -f "$MON" "$QMP" "$VIPMON"
fi
# Start from the clean VIP data flash (saved settings) unless --keep-vip-state: a QEMU killed mid-write can
# leave changed settings behind (seen: menus came up in Chinese after an aborted boot).
C=$R/build/cache/std_plus_pss-6.5inch_${RCD330_EMU_FW}_VW_PQ_ROW
if [ "$DRY" = 0 ] && [ "$KEEPVIP" = 0 ] && [ -f "$C/vip_dflash.bin.orig" ]; then
    cp "$C/vip_dflash.bin.orig" "$C/vip_dflash.bin"
fi
# Same as emulator/docker-run.sh: keep stdin for QEMU (<&0) so typing reaches the radio's console (upstream has
# had the <&0 itself since rcd330-fw ae7adf5; the first edit then matches nothing and changes nothing).
# Second edit: RCD330_EXTRA_ARGS (word-split, no spaces inside an argument) is added to the QEMU command.
# Third edit: the VIP's QEMU gets a monitor socket instead of "-monitor none", plus RCD330_VIP_EXTRA_ARGS.
sed -e 's|^\( *\)"\${QEMU_CMD\[@\]}" &$|\1"${QEMU_CMD[@]}" <\&0 \&|' \
    -e 's|^    -serial stdio$|    -serial stdio ${RCD330_EXTRA_ARGS:-}|' \
    -e 's|^    -monitor none$|    -monitor ${RCD330_VIP_MON_ARG:-none} ${RCD330_VIP_EXTRA_ARGS:-}|' \
    tools/run_rcd330.sh > tools/run_rcd330_native.sh
grep -q 'RCD330_EXTRA_ARGS' tools/run_rcd330_native.sh || { echo "upstream run_rcd330.sh changed; update this script" >&2; exit 1; }
grep -q 'RCD330_VIP_MON_ARG' tools/run_rcd330_native.sh || { echo "upstream run_rcd330.sh changed (VIP monitor line); update this script" >&2; exit 1; }
chmod +x tools/run_rcd330_native.sh
RCD330_VIP_MON_ARG="unix:$VIPMON,server=on,wait=off" RCD330_VIP_EXTRA_ARGS="$VIPEXTRA" \
RCD330_EXTRA_ARGS="$EXTRA" RCD330_VNC=1 RCD330_BIND=127.0.0.1 exec ./tools/run_rcd330_native.sh \
    --fw "$FW" --headless --monitor "$MON" --qmp "$QMP" ${ARGS[@]+"${ARGS[@]}"}
