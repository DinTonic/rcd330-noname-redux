#!/bin/bash
# Read-only check: are dmaniaa's two emulator upstreams (rcd330-fw, qemu-rcd330) newer than the versions pinned in
# emulator/docker-build.sh? Prints the newer commits and the files they touch, so an update is noticed.
# Changes nothing (no clone, no Docker): git ls-remote for the branch heads, GitHub's public compare API for the list.
#
#   emulator/check-upstream.sh          # exit 0 = both up to date, 1 = something newer, 2 = could not check
#   emulator/check-upstream.sh --warn   # for the gate and run.sh: a short warning when newer, else nothing; never
#                                       # waits (the last result, build/upstream-check.txt; renewed in the background
#                                       # once a day or when the pins change); always exit 0; RCD330_NO_UPSTREAM_CHECK=1 = off
#
# Updating: docs/testing.md "Version ... and updating to a new upstream".
set -uo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
C=$ROOT/build/upstream-check.txt
KEY="$(cksum < "$0") $(grep -E '^(FW|QEMU)_REV=' "$ROOT/emulator/docker-build.sh" | cksum)"
if [ "${1:-}" = --refresh ]; then   # (started by --warn in the background)
    mkdir "$C.lock" 2>/dev/null || exit 0
    T=$(mktemp "${TMPDIR:-/tmp}/upstream.XXXXXX")
    bash "$0" > "$T" 2>/dev/null; st=$?
    if [ $st = 0 ] || [ $st = 1 ]; then
        { echo "$KEY"
          [ $st = 0 ] || { echo "!! The emulator's upstream (dmaniaa) is newer than the versions tested here:"
            grep -E '^(dmaniaa/| +[0-9a-f]{10} |  [0-9]+ file)' "$T" | grep -v 'up to date' | sed 's/; outside them.*//; s/^/!! /'
            echo "!! Nothing changes until it is updated: emulator/check-upstream.sh for the details, docs/testing.md \"Updating the emulator\"."; }
        } > "$C.new" && mv "$C.new" "$C"
    fi
    rm -f "$T"; rmdir "$C.lock"
    exit 0
fi
if [ "${1:-}" = --warn ]; then
    [ -z "${RCD330_NO_UPSTREAM_CHECK:-}" ] || exit 0
    mkdir -p "$ROOT/build"
    # the last result at once; a new one in the background when it is a day old or the pins changed
    { [ -f "$C" ] && [ -z "$(find "$C" -mmin +1440 2>/dev/null)" ] && [ "$(sed -n 1p "$C")" = "$KEY" ]; } ||
        (bash "$0" --refresh </dev/null >/dev/null 2>&1 &)
    [ -f "$C" ] && [ "$(sed -n 1p "$C")" = "$KEY" ] && sed 1d "$C"
    exit 0
fi
BE=$ROOT/emulator/docker-build.sh
pin() { sed -n "s/^$1=\${[A-Z_]*:-\([0-9a-f]\{40\}\)}.*/\1/p; s/^$1=\([0-9a-f]\{40\}\)$/\1/p" "$BE" | head -1; }
FW_PIN=$(pin FW_REV)
QEMU_PIN=$(pin QEMU_REV)
[ -n "$FW_PIN" ] && [ -n "$QEMU_PIN" ] || { echo "could not read the pins from $BE" >&2; exit 2; }

status=0
check() {   # <owner/repo> <branch> <pinned sha>
    local repo=$1 branch=$2 pinned=$3 head
    head=$(git ls-remote "https://github.com/$repo" "refs/heads/$branch" 2>/dev/null | cut -f1)
    if [ -z "$head" ]; then
        echo "$repo: could not reach GitHub"
        status=2
        return
    fi
    if [ "$head" = "$pinned" ]; then
        echo "$repo ($branch): up to date (${pinned:0:10})"
        return
    fi
    [ "$status" = 2 ] || status=1
    echo "$repo ($branch): pinned ${pinned:0:10}, upstream now ${head:0:10}"
    curl -fsS -H 'Accept: application/vnd.github+json' \
        "https://api.github.com/repos/$repo/compare/$pinned...$head" 2>/dev/null |
        python3 -I -c "$LIST_PY"
}
LIST_PY=$(cat <<'PY'
import json, sys
try:
    d = json.load(sys.stdin)
except Exception:
    print('  (no commit list: GitHub API not reachable or rate-limited; see the repository page)')
    sys.exit()
print(f"  {d.get('ahead_by', '?')} newer commit(s), {d.get('behind_by', 0)} behind:")
for c in d.get('commits', []):
    m = c['commit']
    print(f"  {c['sha'][:10]} {m['author']['date'][:10]} {m['message'].splitlines()[0][:110]}")
files = [f['filename'] for f in d.get('files', [])]
ours = [f for f in files if not f.startswith(('docs/', 'src/hmi/')) and not f.endswith('.md')]
print(f'  {len(files)} file(s) changed, {len(files) - len(ours)} in docs/ and src/hmi/ (the HMI rebuild); outside them (what can matter for us):')
for f in ours[:80]:
    print(f'    {f}')
if len(ours) > 80:
    print(f'    ... {len(ours) - 80} more')
PY
)
check dmaniaa/rcd330-fw main "$FW_PIN"
check dmaniaa/qemu-rcd330 rcd330 "$QEMU_PIN"
case $status in
0) echo "Both pins are the latest upstream." ;;
1) echo "Newer upstream commits exist: read their diffs, then follow docs/testing.md (\"updating to a new upstream\")." ;;
esac
exit $status
