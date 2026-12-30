#!/bin/bash
# Builds the install package from your own VW 5624 update. It never touches a radio, a stick or a card.
#
#   ./build.sh                          # every stage; the update is firmware/<FIRMWARE_FILE> (also in a subfolder)
#   FW=/path/to/update.tar ./build.sh   # the update somewhere else
#   ./build.sh wcpd_audio package             # only these stages (names: scripts/build-all.sh)
#
# Output: out/std_plus_pss-6.5inch_5624_VW_PQ_ROW_WCPFULL.tar and out/SHA256SUMS. out/ holds VW's firmware: never
# publish it. Then scripts/quick-build.sh for fast rebuilds (docs/building.md).
set -euo pipefail
ROOT=$(cd "$(dirname "$0")" && pwd)
. "$ROOT/config/pins.env"                                   # FIRMWARE_SHA256 and the source pins

# The update: FW=, else firmware/$FIRMWARE_FILE or firmware/*/$FIRMWARE_FILE (VW's own name)
if [ -z "${FW:-}" ]; then
    set_fw=()
    for f in "$ROOT"/firmware/"$FIRMWARE_FILE" "$ROOT"/firmware/*/"$FIRMWARE_FILE"; do [ -f "$f" ] && set_fw+=("$f"); done
    [ ${#set_fw[@]} -eq 1 ] || { echo "Put VW's 5624 update ($FIRMWARE_FILE) in firmware/ (once), or set FW=/path/to/update.tar" >&2; exit 2; }
    FW=${set_fw[0]}
fi
[ -f "$FW" ] || { echo "no such file: $FW" >&2; exit 2; }
FW=$(cd "$(dirname "$FW")" && pwd)/$(basename "$FW")

# Refuse anything but the pinned update, before anything reads it (5614 is no longer a build base)
if command -v sha256sum >/dev/null 2>&1; then SUM=$(sha256sum "$FW" | cut -d' ' -f1); else SUM=$(shasum -a 256 "$FW" | cut -d' ' -f1); fi
[ "$SUM" = "$FIRMWARE_SHA256" ] || { echo "refused: $FW is not the pinned VW 5624 update (SHA-256 $SUM, expected FIRMWARE_SHA256 in config/pins.env; 5614 is no longer a build base)" >&2; exit 3; }
V=5624

# The image and volume for this machine (native arm64 on Apple Silicon, amd64 elsewhere)
case "$(uname -m)" in
    arm64|aarch64) IMG=${IMG:-rcd330-build-native}; VOL=${VOL:-rcd330-native-build}; DF=docker/build-native.Dockerfile ;;
    *)             IMG=${IMG:-rcd330-build};        VOL=${VOL:-rcd330-build};        DF=docker/build.Dockerfile ;;
esac
echo "build image $IMG ($DF; the first time downloads Ubuntu 24.04 packages, ~2.5 GB, a few minutes)"
docker build -q -t "$IMG" -f "$ROOT/$DF" "$ROOT" >/dev/null
docker volume inspect "$VOL" >/dev/null 2>&1 || docker volume create "$VOL" >/dev/null
mkdir -p "$ROOT/out"
# the commit for opt/wcp/build-info, read here on the host (as scripts/quick-build.sh does)
WCP_COMMIT=${WCP_COMMIT:-$(sh "$ROOT/scripts/commit-id.sh")}

docker run --rm -v "$ROOT":/work -v "$VOL":/work/build -v "$(dirname "$FW")":/fw:ro -v "$ROOT/out":/work/out \
    -e FW="/fw/$(basename "$FW")" -e WCP_COMMIT="$WCP_COMMIT" -e WCP_BUILD_DATE="${WCP_BUILD_DATE:-}" \
    -e WCP_REUSE="${WCP_REUSE:-}" -e WCP_CODECS_FORCE="${WCP_CODECS_FORCE:-}" -e WCP_CARGO_TEST="${WCP_CARGO_TEST:-}" -w /work "$IMG" bash scripts/build-all.sh "$@"

ls -l "$ROOT"/out/*.tar 2>/dev/null || true
[ $# -gt 0 ] || tar -xOf "$ROOT/out/std_plus_pss-6.5inch_${V}_VW_PQ_ROW_WCPFULL.tar" wcp/build-info 2>/dev/null || true
echo "Done. Copy only the WCPFULL .tar to a FAT32 stick and check it against out/SHA256SUMS (docs/install.md)."
