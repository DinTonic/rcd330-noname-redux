#!/usr/bin/env python3
"""Build time only: finds, in the radio's Bluetooth program (opt/bt from YOUR update file), the one instruction
wcp-btloop changes and the state words it watches, and writes the tool's C header (btloop_spec.h) into the build's
temporary folder. This file holds no address, code word or byte of the radio's program: every place is found by its
shape (instruction classes, the program's own log texts, its usleep import). The program's SHA-256 and the SHA-256 of
what was found must be a pair in bt.pin, so another bt, or a rule that finds another place, gives no header.

usage: spec.py <the program (ARM ELF)> <installed path> <out.h> [<repository folder>]

What it finds:
  - the init-error branch of bt's init-status handler: deinit calls, a usleep, then "current = 0; if adaption: if
    wanted != 4: wanted = 3; if wanted == 4: one more reset pulse (THE SITE); store wanted; send the re-init message".
    It must occur exactly once, be entered by exactly one conditional branch, and both its ends must jump to one tail;
  - the state words from the same struct: current and wanted (the branch), the menu toggle (the three loads before
    the init-status log text), "init done" (the success path's store of 1);
  - the configuration state machine's status and step bytes (BtConfigStatusErrorMsg clears both; BtConfigInitSM's
    start sets both to 1 and its success sets status 2).
Our word: "move-if-equal <the branch's register>, #1" with the stock branch's condition (VW's own init-once value).
With a repository folder it then reads every text file there for a number it found (an address, a stock word); a hit
means no header.
Exit 0 with a header; 1 refused (no header; the reason on stderr).
"""
import hashlib, os, re, struct, subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, '..', 'wcp-racecalm'))
from sites import Elf, usleep_plt  # noqa: E402

FIELDS = ['cur', 'want', 'tog', 'init', 'cst', 'step']   # the order of bl_core.h's enum
LOGTXT = b'tm_bt_initialize_status_handler<<<<>, currentCmpSt = %d, desiredCmpSt = %d, btOnOffState = %d'
ERRFN = b'BtConfigStatusErrorMsg\0'
SMFN = b'BtConfigInitSM\0'
AL, EQ, NE = 14, 0, 1


class Refused(Exception):
    pass


def need(ok, why):
    if not ok:
        raise Refused(why)


# ---- instruction classes (ARM, 32-bit), by their fields: no instruction word is written here
def cond(w): return w >> 28
def top(w): return (w >> 20) & 255                  # bits 27-20: the class and its flags
def bl_t(w, a):      # bl (always) -> target
    if cond(w) != AL or (w >> 24) & 15 != 11: return None
    o = w & 0xffffff
    return a + 8 + ((o - (1 << 24)) if o & 0x800000 else o) * 4
def b_t(w, a, c):    # b with condition c -> target
    if (w >> 24) & 15 != 10 or cond(w) != c: return None
    o = w & 0xffffff
    return a + 8 + ((o - (1 << 24)) if o & 0x800000 else o) * 4
def ldr_lit(w, a):   # ldr rd, [pc, #+-imm] (always) -> (rd, literal address)
    if cond(w) != AL or top(w) & ~8 != 81 or (w >> 16) & 15 != 15: return None   # ldr, P=1 W=0, U either
    return (w >> 12) & 15, a + 8 + ((w & 0xfff) if w & 0x800000 else -(w & 0xfff))
def ldst(w):         # ldr/str/ldrb/strb rt, [rn, #+imm] (always, no writeback) -> (load, byte, rt, rn, imm)
    if cond(w) != AL or top(w) & ~(4 | 1) != 88: return None               # ldr/str/ldrb/strb, P=1 U=1 W=0
    return bool(w & 0x100000), bool(w & 0x400000), (w >> 12) & 15, (w >> 16) & 15, w & 0xfff
def cmp_i(w):        # cmp rn, #imm (always, no rotation) -> (rn, imm)
    if cond(w) != AL or top(w) != 53 or (w >> 12) & 15 or (w >> 8) & 15: return None
    return (w >> 16) & 15, w & 0xff
def mov_i(w, c=AL):  # mov rd, #imm (no rotation) with condition c -> (rd, imm)
    if top(w) != 58 or (w >> 16) & 15 or (w >> 8) & 15 or cond(w) != c: return None
    return (w >> 12) & 15, w & 0xff
def writes(w, r):    # does this instruction (always) write register r (a call clobbers r0-r3, r12, lr)
    if bl_t(w, 0) is not None: return r in (0, 1, 2, 3, 12, 14)
    if (w >> 26) & 3 == 0:
        return not 8 <= (w >> 21) & 15 <= 11 and (w >> 12) & 15 == r          # data processing, not tst/teq/cmp/cmn
    if (w >> 26) & 3 == 1 and w & (1 << 20): return (w >> 12) & 15 == r   # a load
    return (w >> 25) & 7 == 4 and bool(w & (1 << 20)) and bool(w & (1 << r))   # ldm
def last_set(e, a, r, back=10):   # the value of "mov r, #imm" that last set r before a (None: set otherwise or not seen)
    for i in range(1, back + 1):
        w = e.word(a - 4 * i)
        m = mov_i(w)
        if m and m[0] == r: return m[1]
        if writes(w, r): return None
    return None


class Prog:
    def __init__(self, d):
        self.d = d
        self.e = Elf(d)
        self.lo, self.hi = self.e.text_seg()
        rw = [p for p in self.e.ph if p[0] == 1 and p[6] & 2]
        need(len(rw) == 1, 'expected one writable segment')
        self.rlo, self.rhi = rw[0][2], rw[0][2] + rw[0][5]
        n = (self.hi - self.lo) // 4
        self.t = struct.unpack_from('<%dI' % n, d, 0)
        self.addrs = range(self.lo, self.lo + 4 * n, 4)

    def w(self, a): return self.t[(a - self.lo) // 4]
    def in_rw(self, v): return self.rlo <= v < self.rhi
    def in_text(self, v): return self.lo <= v < self.hi and not v & 3

    def lit(self, a):     # (rd, literal value) of a literal load at a, or None
        x = ldr_lit(self.w(a), a)
        if not x or not self.in_text(x[1]): return None
        return x[0], self.w(x[1])

    def text_loads(self, s):   # every literal load of the address of a text that holds s
        vas = set()
        for p in self.e.ph:
            if p[0] != 1: continue
            seg = self.d[p[1]:p[1] + p[4]]
            i = seg.find(s)
            while i >= 0:
                vas.add(p[2] + seg.rfind(b'\0', 0, i) + 1)
                i = seg.find(s, i + 1)
        return [a for a in self.addrs if (lambda x: x and x[1] in vas)(self.lit(a))]


def find(p):
    e, w = p.e, p.w
    v = {}
    plt = usleep_plt(e)
    # ---- the init-error branch: found around its usleep call
    hits = []
    for c in p.addrs:
        if c - 12 < p.lo or c + 56 > p.hi or bl_t(w(c), c) != plt: continue
        E = c - 12
        if bl_t(w(E), E) is None or bl_t(w(E + 4), E + 4) is None: continue
        r0 = ldr_lit(w(E + 8), E + 8)
        sb = p.lit(E + 16)
        if not r0 or r0[0] != 0 or not sb or not p.in_rw(sb[1]): continue
        rb = sb[0]
        a1, s1, l1, l2, s2 = ldst(w(E + 20)), ldst(w(E + 24)), ldst(w(E + 36)), None, ldst(w(E + 52))
        if not (a1 and a1[0] and a1[1] and a1[3] == rb): continue           # ldrb rt, [rb, #adaption]
        rt = a1[2]
        if not (s1 and not s1[0] and not s1[1] and s1[3] == rb and s1[2] not in (rb, rt)): continue   # str rz, [rb, #cur]
        if cmp_i(w(E + 28)) != (rt, 0) or b_t(w(E + 32), E + 32, EQ) != E + 52: continue
        if not (l1 and l1[0] and not l1[1] and l1[2] == rt and l1[3] == rb): continue                  # ldr rt, [rb, #want]
        if cmp_i(w(E + 40)) != (rt, 4) or mov_i(w(E + 44), NE) != (rt, 3): continue
        if b_t(w(E + 48), E + 48, EQ) != E + 60: continue                                             # THE SITE
        if not (s2 and not s2[0] and not s2[1] and s2[2] == rt and s2[3] == rb and s2[4] == l1[4]): continue
        X = b_t(w(E + 56), E + 56, AL)
        if X is None or bl_t(w(E + 60), E + 60) is None or b_t(w(E + 64), E + 64, AL) != X: continue
        hits.append((E, rb, rt, s1[2], s1[4], l1[4], sb[1], X, r0[1]))
    need(len(hits) == 1, 'init-error branch: %d places (need exactly 1)' % len(hits))
    E, rb, rt, rz, cur_off, want_off, S, X, lit0 = hits[0]
    need(cur_off != want_off, 'current and wanted are one word')
    into = []
    for a in p.addrs:
        x = w(a)
        if (x >> 25) & 7 == 5 and cond(x) != 15 and not E <= a < E + 68:
            o = x & 0xffffff
            if E <= a + 8 + ((o - (1 << 24)) if o & 0x800000 else o) * 4 < E + 68: into.append(a)
    need(len(into) == 1, 'init-error branch: entered from %d places (need 1)' % len(into))
    entry = into[0]
    need(cond(w(entry)) not in (AL, 15) and b_t(w(entry), entry, cond(w(entry))) == E, 'entry is not a conditional branch to its start')
    need(last_set(e, entry, rz) == 0, 'the value stored as current is not 0')
    need(entry < X < entry + 1024, 'the tail is not after the entry')
    site = E + 48
    v['site'], v['stock'] = site, w(site)
    v['new'] = cond(w(site)) << 28 | 58 << 20 | rt << 12 | 1               # mov<the branch's condition> rt, #1
    v['arg'] = lit0
    v['win'] = [E + 4 * i for i in range(17)] + sorted({lit0, ldr_lit(w(E + 16), E + 16)[1]})
    # ---- the success path between entry and tail: the log's three loads (cur, wanted, toggle), init done = 1
    logs = [a for a in p.text_loads(LOGTXT) if entry < a < X]
    need(logs, 'no init-status log text in the success path')
    togs, base = set(), set()
    for a in range(entry + 4, X, 4):
        ls = [(ldst(w(a + 4 * k)), a + 4 * k) for k in range(3)]
        if not all(x for x, _ in ls) or not all(x[0] for x, _ in ls): continue
        rr = {x[3] for x, _ in ls}
        if len(rr) != 1: continue
        wd = sorted(x[4] for x, _ in ls if not x[1]); by = [x[4] for x, _ in ls if x[1]]
        if wd == sorted([cur_off, want_off]) and len(by) == 1 and any(abs(a - l) <= 64 for l in logs):
            togs.add(by[0]); base.add((rr.pop(), a))
    need(len(togs) == 1 and len({r for r, _ in base}) == 1, 'toggle: %d values (need 1)' % len(togs))
    rs, ta = min(base)
    def holds(a, r):     # the literal value register r was last loaded with before a (inside the success path)
        for b in range(a - 4, entry, -4):
            x = p.lit(b)
            if x and x[0] == r: return x[1]
            if writes(w(b), r): return None
        return None
    need(holds(ta, rs) == S, 'the toggle is read from another struct')
    inits = set()
    for a in range(entry + 4, X, 4):
        s = ldst(w(a))
        if s and not s[0] and not s[1] and s[3] == rs and s[4] not in (cur_off, want_off) and last_set(e, a, s[2]) == 1 \
                and holds(a, rs) == S:
            inits.add(s[4])
    need(len(inits) == 1, 'init done: %d stores of 1 (need 1)' % len(inits))
    v['f'] = {'cur': (S + cur_off, 4), 'want': (S + want_off, 4), 'tog': (S + togs.pop(), 1), 'init': (S + inits.pop(), 4)}
    # ---- the configuration state machine: BtConfigStatusErrorMsg clears status and step
    ld = p.text_loads(ERRFN)
    need(ld, 'no BtConfigStatusErrorMsg text')
    pairs = set()
    a = min(ld)
    while a < min(ld) + 1024 and not (cond(w(a)) == AL and top(w(a)) == 139 and (w(a) >> 16) & 15 == 13 and w(a) & (1 << 15)):   # up to its pop {..., pc}
        s1, s2 = ldst(w(a)), ldst(w(a + 4))
        if s1 and s2 and not s1[0] and s1[1] and not s2[0] and s2[1] and s1[2] == s2[2] and s1[3] == s2[3] \
                and s2[4] == s1[4] + 1 and last_set(e, a, s1[2]) == 0:
            cb = [p.lit(b)[1] for b in range(a - 40, a, 4) if p.lit(b) and p.lit(b)[0] == s1[3]]
            if cb and p.in_rw(cb[-1]): pairs.add((cb[-1], s1[4]))
        a += 4
    need(len(pairs) == 1, 'configuration status: %d places (need 1)' % len(pairs))
    C, k = pairs.pop()
    # ... and BtConfigInitSM sets both to 1 at its start and status 2 at its success
    sm = p.text_loads(SMFN)
    need(sm, 'no BtConfigInitSM text')
    start = done = 0
    for a in range(min(sm) - 0x800, max(sm) + 0x400, 4):
        if not p.in_text(a): continue
        s1, s2 = ldst(w(a)), ldst(w(a + 4))
        if not (s1 and not s1[0] and s1[1] and s1[4] == k): continue
        if not [b for b in range(a - 0x800, a, 4) if p.lit(b) and p.lit(b)[0] == s1[3] and p.lit(b)[1] == C]: continue
        val = last_set(e, a, s1[2], 16)
        if val == 1 and s2 and not s2[0] and s2[1] and s2[3] == s1[3] and s2[4] == k + 1 and last_set(e, a + 4, s2[2], 16) == 1:
            start += 1
        if val == 2: done += 1
    need(start >= 1 and done >= 1, 'configuration state machine: start %d, success %d (need both)' % (start, done))
    v['f'].update({'cst': (C + k, 1), 'step': (C + k + 1, 1)})
    for n, (a, wd) in v['f'].items():
        need(p.in_rw(a) and (wd == 1 or not a & 3), 'field %s outside the data or misaligned' % n)
    v['map'] = p.lo
    return v


def canonical(v):
    l = ['site=%x' % v['site'], 'stock=%08x' % v['stock'], 'new=%08x' % v['new'], 'map=%x' % v['map'],
         'win=' + ','.join('%x' % a for a in v['win'])]
    l += ['%s=%x,%d' % (n, v['f'][n][0], v['f'][n][1]) for n in FIELDS]
    return '\n'.join(l) + '\n'


def repo_files(root):
    try:
        g = ['git', '-c', 'safe.directory=*', '-C', root]
        tr = subprocess.run(g + ['ls-files', '-z'], capture_output=True, check=True).stdout.split(b'\0')
        new = subprocess.run(g + ['ls-files', '-z', '--others', '--exclude-standard'], capture_output=True, check=True).stdout.split(b'\0')
        return sorted({f.decode() for f in tr + new if f})
    except (OSError, subprocess.CalledProcessError):
        skip = {'.git', 'build', 'out', 'firmware', 'target', 'carplayd', '__pycache__', 'work'}
        out = []
        for d, ds, fs in os.walk(root):
            ds[:] = sorted(x for x in ds if x not in skip)
            out += [os.path.relpath(os.path.join(d, f), root) for f in fs]
        return out


def lint(p, v, root):   # no number found here may be in the repository
    bad = {v['site'], v['site'] - p.lo, v['new']} | set(v['win']) | {a - p.lo for a in v['win']}
    bad |= {p.w(a) for a in v['win'] if a != v['arg']} | {a for a, _ in v['f'].values()}   # (not usleep's plain argument)
    bad = {x for x in bad if x > 0xfff}
    num = re.compile(r'\b0x[0-9a-fA-F]+\b|\b\d{4,}\b')
    hits = []
    for f in repo_files(root):
        try:
            b = open(os.path.join(root, f), 'rb').read()
        except OSError:
            continue
        if b'\0' in b[:8192]: continue
        for ln, l in enumerate(b.decode('utf-8', 'replace').splitlines(), 1):
            for c in num.findall(l):
                if (int(c, 16) if c.startswith('0x') else int(c)) in bad:
                    hits.append('%s:%d: %s' % (f, ln, c))
    return hits


def main(a):
    if len(a) not in (3, 4):
        sys.exit(__doc__)
    d = open(a[0], 'rb').read()
    sha = hashlib.sha256(d).hexdigest()
    try:
        p = Prog(d)
        v = find(p)
        out = hashlib.sha256(canonical(v).encode()).hexdigest()
        pins = [l.split() for l in open(os.path.join(HERE, 'bt.pin')) if l.strip() and not l.startswith('#')]
        if os.environ.get('BTLOOP_PIN_PRINT'):
            print('%s %s' % (sha, out))
        need(any(x[0] == sha for x in pins), 'a Bluetooth program not in bt.pin (sha256 %s...)' % sha[:16])
        need([sha, out] in [x[:2] for x in pins], 'what was found differs from bt.pin (a rule or reader change)')
        if len(a) == 4:
            hits = lint(p, v, os.path.abspath(a[3]))
            for h in hits:
                print('spec.py: %s: this value comes from VW\'s file; take it out of the repository' % h, file=sys.stderr)
            need(not hits, '%d value(s) from VW\'s file in the repository' % len(hits))
    except Refused as x:
        print('spec.py: REFUSED: %s' % x, file=sys.stderr)
        return 1
    words = [p.w(x) for x in v['win']]
    pack = lambda ws: b''.join(struct.pack('<I', x) for x in ws)
    st = hashlib.sha256(pack(words)).hexdigest()
    pt = hashlib.sha256(pack([v['new'] if x == v['site'] else y for x, y in zip(v['win'], words)])).hexdigest()
    h = ['/* GENERATED at build time by src/wcp-btloop/spec.py from the update file: do not commit. */',
         'static const uint32_t bl_spec_win[%d] = { %s };' % (len(v['win']), ', '.join('0x%xu' % x for x in v['win'])),
         'static const struct bl_spec BL_SPEC = {',
         '    "%s", %du, "%s", 0x%xu,' % (a[1], len(d), sha, p.lo),
         '    0x%xu, 0x%08xu,' % (v['site'], v['new']),
         '    bl_spec_win, %d, "%s", "%s",' % (len(v['win']), st, pt),
         '    { %s }' % ', '.join('{ 0x%xu, %d }' % v['f'][n] for n in FIELDS),
         '};', '']
    open(a[2], 'w').write('\n'.join(h))
    print('spec.py: %s (sha256 %s...): the site and %d state words found, window %d words%s'
          % (a[1], sha[:12], len(FIELDS), len(v['win']), ', repository clean' if len(a) == 4 else ''))
    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
