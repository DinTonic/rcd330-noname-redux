#!/usr/bin/env python3
# (locator form: table bases and positions come from locate.json via hmimodel.setup(); usage gains <locate.json> after <stock hmi>.)
# gen_settings.py (the native Settings page):
#   free layer-4 screen id 0x31 (VW's engineering page 49, empty record) gets OUR root list and touch-path list, built
#   from VW's own Setup-page nodes (copied 12-byte nodes; their children shared by pointer, as gen_phones.py):
#     roots  0 0xe6 root 0 (the page background)
#            1 0xef row 0 (check box, y 63)        -> row 1 "Wireless CarPlay"
#            2 0xef row 1 (drop-down, y 131)       -> row 2 "Keep connected"
#            3 0xe6 row 2 (drop-down, y 199)       -> row 3 "Wi-Fi channel" (PQ hides it on VW's Sound page: branch 0)
#            4 0xef row 3 (check box, y 267)       -> row 4 "Log page on the iPhone"
#            5 0xf0 child 3 (button row, y 403)    -> row 5 "Reset settings"
#            6 0xe6 row 0 (plain row "Volume", y 63) -> row 6 "Car name" (moved to y 335 by the layout table;
#              no touch path: its VW tag would open VW's Volume page, so its taps reach the catch-all, taken by position;
#              before the bars and boxes: an open box draws over it)
#            7, 8 0xe6 roots 2, 3 (top / bottom bar pictures)
#            9 0xe6 root 4 (title + Back)
#           10 0xef root 3 (0xef's drop-down box)  -> Keep connected's box (4 of 5 slots)
#           11 0xe6 root 5 (0xe6's drop-down box)  -> Wi-Fi channel's box (2 of 6 slots)
#           12 a new childless node of 0xb1's full-screen modal element (the catch-all, as gen_phones.py)
#     paths  box paths first (0xe6 box slots + its tap-outside, 0xef box slots + its tap-outside; the boxes' lit-row
#            copies left out: a tap there is the box's tap-outside = close), then Back, the 5 rows, the catch-all last.
#   + the gate word: 0x31's 3rd handler word := VW's generic layer callback (as gate30.py for 0x30), UNCONDITIONAL
#     (hmiprep: one opt name per patch, taken by listoff); guards (identity lines) on 0x31's layer-map entry and its
#     1st/2nd handler words. The record + gate word are always on flash: the link's guard hides VW's engineering page
#     49 drawing our tree in every mode (page.c page_guard).
#   Range: program-end zero area, the last 0x380 bytes before the segment's page end (after phones' part).
# usage: gen_settings.py <stock hmi> <locate.json> <out dir>   (the layout table: screens.loc SETTINGS_LAYOUT)
# writes: settings.patch (hmiprep lines), settings.json (the map + pokes for the emulator probe), hmi_page.h (the link)
import sys, os, struct, hashlib, json
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
src, locj, out = sys.argv[1:4]
import hmimodel; hmimodel.setup(src, locj)
from hmimodel import *

SID = LOC['SET_SCR']
E6, EF, F0 = LOC['SET_TEMPLATES']
PT, SR, ROW6 = LOC['SET_PATH_TAGS'], LOC['SET_ROWS'], LOC['SET_ROW6']   # (scene data: screens.loc SET_*)
ZA, ZEND = SLACK_END - 0x380, SLACK_END        # after phones' part of the program-end zero area
LMAP, HTAB = LOC['LMAP'], LOC['HTAB']
GEN3 = struct.unpack('<I', open(src, 'rb').read()[off(HTAB + LOC['GATE_FROM'] * 12 + 8):][:4])[0]
OLD3 = struct.unpack('<I', open(src, 'rb').read()[off(HTAB + SID * 12 + 8):][:4])[0]

h = Hmi.load(src)
n = h.scr(SID)
assert n == dict(layer=4, slot=0xff, roots=0, npath=0, plist=0, cst=0xff000000, rlist=0), n
assert h.rd(LAYERMAP + 12 + SID * 3, 3) == bytes([4, SID, 0]), 'layer map of 0x31'
assert h.rd(LMAP + SID * 3, 3) == bytes([4, SID, 0])
assert [s for s in range(256) if h.u8(LMAP + s * 3 + 1) == SID] == [SID], 'handler index 0x31 shared'
for s in (E6, EF, F0):
    assert h.scr(s)['layer'] == 4 and h.rd(LMAP + s * 3, 3)[0] == 4, s
e31 = HTAB + SID * 12
H1, H2 = h.u32(e31), h.u32(e31 + 4)
assert OLD3 != GEN3 and SLACK_VA > OLD3 > SEG1_VA and SLACK_VA > GEN3 > SEG1_VA, '0x31 3rd handler / generic handler'
import shapesum
shapesum.check(lambda va, n: h.rd(va, n), 'gen_settings', 'handlers', [(H1, 2), (H2, 1)], '0x31 1st handler (keys: return 0), 2nd (return)')
assert SLACK_VA <= ZA and ZEND <= SLACK_END
assert h.rd(ZA, ZEND - ZA) == bytes(ZEND - ZA), 'our zero range is not zero'

def root(sid, i):
    r = h.scr(sid); assert i < r['roots']; return r['rlist'] + 12 * i
def child(nv, *steps):
    for st in steps:
        e, cc, tag, cp = h.node(nv); assert st < cc, (hex(nv), st, cc); nv = cp + 12 * st
    return nv
def tag(nv): return h.node(nv)[2]
def kids(nv):
    e, cc, t, cp = h.node(nv); return [cp + 12 * i for i in range(cc)]
def sub(nv, kind):
    res = []
    def go(v):
        e, cc, t, cp = h.node(v)
        if (t >> 24) & 0xf == kind: res.append((t, e, v))
        for i in range(cc): go(cp + 12 * i)
    go(nv); return res
def subtags(nv):
    res = []
    def go(v):
        e, cc, t, cp = h.node(v)
        res.append(t)
        for i in range(cc): go(cp + 12 * i)
    go(nv); return res

# ---- the root nodes ----
R = [root(E6, 0), child(root(EF, 1), 0), child(root(EF, 1), 1), child(root(E6, 1), 2), child(root(EF, 1), 3),
     child(root(F0, 0), 3), child(root(E6, 1), 0), root(E6, 2), root(E6, 3), root(E6, 4), root(EF, 3), root(E6, 5)]
want_tags = LOC['SET_ROOT_TAGS']
assert [tag(v) for v in R] == want_tags, [hex(tag(v)) for v in R]
# the catch-all: 0xb1's modal "00 ff" element (as gen_phones.py)
pb = [x for x in h.touch_paths(LOC['MODAL_SCREEN'], []) if x[1] == '00 ff']
assert len(pb) == 1, pb
m_eidx, m_tag = pb[0][4], pb[0][3]
assert m_tag == LOC['FULL_TAG']
MODAL = struct.pack('<HHII', m_eidx, 0, m_tag, 0)
NR = len(R) + 1
roots = b''.join(h.rd(v, 12) for v in R) + MODAL
CATCH_ROOT = NR - 1

# ---- the paths: re-rooted copies of the templates' own paths ----
def tpaths(sid):
    pr = []; p = {t: (steps, nv, tg) for t, steps, nv, tg, e in h.touch_paths(sid, pr)}; assert not pr, pr; return p
pe6, pef, pf0 = tpaths(E6), tpaths(EF), tpaths(F0)
def steps_of(s): return [int(x, 16) for x in s.split()]
P = []   # (name, bytes, expected end tag)
def add(name, b, want):
    P.append((name, bytes(b), want))
# 0xe6 box (root 5 -> 10): slot paths 0..5 and its tap-outside 7 (path 6 = lit-row copy: left out)
for t in range(6):
    s = steps_of(pe6[t][0]); assert s[0] == 5; add('e6box%d' % (5 - t), [11] + s[1:], pe6[t][2])
s = steps_of(pe6[7][0]); assert s == [5, 0, 1, 1, 0xff]; add('e6box_out', [11] + s[1:], pe6[7][2])
assert pe6[6][2] == PT['e6_lit']
# 0xef box (root 3 -> 9): slot paths 0..4, tap-outside 6 (path 5 = lit-row copy: left out)
for t in range(5):
    s = steps_of(pef[t][0]); assert s[0] == 3; add('efbox%d' % (4 - t), [10] + s[1:], pef[t][2])
s = steps_of(pef[6][0]); assert s == [3, 0, 1, 1, 0xff]; add('efbox_out', [10] + s[1:], pef[6][2])
assert pef[5][2] == PT['ef_lit']
# Back (0xe6 root 4 -> 8)
s = steps_of(pe6[8][0]); assert s[0] == 4; add('back', [9] + s[1:], pe6[8][2])
# rows: drop the template's "root, child" prefix, root = our row node
s = steps_of(pef[11][0]); assert s[:2] == [1, 0]; add('row1', [1] + s[2:], pef[11][2])
s = steps_of(pef[10][0]); assert s[:2] == [1, 1]; add('row2', [2] + s[2:], pef[10][2])
s = steps_of(pe6[11][0]); assert s[:2] == [1, 2]; add('row3', [3] + s[2:], pe6[11][2])
s = steps_of(pef[8][0]); assert s[:2] == [1, 3]; add('row4', [4] + s[2:], pef[8][2])
# row 5's own path is left out ON PURPOSE (its tag 0x4010284b is VW's "Update software" button and VW shows
# its Software update page 0xe2 on layer 7 for that tag on ANY screen): a tap there reaches the catch-all, page.c takes
# it by position (the row's area)
s = steps_of(pf0[0][0]); assert s[:2] == [0, 3] and pf0[0][2] == PT['row5']
ROW5_TOUCH_UNUSED = pf0[0][2]
add('catch', [CATCH_ROOT, 0xff], m_tag)
NP = len(P)
plist_va = ZA + len(roots)
pb_va = plist_va + 4 * NP
pbytes, ptrs = b'', []
for name, b, want in P:
    ptrs.append(pb_va + len(pbytes)); pbytes += b
blob = roots + b''.join(struct.pack('<I', p) for p in ptrs) + pbytes
blob += bytes(-len(blob) % 4)
assert ZA + len(blob) <= ZEND, len(blob)
rec = struct.pack('<BBBBIII', 4, 0xff, NR, NP, plist_va, 0xff000000, ZA)

# ---- check the new record walks like the engine (on a patched copy) ----
img = bytearray(h.b)
img[off(ZA):off(ZA) + len(blob)] = blob
img[off(SCR + 16 * SID):off(SCR + 16 * SID) + 16] = rec
g = Hmi(bytes(img))
pr = []
got = g.touch_paths(SID, pr)
assert not pr, pr
assert [x[3] for x in got] == [w for _, _, w in P], [(hex(x[3]), hex(w)) for x, (_, _, w) in zip(got, P)]
wp = []
g.walk_screen(SID, lambda *a: None, wp)
assert not wp, wp[:5]
TAGS = {name: w for name, _, w in P}
assert all(TAGS[k] == PT[k] for k in ('row1', 'row2', 'row3', 'row4', 'back', 'efbox_out', 'e6box_out')) and 'row5' not in TAGS, TAGS

# ---- the map for the link (walk our roots; every tag asserted against the emulator dumps) ----
def row_bg_states(rownode):      # the 3-part row background: 3 states (normal / pressed / ...)
    st = [t for t, e, v in sub(rownode, 3)]
    return st
def dtxt(nv):
    return [(t, e) for t, e, v in sub(nv, 5)]
def one(lst, want=None):
    assert len(lst) == 1, [hex(x) if isinstance(x, int) else x for x in lst]
    if want is not None: assert lst[0] == want, (hex(lst[0]) if isinstance(lst[0], int) else lst[0], want)
    return lst[0]
rows = []
# row node -> its show switch is its first child (switch: [0] nothing, [1] the row)
for i, rv in enumerate(R[1:7]):
    br = h.node(child(rv, 0)); assert (br[2] >> 24) == 0x01 and br[1] in (2,), (i, hex(br[2]), br[1])
    body = child(rv, 0, 1)
    k = kids(body)
    touch = tag(k[0])
    assert touch == TAGS.get('row%d' % (i + 1), ROW5_TOUCH_UNUSED if i == 4 else PT['row6']), (i, hex(touch))
    assert i != 5 or 'row6' not in TAGS, 'row 6 must have no touch path'
    # background states: the composite (kid 1): 3 parts, each one state
    bgs = [t for t, e, v in sub(k[1], 3)]
    assert len(bgs) == 3, (i, [hex(x) for x in bgs])
    sw = [tag(x) for x in k if (tag(x) >> 24) == 0x01]          # the check-box / value switch (kid 2)
    tx = dtxt(body)
    tk = []
    for x in k:
        if (tag(x) >> 24) == 0x01:
            for t, e, v in sub(x, 3):
                if t not in tk: tk.append(t)
    rows.append(dict(show_br=br[2], touch=touch, bg=bgs, sw=sw, tick=tk, txt=[(t, e) for t, e in tx]))
assert [r['show_br'] for r in rows] == SR['show_br'], [hex(r['show_br']) for r in rows]
assert [r['sw'] for r in rows] == SR['sw'], [r['sw'] for r in rows]
assert rows[0]['tick'] == SR['tick0'] and rows[3]['tick'] == SR['tick3'] and rows[5]['tick'] == [], (rows[0]['tick'], rows[3]['tick'])
assert [[t for t, e in r['txt']] for r in rows] == SR['txt']
assert rows[5]['bg'] == SR['bg5'], rows[5]
# boxes
def box(rv, nslot, grp_want, open_br_want, out_want, slot_touch0, txt0):
    ob = h.node(child(rv, 0)); assert ob[2] == open_br_want, hex(ob[2])
    inner = kids(child(rv, 0, 1))
    assert tag(inner[1]) == out_want
    grp = child(rv, 0, 1, 2, 1); assert tag(grp) == grp_want, hex(tag(grp))
    gk = kids(grp)
    frame = gk[0]; fr = [tag(x) for x in kids(frame)]; assert len(fr) == 9 and all((t >> 24) == 0x42 for t in fr)
    slots = []
    for s in range(nslot):
        sv = gk[1 + s]
        sb = h.node(child(sv, 0)); assert (sb[2] >> 24) == 0x01
        body = child(sv, 0, 1); bk = kids(body)
        st = [t for t, e, v in sub(bk[1], 3)]
        ck = tag(bk[2]); assert (ck >> 24) == 0x01
        tk = []
        for t, e, v in sub(bk[2], 3):
            if t not in tk: tk.append(t)
        assert len(tk) == 2, [hex(x) for x in tk]      # the tick: [normal look's state, pressed look's state] (G1b: 1 = tick)
        tx = dtxt(body); assert len(tx) == 1
        slots.append(dict(show_br=sb[2], touch=tag(bk[0]), bg=st, check_br=ck, tick=tk, txt=tx[0]))
    assert slots[0]['touch'] == slot_touch0 and slots[0]['txt'][0] == txt0, (hex(slots[0]['touch']), hex(slots[0]['txt'][0]))
    lit = child(rv, 0, 1, 2, 0, 0)               # the box's copy of the row it opens at (0xe6: the row's own node)
    lsw = h.node(child(lit, 0)); lbody = child(lit, 0, 1); lk = kids(lbody)
    lit_d = dict(node=tag(lit), show_br=lsw[2], bg=[t for t, e, v in sub(lk[1], 3)],
                 sw=[tag(x) for x in lk if (tag(x) >> 24) == 0x01], txt=dtxt(lbody))
    return dict(open_br=ob[2], out=out_want, grp=grp_want, frame=fr, slots=slots, grp_node=tag(frame), lit=lit_d)
bx_ef = box(R[10], *LOC['SET_BOX_EF'])
bx_e6 = box(R[11], *LOC['SET_BOX_E6'])
for s in range(5): assert TAGS['efbox%d' % s] == bx_ef['slots'][s]['touch']
EL = LOC['SET_BOX_EF_LIT']
assert bx_ef['lit']['node'] == EL['node'] and bx_ef['lit']['show_br'] == EL['show_br'] and bx_ef['lit']['sw'] == EL['sw'] \
    and [t for t, e in bx_ef['lit']['txt']] == EL['txt'], bx_ef['lit']
assert bx_e6['lit']['node'] == LOC['SET_BOX_E6_LIT_NODE']        # 0xe6's box lights row 3 itself
assert bx_ef['slots'][0]['tick'] == LOC['SET_BOX_TICKS']['ef'] and bx_e6['slots'][0]['tick'] == LOC['SET_BOX_TICKS']['e6']
for s in range(6): assert TAGS['e6box%d' % s] == bx_e6['slots'][s]['touch']
# header: title text + Back (its touch, its glow switch)
hdr = R[9]
title = dtxt(hdr)
assert title[0][0] == LOC['SET_TITLE_TXT'], hex(title[0][0])
back_br = [t for t, e, v in sub(hdr, 1)]
assert back_br[:2] == LOC['SET_BACK_BR'], [hex(x) for x in back_br]
back_bg = [t for t, e, v in sub(hdr, 3)]
assert len(back_bg) == 3

# every tag of every subtree we draw (the probe's snapshot list and the layout table's allowed set)
allt = sorted(set(t for v in R for t in subtags(v)))
J = dict(screen=SID, layer=4, roots=NR, paths=NP, root_list_va=ZA, path_list_va=plist_va, blob_bytes=len(blob),
         rec_va=SCR + 16 * SID, rec=list(struct.unpack('<4I', rec)), templates=[E6, EF, F0],
         gate=dict(va=e31 + 8, old=OLD3, new=GEN3), handlers=[H1, H2],
         catch_tag=m_tag, tags=TAGS, path_order=[nm for nm, _, _ in P],
         rows=rows, box_ef=bx_ef, box_e6=bx_e6, title=title[0], back=dict(touch=TAGS['back'], show_br=back_br[0],
         glow_br=back_br[1], bg=back_bg), all_tags=allt,
         pokes=[[ZA, blob.hex()], [SCR + 16 * SID, rec.hex()], [e31 + 8, struct.pack('<I', GEN3).hex()]],
         patched_sha256_alone=None)

lines = ['# settings (the Settings page = our screen 0x31 with VW Setup-page nodes; gate word unconditional), hmiprep format:',
         '# <hex file offset> <sha256 of the stock bytes> <new bytes>',
         '# generated by gen_settings.py from the stock 5614 hmi (sha256 %s)' % STOCK_SHA]
def line(va, new, why):
    o = off(va); old = h.b[o:o + len(new)]
    lines.append('# settings: ' + why)
    lines.append('%x %s %s' % (o, hashlib.sha256(old).hexdigest(), new.hex()))
    img[o:o + len(new)] = new
line(ZA, blob, 'root list of 0x31 (%d roots), its touch-path list (%d paths) and the paths' % (NR, NP))
line(SCR + 16 * SID, rec, 'screen 0x31 record = layer 4, %d roots, %d paths (both lists ours)' % (NR, NP))
line(LMAP + SID * 3, bytes([4, SID, 0]), 'guard: 0x31 layer-map entry (unchanged)')
line(e31, h.rd(e31, 8), 'guard: 0x31 keys + notify handler words (unchanged)')
line(e31 + 8, struct.pack('<I', GEN3), "the gate: 0x31's 3rd handler word := VW's generic layer callback (0x67's)")
J['patched_sha256_alone'] = hashlib.sha256(img).hexdigest()

# ---- the layout table (page-lay.json from gen_page_lay.py; optional here: the probe run makes it) ----
LAY = [list(t) for t in LOC['SETTINGS_LAYOUT']]
# row 6 = 0xe6's plain row 0: VW's Sound page lays its pieces out as it lays out 0xe6 row 2 (our row 3: the same
# 3-part background of the same sizes, the same text kind): the values of row 3's entries copied onto row 6's tags by
# their place in the subtree (asserted), plus the move to y 335 (VW's rows are 68 apart: 63 + 4 * 68). Not from a
# snapshot of VW's own page (VW never shows that row at 335).
if LAY:
    r3, r6 = subtags(R[3]), subtags(R[6])
    pos = {13: 13, 14: 14, 15: 15, 16: 16, 38: 29}   # row 3 index -> row 6 index: middle pictures x3, right cap, text
    for a, b in ((13, 13), (14, 14), (15, 15), (16, 16)): assert (r3[a] >> 24) == (r6[b] >> 24), (a, hex(r3[a]), hex(r6[b]))
    assert r3[38] == ROW6['r3_text'] and r6[29] == ROW6['r6_text'] and r6[16] == ROW6['r6_mid'] and r3[16] == ROW6['r3_mid']
    add = []
    for op, tg, v in LAY:
        if tg in r3 and r3.index(tg) in pos: add.append([op, r6[pos[r3.index(tg)]], v])
    got = sorted((op, tg) for op, tg, v in add)
    assert got == sorted(tuple(x) for x in ROW6['copied']), [(o, hex(t)) for o, t in got]
    ROW6_Y = ROW6['y0'] + 4 * ROW6['pitch']
    add.append([2, ROW6['group'], (0 & 0xffff) | ((ROW6_Y - ROW6['y0']) << 16)])   # dyn offset: the row's own y is y0
    assert not any(tg in r6 for op, tg, v in LAY if tg not in ROW6['shared']), 'row 6 tags already in the table'
    LAY = LAY + add
for op, tg, v in LAY:
    assert tg in allt, 'layout tag %#x not in our tree' % tg
    assert 1 <= op <= 6
J['lay_n'] = len(LAY)

os.makedirs(out, exist_ok=True)
open(os.path.join(out, 'settings.patch'), 'w').write('\n'.join(lines) + '\n')
hx = lambda v: '%#x' % v if isinstance(v, int) else [hx(x) for x in v] if isinstance(v, (list, tuple)) else \
    {k: hx(x) for k, x in v.items()} if isinstance(v, dict) else v
json.dump(J, open(os.path.join(out, 'settings.json'), 'w'), indent=1)

# ---- hmi_page.h for the link (os_hmi.c): one struct hmi_page_map initializer (link.h's order) + the layout table ----
OWN = [1, 2, 2, 1, 2, 4, 1, 1, 1, 1, 2, 1]       # per root: which template's pieces (bit 0 0xe6, 1 0xef, 2 0xf0)
own = {}
for k, v in enumerate(R):
    for t in subtags(v): own[t] = own.get(t, 0) | OWN[k]
def ci(v): return '0x%xu' % v
def arr(vs, n=None):
    vs = list(vs) + [0] * ((n or len(vs)) - len(vs)); return '{ ' + ', '.join(ci(x) for x in vs) + ' }'
rw = []
for k, r_ in enumerate(rows):
    tx = [e for t, e in r_['txt']]
    rw.append('{ %s, %s, %s, %s, %s, %s }' % (ci(r_['show_br']), ci(r_['touch'] if k < 4 else 0), arr(r_['bg'], 3),
              ci(r_['sw'][0]), arr(r_['tick'], 2), arr(tx, 2)))
assert len(rw) == 6
def boxinit(b):
    sl = ', '.join('{ %s, %s, %s, %s, %s, %s }' % (ci(x['show_br']), ci(x['touch']), ci(x['bg'][0] if x['bg'] else 0),
                   ci(x['check_br']), arr(x['tick'], 2), ci(x['txt'][1])) for x in b['slots'])
    return '{ %s, %s, %s, %d, { %s } }' % (ci(b['open_br']), ci(b['out']), ci(b['grp']), len(b['slots']), sl)
assert len(bx_ef['slots']) == 5 and len(bx_e6['slots']) == 6
lit = bx_ef['lit']
MAP = '{ 0x%x, 4, { 0x%x, 0x%x, 0x%x }, %s, %s, %s, %s, { %s }, { %s, %s }, %s, %s, %s, %s }' % (
    SID, E6, EF, F0, ci(m_tag), ci(TAGS['back']), ci(back_br[1]), ci(title[0][1]), ', '.join(rw),
    boxinit(bx_ef), boxinit(bx_e6), ci(lit['show_br']), ci(lit['sw'][0]), arr(lit['bg'], 3), arr([e for t, e in lit['txt']], 2))
HP = ['/* generated by gen_settings.py (positions: never commit). The Settings page map. */',
      '#define HP_PAGE_MAP %s' % MAP,
      '#define HP_REC_VA 0x%x' % (SCR + 16 * SID), '#define HP_REC %s' % arr(struct.unpack('<4I', rec)),
      '#define HP_GATE_VA 0x%x' % (e31 + 8), '#define HP_GATE_NEW 0x%x' % GEN3, '#define HP_GATE_OLD 0x%x' % OLD3,
      '#define HP_LAY_N %d' % len(LAY),
      '#define HP_LAY_OP { %s }' % (', '.join(str(t[0]) for t in LAY) or '0'),
      '#define HP_LAY_TAG { %s }' % (', '.join('0x%x' % t[1] for t in LAY) or '0'),
      '#define HP_LAY_VAL { %s }' % (', '.join('0x%x' % (t[2] & 0xffffffff) for t in LAY) or '0'),
      '#define HP_LAY_OWN { %s }' % (', '.join(str(own[t[1]]) for t in LAY) or '0')]
open(os.path.join(out, 'hmi_page.h'), 'w').write('\n'.join(HP) + '\n')
print('settings: %d roots, %d paths, %d bytes at %#x..%#x; record %s; layout %d; patched sha256 (alone) %s'
      % (NR, NP, len(blob), ZA, ZA + len(blob), rec.hex(), len(LAY), J['patched_sha256_alone']))
