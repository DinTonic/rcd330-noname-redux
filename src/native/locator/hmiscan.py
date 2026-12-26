"""hmiscan: generic, dependency-free reader for a 32-bit ARM (A32) little-endian ET_EXEC program, written for the
locator. Holds NO positions, code words or bytes of any particular program: every value comes from the file it reads.

What it offers (all searches cover the whole file and return every hit, so a caller can require exactly one):
  - ELF segments/sections, va <-> file offset, word/byte/cstr reads
  - PLT entry and GOT slot of an imported symbol, by its dynamic symbol name
  - function starts from .ARM.exidx (the unwind index: one entry per function), func_of(va)
  - one pass over .text: every b/bl (any condition) and blx-immediate by target, every pc-relative ldr by the literal
    word it loads (value -> load sites)
  - strings: every NUL-terminated occurrence of a text, the code that loads its address (through a literal word)
  - C++ (Itanium ABI): typeinfo object of a mangled class name, its vtable(s) (address point), virtual slot k
  - Qt 4 moc: a class's QMetaObject (stringdata starting with the class name), its methods (signature, kind)
  - instruction classes by mask (push-with-lr, pop-with-pc, bx lr, mov/cmp/add immediates, ldrb/strb offsets...)
"""
import bisect, struct
from collections import defaultdict


class Fail(Exception):
    pass


def rot_imm(i):
    v = i & 0xff; r = ((i >> 8) & 0xf) * 2
    return ((v >> r) | (v << (32 - r))) & 0xffffffff if r else v


class Hmi:
    def __init__(self, path):
        d = self.d = open(path, 'rb').read()
        if d[:6] != b'\x7fELF\x01\x01' or struct.unpack_from('<HH', d, 16) != (2, 40):
            raise Fail('not a 32-bit little-endian ARM ET_EXEC')
        phoff, = struct.unpack_from('<I', d, 28); phent, phnum = struct.unpack_from('<HH', d, 42)
        self.load = []
        for i in range(phnum):
            t, off, va, _, fsz, msz, fl, _ = struct.unpack_from('<8I', d, phoff + i * phent)
            if t == 1: self.load.append((va, off, fsz, msz, fl))
        shoff, = struct.unpack_from('<I', d, 32); shent, shnum, shstr = struct.unpack_from('<HHH', d, 46)
        sh = [struct.unpack_from('<10I', d, shoff + i * shent) for i in range(shnum)]
        nb = sh[shstr][4]
        self.sec = {}
        for s in sh:
            n = d[nb + s[0]:d.index(b'\0', nb + s[0])].decode()
            self.sec[n] = dict(addr=s[3], off=s[4], size=s[5], type=s[1])
        x = [s for s in self.load if s[4] & 1]; w = [s for s in self.load if s[4] & 2]
        if len(x) != 1 or len(w) != 1: raise Fail('expected one R+X and one RW segment')
        self.X, self.W = x[0], w[0]
        self.text = (self.sec['.text']['addr'], self.sec['.text']['addr'] + self.sec['.text']['size'])
        self._plt(); self._exidx(); self._index()
        # function starts: exidx entries (adjacent ones may be merged by the linker) + every bl/blx target in .text
        fs = set(self.funcs) | {t for t, l in self.callers.items() if self.in_text(t) and any(k != 'b' for _, k in l)}
        # + every push {..., lr} right after the end of other code (pop {..pc}, bx lr, b, or a literal-pool word)
        pool = set(self.lit_at.values()); lo = self.text[0]; W = self._words
        for k in range(1, len(W)):
            if W[k] & 0xffff4000 == 0xe92d4000:
                p = W[k - 1]
                if p & 0xffff8000 == 0xe8bd8000 or p == 0xe12fff1e or p >> 24 == 0xea or lo + 4 * (k - 1) in pool:
                    fs.add(lo + 4 * k)
        self.funcs = sorted(fs)

    # ---- reads
    def off(self, va):
        for sva, so, fsz, _, _ in self.load:
            if sva <= va < sva + fsz: return so + va - sva
        raise Fail('address not backed by the file')
    def va(self, off):
        for sva, so, fsz, _, _ in self.load:
            if so <= off < so + fsz: return sva + off - so
        return None
    def w(self, va): return struct.unpack_from('<I', self.d, self.off(va))[0]
    def b(self, va): return self.d[self.off(va)]
    def h(self, va): return struct.unpack_from('<H', self.d, self.off(va))[0]
    def cstr(self, va): o = self.off(va); return self.d[o:self.d.index(b'\0', o)]
    def in_rw(self, va): return self.W[0] <= va < self.W[0] + self.W[3]
    def in_ro(self, va): return self.X[0] <= va < self.X[0] + self.X[2]
    def in_text(self, va): return self.text[0] <= va < self.text[1]

    # ---- imports
    def _plt(self):
        d = self.d; ds, dstr, rel = self.sec['.dynsym'], self.sec['.dynstr'], self.sec['.rel.plt']
        def name(i):
            n, = struct.unpack_from('<I', d, ds['off'] + 16 * i); o = dstr['off'] + n
            return d[o:d.index(b'\0', o)].decode()
        self.got = {}
        for i in range(0, rel['size'], 8):
            r_off, info = struct.unpack_from('<II', d, rel['off'] + i)
            if info & 0xff == 22: self.got[name(info >> 8)] = r_off
        by_slot = {v: k for k, v in self.got.items()}
        self.plt = {}
        p = self.sec['.plt']
        for a in range(p['addr'] + 20, p['addr'] + p['size'] - 8, 4):     # 12-byte entries after the 20-byte header
            i0, i1, i2 = self.w(a), self.w(a + 4), self.w(a + 8)
            if i0 & 0xfffff000 != 0xe28fc000 or i1 & 0xfffff000 != 0xe28cc000 or i2 & 0xfffff000 != 0xe5bcf000: continue
            g = a + 8 + rot_imm(i0) + rot_imm(i1) + (i2 & 0xfff)
            if g in by_slot: self.plt[by_slot[g]] = a
    def plt_of(self, sym):
        if sym not in self.plt: raise Fail('no PLT entry for an import')
        return self.plt[sym]

    # ---- functions (.ARM.exidx: prel31 function start, then unwind word)
    def _exidx(self):
        e = self.sec['.ARM.exidx']; fs = set()
        for i in range(0, e['size'], 8):
            a = e['addr'] + i; v = self.w(a) & 0x7fffffff
            if v & 0x40000000: v -= 0x80000000
            fs.add((a + v) & 0xffffffff)
        self.funcs = sorted(f for f in fs if self.in_text(f) or self.X[0] <= f < self.text[1])
    def func_of(self, va):
        i = bisect.bisect_right(self.funcs, va) - 1
        if i < 0: raise Fail('before the first function')
        return self.funcs[i]
    def func_end(self, f):
        i = bisect.bisect_right(self.funcs, f)
        return self.funcs[i] if i < len(self.funcs) else self.text[1]
    def func_words(self, f):
        return range(f, self.func_end(f), 4)

    # ---- one pass over .text
    def _index(self):
        lo, hi = self.text
        o = self.off(lo)
        words = struct.unpack_from('<%dI' % ((hi - lo) // 4), self.d, o)
        self.callers = defaultdict(list)       # target -> [(site, kind)] kind: 'bl' 'b' 'blx' (cond != AL keeps 'bl'/'b')
        self.lit_at = {}                       # load site -> literal word address
        self.loads = defaultdict(list)         # literal VALUE -> [load sites]
        for k, w in enumerate(words):
            va = lo + 4 * k
            if (w >> 25) & 7 == 5 and w >> 28 != 0xf:
                off = w & 0xffffff; off -= (1 << 24) if off & 0x800000 else 0
                self.callers[(va + 8 + off * 4) & 0xffffffff].append((va, 'bl' if w & 0x1000000 else 'b'))
            elif w >> 25 == 0x7d:
                off = w & 0xffffff; off -= (1 << 24) if off & 0x800000 else 0
                self.callers[(va + 8 + off * 4 + ((w >> 23) & 2)) & 0xffffffff].append((va, 'blx'))
            elif w & 0x0f7f0000 == 0x051f0000 and w >> 28 != 0xf:          # ldr rX, [pc, #+-imm]
                la = va + 8 + ((w & 0xfff) if w & 0x800000 else -(w & 0xfff))
                if self.in_ro(la):
                    self.lit_at[va] = la
                    self.loads[struct.unpack_from('<I', self.d, self.off(la))[0]].append(va)
        self._words = words

    # ---- instruction helpers (classes, never exact words of a program)
    def target(self, va):
        w = self.w(va)
        if (w >> 25) & 7 != 5 or w >> 28 == 0xf: raise Fail('not a branch')
        off = w & 0xffffff; off -= (1 << 24) if off & 0x800000 else 0
        return (va + 8 + off * 4) & 0xffffffff
    def is_bl(self, va, cond_al=True): w = self.w(va); return (w >> 24) == 0xeb if cond_al else ((w >> 24) & 0xf) == 0xb
    def is_b(self, va): return self.w(va) >> 24 == 0xea
    def is_bcond(self, va, cond): return self.w(va) >> 24 == (cond << 4 | 0xa)
    def lit(self, va):
        if va not in self.lit_at: raise Fail('not a literal load')
        return self.w(self.lit_at[va])
    def bls(self, f):                   # every unconditional bl in a function, in order
        return [a for a in self.func_words(f) if self.w(a) >> 24 == 0xeb]
    def litloads(self, f):              # every pc-relative ldr in a function, in order
        return [a for a in self.func_words(f) if a in self.lit_at]
    def is_push_lr(self, va): return self.w(va) & 0xffff4000 == 0xe92d4000
    def is_pop_pc(self, va): return self.w(va) & 0x0fff8000 == 0x08bd8000
    def is_bx_lr(self, va): return self.w(va) & 0x0fffffff == 0x012fff1e
    def mov_imm(self, va, rd=None):     # mov rd, #imm (AL) -> imm or None
        w = self.w(va)
        if w & 0xfff00000 != 0xe3a00000 or (rd is not None and (w >> 12) & 0xf != rd): return None
        return rot_imm(w)
    def cmp_imm(self, va, rn=None):
        w = self.w(va)
        if w & 0x0ff0f000 != 0x03500000 or (rn is not None and (w >> 16) & 0xf != rn): return None
        return rot_imm(w)
    def add_imm(self, va):
        w = self.w(va)
        if w & 0x0ff00000 != 0x02800000: return None
        return rot_imm(w)
    def sub_imm(self, va):
        w = self.w(va)
        if w & 0x0ff00000 != 0x02400000: return None
        return rot_imm(w)
    def ldst_imm(self, va, load, byte):   # ldr/str(b) rX, [rY, #+imm] (pre, no writeback) -> (rt, rn, imm) or None
        w = self.w(va)
        want = 0x05800000 | (0x100000 if load else 0) | (0x400000 if byte else 0)
        if w & 0x0ff00000 != want: return None
        return ((w >> 12) & 0xf, (w >> 16) & 0xf, w & 0xfff)
    def ldrh_reg(self, va):               # ldrh rt, [rn, rm]
        w = self.w(va)
        return w & 0x0ff00ff0 == 0x019000b0

    # ---- strings
    def strings(self, text):
        t = text.encode() + b'\0'; out = []; i = self.d.find(t)
        while i >= 0:
            if i == 0 or self.d[i - 1] == 0:
                v = self.va(i)
                if v is not None: out.append(v)
            i = self.d.find(t, i + 1)
        return out
    def string_loads(self, text):         # code that loads the address of the (whole) string
        return [s for v in self.strings(text) for s in self.loads.get(v, [])]
    def aligned_refs(self, value):        # 4-aligned words anywhere in the file holding value
        pk = struct.pack('<I', value); out = []; i = self.d.find(pk)
        while i >= 0:
            if i % 4 == 0:
                v = self.va(i)
                if v is not None: out.append(v)
            i = self.d.find(pk, i + 1)
        return out

    # ---- C++ Itanium ABI
    def typeinfo(self, mangled):          # typeinfo objects whose name pointer (+4) is the mangled name
        return [r - 4 for v in self.strings(mangled) for r in self.aligned_refs(v)]
    def vtables(self, mangled):           # address points: word before = typeinfo, word before that = 0 (offset-to-top)
        out = []
        for ti in self.typeinfo(mangled):
            for r in self.aligned_refs(ti):
                if self.in_ro(r) and r >= 4 and self.w(r - 4) == 0 and self.in_text(self.w(r + 4)): out.append(r + 4)
        return out

    # ---- Qt 4 moc
    def metaobjects(self, cls):           # QMetaObject {superdata, stringdata, data, extradata}: stringdata = "cls\0..."
        out = []
        for s in self.strings(cls):
            for r in self.aligned_refs(s):
                mo = r - 4
                try:
                    data = self.w(mo + 8)
                    if self.in_ro(data) and self.w(data) in (1, 2, 3, 4, 5, 6) and self.w(data + 4) == 0: out.append(mo)
                except Fail: pass
        return out
    def moc_methods(self, mo):            # [(local index, signature, flags)]
        sd, data = self.w(mo + 4), self.w(mo + 8)
        n, at = self.w(data + 16), self.w(data + 20)
        return [(k, self.cstr(sd + self.w(data + 4 * (at + 5 * k))).decode(), self.w(data + 4 * (at + 5 * k + 4)))
                for k in range(n)]

    # ---- switch tables: "cmp rX, #N; ldrls pc, [pc, rX, lsl #2]; b default; .word case0 ..." (gcc -fno-pic) or
    #      "cmp rX, #N; addls pc, pc, rX, lsl #2; b default; b case0; ..."; returns [(dispatch site, [case targets])]
    def switch_cases(self, f):
        out = []
        for a in self.func_words(f):
            w = self.w(a)
            if w & 0xfffffff0 not in (0x979ff100, 0x908ff100): continue
            n = self.cmp_imm(a - 4)
            if n is None: continue
            if w & 0xfffffff0 == 0x979ff100: out.append((a, [self.w(a + 8 + 4 * k) for k in range(n + 1)]))
            else: out.append((a, [self.target(a + 8 + 4 * k) if self.is_b(a + 8 + 4 * k) else None for k in range(n + 1)]))
        return out

    def strings_containing(self, sub):    # start addresses of every NUL-terminated string that contains sub
        t = sub.encode(); out = set(); i = self.d.find(t)
        while i >= 0:
            s = self.d.rfind(b'\0', 0, i) + 1
            v = self.va(s)
            if v is not None: out.add(v)
            i = self.d.find(t, i + 1)
        return sorted(out)
    def substr_loads(self, sub):
        return [s for v in self.strings_containing(sub) for s in self.loads.get(v, [])]
