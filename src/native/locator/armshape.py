"""armshape: a small, generic A32 decoder for SHAPE checks ("is this instruction `push {r4, lr}`?") so build scripts
can state the instruction they expect as assembly instead of as a code word. Holds no positions and no words of any
particular program. asm(h, va) -> a tuple; unknown forms -> ('?',). Condition: appended to the tuple when not 'al'
(b/bl/bx/pop/cmp/tst/ldr/str forms). Registers are numbers (sp 13, lr 14, pc 15); sets are frozensets.
"""
from hmiscan import rot_imm

CONDS = ['eq', 'ne', 'cs', 'cc', 'mi', 'pl', 'vs', 'vc', 'hi', 'ls', 'ge', 'lt', 'gt', 'le', 'al', 'nv']


def regs(m): return frozenset(r for r in range(16) if m >> r & 1)


def asm(h, va):
    w = h.w(va); c = CONDS[w >> 28]; rd, rn, rm = (w >> 12) & 15, (w >> 16) & 15, w & 15
    def br(): o = w & 0xffffff; o -= (1 << 24) if o & 0x800000 else 0; return va + 8 + o * 4
    if (w >> 25) & 7 == 5 and c != 'nv':
        return ('bl' if w >> 24 & 1 else 'b', br()) + (() if c == 'al' else (c,))
    if w & 0x0fff0000 == 0x092d0000: return ('push', regs(w & 0xffff))
    if w & 0x0fff0000 == 0x08bd0000: return ('pop', regs(w & 0xffff)) + (() if c == 'al' else (c,))
    if w & 0x0fff0000 == 0x088d0000: return ('stm_sp', regs(w & 0xffff))
    if w & 0x0fffffff == 0x012fff1e: return ('bx', 14) + (() if c == 'al' else (c,))
    if w & 0x0f7f0000 == 0x051f0000 and w & 0x00100000:            # ldr rt, [pc, #+-imm]
        a = va + 8 + (w & 0xfff) * (1 if w & 0x800000 else -1)
        return ('ldr=', rd, h.w(a))
    if w & 0x0e000000 == 0x04000000 and w & 0x01000000 and not w & 0x00200000 and not w & 0x02000000:
        op = ('ldr' if w & 0x100000 else 'str') + ('b' if w & 0x400000 else '')
        return (op, rd, rn, (w & 0xfff) * (1 if w & 0x800000 else -1)) + (() if c == 'al' else (c,))
    if w & 0x0e400090 == 0x00400090 and w & 0x01000000 and not w & 0x00200000:    # ldrh/strh/ldrsb/ldrsh imm
        imm = ((w >> 4) & 0xf0) | (w & 0xf); sh = (w >> 5) & 3; ld = w & 0x100000
        op = {(1, 0): 'strh', (1, 1): 'ldrh', (2, 1): 'ldrsb', (3, 1): 'ldrsh'}.get((sh, 1 if ld else 0), '?')
        return (op, rd, rn, imm * (1 if w & 0x800000 else -1))
    if w & 0x0e400090 == 0x00000090 and w & 0x01000000 and not w & 0x00200000 and (w >> 5) & 3 == 1 and w & 0x100000:
        return ('ldrh_r', rd, rn, rm)
    dp = (w >> 21) & 15; s = w >> 20 & 1
    if w & 0x0e000000 == 0x02000000:                                 # data processing, immediate
        imm = rot_imm(w & 0xfff)
        name = {13: 'mov', 4: 'add', 2: 'sub', 10: 'cmp', 0: 'and', 8: 'tst', 12: 'orr', 15: 'mvn'}.get(dp)
        if name in ('mov', 'mvn'): return (name, rd, imm)
        if name in ('cmp', 'tst'): return (name, rn, imm) + (() if c == 'al' else (c,))
        if name: return (name, rd, rn, imm)
    if w & 0x0e000010 == 0x00000000:                                 # data processing, register, immediate shift
        sh = (w >> 7) & 31; st = ['lsl', 'lsr', 'asr', 'ror'][(w >> 5) & 3]
        if dp == 13 and not sh: return ('mov', rd, ('r', rm))
        if dp == 10 and s: return ('cmp', rn, ('r', rm)) + (() if c == 'al' else (c,))
        name = {4: 'add', 2: 'sub', 12: 'orr', 0: 'and'}.get(dp)
        if name: return (name, rd, rn, ('r', rm) if not sh else (st, rm, sh))
    return ('?',)
