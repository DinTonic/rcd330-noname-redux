#!/usr/bin/env python3
# lint.py <VW's hmi> [<repository folder>]: proves that no number from VW's program is in this repository.
#
# The locator finds every position the native screen needs in YOUR copy of the radio's hmi program at build time;
# none of them may ever be written into a file of the repository. This check runs the locator (rules.loc, derive.loc,
# screens.loc) on your hmi and then reads every file of the repository (git's tracked files plus new files that are
# not ignored; without git: every file outside build/, out/, firmware/, .git/, target/ and carplayd/) for:
#   - a located value: a position, table base, bound or guard address the locator found, also as a file offset;
#   - a stock word: the 32-bit word of VW's program at any located or guarded address (outside src/native only from
#     0x10000 up: a small number such as a protocol event id there is not distinctive of VW's file);
#   - in src/native only: an address-shaped number (inside the program's segments) that is not our scene data.
# Our scene data (screens.loc: screen ids, tags, layouts; every node tag of VW's screens) is ours by design and allowed,
# as are generic ARM instruction classes in the two readers and our own segment sizes.
# make-patch runs this on every native build; scripts/quick-build.sh also runs it when the native part is not rebuilt.
# Exit 0 = clean, 1 = a number from VW's file found (each one listed; the build then has no native screen), 2 = error.
import os, re, subprocess, sys

L = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, L)
import locate  # noqa: E402

SKIP_DIRS = {'.git', 'build', 'out', 'firmware', 'target', 'carplayd', '__pycache__', 'work'}
NUM = re.compile(r'\b0x[0-9a-fA-F]+\b|\b\d{4,}\b')


def repo_files(root):
    try:
        g = ['git', '-c', 'safe.directory=*', '-C', root]
        tr = subprocess.run(g + ['ls-files', '-z'], capture_output=True, check=True).stdout.split(b'\0')
        new = subprocess.run(g + ['ls-files', '-z', '--others', '--exclude-standard'], capture_output=True, check=True).stdout.split(b'\0')
        fs = sorted({f.decode() for f in tr + new if f})
        return [f for f in fs if os.path.isfile(os.path.join(root, f))], 'git'
    except (OSError, subprocess.CalledProcessError):
        out = []
        for d, ds, fs in os.walk(root):
            ds[:] = sorted(x for x in ds if x not in SKIP_DIRS)
            for f in fs:
                p = os.path.relpath(os.path.join(d, f), root)
                if p.startswith('firmware/') and p != 'firmware/README.md':
                    continue
                out.append(p)
        return sorted(out), 'walk'


def main(argv):
    if len(argv) not in (2, 3):
        print('usage: lint.py <VW\'s hmi> [<repository folder>]', file=sys.stderr); return 2
    hmi = argv[1]
    root = os.path.abspath(argv[2] if len(argv) == 3 else os.path.join(L, '..', '..', '..'))
    try:
        h, r = locate.run(hmi, [os.path.join(L, f) for f in ('screens.loc', 'rules.loc', 'derive.loc')], quiet=True)
    except Exception as e:
        print('lint: the locator could not read %s: %s' % (hmi, e), file=sys.stderr); return 2
    if r['errors']:
        print('lint: the locator failed on this hmi (%d rule errors): nothing to check against' % len(r['errors']), file=sys.stderr)
        return 2

    def ints(v, into):
        if isinstance(v, bool): return
        if isinstance(v, int): into.add(v)
        elif isinstance(v, (list, tuple, set)):
            for x in v: ints(x, into)
        elif isinstance(v, dict):
            for x in v.values(): ints(x, into)

    loc, data = set(), set()
    for k, v in r['values'].items():
        ints(v, data if r['origin'][k][0] == 'screens.loc' else loc)
    # scene data by design: every node tag of every screen's tree, the screen records' non-pointer words
    env = r['env']
    for sid in range(255):
        try:
            for va in env['scene_nodes'](env['SCR_TABLE'], sid):
                data.add(env['node'](va)[2])
            data.add(h.w(env['SCR_TABLE'] + 16 * sid + 8))
        except Exception:
            pass
    ours = {0x30000, 0x1a000, 0x10000}                       # our link segment's size / part 0 / part 1 (our choices)
    allow = ours | {0x300000, 0xd800, 0xe000, 0xfeff,        # tag table field 3; UTF-16 surrogate/BOM constants
                    0xfffff, 0xffff, 0x00800200, 0x00800180, 0x00400090}   # index masks; A32 class values
    data |= {0xe8bd8000, 0xe12fff1e, 0xe3a00000, 0x10000}    # pop {..pc} class, bx lr, mov #imm class; 64 Ki (a bound)
    addrs = {v for v in loc if h.in_ro(v) or h.in_rw(v)} | set(r['guards']) | set(r['nguards'])
    bad_vals = {v for v in loc if v > 0xfff} - data
    for a in list(addrs):
        try: bad_vals.add(h.off(a))
        except Exception: pass
    words = set()
    for a in addrs:
        try: words.add(h.w(a & ~3))
        except Exception: pass
    words = {x for x in words if x > 0xfff} - data
    xe = (h.X[0] + h.X[2] + 0xfff) & ~0xfff
    inseg = lambda x: h.X[0] <= x < xe or h.in_rw(x)          # the R+X segment up to its page end, RW

    files, how = repo_files(root)
    if not files:
        print('lint: no files found under %s' % root, file=sys.stderr); return 2
    hits = n = 0
    for f in files:
        try:
            b = open(os.path.join(root, f), 'rb').read()
        except OSError:
            continue
        if b'\0' in b[:8192]:
            continue                                          # pictures and other binary files (the scanner reviews them)
        n += 1
        native = f.startswith('src/native/')
        for ln, l in enumerate(b.decode('utf-8', 'replace').splitlines(), 1):
            for c in NUM.findall(l):
                x = int(c, 16) if c.startswith('0x') else int(c, 10)
                why = 'a position the locator finds in VW\'s file' if x in bad_vals else \
                      'a word of VW\'s program at a located place' if x in words and (native or x >= 0x10000) else \
                      'an address inside VW\'s program that is not our scene data' if native and c.startswith('0x') and \
                      x >= 0x8000 and x not in data and inseg(x) and x not in allow and x & (x - 1) else None
                if why:
                    print('%s:%d: %s: this value comes from VW\'s file (%s); take it out of the repository' % (f, ln, c, why))
                    hits += 1
    print('lint: %d text files (%s), %d located values, %d stock words checked, %d hits' % (n, how, len(bad_vals), len(words), hits))
    return 1 if hits else 0


if __name__ == '__main__':
    sys.exit(main(sys.argv))
