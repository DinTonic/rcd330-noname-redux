#!/bin/sh
# wcp-racecalm's host tests (no radio, no emulator):
#  1. rc_core.c's matching with made-up words (test_core.c), with the host's cc;
#  2. sites.py on a small ARM program made here (fake_watcher.c: two usleep(100000) waits and one usleep(50000)),
#     when an ARM cross compiler is there (the build container): both waits found, the 50 ms one not, the header
#     compiles with the tool's structures.
# Run from anywhere: sh src/wcp-racecalm/test/run_tests.sh
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
T=$(mktemp -d /tmp/racecalm-test.XXXXXX)
trap 'rm -rf "$T"' EXIT
CC=${HOSTCC:-cc}
$CC -O2 -Wall -Wextra -I"$HERE/.." -o "$T/tcore" "$HERE/test_core.c" "$HERE/../rc_core.c"
"$T/tcore"
XCC=${XCC:-arm-linux-gnueabi-gcc-9}
if command -v "$XCC" >/dev/null 2>&1; then
    $XCC -O2 -march=armv5te -marm -no-pie -fno-pie -o "$T/fake" "$HERE/fake_watcher.c"
    python3 -I "$HERE/../sites.py" "$T/fake" /usr/bin/fake "$T/racecalm_sites.h" | tee "$T/out"
    grep -q '^sites.py: 2 usleep(100000) call(s) over [12] literal word(s); ' "$T/out" || { echo "FAIL: sites.py on the made-up program"; exit 1; }
    # (the made-up program has three usleep calls: "2 call(s)" above means the 50 ms one was left out)
    printf '#include "rc_core.h"\n#include "racecalm_sites.h"\nint main(void) { return RC_SPEC.npatch < 1; }\n' > "$T/h.c"
    $CC -Wall -I"$HERE/.." -I"$T" -o "$T/h" "$T/h.c" && "$T/h"
    # refused: a program with no such wait (the 100000 changed into 100001 in the file)
    python3 -I - "$T/fake" "$T/fake2" <<'PY'
import struct, sys
d = bytearray(open(sys.argv[1], 'rb').read())
k = 0
for i in range(0, len(d) - 3, 4):
    if struct.unpack_from('<I', d, i)[0] == 100000:
        struct.pack_into('<I', d, i, 100001); k += 1
assert k >= 1
open(sys.argv[2], 'wb').write(d)
PY
    if python3 -I "$HERE/../sites.py" "$T/fake2" /usr/bin/fake "$T/x.h" 2>"$T/err"; then echo "FAIL: sites.py took a program without the wait"; exit 1; fi
    grep -q 'no usleep(100000)' "$T/err" || { echo "FAIL: wrong refusal: $(cat "$T/err")"; exit 1; }
    echo "sites.py: made-up ARM program OK (2 waits found, 50 ms wait left out, a program without the wait refused)"
else
    echo "sites.py test skipped: no $XCC (run it in the build container)"
fi
