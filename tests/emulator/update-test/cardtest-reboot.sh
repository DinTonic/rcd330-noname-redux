#!/bin/sh
# EMULATOR ONLY (emu.sh layer installed with UT_CARDTEST=1). Stand-in for reboot: the emulator cannot carry files
# over a restart, so this prints what the radio would restart with, and returns.
B=/opt/dbg/busybox
{
echo "CARDTEST: reboot asked at uptime $($B cat /proc/uptime), boot id $($B cat /proc/sys/kernel/random/boot_id)"
sleep 2
echo "CARDTEST: before the shutdown run"
# what the radio's shutdown does first (inittab: shutdown = rcS stop, which runs launch.sh again in normal mode)
( cd /opt && ./launch.sh >/dev/null 2>&1 )
echo "CARDTEST: right after the shutdown run of launch.sh"
sleep 1
echo "CARDTEST: /opt/wcp/state/bind-next-boot: $($B cat /opt/wcp/state/bind-next-boot 2>&1); /pss2/wcp/bind-next-boot (old place): $($B cat /pss2/wcp/bind-next-boot 2>&1)"
echo "CARDTEST: watchers: $(for f in /proc/[0-9]*/cmdline; do $B tr '\0' ' ' < $f 2>/dev/null | $B grep -q 'opt/wcp/run.sh' && echo -n "${f%/cmdline} "; done)"
echo "CARDTEST: history.txt:"; $B sed 's/^/CARDTEST:   /' /opt/wcp/state/history.txt 2>&1
echo "CARDTEST: /pss2/wcpui: $($B ls /pss2/wcpui 2>&1 | $B tr '\n' ' ')"
echo "CARDTEST: hmi running: $($B pidof hmi); card: $($B ls /mnt/sdcard | $B tr '\n' ' ')"
echo "CARDTEST END"
} > /dev/console 2>&1
exit 0
