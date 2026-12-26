#!/usr/bin/env python3
"""The Phones list gate (locator form): the list screen's 3rd per-screen handler word := VW's generic one (the one
GATE_FROM uses), so the engine show of the list screen reaches hmi's layer list. Writes hmiprep "opt listoff" lines
(applied only without /pss2/wcpui/listoff). Positions come from locate.json; code shapes are checked
by digest (shapesum.py) against the user's own file.
Lines: 1. guard: the generic handler (null check, ev 4 -> layer off, ev 8 -> layer on); 2. guard: the list screen's
layer-map entry; 3. guard: its 1st and 2nd handler words; 4. the gate word.
usage: gate30.py STOCK_HMI LOCATE_JSON OUT_PATCH"""
import hashlib, json, os, struct, sys
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
from hmiscan import Hmi
from armshape import asm as _asm
import shapesum

SW = 'listoff'
h = Hmi(sys.argv[1]); b = h.d; H = json.load(open(sys.argv[2]))['values']
asm = lambda va: _asm(h, va)
LMAP, HTAB, SCR, VW = H['LMAP'], H['HTAB'], H['GATE_SCR'], H['GATE_FROM']
f = h.off
w32 = h.w
e30, e67 = HTAB + SCR * 12, HTAB + VW * 12
GEN3, OLD3 = w32(e67 + 8), w32(e30 + 8)
# the layer-map entries: both element 3 of group 0, each its own handler index; no other screen shares the list's index
assert b[f(LMAP + SCR * 3):f(LMAP + SCR * 3) + 3] == bytes([3, SCR, 0]), 'list layer-map entry'
assert b[f(LMAP + VW * 3):f(LMAP + VW * 3) + 3] == bytes([3, VW, 0]), 'generic screen layer-map entry'
assert [s for s in range(256) if b[f(LMAP + s * 3) + 1] == SCR] == [SCR], 'handler index shared'
# the generic handler (null check, ev 4 -> layer on, ev 8 -> layer off, both through one layer-set call), the list
# screen's old 3rd handler and its 1st/2nd handlers (return 0 / return): code shapes by digest (shapesum.py)
assert asm(GEN3 + 36)[0] == 'b' and asm(GEN3 + 36)[1:] == asm(GEN3 + 48)[1:], 'generic handler: both tails to one layer-set call'
shapesum.check(lambda va, n: b[f(va):f(va) + n], 'gate30', 'handlers', [(GEN3, 13), (OLD3, 8), (w32(e30), 2), (w32(e30 + 4), 1)],
               'generic handler, the list screen\'s old 3rd, 1st and 2nd handlers')

def line(va, new, why):
    off = f(va); old = b[off:off + len(new)]
    return '# gate30: %s\nopt %s %x %s %s\n' % (why, SW, off, hashlib.sha256(old).hexdigest(), new.hex())

gen = b[f(GEN3):f(GEN3) + 4 * 13]
out = '# gate30 (the Phones list on by default): screen 0x%x shows through the engine like 0x%x.\n' % (SCR, VW)
out += '# Every line applies only without /pss2/wcpui/%s (card wcp-list-off); then 0x%x stays stock.\n' % (SW, SCR)
out += line(GEN3, gen, 'guard: the generic layer callback (unchanged)')
out += line(LMAP + SCR * 3, bytes([3, SCR, 0]), 'guard: 0x%x layer-map entry (unchanged)' % SCR)
out += line(e30, b[f(e30):f(e30) + 8], 'guard: 0x%x keys + notify handler words (unchanged)' % SCR)
out += line(e30 + 8, struct.pack('<I', GEN3), "the gate: 0x%x's 3rd handler word := 0x%x's generic one" % (SCR, VW))
open(sys.argv[3], 'w').write(out)
print('gate30: 4 opt lines under /pss2/wcpui/%s' % SW)
