#!/bin/sh
# Seed folders for the boot gate's emulator suites (tests/emulator/fast/boot-gate.txt): the files a card switch or
# an earlier start would have left on the radio, given to emu-fast.py as --opt extra=<folder> (the folder's files go
# into the image at the same paths). Marker files only; nothing of the radio's own is copied here.
#   seeds.sh <kind> <folder> [package.tar | test library]
# kinds:
#   n38, n38-restore, n38-cut, n38-undo1, n38-undobad, n38-killed, n38-nv, n38-nvdr   the changed hmi on flash: nativeui
#                       + a prestart script (emu-fast.py --opt prestart=1): hmiprep apply install, then an earlier start's
#                       leftovers (n38-nv: hmi-state of a native start that ended before its verdict without drawing,
#                       1 such before it: this start runs VW's hmi once; n38-nvdr: the same, but its screen had drawn: native stays)
#   rescue              /sysupdate/flag.ini + update_info.ini as the card file wcp-rescue writes them
#   safe-start          /pss2/wcp/hmi = two starts in a row that went off still "stuck" (stuck2)
set -eu
[ $# -ge 2 ] || { sed -n '2,12p' "$0"; exit 2; }
K=$1; D=$2; A=${3:-}
REPO=$(cd "$(dirname "$0")/../../.." && pwd)
PKG_DEFAULT=$REPO/out/std_plus_pss-6.5inch_${RCD330_EMU_FW:-5614}_VW_PQ_ROW_WCPFULL.tar
sha() { if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -c1-64; }
[ ! -e "$D" ] || [ -z "$(ls -A "$D" 2>/dev/null)" ] || { echo "seeds.sh: $D is not empty" >&2; exit 1; }
mkdir -p "$D"
case "$K" in
n38|n38-restore|n38-cut|n38-undo1|n38-undobad|n38-killed|n38-nv|n38-nvdr)
    # the changed hmi ON FLASH: nativeui + /opt/wcp-emu-prestart.sh (run by launch.sh before our start line with
    # emu-fast.py --opt prestart=1): hmiprep apply install as the WCPFULL install does it, then what an earlier start
    # would have left: a restore marker (restore), + a cut restore's .part (cut), copy 1 of the undo damaged (undo1),
    # both damaged (undobad); killed = the flash job killed while it writes its .part (as the install's time limit would)
    mkdir -p "$D/pss2/wcpui" "$D/opt"; : > "$D/pss2/wcpui/nativeui"
    { echo '#!/bin/sh'; echo '# EMULATOR ONLY (boot gate seed)'; echo 'B=/opt/dbg/busybox'
      if [ "$K" = n38-killed ]; then
          echo '/opt/wcpui/hmiprep apply install & P=$!; i=0'
          echo 'while [ ! -s /opt/hmi.wcp-part ] && [ $i -lt 300 ] && kill -0 $P 2>/dev/null; do { $B usleep 20000 2>/dev/null || sleep 1; }; i=$((i+1)); done'
          echo 'kill -9 $P; wait $P; echo "killed at part=$($B stat -c %s /opt/hmi.wcp-part 2>/dev/null)"; rm -f /pss2/wcpui/nativeui'
      else
          echo '/opt/wcpui/hmiprep apply install; echo "apply rc=$?"'
          case "$K" in n38|n38-nv|n38-nvdr) ;; *) echo 'echo "emulator: a bad start before" > /pss2/wcpui/hmi-restore' ;; esac
          # two native starts in a row killed before their 60 s verdict: the 1st left nv=1, the 2nd its boot id
          case "$K" in n38-nv) echo 'echo "bad=0 nv=1 pend=0badb00f mode=changed" > /pss2/wcpui/hmi-state' ;; esac
          case "$K" in n38-nvdr) echo 'echo "bad=0 nv=1 pend=0badb00f mode=changed dr=1" > /pss2/wcpui/hmi-state' ;; esac
          case "$K" in n38-cut) echo '$B head -c 300000 /opt/hmi > /opt/hmi.wcp-part' ;; esac
          case "$K" in n38-undo1|n38-undobad) echo 'echo x >> /opt/wcpui/hmi.undo' ;; esac
          case "$K" in n38-undobad) echo 'echo x >> /pss2/wcpui/hmi.undo' ;; esac
      fi
      echo '/opt/wcpui/hmiprep flash sha; ls -l /opt/hmi /opt/wcpui/hmi.rec /opt/wcpui/hmi.undo /pss2/wcpui/hmi.undo 2>&1'
    } > "$D/opt/wcp-emu-prestart.sh" ;;
rescue)
    # what wcp-rescue writes (run.sh rescuecardfiles; the format checked by the rehearsal): the next start runs
    # VW's updater instead of launch.sh. The emulator has no SD card, so the two files are seeded as the card leaves them.
    # EMULATOR ONLY: the install kit's /bin/mount (update-test/mount-wrapper.sh): the emulator's normal mount shim ignores
    # /dev/... mounts, so sysupdate's mount of the stick at /sysupdate/mntPoint would do nothing (ERROR_NO_RELEASES_FOUND)
    mkdir -p "$D/bin"; cp "$(dirname "$0")/../update-test/mount-wrapper.sh" "$D/bin/mount"; chmod 755 "$D/bin/mount"
    mkdir -p "$D/sysupdate"; printf 'FLAG_UPDATE_HOST' > "$D/sysupdate/flag.ini"
    printf '[Package]\nCURRENT_LANG=0\nPACK_NAME=std_plus_pss-6.5inch_%s_VW_PQ_ROW_WCPFULL.tar\nPACK_STATUS=NEW\n[Version]\nBT_VER=%s\nBAP_VER=%s\n' "${RCD330_EMU_FW:-5614}" "${RESCUE_BT:-C210}" "${RESCUE_BAP:-V2.25.337.12}" > "$D/sysupdate/update_info.ini" ;;
safe-start)
    mkdir -p "$D/pss2/wcp"
    echo "stuck2 0badb00t up=60.00 no GPU line, display interrupts under 20" > "$D/pss2/wcp/hmi" ;;
*) echo "seeds.sh: unknown kind $K" >&2; exit 2 ;;
esac
find "$D" -type f | sort
