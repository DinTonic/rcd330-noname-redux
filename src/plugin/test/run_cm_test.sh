#!/bin/sh
# BUILD-MACHINE TEST ONLY: wcpcm.so inside connect_mgr (boot.sh preloads it at every start) passes the radio's
# own answers through unchanged, against a stand-in libvmf_client and a made-up /sys and /tmp/wcp. Proves the rule,
# not anything about the radio. (Only the pass-through cases are kept, the cable and stock side; the empty answers
# of a wireless start are not tested here.) Run
# inside the build image:
#   docker run --rm --pull never -v "$PWD":/work -w /work rcd330-build-native sh src/plugin/test/run_cm_test.sh
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
T=$(mktemp -d /tmp/wcpcm-test.XXXXXX)
sleep 600 & SP=$!     # a live pid for the flag (this shell may be pid 1 in a container)
trap 'kill $SP 2>/dev/null; rm -rf "$T"' EXIT
mkdir -p "$T/tmp/stock" "$T/sys/bus/usb/devices" "$T/sys/class/net"
CF="-O2 -Wall -Wextra -Wno-unused-parameter"
gcc $CF -shared -fPIC -o "$T/libvmf_client.so" "$HERE/cm_vmf_stub.c"
gcc $CF -o "$T/tmp/stock/connect_mgr" "$HERE/cm_harness.c" -L"$T" -lvmf_client -Wl,-rpath,"$T"
cp "$T/tmp/stock/connect_mgr" "$T/other"
gcc $CF -shared -fPIC -fvisibility=hidden -o "$T/wcpcm.so" "$HERE/../wcpcm.c" -ldl \
    -DWCP_TMP="\"$T/tmp\"" -DWCP_SYS="\"$T/sys\""
P=0; F=0
ok() { P=$((P+1)); echo "PASS $1"; }
bad() { F=$((F+1)); echo "FAIL $1"; }
run() { LD_PRELOAD="$T/wcpcm.so" "${EXE:-$T/tmp/stock/connect_mgr}" "$@" 2>&1; }
# $1 name, $2 expected line, then the harness arguments
want() { n=$1; w=$2; shift 2; o=$(run "$@"); [ "$o" = "$w" ] && ok "$n" || bad "$n: got [$o] want [$w]"; }
dev() { mkdir -p "$T/sys/bus/usb/devices/$1"; echo "$2" > "$T/sys/bus/usb/devices/$1/idVendor"; echo "$3" > "$T/sys/bus/usb/devices/$1/idProduct"
        echo "$4" > "$T/sys/bus/usb/devices/$1/bDeviceClass"; [ -z "${5:-}" ] || { mkdir -p "$T/sys/bus/usb/devices/$1/$1:1.0"; echo "$5" > "$T/sys/bus/usb/devices/$1/$1:1.0/bInterfaceClass"; }; }
SER='sent 201:4 len 50 text "0123456789ABCDEF"'; EMPTYS='sent 201:4 len 50 text ""'
NAME='sent 201:3 len 20 text "iPhone"'
dev usb1 1d6b 0002 09 09
dev 1-1 0bda c820 ef e0
# no flag: unchanged
want "no wireless flag: serial unchanged" "$SER" 201 4 0123456789ABCDEF 50
printf 'pid=999999\nif=wlan0\nup=1.00\n' > "$T/tmp/wireless-session"
want "flag of a dead pid: serial unchanged" "$SER" 201 4 0123456789ABCDEF 50
printf 'pid=%s\nif=wlan0\nup=1.00\n' "$SP" > "$T/tmp/wireless-session"
want "already empty: unchanged" "$EMPTYS" 201 4 "" 50
want "another message (201:9): unchanged" 'sent 201:9 len 4 text "WXYZ"' 201 9 WXYZ 4
want "longer than these answers: unchanged" 'sent 201:4 len 80 text "0123"' 201 4 0123 80
EXE=$T/other want "not inside connect_mgr's copy: unchanged" "$SER" 201 4 0123456789ABCDEF 50
dev 1-1.2 1234 5678 00 08
dev 1-1.3 05ac 12a8 00 06
want "an iPhone on the cable: serial unchanged" "$SER" 201 4 0123456789ABCDEF 50
want "an iPhone on the cable: name unchanged" "$NAME" 201 3 iPhone 20
rm -rf "$T/sys/bus/usb/devices/1-1.3"
dev 1-1.3 18d1 4ee1 00 ff
want "an Android phone (not storage): unchanged" "$SER" 201 4 0123456789ABCDEF 50
rm -rf "$T/sys/bus/usb/devices/1-1.3"
dev 1-1.3 04e8 6860 00
want "a device without interface info: unchanged" "$SER" 201 4 0123456789ABCDEF 50
rm -rf "$T/sys/bus/usb/devices/1-1.3"
mkdir -p "$T/sys/class/net/usb0"; echo up > "$T/sys/class/net/usb0/operstate"
want "usb0 with a link (cable CarPlay): unchanged" "$SER" 201 4 0123456789ABCDEF 50
echo unknown > "$T/sys/class/net/usb0/operstate"
echo zz > "$T/sys/bus/usb/devices/1-1.2/idVendor"
want "unreadable vendor: unchanged" "$SER" 201 4 0123456789ABCDEF 50
grep -q "sent unchanged: Apple USB device 05ac:12a8" "$T/tmp/wcpbind.log" && ok "log line" || bad "log line"
[ $F = 0 ] || { echo "--- log"; cat "$T/tmp/wcpbind.log" 2>&1; }
echo "wcpcm test: $P PASS $F FAIL"
[ $F = 0 ]
