#!/bin/sh
# Prints the commit this checkout is at, for the build details on the radio's Software update page (opt/wcp/build-info,
# scripts/package.py): the short hash, with "+" when tracked files differ from it; "unknown" when git is missing or this
# folder is not the top of a git checkout of its own (e.g. a copy inside another repository). Reads only.
ROOT=$(cd "${0%/*}/.." && pwd -P)
command -v git >/dev/null 2>&1 || { echo unknown; exit 0; }
top=$(git -C "$ROOT" rev-parse --show-toplevel 2>/dev/null) || { echo unknown; exit 0; }
[ "$(cd "$top" 2>/dev/null && pwd -P)" = "$ROOT" ] || { echo unknown; exit 0; }
c=$(git -C "$ROOT" rev-parse --short=7 HEAD 2>/dev/null) || { echo unknown; exit 0; }
case "$c" in *[!0-9a-f]*|'') echo unknown; exit 0 ;; esac
[ -z "$(git -C "$ROOT" status --porcelain --untracked-files=no 2>/dev/null)" ] || c="$c+"
echo "$c"
