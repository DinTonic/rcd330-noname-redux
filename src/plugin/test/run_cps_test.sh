#!/bin/sh
# Host test of wcpbind's "cp" (src/plugin/test/cps_test.c). $1 = the radio's start_carplay.sh, read only at test time
# (default: from the update file in /fw, else "-": the made-up scripts only). Run in the build container.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
T=$(mktemp -d /tmp/cps-test.XXXXXX); trap 'rm -rf "$T"' EXIT
S=${1:-}
if [ -z "$S" ]; then
    FW=${FW:-$(ls /fw/*5624*.tar /fw/*/*5624*.tar 2>/dev/null | head -n1 || true)}
    if [ -n "$FW" ] && tar -xf "$FW" -C "$T" opt/start_carplay.sh 2>/dev/null; then S=$T/opt/start_carplay.sh; else S=-; fi
fi
gcc -O2 -Wall -Wextra -Wno-unused-function -o "$T/cps_test" "$HERE/cps_test.c" -DWCP_STOCK_SIZE=1 -DWCP_STOCK_REV='"t"' \
    -DWCP_WRAPPER_SIZE=1 -DWCP_WRAPPER_SHA256='"t"' -DWCP_CM_SIZE=1 -DWCP_CM_SHA256='"t"' -DWCP_CMLIB_SIZE=1 -DWCP_CMLIB_SHA256='"t"'
WCP_BIND_LOG=$T/log "$T/cps_test" "$S" "$T"
