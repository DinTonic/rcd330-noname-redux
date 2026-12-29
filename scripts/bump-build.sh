#!/bin/sh
# Raises the version in config/version before a build that goes to a car:
#   scripts/bump-build.sh             next test build: 1.0.0 -> 1.1.0-beta.1, 1.1.0-beta.1 -> 1.1.0-beta.2
#   scripts/bump-build.sh --release   the car-tested release: 1.1.0-beta.7 -> 1.1.0
# The version shows on the Software update page and in the install report (the version mark in System information
# stays the plain software number). build_full.py never raises it by itself (a plain rebuild of the same sources keeps its version),
# but it warns when the payload differs from the one first built under the current version.
set -eu
F=$(cd "$(dirname "$0")/.." && pwd)/config/version
v=$(sed -n 1p "$F")
rel=0
case "${1:-}" in
    "") ;;
    --release) rel=1 ;;
    *) echo "usage: $0 [--release]" >&2; exit 2 ;;
esac
echo "$v" | grep -Eq '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-beta\.[1-9][0-9]*)?$' \
    || { echo "bad version '$v' in $F (want X.Y.Z or X.Y.Z-beta.N)" >&2; exit 1; }
base=${v%%-*}
case "$v" in
    *-beta.*) n=${v##*-beta.}
              if [ $rel = 1 ]; then new=$base; else new="$base-beta.$((n + 1))"; fi ;;
    *)        [ $rel = 0 ] || { echo "$v is already a release" >&2; exit 1; }
              ma=${base%%.*}; mi=${base#*.}; mi=${mi%%.*}
              new="$ma.$((mi + 1)).0-beta.1" ;;
esac
printf '%s\n' "$new" > "$F"   # the payload line goes: the next build records its own
echo "version now $new (was $v)"
