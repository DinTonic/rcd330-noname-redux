#!/bin/bash
# Native emulator for scripted runs: emulator/run.sh on its own pty, console appended to
# ${RCD330_NATIVE_DIR:-~/rcd330-native-emu}/run/console.log (the previous log is kept as console.log.prev), typing
# through run/in.fifo (emulator/console/type.py). Arguments go to emulator/run.sh. Blocks until the
# emulator ends (start it in the background). Stop: printf 'quit\n' | nc -U /tmp/mon.sock
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
. "$HERE/../instance.sh"   # RCD330_EMU_INSTANCE=2: ~/rcd330-native-emu-i2/run, stop via /tmp/rcd330-i2-mon.sock
if [ "$RCD330_INST" = 1 ]; then
RUN=${RCD330_NATIVE_DIR:-$HOME/rcd330-native-emu}/run
else
RUN=${RCD330_NATIVE_DIR:-$HOME/rcd330-native-emu-i$RCD330_INST}/run
fi
mkdir -p "$RUN"
cd "$RUN"
[ ! -f console.log ] || mv -f console.log console.log.prev
exec python3 "$HERE/ptyrun.py" console.log in.fifo "$HERE/../run.sh" "$@"
