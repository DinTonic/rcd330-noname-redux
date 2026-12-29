#!/usr/bin/env python3
"""Builds WCPTEST8, the build intermediate that scripts/package_full.py turns into WCPFULL (the only install package).

usage: build.py <your radio's 5614 update .tar> <folder with the built files> [output folder]

The folder must hold: the five .ko modules, hostapd, busybox, wcpd-audio, rtl8821c_fw.bin and rtl8821c_config.bin
(Realtek Bluetooth firmware from linux-firmware), wcp-vmf (src/wcp-vmf/build.sh), plugin/wcpdev.so + plugin/wcpbind
(src/plugin/build.sh) and wcp-multi (src/wcp-multi/build.sh: rtk-btfw, wcp-racecalm, wcp-eject and hmiprep in one
program, shipped as ui/hmiprep; one program instead of four saves flash space). No SSH (flash space).
On the radio's flash (/opt/wcp, the root file system, where room is short: docs/developing.md "Flash budget"):
run.sh, boot.sh, busybox, plugin/ (bound early in the test boot), MANIFEST.sha256, fast/ with the start-up
programs uncompressed (wcpd, hostapd, wcp-vmf, the Bluetooth firmware, every module but 8821cu: run.sh checks
each against the manifest and links it into its RAM disk, no unpacking; measured on the radio, unpacking everything took
14.7 s of a 38.6 s start) and one compressed archive with a manifest of its own: wifi.tar.gz (gzip) with only the
Wi-Fi driver 8821cu.ko (unpacked from the start's first second; ~2.4 s on the radio). run.sh unpacks it into the RAM disk
in the background.
wcpd (fast/wcpd) is wcpd-audio: wcpd with the translator's audio decoders (scripts/build-all.sh codecs wcpd_audio; FFmpeg
aac (float only, no aac_fixed) + libopus, docs/translator.md). Without wcp-audio.txt on the card it behaves exactly like the
plain build (stage wcpd, not in the default build); the build refuses a wcpd-audio without the decoders.
The radio's own stdplus.ini is copied from your update file with only AP_VER changed, so the
updater accepts the package; it is never installed on the radio (only opt/wcp is listed).
opt/wcp/ui/ holds the native screen's two files: hmiprep (the four-tool program) and hmi.patch.
There is no separate remove package: the way back to stock is a flash of the plain VW 5614 update, which the updater
accepts (WCPFULL leaves AP_VER 7.4.0.5 on the radio).
"""
import datetime, gzip, hashlib, io, lzma, os, re, sys, tarfile
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
here = os.path.join(ROOT, 'src', 'boot')    # the shipped scripts (run.sh, boot.sh, after_install.sh)
CONF = os.path.join(ROOT, 'config')         # version, build-info
fw, built = sys.argv[1], sys.argv[2]
out = sys.argv[3] if len(sys.argv) > 3 else '.'
# (flash space) without the crypto modules arc4, hmac, sha256_generic and ccm: nothing imports them
MODULES = ['cfg80211', 'bluetooth', 'rfcomm', 'btusb', '8821cu']
OURS = ['run.sh', 'boot.sh']   # from src/boot/
# the start-up programs, uncompressed on flash in fast/: run.sh links them into its RAM disk (/tmp/wcp/bin)
# (rtk-btfw is not here: it is a name of ui/hmiprep (wcp-multi), linked into RAM by run.sh)
FAST = [m + '.ko' for m in MODULES if m != '8821cu'] + ['wcpd', 'hostapd', 'wcp-vmf',
    'rtl8821c_fw.bin', 'rtl8821c_config.bin']
# ui/ = the native screen's files, which WCPFULL's after-script links into /opt/wcpui.
UI = ['hmiprep', 'hmi.patch']
# hmi.patch: the native screen's patch (link + App-Connect tables; used only with /pss2/wcpui/nativeui), checked
# against the 5614 hmi and copied next to hmiprep by src/hmiprep/build.sh (HMIPREP_PATCH; private, built from build/re, never
# committed; no VW bytes: old bytes only as SHA-256). HMIPREP_PATCH_OUT: another file (tests).
# (flash space) ui/hmiprep is wcp-multi (src/wcp-multi/build.sh -> <folder>/wcp-multi): hmiprep, rtk-btfw,
# wcp-racecalm and wcp-eject in one program, picked by the name it runs under (hmiprep for any other name), so the
# launch.sh line and the install's /opt/wcpui link stay as they were; hmi.patch still comes from the hmiprep build.
UISRC = {'hmiprep': os.environ.get('HMIPREP_BIN') or os.path.join(built, 'wcp-multi')}
UISRC['hmi.patch'] = os.environ.get('HMIPREP_PATCH_OUT') or os.path.join(os.path.dirname(os.path.abspath(built)), 'hmiprep', 'hmi.patch')
# Without hmi.patch (a clone without the native screen's patch, or a locator that found no unique place for it:
# src/hmiprep/build.sh) the package is built with VW's own screen: ui/ holds hmiprep only (still needed: it is also
# rtk-btfw, wcp-eject and wcp-racecalm), and WCPFULL's after-script installs wireless CarPlay without the native screen's
# start line ("ui/hmi.patch is not in the manifest"; VW's hmi is never changed). WCP_NATIVE_REQUIRED=1 makes a missing
# patch an error instead (scripts/quick-build.sh sets it when the maintainer's private patch is there).
NATIVE = os.path.isfile(UISRC['hmi.patch'])
if not NATIVE:
    assert os.environ.get('WCP_NATIVE_REQUIRED') != '1', '%s missing and WCP_NATIVE_REQUIRED=1: run the hmiprep stage ' \
        'with the patch (scripts/build-all.sh hmiprep)' % UISRC['hmi.patch']
    print('native screen: NONE in this build (no %s): the package keeps VW\'s own screen; wireless CarPlay is the same '
          '(pair the iPhone via Settings > General > CarPlay)' % UISRC['hmi.patch'])
    UI.remove('hmi.patch')
    del UISRC['hmi.patch']
for _n, _p in UISRC.items():
    assert os.path.isfile(_p), '%s missing: WCPFULL ships the native screen\'s files; run %s first' % (
        _p, 'the multi stage (scripts/build-all.sh multi)' if _n == 'hmiprep' else 'the hmiprep stage (scripts/build-all.sh hmiprep)')
# ui/hmiprep must be the four-tool program (a stand-alone hmiprep would leave the Bluetooth firmware loader, the
# driver-CD eject and wcp-racecalm without a program)
_mt = open(UISRC['hmiprep'], 'rb').read()
for _u in (b'usage: hmiprep go', b'usage: rtk-btfw hciN', b'usage: wcp-eject', b'usage: wcp-racecalm'):
    assert _u in _mt, '%s: not the four-tool program (wcp-multi; no %r)' % (UISRC['hmiprep'], _u)
# uncompressed on flash: needed before (or for) the unpacking, and the start-up programs
# (wcp-racecalm, run by the watcher from flash, is a name of ui/hmiprep, see UI)
FLASH = OURS + ['busybox', 'plugin/wcpdev.so', 'plugin/wcpbind', 'plugin/wcpcm.so'] + ['fast/' + n for n in FAST] + \
    ['ui/' + n for n in UI]
# inside the archive: unpacked into RAM (/tmp/wcp/bin) by run.sh in the background; the Wi-Fi driver in its own.
WIFI = ['8821cu.ko']
WIFIARCH = 'wifi.tar.gz'   # gzip: unpacks ~8x faster than xz on the radio (xz took 8.3 s under the start's load)
assert not set(FAST) & set(WIFI)
assert len(FAST) + len(WIFI) == len(MODULES) + 5
# (flash space) run.sh and boot.sh go to the radio without their comments: whole comment lines, blank lines and
# trailing comments outside quotes and here-documents are dropped (the repo copy keeps them; ~63 KiB less on flash).
# Line 1 (#!/bin/sh) stays. Proof at every build: bash's own parse of the shipped text and of the repo text (both as
# one function body, printed back by `declare -f`, which keeps every quoted string and here-document) must be
# identical, else the build stops. Shell error line numbers from the radio refer to the shipped file (in the package).
def strip_sh(text, name):
    assert text.endswith('\n'), name + ': no last newline'
    lines = text[:-1].split('\n'); out = []; state = 'n'; pend = []; hd = None; cont = False
    for i, line in enumerate(lines):
        if hd is not None:   # inside a here-document: kept as it is
            out.append(line)
            if (line.lstrip('\t') if hd[0][1] else line) == hd[0][0]:
                hd.pop(0); hd = hd or None
            continue
        if i > 0 and state == 'n' and not cont and (line.strip() == '' or line.lstrip().startswith('#')):
            continue
        # (flash space) the indentation too, on lines that start outside quotes and are no continuation line
        # (after a backslash line end the blanks would join the words): ~14 KiB of run.sh; the same parse proof below
        if i > 0 and state == 'n' and not cont:
            line = line.lstrip(' \t')
        j = 0; n = len(line); cut = None; cont = False
        while j < n:
            c = line[j]
            if state == 'sq':
                if c == "'": state = 'n'
            elif state == 'dq':
                if c == '\\': j += 1
                elif c == '"': state = 'n'
            elif c == '\\':
                cont = j == n - 1; j += 1
            elif c == "'": state = 'sq'
            elif c == '"': state = 'dq'
            elif c == '#' and (j == 0 or line[j - 1] in ' \t;&|()'):
                cut = j; break
            elif line.startswith('<<', j) and not line.startswith('<<<', j):
                k = j + 2; tabs = line[k:k + 1] == '-'; k += tabs
                while k < n and line[k] in ' \t': k += 1
                m = re.match(r"""['"]?([A-Za-z_0-9]+)['"]?""", line[k:])
                assert m, '%s line %d: here-document word not understood' % (name, i + 1)
                pend.append((m.group(1), tabs)); j = k + m.end() - 1
            j += 1
        if cut is not None and i > 0 and line[:cut].strip():
            line = line[:cut].rstrip()
        out.append(line)
        if pend and state == 'n': hd, pend = pend, []
    assert state == 'n' and not hd and not pend, '%s: quotes or here-documents not closed at the end' % name
    return '\n'.join(out) + '\n'
def sh_parse(text):   # bash's normalised parse (comments and layout gone, strings and here-documents kept)
    import subprocess
    r = subprocess.run(['bash', '-c', 'eval "wcp_f() {\n$(cat)\n}" && declare -f wcp_f'], input=text.encode(),
                       stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    assert r.returncode == 0 and r.stdout, 'bash could not parse the script: %s' % r.stderr.decode()[:300]
    return r.stdout
# The update file's software (CUSTM_PQ of its stdplus.ini: 5614 or 5624; scripts/package_full.py checks the file itself)
_fwt = tarfile.open(fw)
orig = _fwt.extractfile('opt/stdplus.ini').read()
_v = re.findall(rb'(?m)^CUSTM_PQ=([0-9]{4})\r?$', orig)
assert len(_v) == 1 and _v[0] in (b'5614', b'5624'), 'expected a 5614 or 5624 update file (CUSTM_PQ)'
V = _v[0].decode()
# the rescue card's package name when no stick is in (run.sh): this update's WCPFULL
RESCUE = ('RESCUE_PACK=std_plus_pss-6.5inch_5614_VW_PQ_ROW_WCPFULL.tar\n',
          'RESCUE_PACK=std_plus_pss-6.5inch_%s_VW_PQ_ROW_WCPFULL.tar\n' % V)
SHIPPED = {}
for _n in OURS:
    _t = open(os.path.join(here, _n)).read()
    if _n == 'run.sh':
        assert _t.count(RESCUE[0]) == 1, 'run.sh: no single ' + RESCUE[0].strip()
        _t = _t.replace(RESCUE[0], RESCUE[1])
    _s = strip_sh(_t, _n)
    assert _s.startswith('#!/bin/sh\n') and _s.endswith('\n'), _n + ': shebang or last newline lost'
    assert sh_parse(_s) == sh_parse(_t), _n + ': the shipped (comment-free) text parses differently from the repo text'
    SHIPPED[_n] = _s.encode()
    print('%s: %d -> %d bytes on the radio (comments dropped; same parse)' % (_n, len(_t.encode()), len(SHIPPED[_n])))
def src(n):
    if n.startswith('ui/'):    # the native screen's files
        return UISRC[n[len('ui/'):]]
    if n.startswith('fast/'):   # the start-up programs, not in the archive
        n = n[len('fast/'):]
    if n in OURS:
        return os.path.join(here, n)
    if n == 'wcpd':   # the build with the audio decoders, shipped under the same name
        return os.path.join(built, 'wcpd-audio')
    sub = os.path.join(built, 'modules', n)  # build-all.sh keeps modules in a subfolder
    return sub if os.path.exists(sub) else os.path.join(built, n)
# The shipped wcpd must carry the decoders (the C glue's version text is only linked in with them).
_w = open(src('wcpd'), 'rb').read()
# The marker is "FFmpeg libavcodec %u.%u.%u decoders" (FFmpeg is built without the
# fixed-point decoder, flash space; the rehearsal runs the real wcpd's --codec-bench to see that only the float one is in)
assert b'FFmpeg libavcodec %u.%u.%u decoders ' in _w and b'libopus ' in _w, src('wcpd') + ': no audio decoders in it'
# The package's stdplus.ini is never installed, so the radio keeps 7.4.0.3 and 7.4.9.9
# still differs from it (the updater only needs a different version).
_ap = {'5614': (b'AP_VER=7.4.0.3', 2, b'AP_VER=7.4.9.9'), '5624': (b'AP_VER=8.8.9.1', 1, b'AP_VER=8.8.9.9')}[V]
assert orig.count(_ap[0]) == _ap[1], 'expected a %s update file (%s)' % (V, _ap[0].decode())
INI = orig.replace(_ap[0], _ap[2], 1)
# the native screen's files were built for this update's hmi (not a stale build for another update): hmiprep carries
# its SHA-256, and every byte line of hmi.patch inside the file matches its bytes
_hmi = _fwt.extractfile('opt/hmi').read()
_hsha = hashlib.sha256(_hmi).hexdigest().encode()
assert _hsha in open(UISRC['hmiprep'], 'rb').read(), '%s: not built for this update\'s opt/hmi (%s): run the hmiprep and multi stages with this FW' % (UISRC['hmiprep'], V)
if NATIVE:
    _nb = 0
    for _l in open(UISRC['hmi.patch'], 'rb').read().decode().splitlines():
        _w = _l.split()
        if len(_w) == 3 and re.fullmatch(r'[0-9a-f]+', _w[0]) and re.fullmatch(r'[0-9a-f]{64}', _w[1]):
            _o = int(_w[0], 16); _ln = len(_w[2]) // 2
            if _o + _ln <= len(_hmi):
                assert hashlib.sha256(_hmi[_o:_o + _ln]).hexdigest() == _w[1], \
                    '%s: not made for this update\'s opt/hmi (%s; line at %x): run the hmiprep stage with this FW' % (UISRC['hmi.patch'], V, _o)
                _nb += 1
    assert _nb > 0, UISRC['hmi.patch'] + ': no byte line inside the file'
del _hmi
CONFIG = b'kernel_update:0\nbootloader_update:0\nvip_update:0\nbt_update:0\nmiddleware_update:1\n[file]:[opt/wcp]\n'
BEFORE = b'#!/bin/sh\necho before: nothing to do\n'
# The plug-in's settings: logs in RAM (/tmp/wcp/devplugin.log, run.sh copies it to the card), every event logged.
PLUGIN_CONF = b'events=1\n'
def script(*names):   # the scripts one after the other, as one (the first one's #!/bin/sh line only)
    parts = [open(os.path.join(here, n), 'rb').read() for n in names]
    for p in parts: assert p.startswith(b'#!/bin/sh\n') and p.endswith(b'\n')
    return parts[0] + b''.join(p[len(b'#!/bin/sh\n'):] for p in parts[1:])
def build(name, after, payload, dirs, folder='opt/wcp'):
    files = [('config.txt', CONFIG.replace(b'opt/wcp', folder.encode())), ('opt/stdplus.ini', INI), ('script/before_app_update.sh', BEFORE),
             ('script/after_app_update.sh', after if isinstance(after, bytes) else script(after))] + payload
    with tarfile.open(os.path.join(out, name), 'w', format=tarfile.GNU_FORMAT) as t:
        for d in ['opt', folder] + dirs + ['script']:
            i = tarfile.TarInfo(d); i.type = tarfile.DIRTYPE; i.mode = 0o755; i.mtime = 1797000000; t.addfile(i)
        for n, data in files:
            i = tarfile.TarInfo(n); i.size = len(data); i.mode = 0o755; i.mtime = 1797000000; t.addfile(i, io.BytesIO(data))
def manifest(pairs):    # sha256sum format
    return b''.join(b'%s  %s\n' % (hashlib.sha256(d).hexdigest().encode(), n.encode()) for n, d in pairs)
# The archive: a plain tar (ustar, fixed dates and owners, so the same files give the same bytes) of the PACKED files
# and their own MANIFEST.sha256, as xz. Made for busybox's small decoder (our busybox on the radio unpacks it):
# CRC32 check, plain LZMA2 (no ARM filter: that decoder is built without it), 8 MiB dictionary (the whole tar fits,
# and unpacking needs about that much memory).
def archive(name, names):
    packed = [(n, open(src(n), 'rb').read()) for n in names]
    _t = io.BytesIO()
    with tarfile.open(fileobj=_t, mode='w', format=tarfile.USTAR_FORMAT) as t:
        for n, data in packed + [('MANIFEST.sha256', manifest(packed))]:
            i = tarfile.TarInfo(n); i.size = len(data); i.mode = 0o755; i.mtime = 1797000000; t.addfile(i, io.BytesIO(data))
    if name.endswith('.gz'):    # gzip (deflate, level 9, no name, date 0: the same files give the same bytes;
        gz = gzip.compress(_t.getvalue(), compresslevel=9, mtime=0)   # gunzip checks its CRC32 and length)
        assert gzip.decompress(gz) == _t.getvalue()
        print('%s: %d files, %d -> %d bytes' % (name, len(packed), len(_t.getvalue()), len(gz)))
        return gz
    assert len(_t.getvalue()) < 8 << 20, name + ': the tar no longer fits the 8 MiB dictionary'
    xz = lzma.compress(_t.getvalue(), format=lzma.FORMAT_XZ, check=lzma.CHECK_CRC32,
                       filters=[{'id': lzma.FILTER_LZMA2, 'preset': 9 | lzma.PRESET_EXTREME, 'dict_size': 8 << 20}])
    assert lzma.decompress(xz) == _t.getvalue()
    print('%s: %d files, %d -> %d bytes' % (name, len(packed), len(_t.getvalue()), len(xz)))
    return xz
WXZ = archive(WIFIARCH, WIFI)
# Every file of opt/wcp with its SHA-256 (sha256sum format, names relative to /opt/wcp), as opt/wcp/MANIFEST.sha256
# (the archive is one of them); the manifest's own SHA-256 and line count go into after_app_update.sh, which adds no
# launch.sh line unless every file on the radio matches (a full /opt can leave a file short).
# opt/wcp/build-info: what the native screen shows on the Software update page (src/wcpui/buildinfo.h reads it):
# the version (config/version), the build date (UTC; WCP_BUILD_DATE=YYYY-MM-DD for tests), the commit
# (WCP_COMMIT, read on the Mac by scripts/quick-build.sh / build-all.sh; "unknown" without it) and the GitHub
# name (config/build-info). build_full.py keeps the date and the commit out of its payload check.
_bn = open(os.path.join(CONF, 'version')).read().split('\n')[0].strip()
_info = dict(l.split(None, 1) for l in open(os.path.join(CONF, 'build-info')).read().splitlines()
             if l.strip() and not l.startswith('#'))
_date = os.environ.get('WCP_BUILD_DATE') or datetime.datetime.now(datetime.timezone.utc).strftime('%Y-%m-%d')
_commit = os.environ.get('WCP_COMMIT') or 'unknown'
_gh = _info.get('github', '').strip()
assert re.fullmatch(r'(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-beta\.[1-9][0-9]*)?', _bn) and len(_bn) <= 20, \
    'config/version: first line must be X.Y.Z or X.Y.Z-beta.N (at most 20 characters)'
assert re.fullmatch(r'[0-9]{4}-(0[1-9]|1[0-2])-(0[1-9]|[12][0-9]|3[01])', _date), 'WCP_BUILD_DATE: YYYY-MM-DD'
assert _commit == 'unknown' or re.fullmatch(r'[0-9a-f]{7,12}\+?', _commit), 'WCP_COMMIT: 7-12 hex digits (+), or unknown'
assert re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9-]*(/[A-Za-z0-9._-]+)?', _gh) and len(_gh) <= 39, \
    'config/build-info: a github line with a GitHub user name or user/repository (at most 39 characters)'
BUILD_INFO = ('version %s\ndate %s\ncommit %s\ngithub %s\n' % (_bn, _date, _commit, _gh)).encode()
print('build-info: ' + BUILD_INFO.decode().replace('\n', '; '))
P8 = [('opt/wcp/' + n, SHIPPED[n] if n in SHIPPED else open(src(n), 'rb').read()) for n in FLASH] + [('opt/wcp/plugin/plugin.conf', PLUGIN_CONF),
                                                                     ('opt/wcp/' + WIFIARCH, WXZ),
                                                                     ('opt/wcp/build-info', BUILD_INFO)]
MANIFEST = b''.join(b'%s  %s\n' % (hashlib.sha256(d).hexdigest().encode(), n[len('opt/wcp/'):].encode()) for n, d in P8)
INSTALL = script('after_install.sh')
for k, v in ((b'@MANIFEST_SHA256@', hashlib.sha256(MANIFEST).hexdigest().encode()), (b'@MANIFEST_LINES@', b'%d' % len(P8))):
    assert INSTALL.count(k) == 1, k
    INSTALL = INSTALL.replace(k, v)
build('std_plus_pss-6.5inch_%s_VW_PQ_ROW_WCPTEST8.tar' % V, INSTALL, P8 + [('opt/wcp/MANIFEST.sha256', MANIFEST)],
      ['opt/wcp/plugin', 'opt/wcp/fast', 'opt/wcp/ui'])
