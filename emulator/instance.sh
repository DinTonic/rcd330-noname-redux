# shellcheck shell=bash  (bash only: sourced by bash scripts)
# EMULATOR ONLY. Sourced by emulator/run.sh, emulator/console/boot.sh and tests/desk-test/desk-test.sh:
# which native emulator instance this is (RCD330_EMU_INSTANCE, 1 = the usual one, 2..9 = extra ones beside it,
# docs/testing.md "Two emulators at once") and which running QEMUs belong to it.
#
# Instance 1 is exactly what it always was: ~/rcd330-native-emu, /tmp/mon.sock, /tmp/qmp.sock,
# /tmp/rcd330-vipmon.sock, VNC 5900, VIP port 4444, lock /tmp/rcd330-emu.lock.
# Instance N >= 2: ~/rcd330-native-emu-iN (an APFS clone, made by emu-fast.py), /tmp/rcd330-iN-{mon,qmp,vipmon,cmd}.sock,
# VNC 5899+N, VIP port 4443+N, lock /tmp/rcd330-emuN.lock, both QEMUs started with "-name rcd330-iN".
# A QEMU belongs to instance N >= 2 when its command line holds "rcd330-iN" (its sockets and -name do); every other
# qemu-system-* belongs to instance 1, so with no extra instance running, instance 1 sees exactly what "pgrep
# qemu-system-" saw before. Works with macOS's bash 3.2.

RCD330_INST=${RCD330_EMU_INSTANCE:-1}
case "$RCD330_INST" in
[1-9]) ;;
*) echo "RCD330_EMU_INSTANCE must be 1..9 (got: $RCD330_INST)" >&2; exit 1 ;;
esac

# pids of the qemu-system-* processes (by process name, as "pgrep qemu-system-") of instance ${1:-this one}
rcd330_qemu_pids() {
    local want=${1:-$RCD330_INST} pid cmd n
    for pid in $(pgrep qemu-system- 2>/dev/null); do
        cmd=$(ps -ww -o command= -p "$pid" 2>/dev/null) || continue
        n=1
        if [[ $cmd =~ rcd330-i([0-9]+)([^0-9]|$) ]]; then n=${BASH_REMATCH[1]}; fi
        [ "$n" = "$want" ] && echo "$pid"
    done
    return 0
}

# status 0 when a QEMU of instance ${1:-this one} runs
rcd330_qemu_running() {
    [ -n "$(rcd330_qemu_pids "$@")" ]
}
