#!/usr/bin/env python3
# gen_addrs.py (locator form): hmi_link.h + link.json for the native link, from the stock 5614 hmi and the locator's
# output (locate.py --json). No positions and no code words; every position comes from locate.json, every
# code shape is checked by digest (shapesum.py, shapes.txt) against the user's own file. The build stops on any mismatch.
# usage: gen_addrs.py <stock hmi> <locate.json> <out dir> <stage1-ours.json> <phones.json> <phones.patch>
import sys, os, json, struct
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
from hmiscan import Hmi
from armshape import asm as _asm
import shapesum

hmi, locj, out = sys.argv[1:4]
h = Hmi(hmi); raw = h.d
J = json.load(open(locj)); H = J['values']
T = lambda v: tuple(T(x) for x in v) if isinstance(v, list) else v
H = {k: T(v) for k, v in H.items()}
fo = h.off
w32 = h.w
asm = lambda va: _asm(h, va)
R = frozenset
def bl_target(va):
    a = asm(va); assert a[0] == 'bl' and len(a) == 2, 'not a bl at %#x' % va
    return a[1]
def b_target(va):
    a = asm(va); assert a[0] == 'b', 'not a b at %#x' % va
    return a[1]
def lit(va):
    a = asm(va); assert a[0] == 'ldr=', 'not ldr [pc] at %#x' % va
    return a[2]
plt_of = h.plt_of
shape = lambda group, spans, why='': shapesum.check(lambda va, n: raw[fo(va):fo(va) + n], 'gen_addrs', group, spans, why)

EXEC = plt_of('_ZN16QCoreApplication4execEv'); ACT = plt_of('_ZN11QMetaObject8activateEP7QObjectPKS_iPPv')
HOOK_BOOT, HOOK_TOUCH, EMIT = H['HOOK_BOOT'], H['HOOK_TOUCH'], H['EMIT']
assert bl_target(HOOK_BOOT) == EXEC, 'boot hook site'
assert bl_target(HOOK_TOUCH) == ACT, 'touch hook site'
shape('emit', [(EMIT + 0x20, 1), (EMIT + 0x28, 2)], 'emitter: MO literal, signal index, argv')
assert lit(EMIT + 0x20) == H['MO_TOUCH'], 'emitter meta-object'
LOCK, UNLOCK, CREATE = plt_of('pthread_mutex_lock'), plt_of('pthread_mutex_unlock'), plt_of('pthread_create')

TL, TL_STRIDE = H['TL'], H['TL_STRIDE']
def slot(spare, frm=None):
    off = w32(TL + spare * TL_STRIDE)
    mx = h.b(TL + spare * TL_STRIDE + 6)
    if frm is not None: mx = min(mx, h.b(TL + frm * TL_STRIDE + 6))
    return (spare, H['TEXT_BUF'] + off * 4, mx)
ROLES = ['TITLE', 'SUB', 'EXTRA', 'PHONES', 'WIRELESS', 'STATUS']
slots = [slot(*H['OWN_' + k]) for k in ROLES]
si = H['SI_ROW']; assert slot(si[0])[1:] == tuple(si[1:]), 'SI row'
slots.append(tuple(si))
for s in slots: assert s[2] >= 8 and H['TEXT_BUF'] <= s[1] and h.in_rw(s[1])

A = json.load(open(sys.argv[4]))
br = [A['branches'][k] for k in ('A', 'P', 'title', 'sub')] + [H['B_A_PH'][3], H['B_A_WL'][3]]
glow_init = [H['B_A_PH'][5], H['B_A_WL'][5]]

# the link's own segment: our choices (part 0 104 KiB, part 1 after it) placed right after hmi's RW segment's file end
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from hmimodel import SEG_VA, SEG_SIZE, LINK_SIZE
SEG_OFF = (len(raw) + 0xfff) & ~0xfff
V = dict(SEG_VA=SEG_VA, SEG_SIZE=SEG_SIZE, LINK_SIZE=LINK_SIZE, SEG_OFF=SEG_OFF,
         HOOK_BOOT=HOOK_BOOT, HOOK_TOUCH=HOOK_TOUCH, PLT_EXEC=EXEC, PLT_ACTIVATE=ACT, PLT_LOCK=LOCK, PLT_UNLOCK=UNLOCK,
         PLT_CREATE=CREATE, MUTEX=H['MUTEX'], SET_TEXT_LIT=H['SET_TEXT_LIT'], SET_TEXT_ID=H['SET_TEXT_ID'],
         SET_BRANCH=H['SET_BRANCH'], ALPHA_SET=H['ALPHA_SET'], LAYERS=H['LAYERS'], NLAYERS=H['NLAYERS'],
         FBO_A=H['FBO_A'], FBO_B=H['FBO_B'], FBO_NONE=H['FBO_NONE'],
         SCR_A=H['SCR_APPCONN'], SCR_P=H['SCR_APPCP'], SCR_SYSINFO=H['SCR_SYSINFO'], SCR_115=H['SCR_CBL_NEW'],
         SCR_113=H['SCR_CBL_CONN'], TOUCH_TAG=H['TOUCH_TAG'], INFO_TAG=H['INFO_TAG'], APPCP_TAG=H['APPCP_TAG'],
         SYSINFO_TAG=H['SYSINFO_TAG'], INFO_ALPHA=H['INFO_ALPHA'], APPCP_ALPHA=H['APPCP_ALPHA'],
         SYSINFO_ALPHA=H['SYSINFO_ALPHA'], CLICK=H['CLICK'], AUDIO_PTR_LIT=H['AUDIO_PTR_LIT'])
# ---- the live branch / state values: each setter's own compare word (no stock getter exists) ----
# wrapper -> lock, API (bl impl), unlock; impl: kind check, index bound literal, base + off literals, the live u16 load
def impl_of(wrapper):
    bls = [a for a in range(wrapper, wrapper + 0x30, 4) if asm(a)[0] == 'bl' and len(asm(a)) == 2]
    assert len(bls) == 3 and bl_target(bls[0]) == H['LOCK_FN'] and bl_target(bls[2]) == H['LOCK_FN'] + 12, 'wrapper shape %#x' % wrapper
    api = bl_target(bls[1])
    return api, bl_target(api + 4)
def live_array(wrapper, group):
    api, f = impl_of(wrapper)
    shape(group, [(wrapper, 1), (api, 2), (f, 2), (f + 0x28, 1), (f + 0x3c, 1), (f + 0x44, 1)], 'wrapper, API, kind check, bound compare, live word load')
    bound = lit(f + 0x20)
    base = lit(f + 0x34)
    if asm(f + 0x38)[0] == 'ldr=': off = lit(f + 0x38)        # base and offset literals
    else:                                                      # one literal, then an immediate add/sub on it before ldrh
        rb = asm(f + 0x34)[1]
        im = [x for x in (asm(v) for v in range(f + 0x38, f + 0x44, 4)) if x[0] in ('add', 'sub') and x[1:3] == (rb, rb) and isinstance(x[3], int)]
        assert len(im) == 1 and asm(f + 0x44)[:4] == ('ldrh', asm(f + 0x44)[1], rb, 0), 'live word load %#x' % f
        off = im[0][3] if im[0][0] == 'add' else -im[0][3]
    return (base + off) & 0xffffffff, bound
BR_RAM, BR_MAX = live_array(H['SET_BRANCH'], 'live_branch')
ST_RAM, ST_MAX = live_array(H['NP_STATE'], 'live_state')
assert (BR_RAM, BR_MAX, ST_RAM, ST_MAX) == (H['BR_RAM'], H['BR_MAX'], H['ST_RAM'], H['ST_MAX']), 'live arrays: locator and setter shapes disagree'
for a in (BR_RAM, ST_RAM): assert h.in_rw(a) and h.in_rw(a + 0x4000), 'live arrays not in hmi data/bss'

# ---- the Phones list map (phones.json) ----
P = json.load(open(sys.argv[5]))
X = lambda v: int(v, 16) if isinstance(v, str) else v
SCR, TMPL, LAYER = X(P['screen']), X(P['template']), P['layer']
SCR_TABLE = H['SCR_TABLE']
assert h.b(SCR_TABLE + SCR * 16) == LAYER and h.b(SCR_TABLE + TMPL * 16) == LAYER, 'screen layers'
POP_LAYER = H['NP_CONFIRM'][1]; assert POP_LAYER == 0x12
hd = P['header']
rows = [dict((k, X(r[k])) for k in ('group', 'content_branch', 'icon_branch', 'bin_branch', 'bin_icon_branch', 'name_layout',
                                    'row_touch', 'bin_touch')) for r in P['rows']]
for i, r in enumerate(P['rows']): rows[i]['st'] = [X(v) for v in r['icon_states']]
assert len(rows) == 5 and len(P['empty_box_layouts']) == 6
brs = [X(hd['back_glow_branch']), X(hd['add_icon_branch']), X(hd['delall_branch']), X(P['body_branch'])] + \
      [r[k] for r in rows for k in ('content_branch', 'icon_branch', 'bin_branch', 'bin_icon_branch')]
sts = [s_ for r in rows for s_ in r['st']]
for b in brs: assert b >> 24 == 1 and (b & 0xfffff) <= BR_MAX, 'branch %#x' % b
for s_ in sts: assert s_ >> 24 == 3 and (s_ & 0xfffff) <= ST_MAX, 'state %#x' % s_
grps = [r['group'] for r in rows] + [X(P['cursor_group'])]
for g in grps: assert g & 0x4f000000 == 0x40000000 and (g & 0xfffff) <= H['GROUP_MAX'], 'dyn group %#x' % g
TEXT_BUF, TEXT_IDS = H['TEXT_BUF'], H['TEXT_IDS']; assert H['NP_TL'] == TL and H['NP_TL_STRIDE'] == TL_STRIDE
lays = [X(P['title_layout'])] + [r['name_layout'] for r in rows] + [X(v) for v in P['empty_box_layouts']]
for l in lays: assert 8 <= h.b(TL + l * TL_STRIDE + 6) < 255, 'layout %#x' % l
# ---- the list's layout: tint and text colour, each through its locked wrapper; the live word = the impl's compare word
SET_TINT, SET_TCOL = H['SET_TINT'], H['SET_TCOL']
ta, ti = impl_of(SET_TINT); ca, tc = impl_of(SET_TCOL)
TINT_MAX, TINT_PIC = H['TINT_MAX'], H['TINT_PIC']
TCOL_MAX, TCOL_BASE = H['TXT_REC_MAX'], H['TXT_REC'] + 8
assert TCOL_MAX == lit(tc + 0x74) and TCOL_BASE == lit(tc + 0x80) + 8, 'text colour impl literals'
shape('tint_colour', [(ta, 2), (ti, 1), (ca, 2), (tc, 1), (tc + 0x84, 2)], 'APIs, dyn-tags-only tests, 16-byte colour records')
for a in (TINT_PIC, TCOL_BASE): assert h.in_rw(a), 'live words not in hmi data/bss %#x' % a
LAY = [list(t) for t in H['PHONES_LAYOUT']]                                # (scene data: screens.loc)
assert len(LAY) == 85
for op, tag, v in LAY:
    i = tag & 0xfffff
    if op == 5: assert tag & 0x4f000000 == 0x42000000 and i <= TINT_MAX, 'tint tag %#x' % tag
    if op == 6: assert tag & 0x4f000000 == 0x45000000 and i <= TCOL_MAX, 'colour tag %#x' % tag
    if op <= 4: assert tag & 0x40000000 and (tag & 0xf00000) in (0x100000, 0x300000, 0x400000), 'move/stretch tag %#x' % tag
# ---- the gate word: the list screen's 3rd handler word, the generic handler when hmiprep applied the list's lines
HTAB = H['HTAB']
GATE_VA = HTAB + H['GATE_SCR'] * 12 + 8; GATE_NEW = w32(HTAB + H['GATE_FROM'] * 12 + 8); GATE_OLD = w32(GATE_VA)
assert h.b(H['LMAP'] + H['GATE_SCR'] * 3 + 1) == H['GATE_SCR'] and h.in_text(GATE_NEW) and h.in_text(GATE_OLD) and GATE_NEW != GATE_OLD, 'gate word'
# phones.patch's new record of our screen: the link turns the list on only if hmi holds it (os_hmi.c)
REC_VA = SCR_TABLE + SCR * 16
rec_new = None
for l in open(sys.argv[6]):
    w = l.split()
    if len(w) == 3 and not l.startswith('#') and int(w[0], 16) == fo(REC_VA): rec_new = bytes.fromhex(w[2])
assert rec_new is not None and len(rec_new) == 16 and rec_new != raw[fo(REC_VA):fo(REC_VA) + 16], 'phones.patch: our record line'
REC = list(struct.unpack('<4I', rec_new))
LIST_MAP = [SCR, LAYER, TMPL, POP_LAYER, lays[0], lays[6:12], X(hd['back_touch']), X(hd['add_touch']), X(hd['delall_touch']),
            X(P['catch_all_tag']), brs[0], brs[1], brs[2], brs[3], grps[5],
            [[r['group'], r['content_branch'], r['icon_branch'], r['bin_branch'], r['bin_icon_branch'], r['st'][0], r['st'][1],
              r['name_layout'], r['row_touch'], r['bin_touch']] for r in rows]]
# ---- the native Disconnect's two hooks: press (VW's handler arms the USB-reset flag with its first call) and reset
INST, DISC_SET, DISC_GET = H['INST'], H['DISC_SET'], H['DISC_GET']
HOOK_DPRESS, HOOK_DRESET, DC_HANDLER, DC_VTBL = H['HOOK_DPRESS'], H['HOOK_DRESET'], H['DC_HANDLER'], H['DC_VTBL']
assert h.aligned_refs(DC_HANDLER) == [DC_VTBL], 'the handler: one reference, its vtable word'
assert bl_target(DC_HANDLER + 8) == INST, 'handler entry'
assert bl_target(HOOK_DPRESS) == DISC_SET and HOOK_DPRESS == DC_HANDLER + 0x10, 'press site: calls the setter'
assert bl_target(HOOK_DRESET - 4) == INST and bl_target(HOOK_DRESET) == DISC_GET, 'reset site: bl instance; bl getter'
RS = b_target(HOOK_DRESET + 8); TAIL = HOOK_DRESET + 12
assert RS == H['RS'] and bl_target(RS) == INST, 'reset branch'
reset_fn = bl_target(RS + 0x1c)
assert h.string_loads(' ==== HMI ==== INFO: VPowerProxy::RequestUSBReset') and \
    any(h.func_of(s) == reset_fn for s in h.string_loads(' ==== HMI ==== INFO: VPowerProxy::RequestUSBReset')), 'reset branch: RequestUSBReset'
assert b_target(RS + 0x20) == TAIL, 'reset branch ends in the no-reset tail'
assert bl_target(HOOK_DRESET - 0x14) == INST and bl_target(HOOK_DRESET - 0x10) == bl_target(RS + 4), 'check before the site'
shape('disc', [(DISC_GET, 2), (DISC_SET, 1), (DISC_SET + 0x4c, 1), (DISC_SET + 0x54, 1), (INST, 1), (INST + 0x0c, 1), (DC_HANDLER, 2),
               (HOOK_DPRESS - 4, 1), (HOOK_DRESET - 8, 1), (HOOK_DRESET + 4, 2), (RS + 0x20, 1), (TAIL, 2)], 'Disconnect getter/setter, handler, press and reset sites, tail')
V.update(DISC_SET=DISC_SET, DISC_GET=DISC_GET)
# ---- VW's render call inside its own lock: the bl at DRAW_SITE -> link_draw_stub (calls link_draw, then the render)
DRAW_WRAP, DRAW_SITE, DRAW_TO, DRAW_INNER, DRAW_CALLER = H['DRAW_WRAP'], H['DRAW_SITE'], H['DRAW_TO'], H['DRAW_INNER'], H['DRAW_CALLER']
assert lit(DRAW_WRAP + 4) == H['MUTEX'], 'draw: the wrapper loads hmi\'s mutex'
assert bl_target(DRAW_WRAP + 0xc) == LOCK, 'draw: the wrapper takes the lock'
assert DRAW_SITE == DRAW_WRAP + 0x10 and bl_target(DRAW_SITE) == DRAW_TO, 'draw: the site is bl render'
assert b_target(DRAW_SITE + 0x10) == UNLOCK, 'draw: the wrapper ends in the unlock'
assert w32(DRAW_SITE + 0x14) == H['MUTEX'], 'draw: the literal after the wrapper'
assert bl_target(DRAW_TO + 8) == DRAW_INNER, 'draw: the render calls the scene walk'
shape('draw', [(DRAW_WRAP, 3), (DRAW_SITE + 4, 4), (DRAW_TO, 2), (DRAW_TO + 0xc, 2)], 'locked render wrapper and the render')
assert bl_target(DRAW_CALLER) == DRAW_WRAP, 'draw: the wrapper caller'
def br_any(va, w):
    if (w >> 25) & 7 == 5 and w >> 28 != 0xf:
        o = w & 0xffffff; o -= (1 << 24) if o & 0x800000 else 0; return va + 8 + o * 4
    if w >> 25 == 0x7d:
        o = w & 0xffffff; o -= (1 << 24) if o & 0x800000 else 0; return va + 8 + o * 4 + ((w >> 23) & 2)
    return None
TEXT_VA, TEXT_END = h.X[0], h.X[0] + h.X[2]
def calls_to(targets):
    C = {t: [] for t in targets}
    for va in range(TEXT_VA, TEXT_END & ~3, 4):
        t = br_any(va, w32(va))
        if t in C: C[t].append(va)
    return C
CALLS = calls_to((DRAW_TO, DRAW_WRAP, DRAW_INNER))
assert CALLS[DRAW_TO] == [DRAW_SITE], 'draw: the render has other callers'
assert CALLS[DRAW_WRAP] == [DRAW_CALLER], 'draw: the wrapper has other callers'
assert CALLS[DRAW_INNER] == [DRAW_TO + 8], 'draw: the scene walk has other callers'
for a in (DRAW_TO, DRAW_WRAP, DRAW_SITE, DRAW_TO | 1, DRAW_WRAP | 1):
    assert not h.aligned_refs(a), 'draw: an aligned pointer to a hook target'
V.update(DRAW_TO=DRAW_TO)

# ---- VW's own keyboard for OUR car name: five sites on hmi's page thread
KB_T, KB_T_TO, KB_T_CALL, KB_T_FN = H['KB_T'], H['KB_T_TO'], H['KB_T_CALL'], H['KB_T_FN']
KB_MC, KB_OK, KB_OK_FN, KB_EN, KB_EN_FN, KB_BK, KB_BK_FN = (H[k] for k in ('KB_MC', 'KB_OK', 'KB_OK_FN', 'KB_EN', 'KB_EN_FN', 'KB_BK', 'KB_BK_FN'))
KB_FILL, KB_FILL_FN = H['KB_FILL'], H['KB_FILL_FN']
KB_INST, KB_SETMODE, KB_SET8A, KB_GET8A, KB_DISP, KB_SHOW, KB_CLOSE = (H[k] for k in ('KB_INST', 'KB_SETMODE', 'KB_SET8A', 'KB_GET8A', 'KB_DISP', 'KB_SHOW', 'KB_CLOSE'))
KB_SCR, KB_P_SCR, KB_P_8A, KB_P_MODE, KB_P_TEXT = H['KB_SCR'], H['KB_P_SCR'], H['KB_P_8A'], H['KB_P_MODE'], H['KB_P_TEXT']
assert bl_target(KB_T_CALL) == KB_T_FN and KB_T == KB_T_CALL + 8 and b_target(KB_T) == KB_T_TO, 'kbd_tail: call, then b exit'
for s_, f_ in ((KB_OK, KB_OK_FN), (KB_EN, KB_EN_FN), (KB_BK, KB_BK_FN)):
    assert KB_MC < s_ < KB_MC + 0x400 and bl_target(s_) == f_, 'keyboard slot site'
assert bl_target(KB_BK_FN + 4) == KB_DISP and b_target(KB_BK_FN + 0x10) == KB_CLOSE, 'Back slot = close(keyboard)'
assert bl_target(KB_FILL) == KB_FILL_FN and bl_target(KB_FILL - 0x2c) == KB_INST and bl_target(KB_FILL - 0x28) == KB_GET8A, 'kbd_fill: reached after the name-row test'
shape('kbd', [(KB_T_CALL - 4, 1), (KB_T_CALL + 4, 1), (KB_T_TO, 1), (KB_T_TO + 0xc, 1)] +
      [x for s_ in (KB_OK, KB_EN, KB_BK) for x in ((s_ - 0xc, 1), (s_ - 4, 1), (s_ + 4, 1))] +
      [(KB_BK_FN, 1), (KB_BK_FN + 8, 1), (KB_EN_FN + 4, 1), (KB_EN_FN + 0x34, 1), (KB_FILL - 4, 1), (KB_FILL + 4, 1),
       (KB_FILL - 0x24, 1), (KB_FILL_FN, 1), (KB_SETMODE, 1), (KB_SET8A, 1), (KB_GET8A, 1), (KB_INST, 1), (KB_DISP, 1)],
      'touch-case tail, slot sites, Back/text-field slots, fill site, keyboard data accessors')
KCALLS = calls_to((KB_OK_FN, KB_EN_FN, KB_FILL_FN))
assert KCALLS[KB_OK_FN] == [KB_OK] and KCALLS[KB_EN_FN] == [KB_EN], 'keyboard OK / text-field slots: other callers'
assert KB_FILL in KCALLS[KB_FILL_FN] and len(KCALLS[KB_FILL_FN]) == 4, 'copy of VW name: callers'
for a in (KB_T, KB_OK, KB_EN, KB_BK, KB_FILL, KB_OK_FN, KB_EN_FN):
    assert not h.aligned_refs(a), 'kbd: an aligned pointer to a hook site'
V.update(KB_T_TO=KB_T_TO, KB_OK_FN=KB_OK_FN, KB_EN_FN=KB_EN_FN, KB_BK_FN=KB_BK_FN, KB_FILL_FN=KB_FILL_FN, KB_INST=KB_INST,
         KB_SETMODE=KB_SETMODE, KB_SET8A=KB_SET8A, KB_DISP=KB_DISP, KB_SHOW=KB_SHOW, KB_SCR=KB_SCR, KB_P_SCR=KB_P_SCR,
         KB_P_8A=KB_P_8A, KB_P_MODE=KB_P_MODE, KB_P_TEXT=KB_P_TEXT, KB_S_T=KB_T, KB_S_OK=KB_OK, KB_S_EN=KB_EN, KB_S_BK=KB_BK,
         KB_S_FILL=KB_FILL)
KB_HOOKS = {'kbd_tail': [KB_T, fo(KB_T), w32(KB_T), 'b'], 'kbd_ok': [KB_OK, fo(KB_OK), w32(KB_OK)],
            'kbd_entry': [KB_EN, fo(KB_EN), w32(KB_EN)], 'kbd_back': [KB_BK, fo(KB_BK), w32(KB_BK)],
            'kbd_fill': [KB_FILL, fo(KB_FILL), w32(KB_FILL)]}

def c_init(v): return '{ %s }' % ', '.join(c_init(x) for x in v) if isinstance(v, list) else '0x%x' % v

assert V['SEG_VA'] >= h.W[0] + h.W[3] and V['SEG_VA'] + V['LINK_SIZE'] - HOOK_BOOT < 32 << 20
with open(out + '/hmi_link.h', 'w') as o:
    o.write('/* generated by gen_addrs.py from the 5614 hmi: positions, never commit */\n')
    for k, v in V.items(): o.write('#define HL_%s 0x%x\n' % (k, v))
    o.write('#define HL_SLOTS { %s }\n' % ', '.join('{ 0x%x, 0x%x, %u }' % s for s in slots))
    o.write('#define HL_BRANCHES { %s }\n' % ', '.join('0x%x' % (0x01000000 | b) for b in br))
    o.write('#define HL_GLOW_INIT { %s }\n' % ', '.join(str(g) for g in glow_init))
    for k, v in dict(BR_RAM=BR_RAM, BR_MAX=BR_MAX, ST_RAM=ST_RAM, ST_MAX=ST_MAX, TEXT_BUF=TEXT_BUF, TEXT_IDS=TEXT_IDS, TL=TL,
                     TL_STRIDE=TL_STRIDE, SHOW=H['NP_SHOW'], HIDE=H['NP_HIDE'], SET_XY=H['NP_SET_XY'], GET_XY=H['NP_GETXY'],
                     SET_STATE=H['NP_STATE']).items():
        o.write('#define HL_%s 0x%x\n' % (k, v))
    o.write('#define HL_LIST_MAP %s\n' % c_init(LIST_MAP))
    o.write('#define HL_LIST_REC_VA 0x%x\n#define HL_LIST_REC { %s }\n' % (REC_VA, ', '.join('0x%x' % w for w in REC)))
    for k, v in dict(SET_TINT=SET_TINT, TINT_PIC=TINT_PIC, TINT_MAX=TINT_MAX, SET_TCOL=SET_TCOL, TCOL_BASE=TCOL_BASE,
                     TCOL_MAX=TCOL_MAX, GATE_VA=GATE_VA, GATE_NEW=GATE_NEW, LAY_N=len(LAY)).items():
        o.write('#define HL_%s 0x%x\n' % (k, v))
    o.write('#define HL_LAY_OP { %s }\n' % ', '.join(str(t[0]) for t in LAY))
    o.write('#define HL_LAY_TAG { %s }\n' % ', '.join('0x%x' % t[1] for t in LAY))
    o.write('#define HL_LAY_VAL { %s }\n' % ', '.join('0x%x' % t[2] for t in LAY))
json.dump(dict(V, TINT_PIC=TINT_PIC, TCOL_BASE=TCOL_BASE, GATE_VA=GATE_VA, GATE_NEW=GATE_NEW, GATE_OLD=GATE_OLD, lay=LAY, BR_RAM=BR_RAM, BR_MAX=BR_MAX, ST_RAM=ST_RAM, ST_MAX=ST_MAX, list_map=LIST_MAP, list_rec=[REC_VA] + REC, slots=slots, branches=br, hooks={'boot': [HOOK_BOOT, fo(HOOK_BOOT), w32(HOOK_BOOT)],
                                                   'touch': [HOOK_TOUCH, fo(HOOK_TOUCH), w32(HOOK_TOUCH)],
                                                   'disc_press': [HOOK_DPRESS, fo(HOOK_DPRESS), w32(HOOK_DPRESS)],
                                                   'disc_reset': [HOOK_DRESET, fo(HOOK_DRESET), w32(HOOK_DRESET)],
                                                   'draw': [DRAW_SITE, fo(DRAW_SITE), w32(DRAW_SITE)], **KB_HOOKS}),
          open(out + '/link.json', 'w'), indent=1)
print('hmi_link.h + link.json: %d slots, %d switches; draw callers %d/%d/%d' % (len(slots), len(br), len(CALLS[DRAW_TO]), len(CALLS[DRAW_WRAP]), len(CALLS[DRAW_INNER])))
