#!/usr/bin/env python3
"""The radio's Disconnect control on App-Connect (locator form): VW's bar set-up creates it through the control factory
with x, y, w, h (the width an immediate in the call site, not shared with any other call); its result is
stored in the page's Disconnect slot. New width DC_NEW_W (screens.loc): only the button's own bar slot.
The site comes from locate.json (DC_W_INSN); its shape is checked by digest (shapesum.py). One hmiprep byte line.
usage: dcfactory.py STOCK_HMI LOCATE_JSON OUT_PATCH"""
import hashlib, json, os, struct, sys
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
from hmiscan import Hmi
from armshape import asm as _asm
import shapesum

h = Hmi(sys.argv[1]); b = h.d; H = json.load(open(sys.argv[2]))['values']
asm = lambda va: _asm(h, va)
W_INSN, NEW_W, SLOT = H['DC_W_INSN'], H['DC_NEW_W'], H['DC_SLOT']
old_w = asm(W_INSN)                                                   # (its immediate: the old width, for the comment)
shapesum.check(lambda va, n: b[h.off(va):h.off(va) + n], 'dcfactory', 'call', [(W_INSN, 13)],
               'w, y, h immediates, the stack push, this/2/x, the factory call, its result stored in the Disconnect slot')
assert 0 < NEW_W < 256 and NEW_W < old_w[2]
new = struct.pack('<I', (h.w(W_INSN) & 0xfffff000) | NEW_W)          # same instruction, immediate NEW_W (rotation 0)
off = h.off(W_INSN)
old = b[off:off + 4]
with open(sys.argv[3], 'w') as o:
    o.write('# dcfactory: the radio\'s Disconnect control created %d wide (was %d): only its own bar slot\n' % (NEW_W, old_w[2]))
    o.write('%x %s %s\n' % (off, hashlib.sha256(old).hexdigest(), new.hex()))
print('dcfactory: Disconnect control width %d -> %d' % (old_w[2], NEW_W))
