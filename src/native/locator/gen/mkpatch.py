# The native link's patch lines in hmiprep's format. No positions in this file:
# they come from link.json (gen_addrs.py) and the blob's own symbol table.
#   python3 -I mkpatch.py <link.json> <link.bin> <nm output of link.elf> <stock hmi> <out patch> [<hmi_gen.h>]
# With hmi_gen.h and the blob's mark stubs: + the phone mark guard's 3 static branches.
import sys, os, json, hashlib, struct
J = json.load(open(sys.argv[1])); blob = open(sys.argv[2], 'rb').read()
syms = {l.split()[2]: int(l.split()[0], 16) for l in open(sys.argv[3]) if len(l.split()) == 3}
stock = open(sys.argv[4], 'rb').read()
va, off, size = J['SEG_VA'], J['SEG_OFF'], J['LINK_SIZE']
assert len(blob) <= size, 'blob %d bytes > the link part %d' % (len(blob), size)
assert off == (len(stock) + 0xfff) & ~0xfff, 'SEG_OFF is not the stock size rounded up to 4 KiB'
def bl(site, to):
    d = to - (site + 8); assert d % 4 == 0 and -(1 << 25) <= d < (1 << 25), 'bl out of range'
    return struct.pack('<I', 0xeb000000 | ((d >> 2) & 0xffffff))
# the phone mark guard's static branches (mark.c, os_hmi.c's stubs): the list setter's entry -> b link_mk_set_stub
# (VW's word there is the stub's moved word), the 20 s start timer's two pop-up calls -> bl link_mk_pop_stub.
# Places from the add-on's header (hmi_gen.h's MK_ part, derive.py's checks); every old word asserted here again.
MK = []
if len(sys.argv) > 6 and 'link_mk_set_stub' in syms:
    G = {}
    for l in open(sys.argv[6]):
        w = l.split(None, 2)
        if len(w) == 3 and w[0] == '#define' and w[1].startswith('HMI_MK_'):
            G[w[1]] = [int(x.strip().rstrip('u'), 16) for x in w[2].strip().strip('{}').split(',')]
    e_phoff, = struct.unpack_from('<I', stock, 0x1c); e_phnum, = struct.unpack_from('<H', stock, 0x2c)
    loads = [struct.unpack_from('<8I', stock, e_phoff + 32 * i) for i in range(e_phnum)]
    def fo_of(v):
        for t, o, pv, _, fs, _, fl, _ in loads:
            if t == 1 and pv <= v < pv + fs and fl & 1: return o + v - pv
        raise SystemExit('mark: %#x not in an executable PT_LOAD of the stock file' % v)
    def word(v): return struct.unpack_from('<I', stock, fo_of(v))[0]
    def br(site, to, op):
        d = to - (site + 8); assert d % 4 == 0 and -(1 << 25) <= d < (1 << 25), 'mark: branch out of range'
        return struct.pack('<I', op | ((d >> 2) & 0xffffff))
    mkset, = G['HMI_MK_SET']; pops = G['HMI_MK_POP']; popfn, = G['HMI_MK_POPFN']; guard = G['HMI_MK_GUARD']
    w_ = word(mkset)
    assert len(pops) == 2 and guard[0] == mkset and w_ == guard[1], 'mark: the setter entry differs from the add-on header'
    sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    import shapesum
    shapesum.check(lambda v, n: stock[fo_of(v):fo_of(v) + n], 'mkpatch', 'mark', [(mkset, 1), (pops[0], 1), (pops[1], 1)],
                   'the list setter entry and the start timer\'s two pop-up calls')
    was = '%s r%d, #%d' % ('cmp' if (w_ >> 21) & 15 == 10 else '?', (w_ >> 16) & 15, w_ & 0xff)   # VW's entry word, as text
    moved = syms['link_mk_moved'] - va
    assert 0 <= moved < len(blob) - 4 and struct.unpack_from('<I', blob, moved)[0] == word(mkset), "mark: the stub's moved word is not VW's"
    for s_ in ('link_mk_set_stub', 'link_mk_pop_stub'): assert va <= syms[s_] < va + len(blob), s_
    for q in pops: assert struct.pack('<I', word(q)) == br(q, popfn, 0xeb000000), 'mark: %#x is not bl to the pop-up function' % q
    MK = [('mkset', mkset, br(mkset, syms['link_mk_set_stub'], 0xea000000), 'b link_mk_set_stub (was %s, moved into it)' % was)]
    MK += [('mkpop%d' % i, q, br(q, syms['link_mk_pop_stub'], 0xeb000000), 'bl link_mk_pop_stub (was bl to the pop-up function)')
           for i, q in enumerate(pops)]
L = ['# native link: new segment, the link blob at its start, %d branches (boot, touch, 2 Disconnect, 3 mark, the draw hook, 5 keyboard). Generated.' % (4 + len(MK) + ('draw' in J['hooks']) + 5 * ('kbd_ok' in J['hooks'])),
     'segment %x %x rwx' % (va, J['SEG_SIZE'])]
# (flash space) hmiprep zero-fills the segment, so the blob's zero runs need no line: only its
# non-zero parts are written, each as its own range line (old bytes = zeros). A run is left out only when it is longer
# than a line's own cost (offset + hash, ~75 characters = ~37 bytes of hex): ELIDE_MIN. LINK_NOELIDE=1 = one line (old form).
ELIDE_MIN = 48
def parts(b):
    if os.environ.get('LINK_NOELIDE') == '1': return [(0, len(b))]
    out = []; i = 0; n = len(b)
    while i < n:
        while i < n and b[i] == 0: i += 1                  # leading zeros of a part are never written
        if i >= n: break
        j = i
        while j < n:
            if b[j]: j += 1; continue
            k = j
            while k < n and b[k] == 0: k += 1
            if k - j >= ELIDE_MIN or k == n: break         # a long zero run (or the blob's zero tail) ends the part
            j = k
        out.append((i, j)); i = j
    return out
P = parts(blob)
assert bytes(len(blob)) == bytes(len(blob)) and all(not any(blob[a:b]) for a, b in
       [(0, P[0][0])] + [(P[k][1], P[k + 1][0]) for k in range(len(P) - 1)] + [(P[-1][1], len(blob))]), 'a left-out run is not zero'
L.append('# link blob: %d bytes at vaddr %#x' % (len(blob), va) if os.environ.get('LINK_NOELIDE') == '1' else
         '# link blob: %d bytes at vaddr %#x (%d line(s); zero runs of %d+ bytes left out: the segment is zero-filled)'
         % (len(blob), va, len(P), ELIDE_MIN))
for a, b in P:
    L.append('%x %s %s' % (off + a, hashlib.sha256(bytes(b - a)).hexdigest(), blob[a:b].hex()))
# + the native Disconnect's two hooks (gen_addrs.py checks both sites' shapes and their stock bl targets)
for name, stub, plt in ((('boot', 'link_boot_stub', 'PLT_EXEC'), ('touch', 'link_touch_stub', 'PLT_ACTIVATE'),
                        ('disc_press', 'link_disc_press_stub', 'DISC_SET'), ('disc_reset', 'link_disc_reset_stub', 'DISC_GET'))
                       + ((('draw', 'link_draw_stub', 'DRAW_TO'),) if 'draw' in J['hooks'] else ())):   # the page hook
    site, fo, word = J['hooks'][name]
    old = stock[fo:fo + 4]
    assert struct.unpack('<I', old)[0] == word, name
    assert va <= syms[stub] < va + len(blob), stub
    L.append('# hook %s: bl %s (was bl %s)' % (name, stub, plt))
    L.append('%x %s %s' % (fo, hashlib.sha256(old).hexdigest(), bl(site, syms[stub]).hex()))
# (page hook) the render call's bl word: the stock word is bl DRAW_TO (gen_addrs.py checked the shape, the single
# callers and the pointers), here again: the old word, the new bl's target, and no SHT_REL/SHT_RELA entry on its 4 bytes
if 'draw' in J['hooks']:
    dsite, dfo, dword = J['hooks']['draw']
    assert struct.unpack('<I', stock[dfo:dfo + 4])[0] == dword == struct.unpack('<I', bl(dsite, J['DRAW_TO']))[0], 'draw: the stock word is not bl DRAW_TO'
    assert va <= syms['link_draw_stub'] < va + len(blob) and syms['link_draw_stub'] % 4 == 0, 'link_draw_stub'
    shoff, = struct.unpack_from('<I', stock, 0x20); shent, shnum = struct.unpack_from('<HH', stock, 0x2e)
    nrel = 0
    for i in range(shnum):
        sh = struct.unpack_from('<10I', stock, shoff + i * shent)
        if sh[1] in (4, 9):
            es = 12 if sh[1] == 4 else 8
            for k in range(sh[5] // es):
                r, = struct.unpack_from('<I', stock, sh[4] + k * es); nrel += 1
                assert not (dsite - 3 <= r < dsite + 4), 'draw: relocation at %#x touches the site' % r
    assert nrel > 0, 'draw: no relocation sections read'
    print('draw hook: %#x bl link_draw_stub (%#x), %d relocations checked, none on it' % (dsite, syms['link_draw_stub'], nrel))
# VW's keyboard for our car name: 5 sites on hmi's page thread (gen_addrs.py checked each shape, target and caller);
# here again: the stock word, the stub inside the blob, the new branch's target, no relocation on the 4 bytes
KB = [('kbd_tail', 'link_kbd_tail_stub'), ('kbd_ok', 'link_kbd_ok_stub'), ('kbd_entry', 'link_kbd_entry_stub'),
      ('kbd_back', 'link_kbd_back_stub'), ('kbd_fill', 'link_kbd_fill_stub')]
if all(n in J['hooks'] for n, _ in KB):
    shoff, = struct.unpack_from('<I', stock, 0x20); shent, shnum = struct.unpack_from('<HH', stock, 0x2e)
    rels = []
    for i in range(shnum):
        sh = struct.unpack_from('<10I', stock, shoff + i * shent)
        if sh[1] in (4, 9):
            es = 12 if sh[1] == 4 else 8
            rels += [struct.unpack_from('<I', stock, sh[4] + k * es)[0] for k in range(sh[5] // es)]
    assert rels, 'kbd: no relocation sections read'
    for name, stub in KB:
        h_ = J['hooks'][name]; site, fo_, word = h_[:3]; isb = len(h_) > 3 and h_[3] == 'b'
        old = stock[fo_:fo_ + 4]
        assert struct.unpack('<I', old)[0] == word and word >> 24 == (0xea if isb else 0xeb), name
        assert va <= syms[stub] < va + len(blob) and syms[stub] % 4 == 0, stub
        assert not any(site - 3 <= r < site + 4 for r in rels), '%s: a relocation touches the site' % name
        d = syms[stub] - (site + 8); assert -(1 << 25) <= d < (1 << 25)
        new = struct.pack('<I', (0xea000000 if isb else 0xeb000000) | ((d >> 2) & 0xffffff))
        L.append('# hook %s: %s %s (was %s)' % (name, 'b' if isb else 'bl', stub, 'b exit' if isb else 'bl VW'))
        L.append('%x %s %s' % (fo_, hashlib.sha256(old).hexdigest(), new.hex()))
    print('kbd hooks: %d sites, %d relocations checked, none on them' % (len(KB), len(rels)))
for name, site, new, what in MK:
    fo = fo_of(site); old = stock[fo:fo + 4]
    L.append('# hook %s: %s' % (name, what))
    L.append('%x %s %s' % (fo, hashlib.sha256(old).hexdigest(), new.hex()))
open(sys.argv[5], 'w').write('\n'.join(L) + '\n')
print('patch: %s (%d bytes blob, %d lines)' % (sys.argv[5], len(blob), len(L)))
