#!/usr/bin/env python3
"""locate.py: finds, in the user's own copy of the radio's hmi program, every position the native screen needs, from
rules files that hold NO addresses, code words or bytes of the radio's program.

usage: locate.py <hmi> <rules file>... [--json out.json] [--hand out.txt] [--explain] [--pin pin.sha256]
                 [--print-pin] [--quiet]

A rules file is a list of lines:
    name = expr          an intermediate (lower case) or an output value (UPPER CASE)
    check expr           must be true, or the run stops
    guard expr[, n]      n stock words from expr on: checked again at run time before the hooks go in (HMI_GUARDS)
    nguard expr[, n]     the same for the native screen's data (HMI_NGUARDS)
    section hand         UPPER values after this line also go into the hand file (--hand, read by src/wcpui/derive.py)
    section pos          UPPER values after this line go into the JSON only (default)
    hmi <sha256>         the lines after it count only for the hmi file with this SHA-256 (its own scene data, where
                         it differs from the lines before); 'hmi any' ends that, as does the end of the file
    # ...                comment (a '#' inside quotes is text)
Files are read in order and share one set of names, so a data file (our scene IDs) can come first.
Every search primitive covers the whole program and returns every hit; one(...) turns a hit list into a value and
stops the run unless there is EXACTLY one hit. Each one() is counted, so --explain shows how unique every rule is.

On ANY failure (0 or 2+ hits, a failed check, an UPPER value that is None, an error in a rule) nothing is written and the
exit status is 1; each failure names its file, line and rule. --pin compares the SHA-256 of the canonical output (sorted
name=value lines, guard and nguard words) with the pinned one: a rule or reader change that moves any value is an error
(exit 2), even when every rule still finds exactly one place.

Anchors the primitives offer (strongest first): imported symbol names (PLT/GOT), texts in the program (log texts,
source file names, picture paths) and the code that loads their address, C++ class names (typeinfo -> vtable ->
virtual slot), Qt moc data (class -> meta-object -> method index by signature -> qt_metacall switch case),
call-graph relations to already located functions, literal words loaded inside located functions, the scene tables'
own record format, and as a last resort instruction CLASSES with wildcards (never exact words of the program).
"""
import hashlib, json, os, re, struct, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from hmiscan import Hmi, Fail, rot_imm
from armshape import asm


def build_env(h, stats, guards, nguards):
    cur = {'line': 0, 'name': None, 'file': ''}

    def one(xs, what=''):
        xs = sorted(set(xs), key=lambda v: (str(type(v)), v))
        stats.append((cur['file'], cur['line'], cur['name'], what, len(xs)))
        if len(xs) != 1:
            raise Fail('%s: %d hits (need exactly 1)' % (what or 'one()', len(xs)))
        return xs[0]

    def uniq(xs): return sorted(set(xs))
    fn = h.func_of
    def fns(sites): return uniq(fn(s) for s in sites)
    def callers(t, kind='bl'): return [a for a, k in h.callers.get(t, []) if kind is None or k == kind]
    def callers_in(t, f, kind='bl'): return [a for a in callers(t, kind) if fn(a) == f]
    def strfn(sub): return one(fns(h.substr_loads(sub)), 'function loading "%s"' % sub[:40])
    def strfns(sub): return fns(h.substr_loads(sub))
    def loads_str(f, sub): return any(fn(s) == f for s in h.substr_loads(sub))
    def vtable(m): return one(h.vtables(m), 'vtable of ' + m)
    def vslot(vt, k): return h.w(vt + 4 * k)
    def moc(cls): return one(h.metaobjects(cls), 'meta-object of ' + cls)
    def mindex(mo, sig): return one([k for k, s, _ in h.moc_methods(mo) if s.startswith(sig)], 'moc method ' + sig)
    def case(f, k):
        sws = h.switch_cases(f)
        if len(sws) != 1: raise Fail('switch count %d' % len(sws))
        return sws[0][1][k]
    def block(a, limit=64):    # straight-line run from a up to and including the first b / pop-pc / bx lr
        out = []
        for i in range(limit):
            x = a + 4 * i; out.append(x)
            if h.is_b(x) or h.is_pop_pc(x) or h.is_bx_lr(x): return out
        raise Fail('no block end')
    def bls_in(addrs, target=None): return [a for a in addrs if h.is_bl(a) and (target is None or h.target(a) == target)]
    def fwords(f): return list(h.func_words(f))
    def target(a): return h.target(a)
    def bl_to(a):          # target of an unconditional bl (anything else fails)
        if not h.is_bl(a): raise Fail('not a bl')
        return h.target(a)
    def b_to(a):           # target of an unconditional b
        if not h.is_b(a): raise Fail('not a b')
        return h.target(a)
    def tail_b(a): return h.is_b(a)
    def lit(a): return h.lit(a)
    def litaddr(a):        # where the literal word that the load at a reads is
        if a not in h.lit_at: raise Fail('not a literal load')
        return h.lit_at[a]
    def litloads(f): return h.litloads(f)
    def rolits(f):         # the data addresses (read-only data or writable data, not code) a function loads, in order
        out = []
        for a in h.litloads(f):
            v = h.lit(a)
            if (h.in_rw(v) or (h.in_ro(v) and not h.in_text(v))) and v not in out: out.append(v)
        return out
    def loaders(v): return fns(s for s in h.loads.get(v, []) if h.in_text(s))
    def mov(a, rd=None): return h.mov_imm(a, rd)
    def cmpi(a, rn=None): return h.cmp_imm(a, rn)
    def ldrb(a): return h.ldst_imm(a, True, True)
    def strb(a): return h.ldst_imm(a, False, True)
    def ldr(a): return h.ldst_imm(a, True, False)
    def str_(a): return h.ldst_imm(a, False, False)
    def ldrb_any(a):       # ldrb rt, [rn, #+-imm] (pre, no writeback) -> (rt, rn, signed imm) or None
        x = h.w(a)
        if x & 0x0f700000 != 0x05500000: return None
        return ((x >> 12) & 0xf, (x >> 16) & 0xf, (x & 0xfff) if x & 0x800000 else -(x & 0xfff))
    def mld(a):            # halfword/signed loads and halfword stores with an immediate offset (pre, no writeback):
        x = h.w(a)         # -> (op, rt, rn, imm) with op 'ldrh' 'ldrsh' 'ldrsb' 'strh', or None
        if x & 0x0e400090 != 0x00400090 or not x & 0x01000000 or x & 0x00200000: return None
        sh = (x >> 5) & 3; L = (x >> 20) & 1
        op = {(1, 1): 'ldrh', (1, 2): 'ldrsb', (1, 3): 'ldrsh', (0, 1): 'strh'}.get((L, sh))
        if op is None: return None
        imm = ((x >> 4) & 0xf0) | (x & 0xf)
        return (op, (x >> 12) & 0xf, (x >> 16) & 0xf, imm if x & 0x800000 else -imm)
    def argl(site, reg, back=8):   # the literal loaded into register reg within `back` words before a call site
        for k in range(1, back + 1):
            a = site - 4 * k
            if a in h.lit_at and (h.w(a) >> 12) & 0xf == reg: return h.lit(a)
        return None
    def movreg(a):         # mov rd, rm (AL, no shift) -> (rd, rm) or None
        x = h.w(a)
        return ((x >> 12) & 0xf, x & 0xf) if x & 0xffff0ff0 == 0xe1a00000 else None
    def stm_sp(a):         # stm sp, {regs} (AL) -> the register list as a list, or None
        x = h.w(a)
        return [r for r in range(16) if x >> r & 1] if x & 0xffff0000 == 0xe88d0000 else None
    def isstr(v):          # a printable NUL-terminated text of 2+ characters starts at v
        try:
            s = h.cstr(v)
            return len(s) >= 2 and all(32 <= c < 127 for c in s)
        except Fail: return False
    def tables(f):         # rolits without texts: the tables a function loads, in order
        return [v for v in rolits(f) if not isstr(v)]
    def andimm(a):         # and rd, rn, #imm -> (rd, rn, imm)
        x = h.w(a)
        return ((x >> 12) & 0xf, (x >> 16) & 0xf, rot_imm(x)) if x & 0x0ff00000 == 0x02000000 else None
    def tstimm(a):
        x = h.w(a)
        return ((x >> 16) & 0xf, rot_imm(x)) if x & 0x0ff0f000 == 0x03100000 else None
    def getter_byte(off):  # every 2-instruction function "ldrb r0, [r0, #off]; bx lr"
        return [f for f in h.funcs if h.ldst_imm(f, True, True) == (0, 0, off) and h.is_bx_lr(f + 4)]
    def setter_byte(off):  # every 2-instruction function "strb r1, [r0, #off]; bx lr"
        return [f for f in h.funcs if h.ldst_imm(f, False, True) == (1, 0, off) and h.is_bx_lr(f + 4)]
    def aligned_refs(v): return h.aligned_refs(v)
    def no_aligned_refs(*vs): return all(not h.aligned_refs(v) for v in vs)
    def prev(a): return a - 4
    def nxt(a): return a + 4
    def lock_wrappers(lock_fn, unlock_fn):   # functions that call lock_fn and unlock_fn: [(f, [API targets])]
        out = []
        for f in fns(callers(lock_fn)):
            t = [h.target(x) for x in h.bls(f)]
            if unlock_fn in t: out.append((f, [x for x in t if x not in (lock_fn, unlock_fn)]))
        return out
    def first_callee(f): b = h.bls(f); return h.target(b[0]) if b else None
    def first_bl(f): b = h.bls(f); return b[0] if b else None
    def is_bl(a): return h.is_bl(a)
    def addi(a): return h.add_imm(a)
    def callees(f): return [h.target(x) for x in h.bls(f)]
    def impl_kind(impl):   # the tag-kind test an engine function starts with: ('and', mask, value) or ('tst', bits)
        if impl is None: return None
        a = andimm(impl); c = cmpi(impl + 4)
        if a and c is not None and a[1] == 0: return ('and', a[2], c)
        t = tstimm(impl)
        if t and t[0] == 0: return ('tst', t[1])
        return None
    def kindset(f):        # the tag kinds an engine function compares (kind << 24), as a sorted list (a multiset)
        if f is None: return []
        return sorted(cmpi(a) >> 24 for a in fwords(f) if cmpi(a) and cmpi(a) & 0xffffff == 0 and cmpi(a) >> 24 < 16)
    def word(a): return h.w(a)
    w = word
    def byte(a): return h.b(a)
    def hw(a): return h.h(a)
    def call(a): return bl_to(a)
    def jump(a): return b_to(a)
    def literal(a): return h.lit(a)
    def add_imm(a):
        v = h.add_imm(a)
        if v is None: raise Fail('not an add immediate')
        return v
    def subi(a): return h.sub_imm(a)
    def bcond(a, c): return h.is_bcond(a, c)
    def lin(a, n, reg):    # straight-line address sums from a (n words, up to the first b) with register reg = i: every
        R = {reg: (0, 1)}  # ldrb/strb [rn, #+-imm] whose rn is c + k*i -> [(site, 'ldrb'|'strb', rt, c, k)]
        out = []
        for x in range(a, a + 4 * n, 4):
            if h.is_b(x): break
            v = h.w(x); al = v >> 28 == 14; i = asm(h, x); op = i[0]
            if op == 'ldr=':
                R.pop(i[1], None)
                if al: R[i[1]] = (i[2], 0)
            elif op in ('add', 'sub') and al and len(i) == 4 and i[2] in R and isinstance(i[3], int):
                c, k = R[i[2]]; R[i[1]] = ((c + i[3] if op == 'add' else c - i[3]) & 0xffffffff, k)
            elif op == 'add' and al and len(i) == 4 and i[2] in R and isinstance(i[3], tuple) and i[3][0] in ('r', 'lsl') and i[3][1] in R:
                sh = i[3][2] if i[3][0] == 'lsl' else 0; (c1, k1), (c2, k2) = R[i[2]], R[i[3][1]]
                R[i[1]] = ((c1 + (c2 << sh)) & 0xffffffff, k1 + (k2 << sh))
            elif op in ('ldrb', 'strb'):
                if i[2] in R:
                    c, k = R[i[2]]; out.append((x, op, i[1], (c + i[3]) & 0xffffffff, k))
                if op == 'ldrb': R.pop(i[1], None)
            elif op in ('push', 'pop', 'bl', 'stm_sp') or (op == '?' and (v >> 25) & 7 == 4):
                if op != 'push' and op != 'stm_sp': R.clear()    # pop/ldm or a call: forget everything
            elif op not in ('cmp', 'tst', 'str', 'strh', 'b', 'bx'):
                R.pop((v >> 12) & 15, None)                     # any other result: its register is unknown
        return out
    def low12(a): return h.w(a) & 0xfff
    def is_op(a, mask, value): return h.w(a) & mask == value
    def in_rw(v): return h.in_rw(v)
    def in_ro(v): return h.in_ro(v)
    def in_text(v): return h.in_text(v)
    def plt(s): return h.plt_of(s)
    def got(s):
        if s not in h.got: raise Fail('no link-table slot for an import')
        return h.got[s]
    slot = got
    def cstr(v): return h.cstr(v).decode('latin-1')
    def record_va(text, layout, ptr_at):   # addresses of the table records whose pointer field at ptr_at leads to text
        out = []
        for v in h.strings(text):
            for r in h.aligned_refs(v):
                if r - ptr_at >= 0: out.append(r - ptr_at)
        if not out: raise Fail('no table record for ' + text)
        return out
    def record(text, layout, ptr_at): return [struct.unpack_from(layout, h.d, h.off(a)) for a in record_va(text, layout, ptr_at)]
    # ---- the scene tables' own format (16-byte screen records, 12-byte nodes: eidx u16, kids u16, tag u32, kids ptr)
    def screen(base, sid):
        layer, slot_, roots, npath, plist, cst, rlist = struct.unpack_from('<BBBBIII', h.d, h.off(base + 16 * sid))
        return dict(layer=layer, slot=slot_, roots=roots, npath=npath, plist=plist, cst=cst, rlist=rlist)
    def node(va): return struct.unpack_from('<HHII', h.d, h.off(va))
    def subtree(va):       # va and every node under it (depth first)
        out = [va]; e, cc, t, cp = node(va)
        if cp and cc:
            for i in range(cc): out += subtree(cp + 12 * i)
        return out
    def scene_nodes(base, sid, roots=None):   # every node under the given roots of a screen (all roots if None)
        s = screen(base, sid); out = []
        for i in (range(s['roots']) if roots is None else roots):
            if i >= s['roots']: raise Fail('screen has no such root')
            out += subtree(s['rlist'] + 12 * i)
        return out
    def nguard_all(vas, n=3):
        for v in vas: _guard(v, n, nguards)
        return len(vas)
    def file_sha256(): return hashlib.sha256(h.d).hexdigest()
    def shape(group, spans):    # code-shape check by digest (shapesum.py, shapes.txt): no instruction in the rules
        import shapesum
        return shapesum.check(lambda va, n: h.d[h.off(va):h.off(va) + n], 'locate', group, spans)

    env = {k: v for k, v in locals().items() if callable(v) and not k.startswith('_')}
    env.update(len=len, min=min, max=max, sorted=sorted, set=set, list=list, tuple=tuple, range=range, any=any,
               all=all, hex=hex, abs=abs, int=int, isinstance=isinstance, str=str, enumerate=enumerate, zip=zip,
               dict=dict, sum=sum, None_=None, __builtins__={})
    return env, cur


def _guard(a, n, into):
    for k in range(n):
        if _H.in_rw(a + 4 * k): raise Fail('a guard word is in writable memory')
        into[a + 4 * k] = _H.w(a + 4 * k)


def strip_comment(raw):
    out, q = [], None
    for i, c in enumerate(raw):
        if q:
            if c == q: q = None
        elif c in '\'"': q = c
        elif c == '#': break
        out.append(c)
    return ''.join(out).strip()


def run(hmi, rule_files, quiet=False):
    global _H
    h = _H = Hmi(hmi); stats = []; guards = {}; nguards = {}
    env, cur = build_env(h, stats, guards, nguards)
    out, origin, hand_names, errors = {}, {}, [], []
    me = hashlib.sha256(h.d).hexdigest()
    for rf in rule_files:
        section = 'pos'; cur['file'] = os.path.basename(rf); skip = False
        pend, pend_n = '', 0
        for n, raw in enumerate(open(rf).read().splitlines(), 1):
            l = strip_comment(raw)
            if not l and not pend: continue
            # a statement continues while its brackets are open (multi-line data in screens.loc)
            if pend: l = pend + ' ' + l; n = pend_n
            depth = 0; q = None; esc = False
            for ch in l:
                if esc: esc = False
                elif q and ch == '\\': esc = True
                elif q: q = None if ch == q else q
                elif ch in '\'"': q = ch
                elif ch in '([{': depth += 1
                elif ch in ')]}': depth -= 1
            if depth > 0:
                pend, pend_n = l, n; continue
            pend = ''
            cur['line'] = n
            try:
                if l in ('section hand', 'section pos'):
                    section = l.split()[1]; continue
                if l.startswith('hmi ') and len(l.split()) == 2:
                    skip = l.split()[1] not in ('any', me); continue
                if skip: continue
                if l.startswith('check '):
                    cur['name'] = 'check'
                    if not eval(l[6:], env): raise Fail('check failed')
                elif l.startswith('guard ') or l.startswith('nguard '):
                    cur['name'] = l.split()[0]
                    a = eval('(' + l.split(None, 1)[1] + ',)', env)
                    _guard(a[0], a[1] if len(a) > 1 else 1, guards if l.startswith('guard ') else nguards)
                else:
                    m = re.fullmatch(r'([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.+)', l)
                    if not m: raise Fail('not understood')
                    k = cur['name'] = m.group(1)
                    v = eval(m.group(2), env); env[k] = v
                    if k.isupper():
                        if v is None: raise Fail('value is None')
                        out[k] = v; origin[k] = (cur['file'], n, raw.strip())
                        if section == 'hand' and k not in hand_names: hand_names.append(k)
            except Fail as e:
                errors.append((cur['file'], n, cur['name'], str(e)))
                if cur['name'] not in ('check', 'guard', 'nguard'): env.setdefault(cur['name'], None)
            except Exception as e:     # a missing value from an earlier failure, or a rule error
                errors.append((cur['file'], n, cur['name'], '%s: %s' % (type(e).__name__, e)))
                if cur['name'] not in ('check', 'guard', 'nguard'): env.setdefault(cur['name'], None)
    if not quiet:
        for f, n, k, e in errors: print('locate: %s line %d (%s): %s' % (f, n, k, e), file=sys.stderr)
    return h, dict(values=out, origin=origin, hand=hand_names, guards=guards, nguards=nguards, stats=stats, errors=errors, env=env)


def fmt(v):
    if isinstance(v, bool): return repr(v)
    if isinstance(v, int): return '0x%x' % v if v >= 0 else '-0x%x' % -v
    if isinstance(v, tuple): return '(' + ', '.join(fmt(x) for x in v) + (',)' if len(v) == 1 else ')')
    if isinstance(v, list): return '[' + ', '.join(fmt(x) for x in v) + ']'
    return repr(v)


def canonical(r):
    L = ['%s=%s' % (k, fmt(r['values'][k])) for k in sorted(r['values'])]
    L += ['guard 0x%x=0x%08x' % kv for kv in sorted(r['guards'].items())]
    L += ['nguard 0x%x=0x%08x' % kv for kv in sorted(r['nguards'].items())]
    return '\n'.join(L) + '\n'


def write_hand(h, r, path):
    """a flat hand file for src/wcpui/derive.py: the file's SHA-256, every 'section hand' value, every guard word"""
    L = ['# GENERATED by locate.py from the rules and your own hmi: positions, never commit.',
         "sha256 = '%s'" % hashlib.sha256(h.d).hexdigest()]
    for k in r['hand']:
        v = r['values'][k]
        if not isinstance(v, (int, str, tuple)) or isinstance(v, bool): raise Fail('hand value %s is not int/str/tuple' % k)
        L.append('%s = %s' % (k, fmt(v)))
    L += ['guard 0x%x, 1' % a for a in sorted(r['guards'])]
    L += ['nguard 0x%x, 1' % a for a in sorted(r['nguards'])]
    open(path, 'w').write('\n'.join(L) + '\n')


if __name__ == '__main__':
    av = sys.argv[1:]
    opt = {}
    for k in ('--json', '--hand', '--pin'):
        if k in av: i = av.index(k); opt[k] = av[i + 1]; av = av[:i] + av[i + 2:]
    flags = {x for x in av if x.startswith('--')}
    a = [x for x in av if not x.startswith('--')]
    if len(a) < 2: sys.exit(__doc__)
    h, r = run(a[0], a[1:], '--quiet' in flags)
    nuniq = sum(1 for s in r['stats'] if s[4] == 1)
    if r['errors']:
        for f, n, k, e in r['errors'][:20] if '--quiet' in flags else []: print('locate: %s line %d (%s): %s' % (f, n, k, e), file=sys.stderr)
        print('locate.py: %d rule(s) failed: NOTHING written (the build keeps VW\'s screen)' % len(r['errors']), file=sys.stderr)
        sys.exit(1)
    can = canonical(r); pin = hashlib.sha256(can.encode()).hexdigest()
    if '--print-pin' in flags: print(pin)
    if '--pin' in opt:
        want = [l.split()[0] for l in open(opt['--pin']) if l.split() and not l.startswith('#')]
        if pin not in want:
            print('locate.py: the output (%s) is not a pinned one (%s): NOTHING written' % (pin[:16], ', '.join(x[:16] for x in want)), file=sys.stderr)
            sys.exit(2)
    if '--explain' in flags:
        by = {}
        for f, n, k, what, cnt in r['stats']: by.setdefault((f, n), []).append('%s=%d' % (what or 'one()', cnt))
        for k in r['values']:
            f, n, raw = r['origin'][k]
            print('%-16s %s:%d  %s' % (k, f, n, '; '.join(by.get((f, n), [])) or '(derived: ' + raw.split('=', 1)[-1].strip()[:70] + ')'))
    if '--json' in opt:
        json.dump(dict(values=r['values'], guards={'%x' % k: v for k, v in r['guards'].items()},
                       nguards={'%x' % k: v for k, v in r['nguards'].items()}, pin=pin,
                       file_sha256=hashlib.sha256(h.d).hexdigest(), file_size=len(h.d),
                       stats=r['stats'], errors=[]), open(opt['--json'], 'w'), indent=1, default=str)
    if '--hand' in opt: write_hand(h, r, opt['--hand'])
    if not ({'--explain', '--print-pin'} & flags) and not opt:
        for k, v in r['values'].items(): print(k, fmt(v))
    print('locate.py: %d values, %d guard + %d nguard words, %d unique searches, 0 failed, pin %s'
          % (len(r['values']), len(r['guards']), len(r['nguards']), nuniq, pin[:16]), file=sys.stderr)
