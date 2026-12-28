#!/bin/bash
# Host tests for hmiprep (the changed hmi ON FLASH), with a test build (HMIPREP_TEST: every path under a test
# folder, the bind faked by a file, the root never remounted, times scaled down). Run by src/wcp-multi/build.sh and
# CI; HMIPREP_HOST = that build.
# The fake hmi (HMIPREP_FAKE, test/mkfake.py) is a 4096-byte ELF header with 'h' bytes after it. The fake /proc has: uptime,
# boot_id, interrupts, and one process (pid 4242) whose comm, stat (state letter, start time) and exe (a link) the cases set.
set -u
H=${HMIPREP_HOST:?HMIPREP_HOST = the test build}
FAKE=${HMIPREP_FAKE:?HMIPREP_FAKE = the fake hmi}
W=$(mktemp -d /tmp/hmiprep-test.XXXXXX)
trap 'pkill -f "$H" 2>/dev/null; rm -rf "$W"' EXIT
export HMIPREP_ROOT=$W/r HMIPREP_TEST_SCALE=0.01 HMIPREP_TEST_ONCE=1
R=$HMIPREP_ROOT
PASS=0; FAIL=0
check() { if eval "$2"; then PASS=$((PASS+1)); echo "PASS $1"; else FAIL=$((FAIL+1)); echo "FAIL $1"; echo "  state: $(cat $R/pss2/wcpui/hmi-state 2>/dev/null) flash: $($H flash 2>/dev/null)"; tail -n 5 $R/pss2/wcpui/hmi-history 2>/dev/null | sed 's/^/  hist: /'; tail -n 4 $R/tmp/wcp-hmiprep.log 2>/dev/null | sed 's/^/  log: /'; fi; }
nokids() { pkill -KILL -f "$H" 2>/dev/null; local t=0; while pgrep -f "$H" >/dev/null && [ $t -lt 100 ]; do sleep 0.02; t=$((t+1)); done; }   # power gone
sha() { dd if=$FAKE bs=1 skip=$(( $1 )) count=$(( $2 )) 2>/dev/null | sha256sum | cut -d' ' -f1; }
z() { head -c $(( $1 )) /dev/zero | sha256sum | cut -d' ' -f1; }
# the test patch: a new segment, a byte line in the stock part, one in the segment, an opt line (listoff), result + optresult
mkpatch() {
    printf 'segment 100000 2000 rx\n10 %s 41424344\n1010 %s 01020304\nopt listoff 900 %s 5a5a\n' "$(sha 0x10 4)" "$(z 4)" "$(sha 0x900 2)" > $W/p0
    RON=$($H check $W/p0 $FAKE $W/oon | sed -n 's/.*result \([0-9a-f]*\).*/\1/p')
    ROFF=$(HMIPREP_CHECK_OPT=off $H check $W/p0 $FAKE $W/ooff | sed -n 's/.*result \([0-9a-f]*\).*/\1/p')
    { cat $W/p0; echo "result $RON"; echo "optresult $ROFF"; } > $W/patch
}
fresh() {   # a radio after a WCPFULL install with native on, before the flash job
    nokids; rm -rf "$R"; mkdir -p $R/opt/wcpui $R/tmp $R/pss2/wcpui $R/proc/sys/kernel/random $R/sysupdate
    cp $FAKE $R/opt/hmi; cp $W/patch $R/opt/wcpui/hmi.patch
    : > $R/pss2/wcpui/nativeui
    boot 11111111
}
boot() {   # a new start: boot id, uptime, no process, no stand-in, no bind
    nokids
    echo "$1-0000-0000-0000-000000000000" > $R/proc/sys/kernel/random/boot_id
    echo "100.00 50.00" > $R/proc/uptime
    printf '           CPU0\n 38:         5  GIC  imx-ipuv3\n' > $R/proc/interrupts
    rm -rf $R/proc/4242 $R/tmp/wcp-hmi-up $R/test-bound $R/tmp/wcp-hmi $R/tmp/wcp-link-bad $R/tmp/wcp-hmiprep.log
    mkdir -p $R/proc/100; echo pwr_agent > $R/proc/100/comm; echo "100 (pwr_agent) S 1 1 1 0 -1 0 0 0 0 0 1 1 0 0 20 0 9 0 50 1000 100" > $R/proc/100/stat
}
proc() {   # $1 state letter, $2 start time (ticks), $3 exe: flash|copy
    mkdir -p $R/proc/4242; echo hmi > $R/proc/4242/comm
    echo "4242 (hmi) $1 1 1 1 0 -1 0 0 0 0 0 7 3 0 0 20 0 9 0 ${2:-0} 1000 100" > $R/proc/4242/stat
    rm -f $R/proc/4242/exe
    if [ "${3:-flash}" = copy ]; then ln -s $R/tmp/wcp-hmi/hmi $R/proc/4242/exe; else ln -s $R/opt/hmi $R/proc/4242/exe; fi
}
gpu() { printf '           CPU0\n 38:        90  GIC  imx-ipuv3\n 41:       300  GIC  galcore\n' > $R/proc/interrupts; }
ends() { cat $R/tmp/wcp-hmiprep.log 2>/dev/null | grep -c "watcher ends"; }
go() {   # runs "go" and waits for its watcher to end
    local n0; n0=$(ends); RC=0
    $H go || RC=$?
    local t=0; while [ "$(ends)" = "$n0" ] && [ $t -lt 400 ]; do sleep 0.02; t=$((t+1)); done
}
patched() { AR=0; $H apply install > $W/apply.out 2>&1 || AR=$?; }   # the install's flash job
st() { cat $R/pss2/wcpui/hmi-state 2>/dev/null; }
hl() { tail -n "${1:-1}" $R/pss2/wcpui/hmi-history 2>/dev/null; }
isstock() { cmp -s $R/opt/hmi $FAKE; }
ispatched() { cmp -s $R/opt/hmi $W/oon; }
mkpatch
check "test patch made (result + optresult)" '[ ${#RON} = 64 ] && [ ${#ROFF} = 64 ] && [ "$RON" != "$ROFF" ]'

# 1. the install's flash job: VW's file -> the changed hmi, undo proven and kept twice, record, no .part
fresh; patched
check "apply install: exit 0, /opt/hmi = the changed file (check's output), variant applied" '[ $AR = 0 ] && ispatched && grep -q "^apply: patched: the changed hmi on flash (variant applied)" $W/apply.out'
check "apply: record (size, inode of the file now at /opt/hmi), both undo copies with their end line, no .part" '[ -s $R/opt/wcpui/hmi.rec ] && grep -q "size=12288 .* ino=$(stat -c %i $R/opt/hmi) .*sha=$RON opt=listoff var=applied" $R/opt/wcpui/hmi.rec && grep -q "^end [0-9a-f]\{64\}$" $R/opt/wcpui/hmi.undo && cmp -s $R/opt/wcpui/hmi.undo $R/pss2/wcpui/hmi.undo && [ ! -e $R/opt/hmi.wcp-part ]'
check "apply: the undo holds only VW bytes of the ranges + the header (no new bytes), first line names the sizes" 'head -n1 $R/opt/wcpui/hmi.undo | grep -q "^hmiundo 1 4096 12288$" && grep -q "^10 [0-9a-f]\{8\}$" $R/opt/wcpui/hmi.undo && grep -q "^54 [0-9a-f]\{64\}$" $R/opt/wcpui/hmi.undo && grep -q "^900 6868$" $R/opt/wcpui/hmi.undo && ! grep -q "41424344" $R/opt/wcpui/hmi.undo'
check "flash: patched; status names it" '[ "$($H flash)" = patched ] && $H status | grep -q "native screen ON; flash: the changed hmi, variant applied; restore not pending"'
patched
check "apply twice: nothing to do (already)" '[ $AR = 0 ] && grep -q "already as wanted" $W/apply.out && ispatched'

# 2. a native start: no copy, no bind, exit 0; verdict GOOD; the SHA-256 check of the flash file
boot 22222222; proc S 0 flash; gpu; go
check "native start: exit 0, no bind, history says (patched) from flash, no copy" '[ $RC = 0 ] && [ ! -e $R/test-bound ] && [ ! -e $R/tmp/wcp-hmi/hmi ] && grep -q "start: native screen: the changed hmi from flash (patched), no copy" $R/pss2/wcpui/hmi-history'
check "native start: SHA-256 of the flash file = record, verdict GOOD" 'grep -q "SHA-256 is the record" $R/tmp/wcp-hmiprep.log && hl | grep -q "verdict GOOD" && grep -q "mode=changed" $R/pss2/wcpui/hmi-state'

# 3. a bad native start (crash): native off + restore marker + bad marker at once; the flash is NOT touched in that start
#    (hmi ran from it); the next start runs VW's hmi from RAM and puts VW's file back
fresh; patched; boot 33333333; proc Z 0 flash; go
check "crash: exit 0 at the start; then nativeui gone, restore + bad markers, the flash still the changed file (no rename over a running hmi)" '[ $RC = 0 ] && ispatched && [ ! -e $R/pss2/wcpui/nativeui ] && [ -e $R/pss2/wcpui/hmi-restore ] && [ -e $R/pss2/wcpui/hmi-bad ] && [ ! -e $R/opt/hmi.wcp-part ]'
check "crash: history says why; bad=1" 'grep -q "verdict BAD (crash: hmi is a zombie): the native screen is OFF until a WCPFULL with another hmi.patch" $R/pss2/wcpui/hmi-history && grep -q "^bad=1 " $R/pss2/wcpui/hmi-state'
check "hmi-bad names the failed hmi.patch (patch=<its SHA-256> <why>)" '[ "$(cut -d" " -f1 $R/pss2/wcpui/hmi-bad)" = "patch=$(sha256sum $R/opt/wcpui/hmi.patch | cut -d" " -f1)" ] && grep -q "crash: hmi is a zombie" $R/pss2/wcpui/hmi-bad'
boot 33333334; proc S 0 copy; go
check "next start: VW's hmi from RAM (exit 1), VW's file back on flash, record + restore marker gone, bad marker kept" '[ $RC = 1 ] && isstock && [ ! -e $R/opt/wcpui/hmi.rec ] && [ ! -e $R/pss2/wcpui/hmi-restore ] && [ -e $R/pss2/wcpui/hmi-bad ] && [ ! -e $R/test-bound ]'
boot 33333335; proc S 0 flash; gpu; go
check "the start after: VW's file from flash, exit 1, no bind" '[ $RC = 1 ] && isstock && [ ! -e $R/test-bound ]'

# 4. a start with a restore pending: VW's hmi rebuilt in RAM (5614 SHA-256), bound, exit 1; flash restored behind it
fresh; patched; echo "test" > $R/pss2/wcpui/hmi-restore; boot 44444444; proc S 0 copy; go
check "restore start: exit 1, the RAM copy = VW's file, bound while hmi started (then lazily unbound)" '[ $RC = 1 ] && cmp -s $R/tmp/wcp-hmi/hmi $FAKE && grep -q "VW.s hmi rebuilt in RAM from the flash + undo copy 1 and bound" $R/pss2/wcpui/hmi-history && grep -q "lazily unmounted before the flash job" $R/tmp/wcp-hmiprep.log && [ ! -e $R/test-bound ]'
check "restore start: flash restored, record + marker gone" 'isstock && [ ! -e $R/opt/wcpui/hmi.rec ] && [ ! -e $R/pss2/wcpui/hmi-restore ] && hl 3 | grep -q "VW.s hmi back on"'

# 5. a restore cut short (power gone after the .part): the next start is VW's from RAM again and finishes it
fresh; patched; echo "test" > $R/pss2/wcpui/hmi-restore; rm -f $R/pss2/wcpui/nativeui
$H apply > $W/a5 2>&1; RC=$?
check "apply outside the install while hmi runs from flash: refused (exit 4), nothing renamed" '[ $RC = 4 ] && ispatched && grep -q "VW.s file goes back only in a start that runs VW.s hmi from RAM" $W/a5'
boot 55555550; proc S 0 copy; HMIPREP_TEST_NORENAME=1 go
check "cut restore (stopped before the rename): a .part left, /opt/hmi still the changed file, restore pending, the RAM copy bound again" '[ -s $R/opt/hmi.wcp-part ] && ispatched && [ -e $R/pss2/wcpui/hmi-restore ] && [ -e $R/test-bound ] && grep -q "the RAM copy is bound over /opt/hmi again" $R/pss2/wcpui/hmi-history'
boot 55555555; proc S 0 copy; go
check "... next start: VW's from RAM (exit 1), restore finished, .part gone" '[ $RC = 1 ] && isstock && [ ! -e $R/opt/hmi.wcp-part ] && [ ! -e $R/pss2/wcpui/hmi-restore ] && [ ! -e $R/opt/wcpui/hmi.rec ]'

# 6. undo copies: one damaged -> the other; both -> restore impossible (changed hmi runs, retried)
fresh; patched; sed -i '2s/$/00/' $R/opt/wcpui/hmi.undo; echo t > $R/pss2/wcpui/hmi-restore; boot 66666661; proc S 0 copy; go
check "undo copy 1 damaged: copy 2 used, restored" '[ $RC = 1 ] && grep -q "undo copy 2 and bound" $R/pss2/wcpui/hmi-history && isstock'
fresh; patched; rm -f $R/opt/wcpui/hmi.undo; echo t > $R/pss2/wcpui/hmi-restore; boot 66666662; proc S 0 copy; go
check "undo copy 1 missing: copy 2 used" '[ $RC = 1 ] && isstock'
fresh; patched; sed -i '2s/$/00/' $R/opt/wcpui/hmi.undo; printf 'x' >> $R/pss2/wcpui/hmi.undo; echo t > $R/pss2/wcpui/hmi-restore; boot 66666663; proc S 0 flash; go
check "both undo copies bad: exit 6 (the changed hmi), no bind, restore still pending, flash unchanged" '[ $RC = 6 ] && [ ! -e $R/test-bound ] && [ -e $R/pss2/wcpui/hmi-restore ] && ispatched'
check "... history: restore impossible, each copy's reason, wcp-rescue and VW's update named" 'grep -q "start: restore impossible: undo copy 1 (/opt/wcpui/hmi.undo): its SHA-256 line does not match (damaged); undo copy 2 (/pss2/wcpui/hmi.undo): .*The changed hmi (patched) runs; the restore stays pending .*wcp-rescue" $R/pss2/wcpui/hmi-history'
boot 66666664; proc S 0 flash; go
check "... the next start tries again (exit 6, logged again)" '[ $RC = 6 ] && [ "$(grep -c "start: restore impossible" $R/pss2/wcpui/hmi-history)" = 2 ]'

# 7. the flash job refuses: too little room, not VW's file, a broken patch; /opt/hmi untouched, native off
fresh; HMIPREP_TEST_FREEKB=1000 $H apply install > $W/a7 2>&1; RC=$?
check "too little room for the .part: exit 4, /opt/hmi untouched, no .part, no record, native off" '[ $RC = 4 ] && isstock && [ ! -e $R/opt/hmi.wcp-part ] && [ ! -e $R/opt/wcpui/hmi.rec ] && grep -q "not enough room on flash for the temporary file (free 1000 KiB" $W/a7 && [ ! -e $R/pss2/wcpui/nativeui ]'
fresh; printf 'g' | dd of=$R/opt/hmi bs=1 seek=4000 conv=notrunc 2>/dev/null; cp $R/opt/hmi $W/odd; $H apply install > $W/a7 2>&1; RC=$?
check "/opt/hmi of the 5614 size, other bytes: refused, untouched" '[ $RC = 4 ] && cmp -s $R/opt/hmi $W/odd && grep -q "not its SHA-256" $W/a7'
fresh; printf 'zz\n' > $R/opt/wcpui/hmi.patch; $H apply install > $W/a7 2>&1; RC=$?
check "broken hmi.patch: refused, untouched" '[ $RC = 4 ] && isstock && grep -q "hmi.patch refused" $W/a7'
fresh; HMIPREP_TEST_NORENAME=1 $H apply install > /dev/null 2>&1; rm -f $R/opt/hmi.wcp-part
boot 77777777; go
check "power gone between the record and the rename: VW's file at /opt/hmi, go says stock (exit 1); the clean-up removes the stale record" '[ $RC = 1 ] && isstock && sleep 0.3 && [ ! -e $R/opt/wcpui/hmi.rec ]'

# 8. switches: Phones list variant changed, native off, forced stock, record stale, unknown file
fresh; patched; : > $R/pss2/wcpui/listoff; boot 88888881; proc S 0 flash; gpu; go
check "listoff set after the flash job: native start as before (exit 0), the other variant at the next flash only" '[ $RC = 0 ] && grep -q "takes effect at the next flash" $R/tmp/wcp-hmiprep.log && ispatched'
patched
check "... the next flash (apply install): the left-out variant" '[ $AR = 0 ] && cmp -s $R/opt/hmi $W/ooff && grep -q "var=left-out" $R/opt/wcpui/hmi.rec'
fresh; patched; rm -f $R/pss2/wcpui/nativeui; boot 88888883; proc S 0 copy; go
check "native switched off: VW's from RAM, flash restored" '[ $RC = 1 ] && isstock && [ ! -e $R/opt/wcpui/hmi.rec ]'
fresh; patched; : > $R/pss2/wcpui/stockhmi; boot 88888884; proc S 0 copy; go
check "forced stock: VW's from RAM, flash restored" '[ $RC = 1 ] && isstock'
fresh; patched; cp $FAKE $R/opt/hmi.vw; mv $R/opt/hmi.vw $R/opt/hmi; boot 88888885; go
check "VW's file put over it (record stale), native still on: exit 1, no bind; the clean-up removes the stale record, VW's file stays (changed only at a flash)" '[ $RC = 1 ] && [ ! -e $R/test-bound ] && sleep 0.3 && isstock && [ ! -e $R/opt/wcpui/hmi.rec ]'
fresh; patched; rm -f $R/pss2/wcpui/nativeui; cp $FAKE $R/opt/hmi.vw; mv $R/opt/hmi.vw $R/opt/hmi; boot 88888895; go
check "... native off: the stale record removed, VW's file stays" '[ $RC = 1 ] && isstock && [ ! -e $R/opt/wcpui/hmi.rec ]'
fresh; patched; head -c 5000 $W/oon > $R/opt/hmi; boot 88888886; go
check "/opt/hmi of an unknown size: exit 5" '[ $RC = 5 ]'
fresh; patched; cp $R/opt/hmi $R/opt/hmi.x; mv $R/opt/hmi.x $R/opt/hmi; boot 88888887; proc S 0 copy; go
check "changed size but another inode than the record: VW's from RAM (proven), then VW's file back on flash" '[ $RC = 1 ] && grep -q "not the file the record describes" $R/pss2/wcpui/hmi-history && isstock && [ ! -e $R/opt/wcpui/hmi.rec ]'

# 9. bad verdicts: link not working, frozen (stopped), SHA-256: native off + markers, restore next start. No drawing
#    and no hmi are NOT verdicts (a start woken with the screen off): the start counts as never drawn if it ends so
bad() { [ -e $R/pss2/wcpui/hmi-restore ] && [ -e $R/pss2/wcpui/hmi-bad ] && [ ! -e $R/pss2/wcpui/nativeui ] && ispatched; }
fresh; patched; boot 99999991; proc S 0 flash; gpu; echo "S the link stopped" > $R/tmp/wcp-link-bad; go
check "link not working after GOOD: native off, restore pending, why in the history" 'bad && grep -q "verdict BAD (the link in the changed hmi is not working (run.sh: S the link stopped))" $R/pss2/wcpui/hmi-history'
stays() { [ ! -e $R/pss2/wcpui/hmi-restore ] && [ ! -e $R/pss2/wcpui/hmi-bad ] && [ -e $R/pss2/wcpui/nativeui ] && ispatched; }
fresh; patched; boot 99999992; echo "100.00 1" > $R/proc/uptime; proc S 9900 flash; go
check "no drawing at 60 s (screen off?): no verdict, native stays on, no marks, pend kept (dr=0)" 'stays && grep -q "no drawing 60 s after hmi.s start .*no verdict yet" $R/pss2/wcpui/hmi-history && ! grep -q "verdict BAD" $R/pss2/wcpui/hmi-history && grep -q "pend=99999992 .*dr=0" $R/pss2/wcpui/hmi-state'
fresh; patched; boot 99999995; echo "100.00 1" > $R/proc/uptime; proc S 9900 flash; env -u HMIPREP_TEST_ONCE $H go; sleep 0.5; : > $R/tmp/wcp-hmi-up; t=0; while ! grep -q "verdict GOOD" $R/pss2/wcpui/hmi-history 2>/dev/null && [ $t -lt 100 ]; do sleep 0.05; t=$((t+1)); done; nokids
check "no drawing at 60 s, then the screen comes on: verdict GOOD (late), native stays" 'stays && grep -q "verdict GOOD: .*after its first 60 s (the screen came on late)" $R/pss2/wcpui/hmi-history && grep -q "pend=- " $R/pss2/wcpui/hmi-state'
fresh; patched; boot 99999998; echo "100.00 1" > $R/proc/uptime; proc T 9900 flash; go
check "stopped at 60 s (state T): frozen, native off at once, restore pending" 'bad && grep -q "verdict BAD (frozen: no drawing, state T" $R/pss2/wcpui/hmi-history'
fresh; patched; boot 99999993; go
check "no hmi process 30 s after the start: no verdict, native stays on, no marks" 'stays && grep -q "no hmi process 30 s after the start: no verdict" $R/pss2/wcpui/hmi-history'
fresh; patched; sed -i "s/sha=[0-9a-f]*/sha=$(z 1)/" $R/opt/wcpui/hmi.rec; boot 99999994; proc S 0 flash; gpu; go
check "flash file's SHA-256 not the record's: native off, restore pending" 'bad && grep -q "SHA-256 on flash is not the record" $R/pss2/wcpui/hmi-history'
# 9b. starts that end before their verdict: counted only when the screen never drew
#     in them; NV_LIM (2) such native starts in a row = bad. "hmi started 0.1 s ago" + uptime fixed = never a verdict.
nv_start() {   # $1 boot id, $2 drew|never: a native start that ends (power gone) before its verdict
    boot $1; proc S 9990 flash
    if [ "$2" = drew ]; then : > $R/tmp/wcp-hmi-up; else gpu; fi   # never: GPU count constant since hmi's start
    RC=0; $H go || RC=$?; sleep 0.4; nokids
}
fresh; patched; nv_start 9b000001 drew; R1=$RC; nv_start 9b000002 drew; R2=$RC; nv_start 9b000003 drew; R3=$RC
check "never-drew rule: three knob restarts after the screen drew: native every time (exit 0), nothing counted, no bad mark" '[ $R1 = 0 ] && [ $R2 = 0 ] && [ $R3 = 0 ] && ispatched && [ -e $R/pss2/wcpui/nativeui ] && [ ! -e $R/pss2/wcpui/hmi-bad ] && [ ! -e $R/pss2/wcpui/hmi-restore ] && grep -q "hmi drew (/tmp/wcp-hmi-up)" $R/pss2/wcpui/hmi-history && grep -q "after the screen had drawn: not counted" $R/pss2/wcpui/hmi-history && grep -q "nv=0 .*dr=1" $R/pss2/wcpui/hmi-state'
nv_start 9b000004 never; R4=$RC
check "never-drew rule: one never-drawn start after them: still native (exit 0), state dr=0" '[ $R4 = 0 ] && [ -e $R/pss2/wcpui/nativeui ] && grep -q "dr=0" $R/pss2/wcpui/hmi-state && ! grep -q "hmi drew" $R/tmp/wcp-hmiprep.log'
nv_start 9b000005 drew; R5=$RC
check "never-drew rule: never-drawn (1 of 2) then a drawn start: the row ends, native stays" '[ $R5 = 0 ] && [ -e $R/pss2/wcpui/nativeui ] && grep -q "the screen never drew: counted (1 of 2 in a row)" $R/pss2/wcpui/hmi-history && [ ! -e $R/pss2/wcpui/hmi-bad ]'
fresh; patched; boot 9b000006; proc S 9990 flash; $H go; sleep 0.3; gpu; sleep 0.5; nokids
check "never-drew rule: the GPU interrupts grew after hmi's start: drew (dr=1); the display interrupts alone never count" 'grep -q "hmi drew (GPU interrupts 300 (-1 at hmi.s start))" $R/pss2/wcpui/hmi-history && grep -q "dr=1" $R/pss2/wcpui/hmi-state'
fresh; patched; nv_start 9b000011 never; R1=$RC; nv_start 9b000012 never; R2=$RC
check "never-drew rule: first never-drawn start counted 1 of 2, the second still native" '[ $R1 = 0 ] && [ $R2 = 0 ] && grep -q "counted (1 of 2 in a row)" $R/pss2/wcpui/hmi-history && [ -e $R/pss2/wcpui/nativeui ] && [ ! -e $R/pss2/wcpui/hmi-bad ]'
once_start() { boot $1; proc S 0 copy; go; }
once_start 9b000013
check "never-drew rule: two never-drawn native starts in a row: VW's hmi from RAM for this start only (exit 1, bound), the changed hmi stays on flash, native stays on, no marks, fb=1" '[ $RC = 1 ] && [ -e $R/test-bound ] && stays && grep -q "round 1 of 3): VW.s hmi from RAM for this start only" $R/pss2/wcpui/hmi-history && grep -q "nv=0 .*fb=1" $R/pss2/wcpui/hmi-state'
nv_start 9b000014 drew; R4=$RC
check "never-drew rule: the start after the VW one is native again (exit 0); it drew: rounds back to 0 (fb=0)" '[ $R4 = 0 ] && stays && grep -q "fb=0" $R/pss2/wcpui/hmi-state'
nv_start 9b000015 never; nv_start 9b000016 never; once_start 9b000017; RA=$RC
nv_start 9b000018 never; nv_start 9b000019 never; once_start 9b00001a; RB=$RC
check "never-drew rule: rounds 1 and 2 (no native start drew between): VW's hmi once each, native stays on" '[ $RA = 1 ] && [ $RB = 1 ] && stays && grep -q "round 2 of 3" $R/pss2/wcpui/hmi-history && grep -q "fb=2" $R/pss2/wcpui/hmi-state'
nv_start 9b00001b never; nv_start 9b00001c never; boot 9b00001d; proc S 0 copy; go
check "never-drew rule: the third round: VW's hmi (exit 1), VW's file back, hmi-bad patch=<sha>, nativeui gone, fb=0" '[ $RC = 1 ] && isstock && [ ! -e $R/pss2/wcpui/nativeui ] && [ "$(cut -d" " -f1 $R/pss2/wcpui/hmi-bad)" = "patch=$(sha256sum $R/opt/wcpui/hmi.patch | cut -d" " -f1)" ] && grep -q "3 rounds of 2 native starts in a row that ended without the screen ever drawing" $R/pss2/wcpui/hmi-history && grep -q "nv=0 .*fb=0" $R/pss2/wcpui/hmi-state'
fresh; patched; nv_start 9b000021 never; boot 9b000022; proc S 0 flash; gpu; echo "100.00 1" > $R/proc/uptime; go; nv_start 9b000023 never; R3=$RC
check "never-drew rule: a never-drawn start, a start with its verdict GOOD, a never-drawn start: native (the row ended)" '[ $R3 = 0 ] && [ -e $R/pss2/wcpui/nativeui ] && [ ! -e $R/pss2/wcpui/hmi-bad ] && grep -q "verdict GOOD" $R/pss2/wcpui/hmi-history'
fresh; patched; mkdir -p $R/opt/wcp; echo "$(sha256sum $R/opt/wcpui/hmi.patch | cut -d" " -f1)  ui/hmi.patch" > $R/opt/wcp/MANIFEST.sha256
boot 9b000031; proc S 9990 flash; gpu; $H go; sleep 0.3; mv $R/opt/wcpui/hmi.patch $W/hp.keep; proc Z 9990 flash; sleep 0.8; nokids
check "never-drew rule: hmi.patch unreadable when the bad mark is written: the SHA-256 from /opt/wcp/MANIFEST.sha256 (never empty/unknown)" '[ "$(cut -d" " -f1 $R/pss2/wcpui/hmi-bad)" = "patch=$(sha256sum $W/hp.keep | cut -d" " -f1)" ]'
mv $W/hp.keep $R/opt/wcpui/hmi.patch; rm -rf $R/opt/wcp

# 10. the limit in a restore start (5 s minimum): no late bind, exit 6, flash restored after
fresh; patched; echo t > $R/pss2/wcpui/hmi-restore; echo 5000 > $R/pss2/wcpui/hmi-restore-ms; boot aaaaaaa1; proc S 0 flash
t0=$(date +%s%N); HMIPREP_TEST_SLOW=6000 $H go; RC=$?; t1=$(date +%s%N); sleep 2.5
check "RAM copy not ready in the limit: exit 6 at the limit, never bound later" '[ $RC = 6 ] && [ $(( (t1 - t0) / 1000000 )) -lt 5600 ] && [ ! -e $R/test-bound ] && grep -q "no late bind" $R/pss2/wcpui/hmi-history'
check "... the flash NOT changed in that start (hmi runs from it), restore still pending, the next start tries again" 'ispatched && [ -e $R/pss2/wcpui/hmi-restore ] && grep -q "the next start tries again" $R/pss2/wcpui/hmi-history'

# 11. one flash job at a time; launch.sh twice in one start
fresh; ( flock 9; sleep 1.5 ) 9> $R/tmp/wcp-hmiapply.lock & sleep 0.3; $H apply install > $W/a11 2>&1; RC=$?; wait
check "another job holds the lock: exit 3, nothing done" '[ $RC = 3 ] && isstock && grep -q "another flash job runs" $W/a11'
fresh; patched; boot bbbbbbb1; proc S 0 flash; gpu; go; echo "100.00 1" > $R/proc/uptime; sed -i 's/pend=-/pend=bbbbbbb1/' $R/pss2/wcpui/hmi-state
n1=$(grep -c "" $R/pss2/wcpui/hmi-history); $H go; RC=$?; sleep 0.2
check "go twice in one native start: the second one exits 0 and changes nothing" '[ $RC = 0 ] && [ "$(grep -c "" $R/pss2/wcpui/hmi-history)" = "$n1" ] && grep -q "already ran in this start" $R/tmp/wcp-hmiprep.log'


# 13. the build-time check command, unchanged
fresh_ui() { fresh; }
# 9e. opt lines: "opt <name> <off> <sha> <new>" applied unless /pss2/wcpui/<name> is there; then optresult is the
# result (offsets in the fake's 'h' bytes). The Phones list's gate word ships as one (name listoff, card wcp-list-off)
optp() {   # $1 = result for the applied file, $2 = optresult (the file without the opt line)
    printf '10 %s 41424344\nopt listoff 900 %s 5a5a\n' "$(sha 0x10 4)" "$(sha 0x900 2)"
    [ -n "${1:-}" ] && echo "result $1"; [ -n "${2:-}" ] && echo "optresult $2"; true
}
fresh_ui; optp > $W/po
ron=$($H check $W/po $R/opt/hmi $W/oon | sed -n 's/.*result \([0-9a-f]*\).*/\1/p')
roff=$(HMIPREP_CHECK_OPT=off $H check $W/po $R/opt/hmi $W/ooff | sed -n 's/.*result \([0-9a-f]*\).*/\1/p')
check "check: opt line applied by default, left out with HMIPREP_CHECK_OPT=off; the two results differ by the opt bytes only" '[ -n "$ron" ] && [ -n "$roff" ] && [ "$ron" != "$roff" ] && [ "$(cmp -l $W/oon $W/ooff | wc -l)" = 2 ] && [ "$(dd if=$W/ooff bs=1 skip=$((0x900)) count=2 2>/dev/null)" = hh ] && [ "$(dd if=$W/oon bs=1 skip=$((0x900)) count=2 2>/dev/null)" = ZZ ]'
check "check: says how many opt lines and whether applied" '$H check $W/po $R/opt/hmi | grep -q ", 1 opt line(s) (listoff) applied$" && HMIPREP_CHECK_OPT=off $H check $W/po $R/opt/hmi | grep -q ", 1 opt line(s) (listoff) left out$"'
optp "$ron" "$roff" > $W/po2
check "check: result and optresult both right, each variant passes" '$H check $W/po2 $R/opt/hmi >/dev/null && HMIPREP_CHECK_OPT=off $H check $W/po2 $R/opt/hmi >/dev/null'
optp "$ron" "$(z 1)" > $W/po3
check "check: a wrong optresult fails the left-out variant only" '$H check $W/po3 $R/opt/hmi >/dev/null && ! HMIPREP_CHECK_OPT=off $H check $W/po3 $R/opt/hmi 2>&1 >/dev/null | grep -qv "optresult line differs" && ! HMIPREP_CHECK_OPT=off $H check $W/po3 $R/opt/hmi >/dev/null 2>&1'
optp "$ron" > $W/po4
check "check: result without optresult (opt lines there): refused" '! $H check $W/po4 $R/opt/hmi 2>/dev/null && $H check $W/po4 $R/opt/hmi 2>&1 | grep -q "result and optresult go together"'
{ printf '10 %s 41424344\n' "$(sha 0x10 4)"; echo "optresult $roff"; } > $W/po5
check "check: optresult without opt lines: refused" '! $H check $W/po5 $R/opt/hmi 2>/dev/null'
{ optp; printf 'opt other 940 %s 5a\n' "$(sha 0x940 1)"; } > $W/po6
check "check: opt lines under two names: refused" '! $H check $W/po6 $R/opt/hmi 2>/dev/null && $H check $W/po6 $R/opt/hmi 2>&1 | grep -q "two names"'
printf 'opt Bad_Name 900 %s 5a5a\n' "$(sha 0x900 2)" > $W/po7
check "check: a bad switch name: refused" '! $H check $W/po7 $R/opt/hmi 2>/dev/null'
printf 'opt listoff 900 %s zz\n' "$(sha 0x900 2)" > $W/po8
check "check: a bad opt line is refused even when left out" '! $H check $W/po8 $R/opt/hmi 2>/dev/null && ! HMIPREP_CHECK_OPT=off $H check $W/po8 $R/opt/hmi 2>/dev/null'
printf 'opt listoff 900 %s 5a5a\n' "$(z 2)" > $W/po9
check "check: wrong old bytes in an opt line: refused when applied, unchecked when left out" '! $H check $W/po9 $R/opt/hmi 2>/dev/null && HMIPREP_CHECK_OPT=off $H check $W/po9 $R/opt/hmi >/dev/null'
# on the radio: the switch file decides; the history line says which; the result/optresult decides GOOD/BAD

# 9d. peek: read-only word dump of a process (run.sh's link stats; our busybox has no dd/od)
check "peek: bad arguments refused (exit 2)" '$H peek 1 1003 4 2>/dev/null; [ $? = 2 ] && { $H peek 1 1000 65 2>/dev/null; [ $? = 2 ]; } && { $H peek x 1000 1 2>/dev/null; [ $? = 2 ]; } && { $H peek 1 10zz 1 2>/dev/null; [ $? = 2 ]; }'
check "peek: a process that is not there: exit 1, a reason" '$H peek 999999 1000 1 2>&1 | grep -q "^peek: /proc/999999/mem"; [ "$($H peek 999999 1000 1 >/dev/null 2>&1; echo $?)" = 1 ]'
sleep 30 & SP=$!; sleep 0.2
A=$(awk '/r-xp|r--p/ { split($1, a, "-"); print a[1]; exit }' /proc/$SP/maps)
WANT=$(dd if=/proc/$SP/mem bs=4 skip=$((0x$A / 4)) count=4 2>/dev/null | od -An -tu4 | tr -s ' \n' '  ' | sed 's/^ //; s/ $//')
if [ -n "$WANT" ]; then
    check "peek: 4 words of a running process = dd|od of the same bytes (ELF magic first)" '[ "$($H peek $SP $A 4)" = "$WANT" ] && [ "${WANT%% *}" = 1179403647 ]'
else echo "  (peek of a live process skipped: /proc/<pid>/mem not readable here)"; fi
kill $SP 2>/dev/null; wait $SP 2>/dev/null

# 12. status and the history's length: a history already over 30 lines, then two starts
fresh; patched
for i in $(seq 1 34); do echo "$(printf '8%07d' $i) up=1.0 filler $i"; done >> $R/pss2/wcpui/hmi-history
for i in 1 2; do boot $(printf '9%07d' $i); go; done
check "history keeps its last 30 lines" '[ "$(grep -c "" $R/pss2/wcpui/hmi-history)" -le 30 ]'
: > $R/pss2/wcpui/stockhmi
check "status shows FORCED STOCK" '$H status | grep -q "FORCED STOCK"'
check "version names the changed-hmi-on-flash hmiprep" '$H version | grep -q "^hmiprep (changed hmi on flash)"'

echo "host tests: $PASS PASS, $FAIL FAIL"
[ $FAIL = 0 ]
