#!/usr/bin/env python3
# ship.py: adds the ship lines to the join:
#   line 2 "# stats <hex> <n>" (link_stats from the link's nm output), line 3 "# wcpui <sha256> <names>" (the wcpui files
#   in SNAPSHOT order), and the "result" / "optresult" lines = the SHA-256 of the changed file with / without the opt lines,
#   computed as hmiprep's `check` computes it (stock bytes, zero fill to SEG_OFF + size, the spare PT_NOTE header turned
#   into the new PT_LOAD, copy lines, then byte lines). src/hmiprep/build.sh still runs hmiprep check on the result.
# usage: ship.py <joined.noresult> <stock hmi> <link.nm> <stats words> <wcpui dir> <out ship file>
import sys, os, hashlib, struct
joined, stock, nm, nw, wdir, out = sys.argv[1:7]
S = open(stock, 'rb').read(); n = len(S)
def result(lines, opt_on):
    seg = None; br = []; cp = []
    for l in lines:
        w = l.split()
        if not w or w[0].startswith('#') or w[0] in ('result', 'optresult'): continue
        if w[0] == 'segment': seg = (int(w[1], 16), int(w[2], 16), {'r': 4, 'rw': 6, 'rx': 5, 'rwx': 7}[w[3]]); continue
        if w[0] == 'copy': cp.append((int(w[1], 16), int(w[3], 16), int(w[4], 16))); continue
        if w[0] == 'opt':
            if not opt_on: continue
            w = w[2:]
        br.append((int(w[0], 16), bytes.fromhex(w[2])))
    seg_off = (n + 0xfff) & ~0xfff
    img = bytearray(S) + bytearray((seg_off + seg[1] - n) if seg else 0)
    if seg:
        phoff, = struct.unpack_from('<I', S, 0x1c); phn, = struct.unpack_from('<H', S, 0x2c)
        notes = [phoff + 32 * i for i in range(phn) if struct.unpack_from('<I', S, phoff + 32 * i)[0] == 4]
        assert len(notes) == 1, 'one spare PT_NOTE'
        struct.pack_into('<8I', img, notes[0], 1, seg_off, seg[0], seg[0], seg[1], seg[1], seg[2], 0x1000)
    for d, s_, ln in cp: img[d:d + ln] = S[s_:s_ + ln]
    for o, b in br: img[o:o + len(b)] = b
    return hashlib.sha256(img).hexdigest()
L = open(joined).read().splitlines(True)
A = next(int(l.split()[0], 16) for l in open(nm) if len(l.split()) == 3 and l.split()[2] == 'link_stats')
names = [l.split()[1] for l in open(os.path.join(wdir, 'SNAPSHOT.sha256')) if l.strip()]
wh = hashlib.sha256(''.join('%s  %s\n' % (hashlib.sha256(open(os.path.join(wdir, f), 'rb').read()).hexdigest(), f) for f in names).encode()).hexdigest()
o = [L[0], '# stats %x %s\n' % (A, nw), '# wcpui %s %s\n' % (wh, ' '.join(names))] + L[1:]
o += ['result %s\n' % result(L, True), 'optresult %s\n' % result(L, False)]
open(out, 'w').write(''.join(o))
