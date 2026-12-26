#!/usr/bin/env python3
"""EMULATOR ONLY. Builds the starting state for the next update test from the console log of the last
one (reboot-stub.sh output): the changed small files it printed as base64 (exact bytes, CR/LF kept),
plus /opt/wcp/* and /opt/wcpui/* taken from the package that was installed (WCPFULL: from its wcp/ folder). Every file is checked against the md5 the
guest printed for it after the install ("TEST-CHG +" lines); it refuses to write the state otherwise.

usage: docker logs rcd330-flash 2>&1 | make_state.py <installed package .tar> <out state.tar> [<state before.tar>]
With <state before> (the state that flash started from) the result is that state plus the changes: files the
guest removed are left out (they are files a package added; stock files cannot be removed by an overlay).
A whole update (WCPFULL or the stock file) also changes files of its own over 64 KiB (they are taken from the package
when their md5 matches) and removes stock files (/pss1/stdplus.ini, /pss2/app_data/*): those are listed in
test/gone.list, which emu.sh removes again at the start of the next boot (gonefix).
"""
import base64, gzip, hashlib, io, re, sys, tarfile
pkg, out = sys.argv[1], sys.argv[2]
base = sys.argv[3] if len(sys.argv) > 3 else None
log = sys.stdin.read().replace('\r', '')
after = dict((p, h) for h, p in re.findall(r'^TEST-CHG \+ ([0-9a-f]{32}) (\S+)$', log, re.M))
gone = [p for h, p in re.findall(r'^TEST-CHG - ([0-9a-f]{32}) (\S+)$', log, re.M) if p not in after]
m = re.search(r'^TEST-B64-BEGIN.*?\n(.*?)^TEST-B64-END$', log, re.M | re.S)
assert (after or gone) and m, 'no report in the log'
files = {}
links = []   # (/opt/wcpui's files are hard links to /opt/wcp/ui's; the guest's tar sends the second name as a link)
# (the radio's own programs print to the same console: a line of theirs can land at the end of one of ours, after its
# 76 characters, starting with a colour code; cut there)
# the VIP's QEMU (dmaniaa upstream) writes "qemu-system-rh850: warning: RH850 CAN
# backlog full, dropping ID 0x..." to the same console, in pieces between the guest's characters (seen during an
# install, inside the base64 lines). Its pieces go; what is left is the guest's text in order. Every file is
# still checked against the guest's md5 below, so a wrong cut cannot pass.
# (pieces seen: "qemu-system-rh850:", " ", "warning: ", "RH850 CAN backlog full, dropping ID 0x<3 hex>", the newline;
# a blank is never base64, so every blank goes too)
_vip = re.sub(r'qemu-system-rh850:|warning:|RH850 CAN backlog full, dropping ID 0x[0-9a-f]{3}| ', '', m.group(1))
blk = [l.split('\x1b')[0] for l in _vip.split('\n')]
# older reports printed the file list one name per line after TEST-B64-BEGIN; a name such as
# opt/wcp/plugin/wcpbind looks like base64, so start at the first full (76-character) base64 line
first = next((i for i, l in enumerate(blk) if len(l) == 76 and re.fullmatch(r'[A-Za-z0-9+/=]+', l)), len(blk))
b64 = ''.join(l for l in blk[first:] if re.fullmatch(r'[A-Za-z0-9+/=]+', l))
if b64:
    with tarfile.open(fileobj=io.BytesIO(gzip.decompress(base64.b64decode(b64)))) as t:
        for i in t.getmembers():
            if i.isfile():
                files[i.name.lstrip('./')] = (t.extractfile(i).read(), i.mode)
            elif i.islnk():   # (/opt/wcpui's files are hard links to /opt/wcp/ui's: the guest's tar keeps one copy)
                links.append((i.name.lstrip('./'), i.linkname.lstrip('./')))
with tarfile.open(pkg) as t:
    for i in t.getmembers():
        if i.isfile() and i.name.startswith('wcp/') and 'opt/' + i.name in after and 'opt/' + i.name not in files:
            files['opt/' + i.name] = (t.extractfile(i).read(), 0o755)   # WCPFULL: its after-script unpacks wcp/ into /opt
            u = 'opt/wcpui/' + i.name[len('wcp/ui/'):]
            if i.name.startswith('wcp/ui/') and u in after and u not in files:   # ... and copies wcp/ui/ into /opt/wcpui
                files[u] = files['opt/' + i.name]                                # (a file too big for the guest's report)
        elif i.isfile() and i.name.startswith(('opt/wcp/', 'opt/wcpui/')) and i.name in after and i.name not in files:
            files[i.name] = (t.extractfile(i).read(), 0o755)
        elif i.isfile() and i.name in after and i.name not in files:   # a whole update's own big files
            d = t.extractfile(i).read()
            if hashlib.md5(d).hexdigest() == after[i.name]:
                files[i.name] = (d, i.mode & 0o7777)
for n, target in links:
    if n not in files and target in files:
        files[n] = files[target]


def hmi_apply(stock, patch, opt_on):
    """VW's hmi with a native-screen patch applied as hmiprep applies it (zero fill to the segment's end, the spare
    PT_NOTE header turned into the new PT_LOAD, copy lines, then byte lines; opt lines only with opt_on)"""
    import struct
    seg, br, cp = None, [], []
    for l in patch.splitlines():
        w = l.split()
        if not w or w[0].startswith('#') or w[0] in ('result', 'optresult'): continue
        if w[0] == 'segment': seg = (int(w[1], 16), int(w[2], 16), {'r': 4, 'rw': 6, 'rx': 5, 'rwx': 7}[w[3]]); continue
        if w[0] == 'copy': cp.append((int(w[1], 16), int(w[3], 16), int(w[4], 16))); continue
        if w[0] == 'opt':
            if not opt_on: continue
            w = w[2:]
        br.append((int(w[0], 16), bytes.fromhex(w[2])))
    n = len(stock); so = (n + 0xfff) & ~0xfff
    img = bytearray(stock) + bytearray((so + seg[1] - n) if seg else 0)
    if seg:
        phoff, = struct.unpack_from('<I', stock, 0x1c); phn, = struct.unpack_from('<H', stock, 0x2c)
        notes = [phoff + 32 * i for i in range(phn) if struct.unpack_from('<I', stock, phoff + 32 * i)[0] == 4]
        assert len(notes) == 1, 'hmi: not one spare PT_NOTE header'
        struct.pack_into('<8I', img, notes[0], 1, so, seg[0], seg[0], seg[1], seg[1], seg[2], 0x1000)
    for d, s_, ln in cp: img[d:d + ln] = stock[s_:s_ + ln]
    for o, b in br: img[o:o + len(b)] = b
    return bytes(img)


# /opt/hmi changed on flash by the native screen's install (hmiprep apply install; too big for the guest's report):
# rebuilt from this package's VW hmi and its own wcp/ui/hmi.patch, with the patch's opt lines or without them; kept
# only when it is the patch's result / optresult AND its md5 equals the guest's (else the check below refuses)
if 'opt/hmi' in after and 'opt/hmi' not in files:
    with tarfile.open(pkg) as t:
        nm = set(t.getnames())
        if {'opt/hmi', 'wcp/ui/hmi.patch'} <= nm:
            stock = t.extractfile('opt/hmi').read(); patch = t.extractfile('wcp/ui/hmi.patch').read().decode()
            want = dict(l.split()[:2] for l in patch.splitlines() if l.startswith(('result ', 'optresult ')))
            for opt_on, key in ((True, 'result'), (False, 'optresult')):
                d = hmi_apply(stock, patch, opt_on)
                if hashlib.sha256(d).hexdigest() == want.get(key) and hashlib.md5(d).hexdigest() == after['opt/hmi']:
                    files['opt/hmi'] = (d, 0o755)
                    print('opt/hmi: VW\'s hmi changed by this package\'s hmi.patch (%s, sha256 %s)' % (key, want[key][:16]))
                    break
bad = [p for p, h in after.items() if p not in files or hashlib.md5(files[p][0]).hexdigest() != h]
assert not bad, 'missing or different from the guest: %s' % bad
kept = 0
gone_before = []
if base:
    with tarfile.open(base) as t:
        for i in t.getmembers():
            if i.name == 'test/gone.list':
                gone_before = t.extractfile(i).read().decode().split()
            elif i.isfile() and i.name not in files and i.name not in gone:
                files[i.name] = (t.extractfile(i).read(), i.mode); kept += 1
    gone = [p for p in gone if not p.startswith(('opt/wcp/', 'opt/wcpui/', 'pss2/wcp/', 'pss2/wcpui/'))]
if gone:
    print('note: removed in the guest, cannot be removed by an overlay: %s (listed in test/gone.list)' % gone)
gone_list = sorted(set(gone_before + gone) - set(files))
if gone_list:
    files['test/gone.list'] = (''.join(p + '\n' for p in gone_list).encode(), 0o644)
with tarfile.open(out, 'w') as t:
    dirs = sorted({'/'.join(p.split('/')[:k]) for p in files for k in range(1, p.count('/') + 1)})
    for d in dirs:
        i = tarfile.TarInfo(d); i.type = tarfile.DIRTYPE; i.mode = 0o755; t.addfile(i)
    for p in sorted(files):
        data, mode = files[p]
        i = tarfile.TarInfo(p); i.size = len(data); i.mode = mode; t.addfile(i, io.BytesIO(data))
print('state: %d files (%d kept from the state before), the changed ones all md5 equal to the guest: %s' % (len(files), kept, ' '.join(sorted(after))))
