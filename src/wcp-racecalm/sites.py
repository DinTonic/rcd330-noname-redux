#!/usr/bin/env python3
"""Build time only: finds in the radio's SD-card watcher program (from the update file) the waits wcp-racecalm changes,
and writes them as a C header for the tool. Nothing of the radio's goes into the repository: the header is written into
the build folder (src/wcp-racecalm/build.sh), and this script holds no addresses or bytes of the radio's.

usage: sites.py <the watcher program (ARM ELF)> <installed path, e.g. /usr/bin/...> <out.h> [old_us new_us]

What it looks for (32-bit ARM, little endian, non-PIE executable):
  - usleep's PLT entry (its R_ARM_JUMP_SLOT in .rel.plt; the 12-byte PLT entry is decoded and must point at that slot);
  - every "ldr r0, [pc, #imm]" directly followed by "bl usleep@plt" whose literal word holds old_us (default 100000);
  - each such literal word must be read ONLY by such call sites (any other pc-relative load or address of it: refused).
Written: the program's size and SHA-256, its code mapping's start, the literal words to change (old_us -> new_us,
default 1000000) and the words around every call site and literal (checked by the tool before it writes anything).
"""
import hashlib, struct, sys

R_ARM_JUMP_SLOT = 22


def die(msg):
    sys.exit('sites.py: ' + msg)


class Elf:
    def __init__(self, data):
        self.d = data
        if data[:4] != b'\x7fELF' or data[4] != 1 or data[5] != 1:
            die('not a 32-bit little-endian ELF')
        (self.type, self.machine, _, _, self.phoff, self.shoff, _, _, self.phentsize, self.phnum, self.shentsize,
         self.shnum, self.shstrndx) = struct.unpack_from('<HHIIIIIHHHHHH', data, 16)
        if self.machine != 40:
            die('not ARM')
        if self.type != 2:
            die('not a fixed-address executable (ET_EXEC)')
        self.ph = [struct.unpack_from('<8I', data, self.phoff + i * self.phentsize) for i in range(self.phnum)]
        sh = [struct.unpack_from('<10I', data, self.shoff + i * self.shentsize) for i in range(self.shnum)]
        names = sh[self.shstrndx]
        self.sec = {}
        for s in sh:
            n = data[names[4] + s[0]:data.index(b'\0', names[4] + s[0])].decode()
            self.sec[n] = {'type': s[1], 'addr': s[3], 'off': s[4], 'size': s[5], 'link': s[6], 'entsize': s[9]}

    def text_seg(self):
        segs = [p for p in self.ph if p[0] == 1 and p[6] & 1]   # PT_LOAD, executable
        if len(segs) != 1:
            die('expected exactly one executable PT_LOAD')
        p = segs[0]
        if p[1] != 0 or p[6] & 2:
            die('the executable PT_LOAD must start at file offset 0 and not be writable')
        return p[2], p[2] + p[4]          # vaddr, vaddr + filesz

    def word(self, va):
        for p in self.ph:
            if p[0] == 1 and p[2] <= va and va + 4 <= p[2] + p[4]:
                return struct.unpack_from('<I', self.d, p[1] + va - p[2])[0]
        die('address 0x%x not in the file' % va)

    def sym_name(self, dynsym, dynstr, idx):
        ent = struct.unpack_from('<IIIBBH', self.d, dynsym['off'] + idx * 16)
        o = dynstr['off'] + ent[0]
        return self.d[o:self.d.index(b'\0', o)].decode()


def arm_imm(w):   # data-processing immediate: 8 bits rotated right by 2 * rot
    rot, imm = (w >> 8) & 15, w & 0xff
    return ((imm >> (2 * rot)) | (imm << (32 - 2 * rot))) & 0xffffffff if rot else imm


def usleep_plt(e):
    for n in ('.plt', '.rel.plt', '.dynsym', '.dynstr'):
        if n not in e.sec:
            die('no %s section' % n)
    plt, rel, ds, dstr = e.sec['.plt'], e.sec['.rel.plt'], e.sec['.dynsym'], e.sec['.dynstr']
    hits = []
    for i in range(rel['size'] // 8):
        off, info = struct.unpack_from('<II', e.d, rel['off'] + 8 * i)
        if info & 0xff == R_ARM_JUMP_SLOT and e.sym_name(ds, dstr, info >> 8) == 'usleep':
            hits.append((i, off))
    if len(hits) != 1:
        die('usleep: %d PLT relocations (want 1)' % len(hits))
    i, slot = hits[0]
    ent = plt['addr'] + 20 + 12 * i
    a, b, c = e.word(ent), e.word(ent + 4), e.word(ent + 8)
    # add ip, pc, #X ; add ip, ip, #Y ; ldr pc, [ip, #Z]!
    if (a & 0xfffff000) != 0xe28fc000 or (b & 0xfffff000) != 0xe28cc000 or (c & 0xfffff000) != 0xe5bcf000:
        die('usleep PLT entry not in the expected 12-byte form')
    got = (ent + 8 + arm_imm(a) + arm_imm(b) + (c & 0xfff)) & 0xffffffff
    if got != slot:
        die('usleep PLT entry does not point at its GOT slot')
    return ent


def pc_refs(e, lo, hi):
    """Every address computed pc-relative by an instruction in [lo, hi): {target: [instruction addresses]}."""
    refs = {}
    for a in range(lo, hi - 3, 4):
        w = e.word(a)
        if w >> 28 == 15:
            continue
        t = None
        if (w & 0x0c1f0000) == 0x041f0000:          # LDR/LDRB with Rn = pc, immediate offset
            if (w >> 25) & 1 == 0 and (w >> 24) & 1:
                t = a + 8 + ((w & 0xfff) if (w >> 23) & 1 else -(w & 0xfff))
        elif (w & 0x0e4f0090) == 0x004f0090 and (w >> 24) & 1 and (w >> 5) & 3:   # LDRH/LDRSB/LDRSH/LDRD, Rn = pc, imm
            off = ((w >> 4) & 0xf0) | (w & 0xf)
            t = a + 8 + (off if (w >> 23) & 1 else -off)
        elif (w & 0x0fef0000) == 0x028f0000:          # ADD Rd, pc, #imm
            t = a + 8 + arm_imm(w)
        elif (w & 0x0fef0000) == 0x024f0000:          # SUB Rd, pc, #imm
            t = a + 8 - arm_imm(w)
        if t is not None:
            refs.setdefault(t & 0xffffffff, []).append(a)
    return refs


def find(e, old):
    lo, hi = e.text_seg()
    plt = usleep_plt(e)
    calls, lits = [], {}
    for a in range(lo + 4, hi - 3, 4):
        w = e.word(a)
        if w & 0xff000000 != 0xeb000000:             # BL, always
            continue
        off = w & 0xffffff
        if off & 0x800000:
            off -= 1 << 24
        if (a + 8 + (off << 2)) & 0xffffffff != plt:
            continue
        p = e.word(a - 4)
        if p & 0xff7ff000 != 0xe51f0000:             # ldr r0, [pc, #+-imm12]
            continue
        lit = a - 4 + 8 + ((p & 0xfff) if (p >> 23) & 1 else -(p & 0xfff))
        if not (lo <= lit and lit + 4 <= hi) or lit & 3 or e.word(lit) != old:
            continue
        calls.append(a)
        lits.setdefault(lit, []).append(a - 4)
    if not lits:
        die('no usleep(%d) with a pc-relative literal found' % old)
    refs = pc_refs(e, lo, hi)
    for lit, loads in lits.items():
        for t in (lit, lit + 1, lit + 2, lit + 3):
            other = [r for r in refs.get(t, []) if r not in loads]
            if other:
                die('the literal at 0x%x is also used elsewhere (0x%x): not only a usleep argument' % (lit, other[0]))
    check = set()
    for a in calls:
        check.update((a - 8, a - 4, a, a + 4))
    for lit in lits:
        check.update((lit - 4, lit + 4))
    check -= set(lits)
    if any(not (lo <= c and c + 4 <= hi) for c in check):
        die('a word around a call site or literal lies outside the code')
    return lo, sorted(check), sorted(lits), calls


def main(a):
    if len(a) not in (3, 5):
        sys.exit(__doc__)
    path, inst, outh = a[0], a[1], a[2]
    old, new = (int(a[3]), int(a[4])) if len(a) == 5 else (100000, 1000000)
    data = open(path, 'rb').read()
    e = Elf(data)
    start, check, lits, calls = find(e, old)
    if len(check) > 64 or len(lits) > 16:
        die('too many words (%d checks, %d literals)' % (len(check), len(lits)))
    h = ['/* GENERATED at build time by src/wcp-racecalm/sites.py from the update file: do not commit. */',
         'static const struct rc_word RC_CHECK[] = {']
    h += ['    { 0x%08xu, 0x%08xu },' % (c, e.word(c)) for c in check]
    h += ['};', 'static const struct rc_patch RC_PATCH[] = {']
    h += ['    { 0x%08xu, %du, %du },' % (l, old, new) for l in lits]
    h += ['};', 'static const struct rc_spec RC_SPEC = {',
          '    "%s", %du, "%s", 0x%08xu,' % (inst, len(data), hashlib.sha256(data).hexdigest(), start),
          '    RC_CHECK, %d, RC_PATCH, %d' % (len(check), len(lits)), '};', '']
    open(outh, 'w').write('\n'.join(h))
    print('sites.py: %d usleep(%d) call(s) over %d literal word(s); %d words checked around them; program %d bytes'
          % (len(calls), old, len(lits), len(check), len(data)))


if __name__ == '__main__':
    main(sys.argv[1:])
