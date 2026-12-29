# hmimodel.py (locator form): the hmi's screen tables as data. No positions; every table base and bound
# comes from the locator's output (locate.json) for the user's own file, read by setup() before `from hmimodel import *`.
# Reads any copy of hmi (stock or patched) from bytes; no VW bytes are written anywhere by this module.
import struct, hashlib, json, os, sys
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
import hmiscan

KIND = {0: 'grp', 1: 'branch', 2: 'img', 3: 'state', 4: 'txt', 5: 'dtxt', 7: 'rect'}
NSCR = 255
# the link's own segment (our choices): part 0 the link, part 1 its zeroed data, the rest free. Our scene data goes into
# the program-end zero area when that holds ZONE_NEED bytes, else into the segment's free rest.
SEG_VA, SEG_SIZE, LINK_SIZE, BSS_SIZE = 0x1000000, 0x30000, 0x1a000, 0x10000
ZONE_NEED = 0x800


def setup(hmi_path, locate_json):
    """table bases and segment bounds from locate.json + the file's ELF headers (module globals)"""
    g = globals()
    J = json.load(open(locate_json)); V = J['values']
    e = hmiscan.Hmi(hmi_path)
    x, w = e.X, e.W
    g.update(STOCK_SHA=J['file_sha256'], STOCK_SIZE=J['file_size'], LOC=V,
             SEG1_VA=x[0], SEG1_OFF=x[1], SEG1_FSZ=x[2])
    g['SEG1_MAPPED_END'] = (x[0] + x[2] + 0xfff) & ~0xfff        # last page mapped whole
    g['SLACK_VA'] = ((x[0] + x[2] + 3) & ~3) + 8                 # first 4-aligned byte 8 past p_filesz end
    g['SLACK_END'] = g['SEG1_MAPPED_END']
    g['SEG_OFF'] = (J['file_size'] + 0xfff) & ~0xfff
    g['IN_SEG'] = g['SLACK_END'] - g['SLACK_VA'] < ZONE_NEED
    if g['IN_SEG']:
        g['SLACK_VA'], g['SLACK_END'] = SEG_VA + LINK_SIZE + BSS_SIZE, SEG_VA + SEG_SIZE
    g['RW_FILE'] = (w[1], w[1] + w[2])                           # RW LOAD's file bytes: never touched
    for k in ('LAYERMAP', 'TEX', 'TEXN', 'GRP_FLAGS', 'NGRP_FLAGS', 'CLIP', 'TL', 'TL_STRIDE', 'TL_MAX', 'DYN_GRP', 'STA_GRP',
              'DYN_IMG', 'STA_IMG', 'DYN_TXT', 'STA_TXT', 'BR_INIT', 'ST_INIT'):
        g[k] = V[k]
    g['SCR'] = V['SCR_TABLE']
    g['NDYN_GRP'] = V['GROUP_MAX']
    g['REC'] = {0: (g['DYN_GRP'], g['STA_GRP'], 0x34), 2: (g['DYN_IMG'], g['STA_IMG'], 0x38),
                4: (g['DYN_TXT'], g['STA_TXT'], 0x3c), 5: (g['DYN_TXT'], g['STA_TXT'], 0x3c)}


def off(va):
    if SEG1_VA <= va < SEG1_MAPPED_END:   # the segment and its slack (mapped; file bytes exist up to the next segment)
        return va - SEG1_VA + SEG1_OFF
    if IN_SEG and SLACK_VA - 8 <= va < SLACK_END:   # our zone in the link's segment (zeros until the patch)
        return va - SEG_VA + SEG_OFF
    raise ValueError('VA %#x outside the R+X segment' % va)


class Hmi:
    def __init__(s, data):
        s.b = bytes(data)

    @classmethod
    def load(cls, path, want_stock=True):
        b = open(path, 'rb').read()
        if want_stock:
            assert len(b) == STOCK_SIZE and hashlib.sha256(b).hexdigest() == STOCK_SHA, 'not the hmi the locator read'
        if IN_SEG: b += bytes(SEG_OFF + SEG_SIZE - len(b))    # the new segment, zero-filled as hmiprep makes it
        return cls(b)

    def rd(s, va, n): o = off(va); return s.b[o:o + n]
    def u8(s, va): return s.b[off(va)]
    def u16(s, va): return struct.unpack_from('<H', s.b, off(va))[0]
    def u32(s, va): return struct.unpack_from('<I', s.b, off(va))[0]
    def node(s, va): return struct.unpack('<HHII', s.rd(va, 12))   # eidx, ccnt, tag, cptr

    def scr(s, sid):
        layer, slot, roots, npath, plist, cst, rlist = struct.unpack('<BBBBIII', s.rd(SCR + sid * 16, 16))
        return dict(layer=layer, slot=slot, roots=roots, npath=npath, plist=plist, cst=cst, rlist=rlist)

    def tl(s, l):
        o, w, mx, font, al = struct.unpack('<IHBBB', s.rd(TL + l * TL_STRIDE, 9))
        return dict(off=o, w=w, max=mx, font=font, align=al)

    def dgrp(s, idx):   # dynamic group record (rodata defaults): a, key, x, y, 3x3 float matrix
        a, key, x, y = struct.unpack('<BxHhh', s.rd(DYN_GRP + idx * 0x34, 8))
        return dict(a=a, key=key, x=x, y=y)

    def dtxt(s, idx):   # dynamic text record defaults: a, layout, x, y, fg, bg
        a, lay, x, y, fg, bg = struct.unpack('<BxHhhII', s.rd(DYN_TXT + idx * 0x3c, 16))
        return dict(a=a, layout=lay, x=x, y=y, fg=fg, bg=bg)

    # ---- the walk (bounds-checked; returns problems instead of crashing) ----
    def walk_screen(s, sid, visit, problems, maxdepth=40):
        r = s.scr(sid)
        seen = set()

        def go(va, n, depth, path):
            if depth > maxdepth:
                problems.append((sid, 'depth > %d at %s' % (maxdepth, path))); return
            for i in range(n):
                nv = va + 12 * i
                try:
                    eidx, cc, tag, cp = s.node(nv)
                except ValueError as ex:
                    problems.append((sid, 'node %s: %s' % (path + [i], ex))); return
                visit(sid, nv, eidx, cc, tag, cp, path + [i])
                p = node_problem(eidx, tag)
                if p: problems.append((sid, 'node %#x %s: %s' % (nv, path + [i], p)))
                if cc:
                    if not cp: problems.append((sid, 'node %#x has %d kids, no pointer' % (nv, cc))); continue
                    if (nv, cp) in seen: continue
                    seen.add((nv, cp))
                    try: off(cp); off(cp + 12 * cc - 1)
                    except ValueError as ex: problems.append((sid, 'kids of %#x: %s' % (nv, ex))); continue
                    go(cp, cc, depth + 1, path + [i])
        if r['roots']:
            try: off(r['rlist']); off(r['rlist'] + 12 * r['roots'] - 1)
            except ValueError as ex: problems.append((sid, 'root list: %s' % ex)); return r
            go(r['rlist'], r['roots'], 0, [])
        return r

    def touch_paths(s, sid, problems):
        r = s.scr(sid)
        out = []
        for t in range(r['npath']):
            try:
                p = s.u32(r['plist'] + 4 * t)
                steps = [s.u8(p)]
                if steps[0] >= r['roots']: problems.append((sid, 'path %d: root %d >= %d' % (t, steps[0], r['roots']))); continue
                nv = r['rlist'] + 12 * steps[0]
                for _ in range(64):
                    st = s.u8(p + len(steps)); steps.append(st)
                    eidx, cc, tag, cp = s.node(nv)
                    if st >= cc: break
                    nv = cp + 12 * st
                else:
                    problems.append((sid, 'path %d: no end in 64 steps' % t)); continue
                eidx, cc, tag, cp = s.node(nv)
                out.append((t, bytes(steps).hex(' '), nv, tag, eidx))
            except ValueError as ex:
                problems.append((sid, 'path %d: %s' % (t, ex)))
        return out


def node_problem(eidx, tag):
    k = (tag >> 24) & 0xf
    if k not in KIND: return 'unknown kind %d' % k
    if k == 2 and eidx >= TEXN: return 'image eidx %#x >= tex count' % eidx
    if k in (4, 5) and eidx > TL_MAX: return 'text layout %#x > %#x' % (eidx, TL_MAX)
    if k == 0 and eidx >= NGRP_FLAGS: return 'group eidx %#x >= %d' % (eidx, NGRP_FLAGS)
    if k == 0 and (tag & 0x40000000) and (tag & 0xfffff) >= NDYN_GRP: return 'dyn group record %#x >= %#x' % (tag & 0xfffff, NDYN_GRP)
    if k == 1 and eidx >= (ST_INIT - BR_INIT) // 2: return 'branch eidx out of the init table'
    return None


def index(h, screens=range(NSCR)):
    """per resource, the screens that use it: layouts, dyn groups, branches (by tag record), dyn texts, touch ends"""
    ix = {'layout': {}, 'dgrp': {}, 'branch': {}, 'dtxt': {}, 'touch': {}, 'state': {}}
    probs = []

    def v(sid, nv, eidx, cc, tag, cp, path):
        k = (tag >> 24) & 0xf
        dyn = bool(tag & 0x40000000)
        if k in (4, 5): ix['layout'].setdefault(eidx, set()).add(sid)
        if k in (4, 5) and dyn: ix['dtxt'].setdefault(tag & 0xfffff, set()).add(sid)
        if k == 0 and dyn: ix['dgrp'].setdefault(tag & 0xfffff, set()).add(sid)
        if k == 1: ix['branch'].setdefault(tag & 0xfffff, set()).add(sid)
        if k == 3: ix['state'].setdefault(tag & 0xfffff, set()).add(sid)
    for sid in screens:
        h.walk_screen(sid, v, probs)
        for t in h.touch_paths(sid, probs):
            ix['touch'].setdefault(t[3] & 0x7fffffff, set()).add(sid)
    return ix, probs


def code_literals(h, values):
    """4-aligned words in .text..rodata equal to any value (a tag passed by page code as a literal)"""
    want = set(values)
    hits = {}
    b = h.b
    for o in range(0, SEG1_FSZ - 3, 4):
        w = struct.unpack_from('<I', b, o)[0]
        if w in want: hits.setdefault(w, []).append(o - SEG1_OFF + SEG1_VA)
    return hits
