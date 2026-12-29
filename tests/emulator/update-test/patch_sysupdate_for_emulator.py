#!/usr/bin/env python3
"""EMULATOR ONLY. The emulated VIP never answers the update handshake, so this makes a copy of the
radio's sysupdate start the install after the 4th retry instead of giving up. Never put the output
on a radio.  usage: patch_sysupdate_for_emulator.py <opt/sysupdate from 5614 or 5624> <output>

The addresses and instruction words are reverse-engineering data for one VW file each, kept out of the public
repository in the gitignored build/re/update-test/sysupdate-<firmware>-patch.txt (on the Mac; 5614, 5624). Every such
file is tried; exactly one must have all its checks pass on the given sysupdate. Inside the rcd330-build container build/
is the Docker volume, so the folder is mounted read-only at /re-update-test (../native.sh does it for --native; for
the Docker commands see README.md). Format, one item per line, '#' starts a comment, numbers in hex or decimal:
    check <vaddr> <spec>    the 32-bit ARM word at <vaddr> of the original file must match <spec>
    put   <vaddr> <spec>    write <spec> there (in file order, after all checks passed)
  <spec>: a plain word (e.g. 0xE1A00000, mov r0,r0), bl:<target> / b:<target> (branch from <vaddr> to <target>), or cond:<n>
  (check: the word's condition field is n; put: replace the condition field with n, keep the rest)."""
import os, struct, sys
from elftools.elf.elffile import ELFFile
import glob
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))))
PLACES = [os.path.join(ROOT, 'build', 're', 'update-test'), '/re-update-test']
DIR = next((p for p in PLACES if glob.glob(os.path.join(p, 'sysupdate-*-patch.txt'))), None)
if DIR is None:
    sys.exit('missing ' + PLACES[0] + '/sysupdate-<firmware>-patch.txt (patch data for one VW file, kept out of the '
             'repository; in the container it is expected in ' + PLACES[1] + ', see README.md)')
src, dst = sys.argv[1], sys.argv[2]
f = ELFFile(open(src, 'rb'))
class NotThis(Exception): pass
def off(va):
    for s in f.iter_segments():
        if s['p_type'] == 'PT_LOAD' and s['p_vaddr'] <= va < s['p_vaddr'] + s['p_filesz']:
            return va - s['p_vaddr'] + s['p_offset']
    raise NotThis('address %#x is not in the file' % va)
orig = open(src, 'rb').read()
b = bytearray(orig)
def word(buf, va): return struct.unpack('<I', buf[off(va):off(va) + 4])[0]
def br(at, t, cond): return (cond << 24) | (((t - (at + 8)) >> 2) & 0xFFFFFF)
def value(va, spec, old):   # (word to compare or write, mask)
    kind, _, n = spec.rpartition(':')
    n = int(n, 0)
    if kind == 'bl': return br(va, n, 0xEB), 0xFFFFFFFF
    if kind == 'b': return br(va, n, 0xEA), 0xFFFFFFFF
    if kind == 'cond': return (n << 28) | (old & 0x0FFFFFFF), 0xF0000000
    if kind == '': return n, 0xFFFFFFFF
    sys.exit('unknown spec %r' % spec)
def load(data):
    items = []
    for line in open(data):
        t = line.split('#', 1)[0].split()
        if not t: continue
        if len(t) != 3 or t[0] not in ('check', 'put'): sys.exit('%s: bad line %r' % (data, line.rstrip()))
        items.append((t[0], int(t[1], 0), t[2]))
    if not any(k == 'put' for k, _, _ in items): sys.exit('%s: nothing to patch' % data)
    return items
def fits(items):   # every check of the file holds on this sysupdate
    try:
        for k, va, spec in items:
            if k == 'check':
                old = word(orig, va); want, mask = value(va, spec, old)
                if old & mask != want & mask: return False
        return True
    except NotThis:
        return False
cand = sorted(glob.glob(os.path.join(DIR, 'sysupdate-*-patch.txt')))
ok = [(data, items) for data, items in ((d, load(d)) for d in cand) if fits(items)]
if len(ok) != 1:
    sys.exit('%s: %d of the patch files in %s fit it (%s); exactly one must' % (src, len(ok), DIR,
             ', '.join(os.path.basename(d) for d in cand)))
data, items = ok[0]
print('sysupdate: ' + os.path.basename(data))
for k, va, spec in items:
    if k == 'put':
        b[off(va):off(va) + 4] = struct.pack('<I', value(va, spec, word(b, va))[0])
open(dst, 'wb').write(b)
