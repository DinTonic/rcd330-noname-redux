#!/usr/bin/env python3
# (locator form: table bases and positions come from locate.json via hmimodel.setup(); usage gains <locate.json> after <stock hmi>.)
# gen_stage1.py: the native App-Connect screens as a static patch of a COPY of the 5614 hmi, in
# hmiprep's patch format ("<hex file offset> <sha256 of the stock bytes> <new bytes hex>", '#' comments).
# What it builds = what wcpui's mk_scr/mk_btn/own_init/own_frame do at run time today (proven in the emulator
# and on the car), but present from hmi's first frame and switched by hmi's own branch mechanism instead of record
# rewrites:
#   App-Connect A (screen 4) and P (screen 2): new root lists in the slack after the R+X segment.
#   A: roots 2/3 (welcome sub/title) become branches {group{stock line}, group{our own slot}} (a text
#   straight under a branch is never drawn); root 7 = branch {nothing, our group}.
#   P: root 7 = branch {nothing, our group}.  Our group: Phones/Wireless touch areas, icon/glow branches, labels,
#   third line (A), status line, phone name (P). Touch paths: ours first, through the branch (not hittable while
#   the branch shows "nothing": stock touch, checked in the emulator).
#   Branch defaults 0 = stock look and touch: with no add-on the screens are as VW's.
#   Own text slots 0x9f4-0x9f9 (screen 0xce, layer 28, never shown): their layout entries take the stock slots'
#   look (own_init's copy, fixed). Status line text records 0xce/0x9f3 (A) and 0x9f2 (P): default place, grey,
#   layout 0x9f9 (hmi takes a dynamic text's font and flags from its default layout).
# usage: gen_stage1.py <stock hmi> <hmi_gen.h from src/wcpui/derive.py> <out dir>
import sys, os, re, struct, hashlib, json
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
src, locj, out = sys.argv[1:4]
import hmimodel; hmimodel.setup(src, locj)
from hmimodel import *

OURS = '--ours' in sys.argv[4:]     # variant: the 4 switches start ON (ours from hmi's first frame)
h = Hmi.load(src)
H = LOC

# ---- our choices (all checked below against the stock file) ----
# (all scene data from screens.loc: ST1_*)
BR_A, BR_P, BR_TT, BR_TS = (LOC['ST1_BRANCHES'][k] for k in ('A', 'P', 'title', 'sub'))
NONE = tuple(LOC['ST1_NONE'])
CONT = tuple(LOC['ST1_CONT'])
ST_TAG_A, ST_TAG_P = LOC['ST1_STATUS_TAGS']
GREY = LOC['ST1_GREY']
OWN_ST_DY, (STAT_Y, STAT_Y2) = LOC['ST1_STATUS_DY'], LOC['ST1_STAT_Y']
SA, SP = LOC['SCR_APPCONN'], LOC['SCR_APPCP']

BK, BICON, BGLOW, BBR, BBRTAG, BBRINIT, BLAY, BLTAG = range(8)
TOUCH = H['TOUCH_TAG']; GLOW = H['GLOW']
own = {k: H['OWN_' + k] for k in ('TITLE', 'SUB', 'EXTRA', 'PHONES', 'WIRELESS', 'STATUS')}

patches = []          # (va, new bytes, why)
def put(va, new, why): patches.append((va, bytes(new), why))
node = lambda e, c, t, p: struct.pack('<HHII', e, c, t, p)

# ---- checks of the stock data we build on ----
A, P = h.scr(SA), h.scr(SP)
assert [A['layer'], A['roots'], A['npath']] == LOC['ST1_SHAPES']['A'] and [P['layer'], P['roots'], P['npath']] == LOC['ST1_SHAPES']['P']
assert SCR + SA * 16 == H['SCR_A_REC'] and SCR + SP * 16 == H['SCR_P_REC']
ra = [h.node(A['rlist'] + 12 * i) for i in range(A['roots'])]
rp = [h.node(P['rlist'] + 12 * i) for i in range(P['roots'])]
assert ra[2][0] == H['CT_SUB'][0] and ra[3][0] == H['CT_TITLE'][0], 'A roots 2/3 are not the welcome lines'
bar = []                                                # screen 4's status bar branch (branch 0, its kid 1 = NONE)
h.walk_screen(SA, lambda sid, nv, e, c, t, p, path: bar.append(p) if t == LOC['BAR_BRANCH_TAG'] and c >= 2 else None, [])
assert bar and all(h.node(p + 12)[:3] == NONE[:3] for p in bar), 'NONE node differs'
fl, sp, ci = struct.unpack('<BBH', h.rd(GRP_FLAGS + CONT[0] * 4, 4))
assert struct.unpack('<hhhh', h.rd(CLIP + ci * 8, 8)) == (0, 0) + tuple(LOC['SCREEN_WH']), 'container clip'
assert fl & 0xc == 0xc, 'container group: flags bits 2-3 = 3 (kids drawn where they are, no row/column layout)'
sg = struct.unpack('<BxHhh', h.rd(STA_GRP + (CONT[1] & 0xfffff) * 0x34, 8))
assert sg[2:] == (0, 0), 'container record not at 0,0'
for b in (BR_A, BR_P, BR_TT, BR_TS):
    assert h.u16(BR_INIT + 2 * b) == 0, 'branch default not 0'

# ---- the slack blob ----
blob = bytearray()
def here(): return SLACK_VA + len(blob)
def emit(bs): va = here(); blob.extend(bs); return va
def align4():
    while len(blob) % 4: blob.append(0)

def button(t, icon, lab_layout):
    """mk_btn: [touch, icon/glow branch, label] nodes; kids allocated in the blob"""
    icon_n = node(icon, 0, t[BICON], 0)
    va_icon = emit(icon_n)
    va_gi = emit(node(GLOW, 0, t[BGLOW], 0) + icon_n)
    idle = 1 if t[BBRINIT] == 1 else 0
    kids = [None, None]
    kids[idle] = node(t[BK], 1, TOUCH, va_icon)
    kids[1 - idle] = node(t[BK], 2, TOUCH, va_gi)
    va_k = emit(kids[0] + kids[1])
    return [node(t[BK], 0, TOUCH, 0), node(t[BBR], 2, t[BBRTAG], va_k), node(lab_layout, 0, t[BLTAG], 0)]

def br(tag_idx, kid0, kid1):
    va = emit(kid0 + kid1)
    return node(tag_idx, 2, 0x01000000 | tag_idx, va)

def grp1(kid):
    """a text as a branch kid, inside a one-kid group. hmi's renderer draws a branch's chosen
    kid with its group/branch routine (not the list routine that dispatches by kind): a kid that is not a group is taken
    for a branch and, having no kid list, is skipped. A text node straight under a branch is NEVER drawn (stock has none:
    every one of its 11098 branch kids is a group or a branch). An earlier version had the title/sub texts straight under
    0x84c/0x852: both lines blank on screen A, ours AND the stock ones (emulator). Group = CONT (800x480 clip,
    static record at 0,0: the texts keep their own places), as the 0x848 group whose texts do draw."""
    return node(CONT[0], 1, CONT[1], emit(kid))

layout = {}
# A: our group
ga = button(H['B_A_PH'], H['ICON_PH'], own['PHONES'][0]) + button(H['B_A_WL'], H['ICON_WL'], own['WIRELESS'][0])
ga += [node(own['EXTRA'][0], 0, H['CT_EXTRA'][3], 0), node(own['STATUS'][0], 0, ST_TAG_A, 0)]
va_ga = emit(b''.join(ga))
cont_a = node(CONT[0], len(ga), CONT[1], va_ga)
roots_a = list(struct.pack('<HHII', *n) for n in ra)
roots_a[2] = br(BR_TS, grp1(roots_a[2]), grp1(node(own['SUB'][0], 0, ra[2][2], 0)))
roots_a[3] = br(BR_TT, grp1(roots_a[3]), grp1(node(own['TITLE'][0], 0, ra[3][2], 0)))
roots_a.append(br(BR_A, node(*NONE), cont_a))
align4(); va_ra = emit(b''.join(roots_a))
# P: our group (the title copy = the phone's name on our own title slot, at A's title record)
gp = button(H['B_P_PH'], H['ICON_PH'], own['PHONES'][0]) + button(H['B_P_WL'], H['ICON_WL'], own['WIRELESS'][0])
gp += [node(own['STATUS'][0], 0, ST_TAG_P, 0), node(own['TITLE'][0], 0, ra[3][2], 0)]
va_gp = emit(b''.join(gp))
cont_p = node(CONT[0], len(gp), CONT[1], va_gp)
roots_p = [struct.pack('<HHII', *n) for n in rp] + [br(BR_P, node(*NONE), cont_p)]
va_rp = emit(b''.join(roots_p))
# touch paths: root 7 (branch) -> kid 1 (our group) -> kid 0 (Phones) / kid 3 (Wireless)
va_pa_ph = emit(bytes([A['roots'], 1, 0, 0xff])); va_pa_wl = emit(bytes([A['roots'], 1, 3, 0xff]))   # our root, our group, Phones / Wireless
align4()
va_la = emit(struct.pack('<II', va_pa_ph, va_pa_wl) + h.rd(A['plist'], 4 * A['npath']))
va_lp = emit(struct.pack('<II', va_pa_ph, va_pa_wl) + h.rd(P['plist'], 4 * P['npath']))
assert here() <= SLACK_END, 'slack too small: %d bytes' % len(blob)
assert h.rd(SLACK_VA - 8, SLACK_END - SLACK_VA + 8) == bytes(SLACK_END - SLACK_VA + 8), 'slack not zero'
# the renderer's rule: every branch kid we make is a group or a branch (see grp1)
def kids_ok(lst, n):
    for i in range(n):
        e, c, t, p = struct.unpack_from('<HHII', blob, lst - SLACK_VA + 12 * i) if SLACK_VA <= lst < SLACK_END else h.node(lst + 12 * i)
        if (t >> 24) & 0xf == 1:
            for j in range(c):
                kt = (struct.unpack_from('<HHII', blob, p - SLACK_VA + 12 * j) if SLACK_VA <= p < SLACK_END else h.node(p + 12 * j))[2]
                assert (kt >> 24) & 0xf in (0, 1), 'branch %#x kid %d is kind %d: never drawn' % (t, j, (kt >> 24) & 0xf)
        if c and p: kids_ok(p, c)
kids_ok(va_ra, len(roots_a)); kids_ok(va_rp, len(roots_p))
put(SLACK_VA, blob, 'stage1: nodes, root lists and touch paths of App-Connect A/P (%d bytes)' % len(blob))

# ---- screen records ----
def rec(sid, r, nroots, npath, plist, rlist):
    put(SCR + 16 * sid, struct.pack('<BBBBIII', r['layer'], r['slot'], nroots, npath, plist, r['cst'], rlist),
        'stage1: screen %#x record -> our lists' % sid)
rec(SA, A, len(roots_a), A['npath'] + 2, va_la, va_ra)
rec(SP, P, len(roots_p), P['npath'] + 2, va_lp, va_rp)

# ---- own text slots: layout entries +4..+19 = the stock slot's look (own_init), length never above the spare's ----
for k in ('TITLE', 'SUB', 'EXTRA', 'PHONES', 'WIRELESS', 'STATUS'):
    spare, frm = own[k]
    d = bytearray(h.rd(TL + spare * TL_STRIDE + 4, 16)); s = h.rd(TL + frm * TL_STRIDE + 4, 16)
    m = d[2]
    d[:] = s; d[2] = min(s[2], m)
    if k == 'STATUS': d[0:2] = h.rd(TL + H['OWN_EXTRA'][1] * TL_STRIDE + 4, 2)   # the third line's width
    put(TL + spare * TL_STRIDE + 4, d, 'stage1: own slot %#x takes the look of %#x' % (spare, frm))

# ---- status line text records (0xce's): default place, grey, layout = the status slot ----
ex = h.dtxt(H['CT_EXTRA'][3] & 0xfffff)
for tag, y in ((ST_TAG_A, ex['y'] + OWN_ST_DY), (ST_TAG_P, ex['y'] + OWN_ST_DY + STAT_Y2 - STAT_Y)):
    va = DYN_TXT + (tag & 0xfffff) * 0x3c
    old = bytearray(h.rd(va, 16))
    new = bytearray(old)
    struct.pack_into('<HhhI', new, 2, own['STATUS'][0], ex['x'], y, GREY)
    put(va, new, 'stage1: status text record %#x default (x %d, y %d, grey, layout %#x)' % (tag, ex['x'], y, own['STATUS'][0]))

if OURS:
    for b in (BR_A, BR_P, BR_TT, BR_TS):
        put(BR_INIT + 2 * b, struct.pack('<H', 1), 'stage1-ours: switch %#x starts on' % b)
# ---- write the patch ----
os.makedirs(out, exist_ok=True)
img = bytearray(h.b)
lines = ['# stage 1 (native App-Connect A/P), hmiprep format: <hex file offset> <sha256 of the stock bytes> <new bytes>',
         '# generated by gen_stage1.py from the stock 5614 hmi (sha256 %s)' % STOCK_SHA]
for va, new, why in sorted(patches):
    o = off(va)
    lines.append('# ' + why)
    lines.append('%x %s %s' % (o, hashlib.sha256(h.b[o:o + len(new)]).hexdigest(), new.hex()))
    img[o:o + len(new)] = new
open(os.path.join(out, 'stage1-ours.patch' if OURS else 'stage1.patch'), 'w').write('\n'.join(lines) + '\n')
info = dict(branches=dict(A=BR_A, P=BR_P, title=BR_TT, sub=BR_TS), slack_used=len(blob), slack_free=SLACK_END - here(),
            roots_a=va_ra, roots_p=va_rp, paths_a=va_la, paths_p=va_lp, touch_tag=TOUCH,
            status_tags=dict(A=ST_TAG_A, P=ST_TAG_P), patched_sha256=hashlib.sha256(img).hexdigest(),
            ranges=[(off(va), len(n)) for va, n, _ in sorted(patches)])
json.dump(info, open(os.path.join(out, 'stage1-ours.json' if OURS else 'stage1.json'), 'w'), indent=1)
print('stage1: %d ranges, slack %d used / %d free, patched sha256 %s' % (len(patches), len(blob), SLACK_END - here(), info['patched_sha256']))
