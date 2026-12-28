#!/bin/sh
# BusyBox 1.20.2, the radio's own shell version, for the rehearsal's RSHELL runs (tests/rehearse.sh,
# scripts/quick-build.sh --full): our start scripts must also pass under the shell the radio really has. Built for
# the BUILD MACHINE (the build container), not for the radio, and never shipped: the package carries its own busybox
# (config/busybox.config).
#
#   scripts/build-bb120.sh                    fetch (pinned, checksum checked), unpack, configure, build; nothing
#                                                   to do when the binary is already there and works
#   BB120_FORCE=1 scripts/build-bb120.sh      build again anyway
#   BB120_STOP=fetch|config scripts/build-bb120.sh   stop after that step (tests)
#
# Output: build/bb120/src/busybox-1.20.2/busybox (the path the rehearsal and quick-build look for).
# Source: the official release tarball from busybox.net, checked against config/pins.env (BUSYBOX120_*; the same values
# are the defaults below). Also stage bb120 of scripts/build-all.sh (in its default run).
#
# Configuration: BusyBox's own defconfig (every applet the rehearsal may link), minus what a 2012 source cannot build
# against today's glibc: RPC (inetd's RPC services; glibc has no <rpc/rpc.h> since 2.32) and NFS mounting. Small
# compatibility shims, only when the C library needs them: stime() (removed from glibc 2.31's headers; date and rdate
# call it), an empty <sys/sysctl.h> (removed in glibc 2.32), <sys/sysmacros.h> and <sys/resource.h> included up front
# (major/minor/makedev left <sys/types.h> in glibc 2.28). -fcommon for GCC >= 10.
# Run inside the build container (Ubuntu 24.04), like the other build steps.
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
[ ! -f "$ROOT/config/pins.env" ] || . "$ROOT/config/pins.env"
V=${BUSYBOX120_VERSION:-1.20.2}
URL=${BUSYBOX120_URL:-https://busybox.net/downloads/busybox-$V.tar.bz2}
SHA=${BUSYBOX120_SHA256:-eb13ff01dae5618ead2ef6f92ba879e9e0390f9583bd545d8789d27cf39b6882}
DL=${BB120_DL:-$ROOT/build/src/bb120}
TOP=${BB120_OUT:-$ROOT/build/bb120}
SRC=$TOP/src/busybox-$V
CC=${HOSTCC:-cc}
J=${J:-$(nproc 2>/dev/null || sysctl -n hw.ncpu 2>/dev/null || echo 2)}
sha256() { if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -c1-64; }
# the binary is BusyBox $V, has the sh applet and runs a little shell arithmetic
works() {
    [ -x "$1" ] && "$1" 2>&1 | head -n 1 | grep -q "BusyBox v$V" && "$1" --list | grep -qx sh &&
        [ "$("$1" sh -c 'x=1; echo "ok $((x + 1))"')" = "ok 2" ]
}
if [ -z "${BB120_FORCE:-}" ] && [ -z "${BB120_STOP:-}" ] && works "$SRC/busybox"; then
    echo "build-bb120: $SRC/busybox is already there and works (BB120_FORCE=1 builds it again)"; exit 0
fi

# ---- fetch + check
mkdir -p "$DL"
T=$DL/busybox-$V.tar.bz2
[ -f "$T" ] || { curl -sSfL --retry 3 --retry-all-errors -o "$T.part" "$URL" && mv "$T.part" "$T"; }
got=$(sha256 "$T")
[ "$got" = "$SHA" ] || { echo "build-bb120: checksum mismatch for $T ($got, pinned $SHA): removed" >&2; rm -f "$T"; exit 1; }
echo "build-bb120: $T sha256 OK"
[ "${BB120_STOP:-}" != fetch ] || exit 0

# ---- unpack fresh. Kbuild cannot work in a path with a blank: then build in a temporary folder and copy only the
# finished busybox to $SRC (the container's /work has none)
rm -rf "$SRC" "$TOP/compat"
case "$TOP" in
*" "*) WTOP=$(mktemp -d "${TMPDIR:-/tmp}/bb120.XXXXXX"); case "$WTOP" in *" "*) echo "build-bb120: no blank-free temp folder" >&2; exit 1 ;; esac
       trap 'rm -rf "$WTOP"' EXIT; echo "build-bb120: blank in $TOP: building in $WTOP" ;;
*) WTOP=$TOP ;;
esac
WSRC=$WTOP/src/busybox-$V
mkdir -p "$WTOP/src" "$WTOP/compat/sys" "$TOP/src"
tar -xjf "$T" -C "$WTOP/src"
[ -f "$WSRC/Makefile" ] || { echo "build-bb120: $WSRC/Makefile missing after unpack" >&2; exit 1; }

# ---- compatibility shims, only where this C library needs them
C=$WTOP/compat/bb120-compat.h
printf '/* build-bb120.sh: shims for building BusyBox %s with a current C library (build machine only) */\n#include <time.h>\n' "$V" > "$C"
probe() { printf '%s\n' "$1" > "$WTOP/compat/probe.c"; "$CC" -Werror=implicit-function-declaration -c -o "$WTOP/compat/probe.o" "$WTOP/compat/probe.c" >/dev/null 2>&1; }
if ! probe '#include <time.h>
int f(void) { time_t t = 0; return stime(&t); }'; then
    cat >> "$C" <<'EOC'
static inline int stime(const time_t *t) { struct timespec ts; ts.tv_sec = *t; ts.tv_nsec = 0; return clock_settime(CLOCK_REALTIME, &ts); }
EOC
    echo "build-bb120: shim stime() -> clock_settime()"
fi
# major()/minor()/makedev() left <sys/types.h> in glibc 2.28 (mknod, ls, stat, mdev use them); setrlimit users
for h in sys/sysmacros.h sys/resource.h; do
    if probe "#include <$h>"; then printf '#include <%s>\n' "$h" >> "$C"; fi
done
if ! probe '#include <sys/sysctl.h>'; then
    : > "$WTOP/compat/sys/sysctl.h"; echo "build-bb120: shim empty <sys/sysctl.h>"
fi
rm -f "$WTOP/compat/probe.c" "$WTOP/compat/probe.o"

# ---- configure: defconfig minus RPC/NFS
cd "$WSRC"
make -s HOSTCC="$CC" defconfig >/dev/null
for k in FEATURE_INETD_RPC FEATURE_HAVE_RPC FEATURE_MOUNT_NFS; do
    sed -i.bak "s/^CONFIG_$k=y\$/# CONFIG_$k is not set/" .config && rm -f .config.bak
done
{ yes "" 2>/dev/null || true; } | make -s HOSTCC="$CC" oldconfig >/dev/null
grep -q '^CONFIG_ASH=y' .config || { echo "build-bb120: no ash in .config" >&2; exit 1; }
! grep -q '^CONFIG_FEATURE_HAVE_RPC=y' .config || { echo "build-bb120: RPC still on" >&2; exit 1; }
[ "${BB120_STOP:-}" != config ] || { echo "build-bb120: configured in $WSRC (BB120_STOP=config)"; exit 0; }

# ---- build + check
make -s -j"$J" HOSTCC="$CC" CC="$CC" EXTRA_CFLAGS="-fcommon -include $C -I$WTOP/compat" busybox
[ "$WSRC" = "$SRC" ] || { mkdir -p "$SRC" && cp "$WSRC/busybox" "$WSRC/.config" "$SRC/"; }
works "$SRC/busybox" || { echo "build-bb120: $SRC/busybox is not a working BusyBox v$V with sh" >&2; exit 1; }
echo "build-bb120: $SRC/busybox ($("$SRC/busybox" --list | wc -l | tr -d ' ') applets) ready for RSHELL"
