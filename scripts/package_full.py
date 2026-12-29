#!/usr/bin/env python3
"""Builds WCPFULL, the only install package: the radio's whole 5614 update (your own update file, every flag and
folder as it is) plus the wireless files and launch.sh lines, with the version (from config/version, raised only by
scripts/bump-build.sh; the version mark in System information stays plain 5614). See
docs/install.md. WCPTEST8 is only the build intermediate its opt/wcp and install steps are taken from.

Input check first: the update file must be a whole 5614 6.5" VW PQ ROW update (config.txt, opt/stdplus.ini,
opt/feature_config.ini, the updater's own file pattern), and before that its SHA-256 must be the one pinned in
config/pins.env (FIRMWARE_SHA256): anything else is refused, also another 5614 variant.
The second known update is VW's 5624 (FIRMWARE_SHA256_5624): the same checks with its own values (BASES below), the
package named ..._5624_..., its own version mark and AP_VER numbers, UBOOT_VER and UIMAGE_VER set to the versions a
real radio runs, and a 20 MiB margin.

usage: build_full.py <your radio's 5614 update .tar> <WCPTEST8 .tar> [output folder]
       build_full.py --compare <your radio's 5614 update .tar> <WCPFULL .tar>

Nothing of the radio's is kept here: everything is read from your update file at build time. The package is your
update file, member for member, header and data blocks copied byte for byte, with only these differences:
- opt/stdplus.ini: AP_VER 7.4.0.3 -> 7.4.0.4 (same length, so its header stays the same). The updater's menu refuses a
  package whose AP_VER equals the radio's; after_app_update.sh sets 7.4.0.5 on the radio, so both the
  plain VW 5614 update (7.4.0.3, the way back to stock) and WCPFULL itself (7.4.0.4) are accepted afterwards.
- script/after_app_update.sh: src/boot/full_after.sh with WCPTEST8's install steps (header: the stock one, new size).
- script/after_app_update.stock.sh (new, right after it): the update file's after_app_update.sh, byte for byte
  (header: the stock one, new name).
- wcp/... (new, after the last stock member): WCPTEST8's opt/wcp files, byte for byte, under the top folder wcp/
  (with ui/, the native screen's two files, which the after-script links into /opt/wcpui),
  which no step of the updater unpacks (its [file] items opt etc usr mirrorlink lib/firmware, and the files it takes
  into /sysupdate/system: opt/stdplus.ini, config.txt, script/, vipImage.bin, bt_ac_firm, kernelImage, u-boot.bin,
  compatlist.ini). The after-script unpacks them from the USB stick into /opt/wcp itself, after the radio's own
  files are in place and only if the root file system has room for them (src/boot/full_after.sh). The package has
  no opt/wcp member: the updater's own "opt" step writes nothing of ours.
config.txt (all five flags 1; [file] opt, etc, usr, mirrorlink, lib/firmware) and script/before_app_update.sh are
the update file's. --compare prints the member-by-member comparison.
"""
import hashlib, io, os, re, sys, tarfile

BLK = 512


def members(path):
    """The tar's members as raw bytes: [(name, header blocks (with any GNU long-name blocks), data blocks)], and the
    bytes after the last member (end-of-archive blocks)."""
    raw = open(path, 'rb').read()
    out, off, pend = [], 0, b''
    while True:
        h = raw[off:off + BLK]
        if len(h) < BLK or h == b'\0' * BLK:
            return out, raw[off:], raw
        size = int(h[124:136].rstrip(b'\0 ') or b'0', 8)
        n = (size + BLK - 1) // BLK * BLK
        typ = h[156:157]
        if typ in (b'L', b'K'):                      # GNU long name/link: belongs to the next header
            pend += raw[off:off + BLK + n]
            off += BLK + n
            continue
        name = h[:100].split(b'\0')[0]
        if h[257:262] == b'ustar' and h[345:500].strip(b'\0') and h[263:265] == b'00':
            name = h[345:500].split(b'\0')[0] + b'/' + name
        if pend:
            name = pend[BLK:].split(b'\0')[0]
        out.append((name.decode(), pend + h, raw[off + BLK:off + BLK + n]))
        pend = b''
        off += BLK + n


def checksum(h):
    h = bytearray(h)
    h[148:156] = b' ' * 8
    s = sum(h)
    h[148:156] = b'%06o\0 ' % s
    return bytes(h)


def with_size(h, size):          # the same header, another size
    h = bytearray(h)
    h[124:136] = b'%011o\0' % size
    return checksum(h)


def with_name(h, name):          # the same header, another name (fits in the 100-byte field)
    h = bytearray(h)
    assert len(name) < 100 and not h[345:500].strip(b'\0')
    h[0:100] = name.encode().ljust(100, b'\0')
    return checksum(h)


def pad(data):
    return data + b'\0' * (-len(data) % BLK)


def compare(stock, full):
    s, s_end, _ = members(stock)
    f, f_end, _ = members(full)
    sd = {n: (h, d) for n, h, d in s}
    same = changed = 0
    lines = []
    order_ok = [n for n, _, _ in f if n in sd] == [n for n, _, _ in s]
    for n, h, d in f:
        if n not in sd:
            size = int(h[-BLK:][124:136].rstrip(b'\0 ') or b'0', 8)
            lines.append('added    %-50s %8d bytes  sha256 %s' % (n, size, hashlib.sha256(d[:size]).hexdigest()[:16]))
            continue
        sh, sdat = sd[n]
        if sh == h and sdat == d:
            same += 1
            continue
        changed += 1
        what = []
        if sh != h:
            diff = [i for i in range(len(h)) if i >= len(sh) or h[i] != sh[i]]
            fields = sorted({('name' if i < 100 else 'mode' if i < 108 else 'uid' if i < 116 else 'gid' if i < 124 else
                              'size' if i < 136 else 'mtime' if i < 148 else 'checksum' if i < 156 else 'other') for i in diff})
            what.append('header fields ' + ','.join(fields))
        if sdat != d:
            what.append('data %s -> %s' % (hashlib.sha256(sdat).hexdigest()[:16], hashlib.sha256(d).hexdigest()[:16]))
        lines.append('changed  %-50s %s' % (n, '; '.join(what)))
    missing = [n for n in sd if n not in {m for m, _, _ in f}]
    print('stock: %d members, full: %d members' % (len(s), len(f)))
    print('identical (header and data bytes): %d' % same)
    print('stock members in the same order: %s; stock members missing: %d %s' % ('yes' if order_ok else 'NO', len(missing), missing))
    print('end-of-archive bytes identical: %s (%d bytes)' % ('yes' if s_end == f_end else 'NO', len(f_end)))
    for l in lines:
        print(l)
    return order_ok and not missing and s_end == f_end


if sys.argv[1:2] == ['--compare']:
    sys.exit(0 if compare(sys.argv[2], sys.argv[3]) else 1)

fw, p8 = sys.argv[1], sys.argv[2]
out = sys.argv[3] if len(sys.argv) > 3 else '.'
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
here = os.path.join(ROOT, 'src', 'boot')    # full_after.sh
CONF = os.path.join(ROOT, 'config')         # version, pins.env


# The known updates: the pin key in config/pins.env, AP_VER of the update file, of the package and on the radio after
# our install (each differs from the others, so the updater's menu takes the plain update, WCPFULL and a reflash),
# same-length edits of opt/stdplus.ini besides AP_VER, the root file system's free room measured on a real radio after
# that whole update, and the room kept free for the updater's own backup at later updates (MARGIN_KB).
# UBOOT_VER and UIMAGE_VER: the updater rewrites u-boot and the kernel whenever the package's names differ from the
# radio's (it writes the running ones there when its screen opens). 5624's own names (uboot_1.5.2, uImage_7.7.12)
# match no image it ships: a real 5624 radio runs u-boot 1.4.1 and kernel 5.1.10, 5614's names, so both are skipped.
# 5624's margin is 20 MiB (the backup takes about 15-17.5 MiB). Its free room: 29660 KiB on a car with these names
# (26752 with VW's: the updater then also keeps u-boot and the kernel in /sysupdate/system, about 3 MiB).
BASES = {
    '5614': {'pin': 'FIRMWARE_SHA256', 'ap': ('7.4.0.3', '7.4.0.4', '7.4.0.5'), 'ini': [],
             'free': 31452, 'margin': 24576, 'budget': 6144},
    '5624': {'pin': 'FIRMWARE_SHA256_5624', 'ap': ('8.8.9.1', '8.8.9.2', '8.8.9.3'),
             'ini': [('UBOOT_VER', 'uboot_1.5.2', 'uboot_1.4.1'), ('UIMAGE_VER', 'uImage_7.7.12', 'uImage_5.1.10')],
             'free': 29660, 'margin': 20480, 'budget': 8192},
}
for _b in BASES.values():
    assert _b['budget'] + _b['margin'] <= _b['free']


# The firmware pins (config/pins.env): the update file must be one this project is built and tested with, byte for
# byte. Checked first, before anything is read from the file or written; a missing or malformed pin refuses too
# (never "no pin = anything goes").
def pinned_sha(key):
    pf = os.path.join(CONF, 'pins.env')
    try:
        vals = [l.split('=', 1)[1].strip() for l in open(pf).read().splitlines() if l.startswith(key + '=')]
    except OSError as e:
        sys.exit('build_full.py: REFUSED: cannot read config/pins.env (%s). Nothing was written.' % e)
    if len(vals) != 1 or not re.fullmatch(r'[0-9a-f]{64}', vals[0]):
        sys.exit('build_full.py: REFUSED: config/pins.env needs exactly one line %s=<64 hex digits>. '
                 'Nothing was written.' % key)
    return vals[0]


PINS = {pinned_sha(b['pin']): v for v, b in BASES.items()}
_h = hashlib.sha256()
with open(fw, 'rb') as _f:
    for _b in iter(lambda: _f.read(1 << 20), b''):
        _h.update(_b)
fw_sha = _h.hexdigest()
print('input: %s\n  sha256 %s' % (fw, fw_sha))
if fw_sha not in PINS:
    sys.exit('build_full.py: REFUSED: %s is not a pinned update.\n  its SHA-256:    %s\n  config/pins.env: %s\n'
             '  This project builds only from those files (docs/install.md). Nothing was written.'
             % (fw, fw_sha, ', '.join('%s %s' % (v, k) for k, v in PINS.items())))
V = PINS[fw_sha]
BASE = BASES[V]
AP_STOCK, AP_PKG, AP_RADIO = BASE['ap']
print('  the pinned %s update (config/pins.env)' % V)
NAME = 'std_plus_pss-6.5inch_%s_VW_PQ_ROW_WCPFULL.tar' % V

stock, end, _ = members(fw)
names = [n for n, _, _ in stock]
get = {n: (h, d) for n, h, d in stock}
assert len(names) == len(set(names)), 'duplicate member names'


def data(n):
    h, d = get[n]
    return d[:int(h[-BLK:][124:136].rstrip(b'\0 ') or b'0', 8)]


# The input check: the update file must be the whole 5614 6.5" VW PQ ROW update this package is meant for. Our parts
# (plug-in, message bus, Phones button positions) were worked out on that software only, and the package is only
# meant for radios already on it (docs/install.md). Anything else is refused before anything is written.
def refuse(why):
    sys.exit('build_full.py: REFUSED: %s\n  %s is not the %s 6.5" VW PQ ROW update this package is built from. '
             'Nothing was written.' % (why, fw, V))


def ini_value(text, key):     # "KEY = value" lines (any spaces around "="), CRLF or LF; all values found
    return [v.strip() for v in re.findall(rb'(?m)^' + re.escape(key) + rb'[ \t]*=[ \t]*([^\r\n]*?)[ \t]*\r?$', text)]


for n in ('config.txt', 'u-boot.bin', 'kernelImage', 'vipImage.bin', 'script/before_app_update.sh',
          'script/after_app_update.sh', 'opt/launch.sh', 'opt/stdplus.ini', 'opt/feature_config.ini', 'opt/sysupdate'):
    if n not in get:
        refuse('it has no %s' % n)
cfg = data('config.txt')
for flag in (b'kernel_update:1', b'bootloader_update:1', b'vip_update:1', b'bt_update:1', b'middleware_update:1'):
    if flag not in cfg:
        refuse('config.txt has no %s (not a whole update)' % flag.decode())
items = re.findall(rb'^\[file\]:\[([^\]]*)\]', cfg, re.M)
if items != [b'opt', b'etc', b'usr', b'mirrorlink', b'lib/firmware']:
    refuse('config.txt lists other folders: %s' % b' '.join(items).decode(errors='replace'))
std = data('opt/stdplus.ini')
for key, want in ((b'AP_VER', AP_STOCK.encode()), (b'CUSTM_PQ', V.encode()), (b'CUSTM_MQB', V.encode()), (b'PACK_TYPE', b'VW_PQ_PSS')):
    if ini_value(std, key) != [want]:
        refuse('opt/stdplus.ini: %s is %s, expected %s' % (key.decode(), b','.join(ini_value(std, key)).decode(errors='replace')
                                                           or 'missing', want.decode()))
feat = data('opt/feature_config.ini')
for key, want in ((b'PROJECT', b'ROW'), (b'PLATFORM', b'PQ'), (b'BRAND', b'VW')):
    if ini_value(feat, key) != [want]:
        refuse('opt/feature_config.ini: %s is %s, expected %s' % (key.decode(), b','.join(ini_value(feat, key)).decode(errors='replace')
                                                                  or 'missing', want.decode()))
if b'std_plus_pss-6.5inch*.tar' not in data('opt/sysupdate'):
    refuse('its updater does not look for std_plus_pss-6.5inch*.tar (not the 6.5" radio)')
if any(n.rstrip('/') in ('opt/wcp', 'wcp') or n.startswith(('opt/wcp/', 'wcp/')) for n in names):
    refuse('it already has opt/wcp or wcp/ (a package of ours, not the stock update)')
if 'script/after_app_update.stock.sh' in get:
    refuse('it already has script/after_app_update.stock.sh (a WCPFULL, not the stock update)')

# opt/stdplus.ini: AP_VER 7.4.0.3 -> 7.4.0.4 (one character; the line VIPAP_VER=7.4.0.3 stays); plus the base's
# same-length edits (BASES)
ini = data('opt/stdplus.ini')
EDITS = [('AP_VER', AP_STOCK, AP_PKG)] + BASE['ini']
ini2 = ini
for key, old, new in EDITS:
    assert len(old) == len(new) and old != new
    pat = rb'(?m)^' + key.encode() + rb'=' + re.escape(old.encode()) + rb'(\r?)$'
    assert len(re.findall(pat, ini2)) == 1, 'expected a %s update file (%s=%s)' % (V, key, old)
    ini2 = re.sub(pat, key.encode() + b'=' + new.encode() + rb'\1', ini2)
    print('opt/stdplus.ini: %s %s -> %s' % (key, old, new))
assert len(ini2) == len(ini) and sum(a != b for a, b in zip(ini, ini2)) == sum(
    sum(a != b for a, b in zip(o, n)) for _, o, n in EDITS)

# WCPTEST8: its opt/wcp members and its own (manifest-checked) install script
with tarfile.open(p8) as t:
    wcp = [m for m in t.getmembers() if m.name.rstrip('/') == 'opt/wcp' or m.name.startswith('opt/wcp/')]
    blobs = {m.name: t.extractfile(m).read() for m in wcp if m.isfile()}
    inst = t.extractfile('script/after_app_update.sh').read().decode()
    man = blobs['opt/wcp/MANIFEST.sha256']
for line in man.decode().splitlines():   # the manifest matches the files it lists
    h, f = line.split('  ', 1)
    assert hashlib.sha256(blobs['opt/wcp/' + f]).hexdigest() == h, f
assert set(blobs) == {'opt/wcp/' + l.split('  ', 1)[1] for l in man.decode().splitlines()} | {'opt/wcp/MANIFEST.sha256'}
assert '@MANIFEST' not in inst and 'MAN_SHA=%s\n' % hashlib.sha256(man).hexdigest() in inst
a = inst.index('F=${R}/opt/launch.sh\n')
b = inst.index("# Marks the radio's software version")
steps = inst[a:b].rstrip('\n')
assert 'VERIFIED=1' in steps and 'stdplus' not in steps and inst[b:].count('\n') < 30
tmpl = open(os.path.join(here, 'full_after.sh')).read()
assert tmpl.count('@WCPTEST8_INSTALL_STEPS@') == 1 and tmpl.count('\n@WCPTEST8_INSTALL_STEPS@\n') == 1
# the base's values first (version mark, AP_VER numbers): with 5614's the text is the one every 5614 build had
for k, v in (('@FW_V@', V), ('@AP_STOCK@', AP_STOCK), ('@AP_PKG@', AP_PKG), ('@AP_RADIO@', AP_RADIO),
             ('@AP_RADIO_RE@', AP_RADIO.replace('.', '\\.'))):
    assert k in tmpl, k
    tmpl = tmpl.replace(k, v)


# What our files take on the radio's flash (UBIFS, LZO): each 4 KiB block LZO1X-1 compressed (kept raw when that
# saves under 64 bytes) behind a 48-byte node header, 8-byte aligned, plus an inode and a directory entry per entry.
# On three car installs this overstated the real use: about 4.3 MiB written (4.1 MiB net, after the earlier native
# files were replaced) against 4.65 MiB estimated.
import ctypes, ctypes.util
_lzo_path = ctypes.util.find_library('lzo2')
# (the calls are made outside assert: python -O drops asserts)
if not _lzo_path:
    sys.exit('no liblzo2 in the build image (docker/build-native.Dockerfile): rebuild the image (docs/building.md)')
_lzo = ctypes.CDLL(_lzo_path)
if _lzo.__lzo_init_v2(0x20a0, ctypes.sizeof(ctypes.c_short), ctypes.sizeof(ctypes.c_int), ctypes.sizeof(ctypes.c_long),
                      4, ctypes.sizeof(ctypes.c_size_t), ctypes.sizeof(ctypes.c_void_p), ctypes.sizeof(ctypes.c_char_p),
                      ctypes.sizeof(ctypes.c_void_p), -1) != 0:
    sys.exit('liblzo2 did not start')
_lzo_wrk = ctypes.create_string_buffer(1 << 17)


def _lzo_len(b):
    out = ctypes.create_string_buffer(len(b) + len(b) // 16 + 64 + 3)
    n = ctypes.c_size_t(0)
    if _lzo.lzo1x_1_compress(b, ctypes.c_size_t(len(b)), out, ctypes.byref(n), _lzo_wrk) != 0 or not 0 < n.value <= len(out):
        sys.exit('LZO compression failed')
    return n.value


def _al8(x):
    return (x + 7) // 8 * 8


def flash_bytes(name, body=None):   # one entry: its data (None: a folder or link) and its name
    t = _al8(160) + _al8(56 + len(os.path.basename(name.rstrip('/'))) + 1)
    for i in range(0, len(body or b''), 4096):
        blk = body[i:i + 4096]
        c = _lzo_len(blk)
        t += _al8(48 + (c if c < len(blk) - 64 else len(blk)))
    return t


def entry_bytes(m):
    return flash_bytes(m.name, blobs[m.name] if m.isfile() else None)


# the native screen's files: the after-script links wcp/ui's two files into /opt/wcpui (hard links) and keeps
# launch.sh of before there (launch.sh.before: the update file's plus the two wireless lines); the folder and these
# three entries count too.
# Without hmi.patch (scripts/package.py: built with VW's own screen) ui/ holds hmiprep only; the after-script then installs
# wireless CarPlay without the native screen's start line and never changes VW's hmi.
NATIVE = 'opt/wcp/ui/hmi.patch' in blobs
assert sorted(n for n in blobs if n.startswith('opt/wcp/ui/')) == ['opt/wcp/ui/hmi.patch', 'opt/wcp/ui/hmiprep'][not NATIVE:], \
    'not the native screen files in WCPTEST8'
# each link counts as an entry, its data only once (in wcp/); launch.sh.before as the update file's launch.sh plus
# 1 KiB for our lines.
_ui_b = flash_bytes('opt/wcpui') + sum(flash_bytes(n) for n in blobs if n.startswith('opt/wcp/ui/')) + \
    flash_bytes('launch.sh.before', data('opt/launch.sh') + b'#' * 1024)
UI_KB = (_ui_b + 1023) // 1024
PAYLOAD_KB = (sum(entry_bytes(m) for m in wcp) + _ui_b + 1023) // 1024
# what this build's hmiprep and hmi.patch take, compressed and raw: the after-script deducts the earlier install's
# (scaled by their raw size there) when only /opt/wcpui still holds them, since replacing them frees that room.
# Native screen only (without hmi.patch the native steps never replace the earlier one).
_ui2 = [m for m in wcp if m.name in ('opt/wcp/ui/hmiprep', 'opt/wcp/ui/hmi.patch')]
UI_OLD_KB = sum(entry_bytes(m) for m in _ui2) // 1024 if NATIVE else 0
UI_NEW_RAW_B = sum(m.size for m in _ui2) if NATIVE else 0
fill = {'@WCPTEST8_INSTALL_STEPS@': '# --- WCPTEST8 install steps (from its after_app_update.sh) ---\n' + steps +
                                    '\n# --- end of the WCPTEST8 steps ---',
        '@PAYLOAD_KB@': str(PAYLOAD_KB),
        '@UI_OLD_KB@': str(UI_OLD_KB),
        '@UI_NEW_RAW_B@': str(UI_NEW_RAW_B),
        '@BUSYBOX_SHA256@': hashlib.sha256(blobs['opt/wcp/busybox']).hexdigest(),
        '@MANIFEST_SHA256@': hashlib.sha256(man).hexdigest(),
        '@MANIFEST_LINES@': str(len(man.decode().splitlines())),
        '@MARGIN_KB@': str(BASE['margin'])}
# The flash budget (docs/developing.md): our files plus the margin must fit in what a real radio had free after the
# whole update (BASES), with room to spare.
assert int(fill['@PAYLOAD_KB@']) <= BASE['budget'], 'our files take %s KiB on flash: more than the %d KiB budget for %s' % (
    fill['@PAYLOAD_KB@'], BASE['budget'], V)
print('flash footprint: %s KiB compressed (of it the native screen /opt/wcpui: %d KiB); needed with the margin: %d KiB '
      '(measured free on a real radio after a whole %s update: %d KiB)' % (fill['@PAYLOAD_KB@'], UI_KB,
      int(fill['@PAYLOAD_KB@']) + BASE['margin'], V, BASE['free']))
# The version (config/version, first line, X.Y.Z or X.Y.Z-beta.N): shown on the Software update page and in the
# install report. Never raised here; the file's second line records the payload first built under that version, and
# a different payload gets a loud warning (raise it with scripts/bump-build.sh before such a build is released).
BF = os.path.join(CONF, 'version')
bl = open(BF).read().split('\n')
BUILD = bl[0].strip()
assert re.fullmatch(r'(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-beta\.[1-9][0-9]*)?', BUILD) and len(BUILD) <= 20, \
    'config/version: first line must be X.Y.Z or X.Y.Z-beta.N (at most 20 characters)'
fill['@BUILD@'] = BUILD
# build-info (wcp/build-info: version, date, commit, GitHub name) is left out, and with it the manifest and
# its hash wherever it stands (@MANIFEST_SHA256@, and MAN_SHA=... in the WCPTEST8 steps), which follow from build-info:
# the manifest only lists the other files' hashes, which are in here themselves. So a rebuild of the same code on
# another day or from another commit keeps the same payload.
assert b'version %s\n' % BUILD.encode() in blobs['opt/wcp/build-info'], 'build-info: not this version'
_ph = hashlib.sha256()
for _k in sorted(fill):
    if _k not in ('@BUILD@', '@MANIFEST_SHA256@'):
        _ph.update(_k.encode() + re.sub(r'MAN_SHA=[0-9a-f]{64}', 'MAN_SHA=-', fill[_k]).encode())
_ph.update(tmpl.encode())
for _n in sorted(blobs):
    if _n not in ('opt/wcp/build-info', 'opt/wcp/MANIFEST.sha256'):
        _ph.update(_n.encode() + blobs[_n])
PAYLOAD = _ph.hexdigest()
# (5614 on the line "payload", another update on its own line "payload-<software>")
PKEY = 'payload' if V == '5614' else 'payload-' + V
rec = [l.split()[1] for l in bl[1:] if l.startswith(PKEY + ' ')]
if not rec and V == '5614':
    open(BF, 'w').write('%s\npayload %s\n' % (BUILD, PAYLOAD) + ''.join(l + '\n' for l in bl[1:] if l.startswith('payload-')))
    print('version %s: payload %s recorded' % (BUILD, PAYLOAD[:16]))
elif not rec:
    open(BF, 'a').write('%s %s\n' % (PKEY, PAYLOAD))
    print('version %s: payload %s recorded' % (BUILD, PAYLOAD[:16]))
elif rec[0] != PAYLOAD:
    print('!' * 100 + '\nWARNING: the payload differs from the one first built as %s (%s..., now %s...). If this build goes '
          'to a car, run scripts/bump-build.sh first.\n' % (BUILD, rec[0][:16], PAYLOAD[:16]) + '!' * 100)
else:
    print('version %s (same payload as first built)' % BUILD)
print('version mark: %s (version %s on the Software update page)' % (V, BUILD))
after = tmpl
for k, v in fill.items():
    assert after.count(k) == 1, k
    after = after.replace(k, v)
assert not re.search(r'@[A-Z0-9_]+@', after), 'placeholder left in full_after.sh'
after = after.encode()
assert after.startswith(b'#!/bin/sh\n') and b'\r' not in after

# new headers: ustar, like the update file's own members; metadata of the WCPTEST8 members (root, 0755)
def our_header(m):
    i = tarfile.TarInfo(m.name.rstrip('/') + ('/' if m.isdir() else ''))
    i.type, i.mode, i.mtime, i.uid, i.gid = m.type, m.mode, m.mtime, m.uid, m.gid
    i.size = 0 if m.isdir() else m.size
    return i.tobuf(format=tarfile.USTAR_FORMAT)

res = []
for n, h, d in stock:
    if n == 'opt/stdplus.ini':
        res.append(h + pad(ini2))
    elif n == 'script/after_app_update.sh':
        res.append(h[:-BLK] + with_size(h[-BLK:], len(after)) + pad(after))
        res.append(h[:-BLK] + with_name(h[-BLK:], 'script/after_app_update.stock.sh') + d)
    else:
        res.append(h + d)
PAY = {}                         # our files: opt/wcp/<f> -> wcp/<f>, after the last stock member
for m in wcp:
    m2 = tarfile.TarInfo(m.name[len('opt/'):])
    m2.type, m2.mode, m2.mtime, m2.uid, m2.gid, m2.size = m.type, m.mode, m.mtime, m.uid, m.gid, m.size
    if m.isfile():
        PAY[m2.name] = blobs[m.name]
    res.append(our_header(m2) + (b'' if m.isdir() else pad(blobs[m.name])))
pkg = b''.join(res) + end
dst = os.path.join(out, NAME)
open(dst + '.tmp', 'wb').write(pkg)
os.replace(dst + '.tmp', dst)
with tarfile.open(dst) as t:   # reads back as a tar, with the intended contents
    assert t.extractfile('script/after_app_update.stock.sh').read() == data('script/after_app_update.sh')
    assert t.extractfile('script/after_app_update.sh').read() == after
    assert t.extractfile('opt/stdplus.ini').read() == ini2
    assert all(t.extractfile(n).read() == v for n, v in PAY.items())
    assert not [n for n in t.getnames() if n.rstrip('/') == 'opt/wcp' or n.startswith('opt/wcp/')], 'opt/wcp in WCPFULL'
    assert sorted(n.rstrip('/') for n in t.getnames() if n.rstrip('/') == 'wcp' or n.startswith('wcp/')) == \
        sorted(m.name.rstrip('/')[len('opt/'):] for m in wcp)
print('native screen: %s' % ('in this package (ui/hmi.patch)' if NATIVE else
      'NONE in this package (built without hmi.patch): the radio keeps VW\'s own screen; wireless CarPlay is the same '
      '(pair the iPhone via Settings > General > CarPlay)'))
print('%s  %s' % (hashlib.sha256(pkg).hexdigest(), dst))
