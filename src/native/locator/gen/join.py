#!/usr/bin/env python3
# join.py: the join of the generated patch parts:
# the set line, the segment line, the link's lines, stage1-ours, dcfactory, phones, settings, the gate word's opt lines.
# usage: join.py <link.patch> <stage1-ours.patch> <dcfactory.patch> <phones.patch> <settings.patch> <gate30.patch> <out>
import sys
lp, s1, dc, ph, st, g30, out = sys.argv[1:8]
L = open(lp).read().splitlines(True)
o = ['# wcp-set: link3 stage1-ours dcfactory phones settings listgate\n']
o.append(next(l for l in L if not l.startswith('#')))
o += [l for l in L if not l.startswith('segment')]
for f in (s1, dc, ph, st): o += open(f).read().splitlines(True)
o += [l for l in open(g30).read().splitlines(True) if not l.startswith('#')]
open(out, 'w').write(''.join(o))
