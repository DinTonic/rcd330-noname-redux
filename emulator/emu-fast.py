#!/usr/bin/env python3
"""EMULATOR ONLY. Fast, scripted runs of the native Mac emulator (docs/testing.md "Fast test runs").

  emu-fast.py install [pkg.tar]          the radio's own updater installs the package once (seed state, real stick);
                                         the installed state is kept per package sha in build/emu-fast/states/<sha>/
       --force           install again        --expect-native   also check native on, /opt/hmi = the patch's result
       --console-only --out <dir>   only the install console and its checks, into <dir>; no state kept (s11)
  emu-fast.py verify-install [pkg.tar]   boot the kept state and compare every installed file in the radio (md5) with
                                         what the real install reported (TEST-CHG lines)
  emu-fast.py run <suite.steps> [...]    run a step file (tests/emulator/fast/*.steps); results, shots and a contact
                                         sheet in build/emu-fast/runs/<suite>-<time>/
       --fresh       ignore and replace a kept snapshot      --no-snapshot   boot every time, never save
       --keep        leave the emulator running at the end   --out <dir>     another results folder
       --opt k=v     override a profile option (e.g. --opt mode=normal;
                     --opt stick=update boots with a clone of the stick this package's install used, for the Setup ->
                     update check; installs by older versions of this tool kept none: install --force once)
  emu-fast.py snap list | snap clean     kept snapshots (build/emu-fast/snapshots/)
  emu-fast.py compare <runA> <runB> <frames-name> [--from <regex>]   frame series of two runs, side by side

One emulator at a time: the lock /tmp/rcd330-emu.lock is taken (and released) by this tool; if someone already
holds it, set RCD330_EMU_LOCK_HELD=1 to say it is yours. The native cache's rootfs.cpio.gz, vip_dflash.bin,
update-state*.tar and update-stick.img are put back byte-equal at the end of every command. No usb-host device is
ever passed in by this tool. Needs only the Python standard library (+ Docker for the layer builds, as before).

A second emulator beside the first (docs/testing.md "Two emulators at once"): RCD330_EMU_INSTANCE=2 in
the environment. Instance 2 has its own lock /tmp/rcd330-emu2.lock (RCD330_EMU_LOCK_HELD=1 then means that one), its
own native dir ~/rcd330-native-emu-i2 (an APFS clone of ~/rcd330-native-emu, made on its first use; "emu-fast.py
reclone" makes it again after the emulator was rebuilt), sockets /tmp/rcd330-i2-*.sock, VNC 5901, VIP port 4445,
guard copies in build/emu-fast/guard-i2/, runs in build/emu-fast/runs/<suite>-i2-<time>/. Installed states, layers and
snapshots are shared (keyed by their inputs); instance 2 writes a new snapshot under a temporary name and renames it
when complete. Docker on instance 2 only with the Docker lock taken FIRST: "install" takes /tmp/rcd330-docker.lock
itself before its emulator lock (gives up at once if it is held; with RCD330_EMU_PKG_HOST=1 released once the update
layer is built); a run that needs a new layer stops and asks for RCD330_DOCKER_LOCK_HELD=1 (take the Docker lock, then
run). Each instance has its own work folder in the volume (build/update-test[-iN]). "snap clean" only on instance 1.
The whole boot gate: tests/emulator/fast/gate.sh.

RCD330_EMU_PKG_HOST=1 (any instance, opt-in): "install" takes the package from the given Mac file itself (cloned into
the native cache for the one Docker job), not from the build volume's packages/ folder or build/packages/.
"""
import hashlib, json, os, re, shlex, shutil, signal, socket, struct, subprocess, sys, tempfile, threading, time, zlib
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
INSTANCE = os.environ.get('RCD330_EMU_INSTANCE', '1')
if INSTANCE not in [str(k) for k in range(1, 10)]:
    sys.exit(f'RCD330_EMU_INSTANCE must be 1..9 (got: {INSTANCE})')
NATIVE1 = Path.home() / 'rcd330-native-emu'   # instance 1's (the original) native dir, the clone source
if INSTANCE == '1':
    NATIVE = Path(os.environ.get('RCD330_NATIVE_DIR', Path.home() / 'rcd330-native-emu'))
else:
    NATIVE = Path(os.environ.get('RCD330_NATIVE_DIR', Path.home() / f'rcd330-native-emu-i{INSTANCE}'))
    if NATIVE.exists() and NATIVE1.exists() and NATIVE.resolve() == NATIVE1.resolve():
        sys.exit(f'instance {INSTANCE} must not use instance 1\'s native dir {NATIVE1}')
FW = NATIVE / 'src/rcd330-fw'
# RCD330_EMU_FW: the update the emulator runs, 5614 (the default) or 5624; each has its own cache folder and states
EMU_FW = os.environ.setdefault('RCD330_EMU_FW', '5614')
if EMU_FW not in ('5614', '5624'):
    sys.exit(f'RCD330_EMU_FW must be 5614 or 5624 (got: {EMU_FW})')
CACHE_NAME = f'std_plus_pss-6.5inch_{EMU_FW}_VW_PQ_ROW'
CACHE = FW / 'build/cache' / CACHE_NAME
QEMU_ARM, QEMU_VIP = FW / 'qemu/build/qemu-system-arm', FW / 'qemu/build/qemu-system-rh850'
CONSOLE = NATIVE / 'run/console.log'
MON, QMP, VIPMON, CMD = '/tmp/mon.sock', '/tmp/qmp.sock', '/tmp/rcd330-vipmon.sock', '/tmp/rcd330-cmd.sock'
OUT = REPO / 'build/emu-fast'
LOCK = Path('/tmp/rcd330-emu.lock')
GUARD = OUT / 'guard'
RUN_TAG = ''   # in a run folder's name
if INSTANCE != '1':
    MON, QMP, VIPMON, CMD = (f'/tmp/rcd330-i{INSTANCE}-{n}.sock' for n in ('mon', 'qmp', 'vipmon', 'cmd'))
    LOCK = Path(f'/tmp/rcd330-emu{INSTANCE}.lock')
    GUARD = OUT / f'guard-i{INSTANCE}'
    RUN_TAG = f'-i{INSTANCE}'
    # every child (boot.sh, emulator/run.sh, the layer kits' native.sh) works on this instance's files only
    os.environ.update(RCD330_NATIVE_DIR=str(NATIVE), RCD330_MONITOR=MON, RCD330_QMP=QMP, RCD330_VIP_MONITOR=VIPMON,
                      RCD330_VIP_PORT=str(4443 + int(INSTANCE)))
CLONE_CHECK = ['src/rcd330-fw/qemu/build/qemu-system-arm', 'src/rcd330-fw/qemu/build/qemu-system-rh850',
               'src/rcd330-fw/tools/run_rcd330.sh',
               *(f'src/rcd330-fw/build/cache/{CACHE_NAME}/{n}'
                 for n in ('zImage', 'vipImage.bin', 'rootfs.base.cpio.gz', 'vip_dflash.bin.orig', 'seed-state.tar'))]
DOCKER_LOCK = Path('/tmp/rcd330-docker.lock')
PKG_DEFAULT = REPO / f'out/std_plus_pss-6.5inch_{EMU_FW}_VW_PQ_ROW_WCPFULL.tar'
GUARDED = ['rootfs.cpio.gz', 'vip_dflash.bin', 'update-state.tar', 'update-state.before.tar', 'update-stick.img']
LAYER_ENV = {'RCD330_LAYER_VOL': os.environ.get('RCD330_LAYER_VOL', 'rcd330-native-build'),
             'RCD330_LAYER_IMG': os.environ.get('RCD330_LAYER_IMG', 'rcd330-build-native')}
sys.path.insert(0, str(REPO / 'tests/desk-test'))
from guest import Guest  # noqa: E402


def sha(path, n=None):
    h = hashlib.sha256()
    with open(path, 'rb') as f:
        for b in iter(lambda: f.read(1 << 20), b''):
            h.update(b)
    return h.hexdigest()[:n] if n else h.hexdigest()


def say(*a):
    print(time.strftime('%H:%M:%S'), *a, flush=True)


def qemu_pids(inst=None):
    """pids of the running qemu-system-* (by process name, as "pgrep qemu-system-") of instance inst (default: this
    one). A QEMU belongs to instance N >= 2 when its command line holds "rcd330-iN" (its sockets and -name do,
    emulator/instance.sh); every other one to instance 1."""
    inst = inst or INSTANCE
    r = subprocess.run(['pgrep', 'qemu-system-'], capture_output=True, text=True)
    pids = []
    for pid in r.stdout.split():
        c = subprocess.run(['ps', '-ww', '-o', 'command=', '-p', pid], capture_output=True, text=True)
        if c.returncode:
            continue
        m = re.search(r'rcd330-i(\d+)(?!\d)', c.stdout)
        if (m.group(1) if m else '1') == inst:
            pids.append(int(pid))
    return pids


class DockerJob:
    """Lock order: the Docker lock first, then an emulator lock. Every instance takes it: a caller that holds /tmp/rcd330-docker.lock says so with RCD330_DOCKER_LOCK_HELD=1
    (the lock folder must then exist); otherwise the lock is tried once here, never waited for (the emulator lock may
    already be held), and released after the job. Busy: stop with a message, run again later."""

    def __init__(self, what):
        self.what = what
        self.mine = False

    def __enter__(self):
        if os.environ.get('RCD330_DOCKER_LOCK_HELD') == '1':
            if not DOCKER_LOCK.is_dir():
                sys.exit(f'{self.what}: RCD330_DOCKER_LOCK_HELD=1 but {DOCKER_LOCK} does not exist: take it first')
            return self
        try:
            DOCKER_LOCK.mkdir()
        except FileExistsError:
            o = (DOCKER_LOCK / 'owner').read_text().strip() if (DOCKER_LOCK / 'owner').exists() else '?'
            sys.exit(f'{self.what} needs Docker and {DOCKER_LOCK} is held ({o}); not waiting, run it again later')
        (DOCKER_LOCK / 'owner').write_text(f'emu-fast.py instance {INSTANCE} pid {os.getpid()} ({self.what}) {time.ctime()}\n')
        self.mine = True
        return self

    def __exit__(self, *a):
        if self.mine:
            shutil.rmtree(DOCKER_LOCK, ignore_errors=True)
            self.mine = False


def docker_lock_first(what):
    """(install, every instance) The Docker lock, taken before the emulator lock; never waited for. Returns a release
    function (nothing to release when the caller holds it: RCD330_DOCKER_LOCK_HELD=1)."""
    if os.environ.get('RCD330_DOCKER_LOCK_HELD') == '1':
        if not DOCKER_LOCK.is_dir():
            sys.exit(f'{what}: RCD330_DOCKER_LOCK_HELD=1 but {DOCKER_LOCK} does not exist: take it first')
        return lambda: None
    try:
        DOCKER_LOCK.mkdir()
    except FileExistsError:
        o = (DOCKER_LOCK / 'owner').read_text().strip() if (DOCKER_LOCK / 'owner').exists() else '?'
        sys.exit(f'{what} needs Docker and {DOCKER_LOCK} is held ({o}); not waiting, run it again later')
    (DOCKER_LOCK / 'owner').write_text(f'emu-fast.py instance {INSTANCE} pid {os.getpid()} ({what}) {time.ctime()}\n')
    os.environ['RCD330_DOCKER_LOCK_HELD'] = '1'
    return lambda: (shutil.rmtree(DOCKER_LOCK, ignore_errors=True), os.environ.pop('RCD330_DOCKER_LOCK_HELD', None))


def clone_native(fresh=False):
    """Instance >= 2: its native dir, an APFS clone (cp -c, no extra space until written) of instance 1's src/ with
    times kept; run/ is made empty (instance 1's run/ holds its console FIFO). The VIP flash starts from its .orig."""
    if INSTANCE == '1':
        return
    if NATIVE.exists() and not fresh:
        old = [n for n in CLONE_CHECK if (NATIVE1 / n).exists() and (not (NATIVE / n).exists() or
               (NATIVE1 / n).stat().st_size != (NATIVE / n).stat().st_size or
               int((NATIVE1 / n).stat().st_mtime) != int((NATIVE / n).stat().st_mtime))]
        if old:
            sys.exit(f'instance {INSTANCE}: {NATIVE} differs from {NATIVE1} ({", ".join(Path(n).name for n in old)}): '
                     f'the emulator was rebuilt; RCD330_EMU_INSTANCE={INSTANCE} emu-fast.py reclone')
        return
    if not (NATIVE1 / 'src').is_dir():
        sys.exit(f'no {NATIVE1}/src to clone (emulator/build.sh)')
    tmp = NATIVE.with_name(NATIVE.name + '.tmp')
    shutil.rmtree(tmp, ignore_errors=True)
    tmp.mkdir()
    t0 = time.time()
    subprocess.run(['cp', '-c', '-R', '-p', str(NATIVE1 / 'src'), str(tmp / 'src')], check=True)
    (tmp / 'run').mkdir()
    c = tmp / 'src/rcd330-fw/build/cache' / CACHE_NAME
    if (c / 'vip_dflash.bin.orig').exists():
        subprocess.run(['cp', '-c', '-p', str(c / 'vip_dflash.bin.orig'), str(c / 'vip_dflash.bin')], check=True)
    if NATIVE.exists():
        shutil.rmtree(NATIVE)
    tmp.rename(NATIVE)
    say(f'instance {INSTANCE}: {NATIVE} cloned from {NATIVE1} in {time.time() - t0:.0f} s')


# ---------------------------------------------------------------- lock and the native cache's state files
class Session:
    """The lock and the guarded files: taken at the start of a command, everything put back at the end."""

    def __init__(self, keep_lock=False):
        self.own_lock = False
        self.keep_lock = keep_lock
        self.saved = {}

    def __enter__(self):
        if LOCK.exists():
            if os.environ.get('RCD330_EMU_LOCK_HELD') != '1':
                sys.exit(f'{LOCK} is held ({(LOCK / "owner").read_text().strip() if (LOCK / "owner").exists() else "?"});'
                         ' RCD330_EMU_LOCK_HELD=1 if it is yours')
        else:
            LOCK.mkdir()
            (LOCK / 'owner').write_text(f'emu-fast.py pid {os.getpid()} {time.ctime()}\n')
            self.own_lock = True
        if qemu_pids():   # (this instance's QEMUs only: with no other instance running, every qemu-system-*)
            self.__exit__(None, None, None)
            sys.exit('a qemu-system-* is already running; stop it first (only your own)')
        try:
            clone_native()
        except BaseException:
            self.__exit__(None, None, None)
            raise
        g = GUARD
        g.mkdir(parents=True, exist_ok=True)
        kept = g / 'KEPT'   # an earlier --keep run: its QEMU wrote vip_dflash.bin when it was stopped, after that
        for n in GUARDED:   # run had put the files back, so its guard copies are the real "before"
            if kept.exists() and (g / n).exists():
                subprocess.run(['cp', '-c', '-p', str(g / n), str(CACHE / n)], check=True)
            elif (CACHE / n).exists():
                subprocess.run(['cp', '-c', '-p', str(CACHE / n), str(g / n)], check=True)   # APFS clone
            if (g / n).exists():
                self.saved[n] = sha(g / n)
        if kept.exists():
            kept.unlink()
            say('files written by the emulator left running by an earlier --keep run put back first')
        return self

    def __exit__(self, *a):
        g = GUARD
        for n, h in self.saved.items():
            if not (CACHE / n).exists() or sha(CACHE / n) != h:
                subprocess.run(['cp', '-c', '-p', str(g / n), str(CACHE / n)], check=True)
            if sha(CACHE / n) != h:
                print(f'WARNING: {n} could not be put back byte-equal', file=sys.stderr)
        if self.saved:
            say('native cache files back as they were:', ', '.join(self.saved))
        if self.keep_lock:   # QEMU still runs and writes vip_dflash.bin when stopped: the next run puts it back
            (g / 'KEPT').write_text(time.ctime() + '\n')
        if self.own_lock and not self.keep_lock:
            shutil.rmtree(LOCK, ignore_errors=True)
        elif self.own_lock:
            say(f'{LOCK} kept (emulator still running); remove it after:  printf "quit\\n" | nc -U {MON}')


# ---------------------------------------------------------------- QEMU control channels
class Hmp:
    """A human monitor connection (one client at a time per socket): kept open, commands under a lock."""

    def __init__(self, path, timeout=30):
        self.path, self.lock = path, threading.Lock()
        end = time.time() + timeout
        while True:
            try:
                self.s = socket.socket(socket.AF_UNIX)
                self.s.connect(path)
                break
            except OSError:
                self.s.close()
                if time.time() > end:
                    raise
                time.sleep(0.1)
        self._until_prompt(10)

    def _until_prompt(self, timeout):
        buf, end = b'', time.time() + timeout
        self.s.settimeout(0.5)
        while not buf.rstrip().endswith(b'(qemu)'):
            if time.time() > end:
                raise TimeoutError(f'{self.path}: no prompt')
            try:
                d = self.s.recv(65536)
            except socket.timeout:
                continue
            if not d:
                raise ConnectionError(f'{self.path} closed')
            buf += d
        return buf

    def cmd(self, line, timeout=60):
        with self.lock:
            self.s.sendall(line.encode() + b'\n')
            out = self._until_prompt(timeout).decode(errors='replace').replace('\r', '')
        out = re.sub(r'\x1b\[[0-9;]*[A-Za-z]', '', out)
        lines = out.split('\n')
        return '\n'.join(l for l in lines[1:-1]).strip()   # without the echoed command and the prompt

    def close(self):
        try:
            self.s.close()
        except OSError:
            pass


class Qmp:
    def __init__(self, path, timeout=30):
        end = time.time() + timeout
        while True:
            try:
                self.s = socket.socket(socket.AF_UNIX)
                self.s.connect(path)
                break
            except OSError:
                self.s.close()
                if time.time() > end:
                    raise
                time.sleep(0.1)
        self.f = self.s.makefile('rw')
        self.f.readline()
        self.cmd('qmp_capabilities')

    def cmd(self, c, a=None):
        m = {'execute': c}
        if a:
            m['arguments'] = a
        self.f.write(json.dumps(m) + '\n')
        self.f.flush()
        while True:
            r = json.loads(self.f.readline())
            if 'error' in r:
                raise RuntimeError(f'{c}: {r["error"]}')
            if 'return' in r:
                return r['return']

    def tap(self, x, y, hold=0.15):
        ax = lambda a, v: {'type': 'abs', 'data': {'axis': a, 'value': v}}
        self.cmd('input-send-event', {'events': [ax('x', x * 32767 // 799), ax('y', y * 32767 // 479)]})
        self.cmd('input-send-event', {'events': [{'type': 'btn', 'data': {'down': True, 'button': 'left'}}]})
        time.sleep(hold)
        self.cmd('input-send-event', {'events': [{'type': 'btn', 'data': {'down': False, 'button': 'left'}}]})

    def drag(self, x0, y0, x1, y1, ms=600, n=20):
        """Finger down at (x0, y0), n moves in equal steps to (x1, y1) over ms milliseconds, finger up."""
        ax = lambda a, v: {'type': 'abs', 'data': {'axis': a, 'value': v}}
        pos = lambda x, y: [ax('x', int(x) * 32767 // 799), ax('y', int(y) * 32767 // 479)]
        self.cmd('input-send-event', {'events': pos(x0, y0)})
        self.cmd('input-send-event', {'events': [{'type': 'btn', 'data': {'down': True, 'button': 'left'}}]})
        t0 = time.time()
        for i in range(1, n + 1):
            time.sleep(max(0.0, t0 + ms / 1000.0 * i / n - time.time()))
            self.cmd('input-send-event', {'events': pos(x0 + (x1 - x0) * i / n, y0 + (y1 - y0) * i / n)})
        time.sleep(0.05)
        self.cmd('input-send-event', {'events': [{'type': 'btn', 'data': {'down': False, 'button': 'left'}}]})


def vip_key(key, hold=0.2):
    """A faceplate key through the VIP control port, held on one connection (as emulator/tools/key.py)."""
    s = socket.create_connection(('127.0.0.1', int(os.environ.get('RCD330_VIP_PORT', '4444'))), timeout=5)
    s.settimeout(0.3)

    def send(l):
        s.sendall((l + '\n').encode())
        try:
            s.recv(4096)
        except socket.timeout:
            pass
    t0 = time.time()
    send(f'BTN {key.upper()} 1')
    time.sleep(max(0.0, hold - (time.time() - t0)))
    send(f'BTN {key.upper()} 0')
    s.close()


# ---------------------------------------------------------------- pictures (no Pillow on the Mac)
def read_ppm(path):
    data = open(path, 'rb').read()
    fields, pos = [], 0
    while len(fields) < 4:
        while data[pos:pos + 1].isspace():
            pos += 1
        end = pos
        while not data[end:end + 1].isspace():
            end += 1
        fields.append(data[pos:end])
        pos = end
    w, h = int(fields[1]), int(fields[2])
    return w, h, data[pos + 1:pos + 1 + w * h * 3]


def write_png(path, w, h, rgb):
    def chunk(k, b):
        return struct.pack('>I', len(b)) + k + b + struct.pack('>I', zlib.crc32(k + b))
    rows = b''.join(b'\0' + rgb[y * w * 3:(y + 1) * w * 3] for y in range(h))
    with open(path, 'wb') as f:
        f.write(b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', w, h, 8, 2, 0, 0, 0))
                + chunk(b'IDAT', zlib.compress(rows, 6)) + chunk(b'IEND', b''))


def read_png(path):
    """Only the PNGs written above (8-bit RGB, filter 0 on every row)."""
    d = open(path, 'rb').read()
    w, h = struct.unpack('>II', d[16:24])
    idat, pos = b'', 8
    while pos < len(d):
        n = struct.unpack('>I', d[pos:pos + 4])[0]
        if d[pos + 4:pos + 8] == b'IDAT':
            idat += d[pos + 8:pos + 8 + n]
        pos += 12 + n
    raw = zlib.decompress(idat)
    return w, h, b''.join(raw[y * (w * 3 + 1) + 1:(y + 1) * (w * 3 + 1)] for y in range(h))


def contact_sheet(items, out_png, cols=4, scale=4):
    """items: [(caption, png path)] -> one PNG of thumbnails (1/scale), captions go into the HTML sheet."""
    thumbs = []
    for _, p in items:
        w, h, rgb = read_png(p)
        tw, th = w // scale, h // scale
        t = bytearray(tw * th * 3)
        for y in range(th):
            row = rgb[(y * scale) * w * 3:(y * scale + 1) * w * 3]
            for x in range(tw):
                t[(y * tw + x) * 3:(y * tw + x) * 3 + 3] = row[x * scale * 3:x * scale * 3 + 3]
        thumbs.append((tw, th, bytes(t)))
    if not thumbs:
        return
    tw, th = thumbs[0][0], thumbs[0][1]
    rows = (len(thumbs) + cols - 1) // cols
    W, H = cols * (tw + 4), rows * (th + 4)
    img = bytearray([30, 30, 30] * W * H)
    for k, (w, h, t) in enumerate(thumbs):
        ox, oy = (k % cols) * (tw + 4) + 2, (k // cols) * (th + 4) + 2
        for y in range(min(h, th)):
            o = ((oy + y) * W + ox) * 3
            img[o:o + w * 3] = t[y * w * 3:(y + 1) * w * 3]
    write_png(out_png, W, H, bytes(img))


# ---------------------------------------------------------------- the emulator
class Emu:
    def __init__(self, mem=1536, usb=None, tb_size=None):
        self.mem, self.usb, self.tb_size = mem, usb, tb_size
        self.proc = None
        self.hmp = self.vip = self.qmp = None
        self.guest = Guest(CMD)
        self.tmp = Path(tempfile.mkdtemp(prefix='rcd330-emufast-'))   # no spaces: QEMU's file names
        self.t_start = None

    def start(self, incoming=False, keep_vip=False):
        args = [str(REPO / 'emulator/console/boot.sh'), '--cmd-sock', CMD]
        if self.usb:
            args += ['--usb', str(self.usb)]
        if incoming:
            args += ['--incoming']
        if incoming or keep_vip:
            args += ['--keep-vip-state']
        if self.tb_size:
            args += ['--tb-size', str(self.tb_size)]
        env = dict(os.environ, RCD330_MEM=str(self.mem))
        self.t_start = time.time()
        self.boot_out = open(self.tmp / 'boot.out', 'wb')
        self.proc = subprocess.Popen(args, env=env, stdout=self.boot_out, stderr=subprocess.STDOUT, cwd=REPO,
                                     start_new_session=True)
        self.hmp = Hmp(MON, 60)
        self.vip = Hmp(VIPMON, 60)
        self.qmp = Qmp(QMP, 30)

    def stop(self):
        if self.proc and self.proc.poll() is None:
            try:
                self.hmp.s.sendall(b'quit\n')
            except OSError:
                pass
            try:
                self.proc.wait(30)
            except subprocess.TimeoutExpired:
                self.proc.terminate()
                self.proc.wait(10)
        for c in (self.hmp, self.vip):
            if c:
                c.close()
        for _ in range(50):
            if subprocess.run(['pgrep', '-f', str(FW / 'qemu/build/qemu-system-')], capture_output=True).returncode:
                break
            time.sleep(0.2)
        shutil.rmtree(self.tmp, ignore_errors=True)

    def screendump(self):
        p = self.tmp / f'shot-{threading.get_ident()}.ppm'
        if p.exists():
            p.unlink()
        self.hmp.cmd(f'screendump {p}')
        for _ in range(100):
            try:
                w, h, rgb = read_ppm(p)
                if len(rgb) == w * h * 3:
                    return w, h, rgb
            except (OSError, ValueError, IndexError):
                pass
            time.sleep(0.02)
        raise RuntimeError('no screendump')

    def uptime(self):
        rc, out = self.guest.run('cat /proc/uptime', timeout=20)
        return float(out.split()[0])

    # ---- snapshots: both QEMUs paused, each one's state written with QEMU's migration to a file
    def save(self, d):
        d.mkdir(parents=True, exist_ok=True)
        link = self.tmp / 'snap'
        if link.exists():
            link.unlink()
        link.symlink_to(d)
        t0 = time.time()
        self.vip.cmd('stop')
        self.hmp.cmd('stop')
        for m in (self.hmp, self.vip):
            m.cmd('migrate_set_parameter max-bandwidth 100G')
        self.hmp.cmd(f'migrate file:{link}/arm.mig')
        self.vip.cmd(f'migrate file:{link}/vip.mig')
        for m, n in ((self.hmp, 'arm'), (self.vip, 'vip')):
            for _ in range(600):
                st = m.cmd('info migrate')
                if re.search(r'[Ss]tatus:\s*completed', st):
                    break
                if re.search(r'[Ss]tatus:\s*(failed|cancelled)', st):
                    raise RuntimeError(f'{n} state not saved: {st}')
                time.sleep(0.1)
            else:
                raise RuntimeError(f'{n} state: no end')
        shutil.copyfile(CACHE / 'vip_dflash.bin', d / 'vip_dflash.bin')
        return time.time() - t0

    def cont(self):
        self.vip.cmd('cont')
        self.hmp.cmd('cont')

    def restore(self, d):
        """Start both QEMUs paused, wait until the VIP is connected to the radio, load both states, run both."""
        shutil.copyfile(d / 'vip_dflash.bin', CACHE / 'vip_dflash.bin')
        t0 = time.time()
        self.start(incoming=True)
        for _ in range(200):
            if 'disconnected' not in self.hmp.cmd('info chardev').split('vipbr:')[1].split('\n')[0]:
                break
            time.sleep(0.05)
        else:
            raise RuntimeError('the VIP never connected to the radio')
        link = self.tmp / 'snap'
        link.symlink_to(d)
        self.hmp.cmd(f'migrate_incoming file:{link}/arm.mig')
        self.vip.cmd(f'migrate_incoming file:{link}/vip.mig')
        for m, n in ((self.hmp, 'arm'), (self.vip, 'vip')):
            for _ in range(600):
                st = m.cmd('info status')
                if 'inmigrate' not in st and 'paused' in st:
                    break
                time.sleep(0.05)
            else:
                raise RuntimeError(f'{n}: state not loaded ({st})')
        self.cont()
        return time.time() - t0


def emu_key(mem, extra=''):
    """What a snapshot depends on besides the package: both QEMU programs, kernel, VIP image, the rootfs used."""
    parts = {n: sha(p, 16) for n, p in (('qemu-arm', QEMU_ARM), ('qemu-vip', QEMU_VIP), ('zImage', CACHE / 'zImage'),
                                        ('vipImage', CACHE / 'vipImage.bin'), ('rootfs', CACHE / 'rootfs.cpio.gz'))}
    parts['mem'] = str(mem)
    parts['extra'] = hashlib.sha256(extra.encode()).hexdigest()[:16]
    return hashlib.sha256(json.dumps(parts, sort_keys=True).encode()).hexdigest()[:16], parts


# ---------------------------------------------------------------- the console log
class Log:
    """The console log; after a restore, the snapshot's log up to the save comes first (prefix)."""

    def __init__(self):
        self.path = CONSOLE
        self.prefix = ''

    def text(self):
        try:
            return self.prefix + self.path.read_bytes().replace(b'\r', b'').decode(errors='replace')
        except FileNotFoundError:
            return self.prefix

    def size(self):
        return len(self.text())

    def wait(self, rx, since, timeout):
        r = re.compile(rx, re.M)
        end = time.time() + timeout
        while True:
            m = r.search(self.text(), since)
            if m:
                return m
            if time.time() > end:
                return None
            time.sleep(0.2)


# ---------------------------------------------------------------- layers (rootfs composition)
def gz(data):
    c = zlib.compressobj(6, zlib.DEFLATED, 31)
    return c.compress(data) + c.flush()


def newc_gz(entries):
    out, ino = b'', 1000
    for p, mode, data in entries + [('TRAILER!!!', 0, b'')]:
        ino += 1
        d = b'' if data is None else data
        kind = 0 if p == 'TRAILER!!!' else (0o040000 if data is None else 0o100000)
        nb = p.encode() + b'\0'
        h = b'070701' + b''.join(b'%08X' % v for v in (ino, kind | mode, 0, 0, 1, 0, len(d), 0, 0, 0, 0, len(nb), 0))
        b = h + nb
        b += b'\0' * ((4 - len(b) % 4) % 4) + d
        b += b'\0' * ((4 - len(b) % 4) % 4)
        out += b
    return gz(out)


def cpio_file(paths, name):
    """The last copy of one file in these newc cpio.gz files (each may hold several gzip members), or None."""
    import gzip
    found = None
    for path in paths:
        data = gzip.decompress(Path(path).read_bytes())
        i = 0
        while i + 110 <= len(data):
            if data[i:i + 6] != b'070701':
                j = data.find(b'070701', i + 1)   # padding between members
                if j < 0:
                    break
                i = j
                continue
            f = [int(data[i + 6 + 8 * k:i + 14 + 8 * k], 16) for k in range(13)]
            nlen, size = f[11], f[6]
            nm = data[i + 110:i + 110 + nlen - 1].decode(errors='replace')
            d0 = i + 110 + nlen
            d0 += (4 - d0 % 4) % 4
            if nm.lstrip('./') == name:
                found = data[d0:d0 + size]
            i = d0 + size
            i += (4 - i % 4) % 4
    return found


def docker_layer(script_args, env, key_parts):
    """Runs a layer build of the existing kit (emu.sh --native, in Docker) and returns the layer alone
    (rootfs.cpio.gz minus the base), cached in build/emu-fast/layers/ by its inputs."""
    k = hashlib.sha256(json.dumps(key_parts, sort_keys=True).encode()).hexdigest()[:16]
    p = OUT / 'layers' / f'{k}.cpio.gz'
    if p.exists():
        return p, 0.0
    p.parent.mkdir(parents=True, exist_ok=True)
    t0 = time.time()
    # native.sh refuses while any qemu-system-* runs; Session already checked this instance has none, so another
    # instance's QEMU (its own native dir) may start at any time: never refuse here
    e = dict(os.environ, **LAYER_ENV, **env, NATIVE_FORCE='1')
    with DockerJob('layer build (' + Path(script_args[0]).name + ', not cached yet)'):
        r = subprocess.run(script_args, env=e, cwd=REPO, capture_output=True, text=True)
    if r.returncode:
        sys.exit(f'layer build failed: {" ".join(script_args)}\n{r.stdout[-2000:]}{r.stderr[-2000:]}')
    base = (CACHE / 'rootfs.base.cpio.gz').read_bytes()
    full = (CACHE / 'rootfs.cpio.gz').read_bytes()
    assert full.startswith(base), 'layer output does not start with the base'
    tmp = p.with_name(f'{p.name}.{INSTANCE}-{os.getpid()}.tmp')   # atomic: the other instance may read it
    tmp.write_bytes(full[len(base):])
    tmp.replace(p)
    (OUT / 'layers' / f'{k}.json').write_text(json.dumps(key_parts, indent=1, sort_keys=True))
    return p, time.time() - t0


def tree_sha(*paths):
    h = hashlib.sha256()
    for p in paths:
        p = REPO / p
        for f in sorted(p.rglob('*')) if p.is_dir() else [p]:
            if f.is_file() and '__pycache__' not in f.parts:
                h.update(str(f.relative_to(REPO)).encode() + sha(f).encode())
    return h.hexdigest()[:16]


def state_dir(pkg_sha):
    return OUT / 'states' / pkg_sha


def compose(profile, opts):
    """Writes the native rootfs.cpio.gz for a profile; returns (description, seconds, package sha or None)."""
    t0 = time.time()
    base = CACHE / 'rootfs.base.cpio.gz'
    base_sha = sha(base, 16)
    layers, desc, pkg_sha = [], [profile], None
    if opts.get('p3', 'none') != 'none':
        sys.exit('p3= is gone (24 Dec 2026: the phase-3 kit was removed with the tests outside the boot gate; git history keeps it)')
    if profile == 'installed':
        pkg = Path(opts.get('pkg', PKG_DEFAULT))
        pkg_sha = sha(pkg)
        st = state_dir(pkg_sha) / 'installed-state.tar'
        if not st.exists():
            sys.exit(f'no installed state for {pkg.name} ({pkg_sha[:12]}): run  emu-fast.py install {pkg}')
        ui = opts.get('ui', 'real')
        if ui not in ('real', 'off'):
            sys.exit(f'ui={ui}: only ui=real (GL extras) or ui=off (the screen add-on and its stand-in are gone)')
        env = {'UT_STATE': 'emu-fast-state.tar', 'UT_WCPUI': '0' if ui == 'off' else '1',
               'UT_RAMDISK': opts.get('ramdisk', '1')}
        tmp_state = CACHE / 'emu-fast-state.tar'
        shutil.copyfile(st, tmp_state)
        try:
            l, _ = docker_layer([str(REPO / 'tests/emulator/update-test/emu.sh'), 'layer', 'installed', '--native'], env,
                                {'kit': 'installed', 'state': sha(st, 16), 'env': env, 'base': base_sha,
                                 'src': tree_sha('tests/emulator/update-test', 'tests/emulator/native.sh',
                                                 'tests/emulator/phones-poc/gl_extras.c'),
                                 'vol': LAYER_ENV['RCD330_LAYER_VOL']})
        finally:
            tmp_state.unlink()
        layers.append(l)
        desc += [f'pkg={pkg_sha[:12]}', f'ui={ui}', f'ramdisk={env["UT_RAMDISK"]}']
        import tarfile
        with tarfile.open(st) as t:
            names = t.getnames()
            gone = t.extractfile('test/gone.list').read().decode() if 'test/gone.list' in names else ''
        # no start=second/first (there is no screen add-on start marker): every boot is a first start
        gone_over = []
    elif profile != 'plain':
        sys.exit(f'unknown profile {profile}')
    # the last layer: small files written here (no Docker)
    over = list(gone_over) if profile == 'installed' else []
    if opts.get('mode') == 'normal':
        over += [('pss2', 0o755, None), ('pss2/wcp', 0o755, None), ('pss2/wcp/mode', 0o644, b'normal\n')]
        desc.append('mode=normal')
    if opts.get('phones'):   # test phones for wcpd's list: "name1,name2" (made-up addresses)
        names = opts['phones'].split(',')
        lines = ''.join(f'02:00:00:00:00:{k + 10:02X}\t{len(names) - k}\t-\t{n}\n' for k, n in enumerate(names))
        over += [('pss2', 0o755, None), ('pss2/wcp', 0o755, None), ('pss2/wcp/phones', 0o644, lines.encode())]
    if opts.get('extra'):   # extra=<Mac folder>: its files go into the image at the same paths (test builds of ours)
        xd = Path(opts['extra']).expanduser()
        if not xd.is_dir():
            sys.exit(f'extra: {xd} is not a folder')
        xh = hashlib.sha256()
        for f in sorted(xd.rglob('*')):
            rel = f.relative_to(xd).as_posix()
            if f.is_dir():
                over.append((rel, 0o755, None))
            elif f.is_file():
                d = f.read_bytes()
                over.append((rel, 0o755 if os.access(f, os.X_OK) else 0o644, d))
                xh.update(rel.encode() + hashlib.sha256(d).digest())
        desc.append(f'extra={xh.hexdigest()[:12]}')
    if opts.get('cpfix', '0') == '1':
        # Emulator only: carplayd's start needs the variable _ naming it (CarPlaySystemInit: strstr(getenv("_"),
        # "carplayd")); the radio's shell sets it for every command, the emulator's does not, so the stock start's
        # carplayd dies and carplay_App never reaches CarPlayCreate (tests/emulator/README.md). The stock start
        # script as it is in the image, only with _ set on the carplayd line, as the radio's shell does.
        sc = cpio_file([base] + layers, 'opt/start_carplay.sh')
        if not sc or b'./carplayd &' not in sc:
            sys.exit('cpfix: no ./carplayd line in opt/start_carplay.sh')
        line = b'_=./carplayd ./carplayd &'
        if opts.get('cpdelay'):   # carplayd started N s late (as if starved at start), carplay_App on time
            line = b'( sleep %s; _=./carplayd ./carplayd ) &' % opts['cpdelay'].encode()
            desc.append(f'cpdelay={opts["cpdelay"]}')
        sc = sc.replace(b'./carplayd &', line, 1)
        if opts.get('cpwrap', '0') == '1':
            # the radio's CarPlay start in order as wcpbind cp makes it (src/plugin/wcpbind.c cps_build: the wait
            # line right before the carplay_App line). On the radio it is a bind mount; the emulator's initramfs refuses
            # bind mounts (EINVAL), so the image gets the same bytes directly.
            wl = b'/opt/wcp/plugin/wcpbind cpwait # WCPCPS-WAIT-1 (carplay_App only once carplayd listens)\n'
            k = sc.find(b'\n./carplay_App &')
            if k < 0 or sc.count(b'./carplay_App &') != 1:
                sys.exit('cpwrap: no single ./carplay_App & line in opt/start_carplay.sh')
            sc = sc[:k + 1] + wl + sc[k + 1:]
            desc.append('cpwrap')
        over.append(('opt/start_carplay.sh', 0o755, sc))
        desc.append('cpfix')
    if opts.get('prestart', '0') == '1':
        # EMULATOR ONLY (boot gate): the extra= seed's /opt/wcp-emu-prestart.sh runs in launch.sh right before our
        # start line (the one with "hmiprep go"). It stands in for a WCPFULL install with the native screen on (hmiprep
        # apply install) and for the states an earlier start would leave (a restore marker, a damaged undo copy, a cut
        # restore), since every emulator run is one cold boot.
        lc = cpio_file([base] + layers, 'opt/launch.sh')
        k = lc.find(b'/opt/wcpui/hmiprep go') if lc else -1
        if k < 0:
            sys.exit('prestart: no "hmiprep go" line in opt/launch.sh')
        s0 = lc.rfind(b'\n', 0, k) + 1
        lc = (lc[:s0] + b'[ -f /opt/wcp-emu-prestart.sh ] && /bin/sh /opt/wcp-emu-prestart.sh </dev/null >/tmp/wcp-emu-prestart.log 2>&1'
              b'   # EMULATOR ONLY (emu-fast.py prestart=1)\n' + lc[s0:])
        over.append(('opt/launch.sh', 0o755, lc))
        desc.append('prestart')
    seen, ov = set(), []
    for e in over:
        if e[0] not in seen:
            seen.add(e[0])
            ov.append(e)
    data = base.read_bytes() + b''.join(l.read_bytes() for l in layers) + (newc_gz(ov) if ov else b'')
    tmp = CACHE / 'rootfs.cpio.gz.tmp'
    tmp.write_bytes(data)
    tmp.replace(CACHE / 'rootfs.cpio.gz')
    return ' '.join(desc), time.time() - t0, pkg_sha


# ---------------------------------------------------------------- the step runner
class Runner:
    def __init__(self, suite, out, fresh=False, snapshots=True, keep=False, opts=None):
        self.suite, self.out, self.fresh, self.snapshots, self.keep = Path(suite), Path(out), fresh, snapshots, keep
        self.over = opts or {}
        self.results, self.shots, self.marks = [], [], {}
        self.log = Log()
        self.emu = None
        self.frames = None
        self.failed = False
        self.popts = {}
        self.hmiup_done = False   # the emulator's stand-in for hmi's GPU evidence written

    @staticmethod
    def publish_snapshot(tmp, final):
        """(instance >= 2) A complete snapshot under its real name: renamed into place when that name is free; an
        old one (--fresh) is moved aside first; when another run wrote that name meanwhile, ours is dropped."""
        old = None
        if final.exists() and (final / 'manifest.json').exists():
            old = final.with_name(f'{final.name}.i{INSTANCE}-old-{os.getpid()}')
            final.rename(old)
        try:
            tmp.rename(final)
        except OSError:
            say(f'snapshot {final.name}: written meanwhile by another run; ours dropped')
            shutil.rmtree(tmp, ignore_errors=True)
        if old:
            shutil.rmtree(old, ignore_errors=True)
        return final

    def hmiup_poke(self):
        """The add-on and run.sh wait for evidence that hmi started its graphics; on the radio that is the GPU
        line of /proc/interrupts, which the emulator lacks (galcore's probe fails). Stand-in: once hmi's first page
        shows on the console (VPageManager::ShowPage), /tmp/wcp-hmi-up is written in the radio. --opt hmiup=off: never
        (the add-on then stays inert, as in a stuck start)."""
        if self.hmiup_done or self.popts.get('hmiup') == 'off' or not self.emu:
            return
        if 'VPageManager::ShowPage' not in self.log.text():
            return
        try:
            if self.emu.guest.run('echo emu-showpage > /tmp/wcp-hmi-up', timeout=10)[0] == 0:
                self.hmiup_done = True
        except Exception:   # noqa: BLE001 (the shell may not answer yet: tried again at the next look)
            pass

    def wait_rx(self, rx, since, to):
        """Log.wait in 1 s slices, with the hmi stand-in looked at between them."""
        end = time.time() + to
        while True:
            self.hmiup_poke()
            m = self.log.wait(rx, since, min(1.0, max(0.0, end - time.time())))
            if m or time.time() >= end:
                return m

    def parse(self):
        steps = []
        for n, line in enumerate(self.suite.read_text().split('\n'), 1):
            s = line.strip()
            if not s or s.startswith('#'):
                continue
            steps.append((n, shlex.split(s, comments=True)))
        return steps

    def rec(self, n, words, status, secs, note=''):
        self.results.append({'line': n, 'step': ' '.join(words), 'status': status, 'secs': round(secs, 2), 'note': note})
        print(f'  {status:5} {secs:6.1f}s  {" ".join(words)[:90]}{("  -- " + note[:150]) if note else ""}', flush=True)
        if status == 'FAIL':
            self.failed = True

    def run(self):
        steps = self.parse()
        self.out.mkdir(parents=True, exist_ok=True)
        (self.out / 'shots').mkdir(exist_ok=True)
        hdr = {w[0]: w[1:] for _, w in steps if w[0] in ('profile', 'mem')}
        mem = int(hdr.get('mem', ['1536'])[0])
        prof = hdr.get('profile', ['plain'])
        opts = dict(a.split('=', 1) for a in prof[1:])
        opts.update(self.over)
        self.popts = opts
        prof = [prof[0]] + [f'{k}={v}' for k, v in opts.items()]
        t_all = time.time()
        say(f'suite {self.suite.name}: profile {" ".join(prof)}')
        desc, secs, pkg_sha = compose(prof[0], opts)
        self.rec(0, ['profile'] + prof, 'OK', secs, desc)
        if pkg_sha and opts.get('pkg') is None and sha(PKG_DEFAULT) != pkg_sha:
            sys.exit('package changed while composing')
        snap_i = next((i for i, (_, w) in enumerate(steps) if w[0] == 'snapshot'), None)
        snap_dir = None
        if snap_i is not None and self.snapshots:
            setup = ' '.join(prof) + '\n' + '\n'.join(' '.join(w) for _, w in steps[:snap_i + 1])
            key, parts = emu_key(mem, setup)
            name = steps[snap_i][1][1]
            snap_dir = OUT / 'snapshots' / f'{(pkg_sha or "stock")[:12]}-{key}-{name}'
        # stick=update: a clone of the stick this package's install used (kept with its installed state by "install",
        # the package on it); stick=<Mac file>: that image (give a copy: the radio may write to it).
        # (for the boot gate's update-menu.steps; not for suites with a snapshot step)
        stick, usb = opts.get('stick'), None
        if stick == 'update':
            ks = state_dir(pkg_sha) / 'update-stick.img' if pkg_sha else None
            if not ks or not ks.exists():
                sys.exit('stick=update: no stick kept with this package\'s install (installs before 24 Dec 2026 kept '
                         'none): run "emu-fast.py install --force" once')
            usb = CACHE / 'stick-run.img'   # (this instance's native cache: no spaces in the path QEMU gets)
            usb.unlink(missing_ok=True)
            subprocess.run(['cp', '-c', '-p', str(ks), str(usb)], check=True)
        elif stick:
            usb = Path(stick).expanduser()
        self.emu = Emu(mem=mem, tb_size=opts.get('tb'), usb=usb)
        i0 = 0
        try:
            if snap_dir and (snap_dir / 'manifest.json').exists() and not self.fresh:
                man = json.loads((snap_dir / 'manifest.json').read_text())
                self.log_start = self.log.size() if CONSOLE.exists() else 0
                secs = self.emu.restore(snap_dir)
                self.log.prefix = ((snap_dir / 'console.log').read_text(errors='replace') if (snap_dir / 'console.log').exists() else '') + '\n=== restored from a snapshot ===\n'
                self.log_start = 0
                up = self.emu.uptime()
                ok = man['uptime'] <= up < man['uptime'] + 30
                self.rec(steps[snap_i][0], ['restore', snap_dir.name], 'OK' if ok else 'FAIL', secs,
                         f'uptime saved {man["uptime"]:.1f} s, now {up:.1f} s')
                i0 = snap_i + 1
                if not ok:
                    raise RuntimeError('restored radio is not where it was saved')
            else:
                self.emu.start()
                self.rec(0, ['boot'], 'OK', time.time() - self.emu.t_start, f'mem {mem} MiB')
            self.log_start = 0
            self.anchor = len(self.log.prefix)
            for i in range(i0, len(steps)):
                n, w = steps[i]
                if w[0] in ('profile', 'mem'):
                    continue
                if w[0].startswith('?'):   # "?addon=off <step>": only when the profile option has that value
                    k, _, v = w[0][1:].partition('=')
                    cur = opts.get(k, EMU_FW if k == 'fw' else '')   # (?fw=: the update the emulator runs)
                    if cur != v:
                        self.rec(n, w, 'SKIP', 0, f'{k} is {opts.get(k, "on" if k == "addon" else cur)}')
                        continue
                    w = w[1:]
                if w[0] == 'snapshot':
                    if snap_dir:
                        final_dir = snap_dir
                        if INSTANCE != '1':   # shared folder: written under a temporary name, renamed when complete
                            snap_dir = snap_dir.with_name(f'{snap_dir.name}.i{INSTANCE}-tmp-{os.getpid()}')
                        up = self.emu.uptime()
                        t = self.emu.save(snap_dir)
                        man = {'name': w[1], 'package_sha': pkg_sha, 'key': key, 'inputs': parts, 'uptime': up,
                               'profile': desc, 'suite': str(self.suite.relative_to(REPO)) if self.suite.is_absolute()
                               and REPO in self.suite.parents else str(self.suite), 'taken': time.ctime(),
                               'setup_steps': setup}
                        (snap_dir / 'console.log').write_text(self.log.text())
                        (snap_dir / 'manifest.json').write_text(json.dumps(man, indent=1))
                        self.emu.cont()
                        self.rec(n, w, 'OK', t, f'saved at uptime {up:.1f} s ({sum(f.stat().st_size for f in snap_dir.iterdir()) >> 20} MiB)')
                        if snap_dir != final_dir:
                            snap_dir = self.publish_snapshot(snap_dir, final_dir)
                    continue
                t0 = time.time()
                if w[0] not in ('wait', 'expect', 'shot', 'frames'):
                    self.anchor = self.log.size()   # a wait matches only what came after the last action
                try:
                    self.hmiup_poke()
                    st, note = self.step(w)
                except Exception as e:   # noqa: BLE001
                    st, note = 'FAIL', f'{type(e).__name__}: {e}'
                self.rec(n, w, st, time.time() - t0, note)
                if st == 'FAIL' and w[0] == 'wait' and '--soft' not in w:
                    say('a wait failed: the rest of the suite is skipped')
                    break
        finally:
            if self.frames:
                self.frames_stop()
            if self.keep:
                say(f'emulator left running (--keep); stop:  printf "quit\\n" | nc -U {MON}')
            else:
                self.emu.stop()
            (self.out / 'console.log').write_text(self.log.text())
            self.report(time.time() - t_all, desc)
        return not self.failed

    # ---- steps
    def step(self, w):
        c, a = w[0], w[1:]
        e = self.emu
        if c == 'bg':   # bg <step ...>: that step in the background (e.g. a long drag while a key is pressed)
            t = threading.Thread(target=self.step, args=(a,), daemon=True)
            t.start()
            self.bg = getattr(self, 'bg', []) + [t]
            return 'OK', ''
        if c == 'bgwait':   # bgwait: until the background steps are done (at most 120 s each)
            for t in getattr(self, 'bg', []):
                t.join(120)
            self.bg = []
            return 'OK', ''
        if c == 'wait':
            kind = a[0]
            to = float(a[2]) if len(a) > 2 and a[2] != '--soft' else 60.0
            if kind == 'log':
                since = self.marks.get(a[4], 0) if len(a) > 4 and a[3] == 'since' else self.anchor
                m = self.wait_rx(a[1], since, to)
                return ('OK', m.group(0)[:160]) if m else ('FAIL', f'not seen in {to:.0f} s')
            if kind == 'page':
                m = self.wait_rx(rf'ShowPage {a[1]}(?!\d)', self.anchor, to)
                return ('OK', '') if m else ('FAIL', f'page {a[1]} not shown in {to:.0f} s')
            if kind == 'shell':
                return ('OK', '') if e.guest.wait(float(a[1]) if len(a) > 1 else 120) else ('FAIL', 'no answer')
            if kind == 'stable':   # wait stable <seconds unchanged> [timeout]
                need, end, last, since = float(a[1]), time.time() + to, None, time.time()
                while time.time() < end:
                    cur = e.screendump()[2]
                    if cur != last:
                        last, since = cur, time.time()
                    elif time.time() - since >= need:
                        return 'OK', ''
                    time.sleep(0.2)
                return 'WARN', 'screen kept changing (a clock or countdown?)'
            if kind == 'sh':   # wait sh "<cmd>" <timeout>: until the command exits 0
                end = time.time() + to
                while time.time() < end:
                    if e.guest.run(a[1], timeout=30)[0] == 0:
                        return 'OK', ''
                    time.sleep(1)
                return 'FAIL', 'never true'
            raise ValueError(f'wait {kind}?')
        if c == 'mark':
            self.marks[a[0]] = self.log.size()
            return 'OK', ''
        if c == 'tap':
            e.qmp.tap(int(a[0]), int(a[1]))
            return 'OK', ''
        if c == 'drag':   # drag x0 y0 x1 y1 [ms] [moves]
            e.qmp.drag(*(int(v) for v in a[:4]), ms=int(a[4]) if len(a) > 4 else 600, n=int(a[5]) if len(a) > 5 else 20)
            return 'OK', ''
        if c == 'key':
            vip_key(a[0], float(a[1]) if len(a) > 1 else 0.2)
            return 'OK', ''
        if c == 'sleep':
            time.sleep(float(a[0]))
            return 'OK', ''
        if c == 'shot':
            w_, h_, rgb = e.screendump()
            p = self.out / 'shots' / f'{a[0]}.png'
            write_png(p, w_, h_, rgb)
            self.shots.append((a[0], p))
            return 'OK', ''
        if c == 'sh':   # sh "<command>" [timeout]: run in the radio, output in the results
            rc, out = e.guest.run(a[0], timeout=float(a[1]) if len(a) > 1 else 60)
            txt = out.decode(errors='replace').strip()
            return ('OK' if rc == 0 else 'WARN'), f'rc {rc}: {txt[-300:]}'
        if c == 'fetch':   # fetch <text file in the radio> <name> [timeout]: into the results folder (files/<name>)
            rc, out = e.guest.run(f'cat {shlex.quote(a[0])}', timeout=float(a[2]) if len(a) > 2 else 120)
            p = self.out / 'files' / a[1]
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_bytes(out + (b'\n' if out and not out.endswith(b'\n') else b''))
            return ('OK' if rc == 0 else 'WARN'), f'{len(out)} bytes -> files/{a[1]}'
        if c == 'hmp':
            return 'OK', e.hmp.cmd(' '.join(a))[:300]
        if c == 'expect' and '--warn' in a:   # a failing check only noted (WARN), e.g. a known cosmetic point
            st, note = self.step([x for x in w if x != '--warn'])
            return ('WARN' if st == 'FAIL' else st), note
        if c == 'expect':
            kind = a[0]
            if kind == 'sh':   # expect sh "<cmd>" "<regex>"
                rc, out = e.guest.run(a[1], timeout=60)
                txt = out.decode(errors='replace')
                return ('PASS', txt.strip()[-200:]) if re.search(a[2], txt, re.M) else ('FAIL', txt.strip()[-300:])
            if kind in ('log', 'nolog'):   # expect log|nolog "<regex>" [since <mark>]  (default: since boot/restore)
                since, until = self.log_start, None
                if len(a) > 3 and a[2] == 'since':
                    since = self.marks[a[3]]
                if len(a) > 4 and a[2] == 'between':
                    since, until = self.marks[a[3]], self.marks[a[4]]
                m = re.search(a[1], self.log.text()[since:until], re.M)
                if kind == 'log':
                    return ('PASS', m.group(0)[:160]) if m else ('FAIL', 'not in the log')
                return ('FAIL', f'seen: {m.group(0)[:160]}') if m else ('PASS', '')
            if kind == 'shot-differs' or kind == 'shot-same':   # expect shot-same <a> <b>
                da = read_png(self.out / 'shots' / f'{a[1]}.png')[2]
                db = read_png(self.out / 'shots' / f'{a[2]}.png')[2]
                same = da == db
                rows = sum(1 for y in range(480) if da[y * 2400:(y + 1) * 2400] != db[y * 2400:(y + 1) * 2400])
                ok = same if kind == 'shot-same' else not same
                return ('PASS' if ok else 'FAIL'), f'{rows} rows differ'
            raise ValueError(f'expect {kind}?')
        if c == 'frames':   # frames start <name> [max seconds] | frames stop
            if a[0] == 'start':
                self.frames_start(a[1], float(a[2]) if len(a) > 2 else 120)
                return 'OK', ''
            n = self.frames_stop()
            return 'OK', n
        raise ValueError(f'unknown step {c}')

    def log_pos(self):
        return self.log.size()

    def frames_start(self, name, maxs):
        d = self.out / 'frames' / name
        d.mkdir(parents=True, exist_ok=True)
        stop = threading.Event()
        info = {'name': name, 'dir': d, 'stop': stop, 'n': 0, 'kept': 0, 'times': []}

        def loop():
            t0, last = time.time(), None
            while not stop.is_set() and time.time() - t0 < maxs:
                try:
                    w_, h_, rgb = self.emu.screendump()
                except Exception:   # noqa: BLE001
                    break
                info['n'] += 1
                ms = int((time.time() - t0) * 1000)
                if rgb != last:
                    rows = 480 if last is None else sum(1 for y in range(h_) if rgb[y * w_ * 3:(y + 1) * w_ * 3]
                                                        != last[y * w_ * 3:(y + 1) * w_ * 3])
                    write_png(d / f'{info["kept"]:04d}.png', w_, h_, rgb)
                    info['times'].append(f'{info["kept"]:04d} {ms} {rows}')
                    info['kept'] += 1
                    last = rgb
        th = threading.Thread(target=loop, daemon=True)
        info['thread'] = th
        self.frames = info
        th.start()

    def frames_stop(self):
        f = self.frames
        if not f:
            return 'no frame series running'
        f['stop'].set()
        f['thread'].join(30)
        (f['dir'] / 'times.txt').write_text('# frame ms-since-start rows-changed\n' + '\n'.join(f['times']) + '\n')
        self.frames = None
        for k in range(f['kept']):
            self.shots.append((f'{f["name"]}/{k:04d}', f['dir'] / f'{k:04d}.png'))
        return f'{f["n"]} screendumps, {f["kept"]} changed frames kept'

    def report(self, total, desc):
        res = self.results
        n_pass = sum(r['status'] == 'PASS' for r in res)
        n_fail = sum(r['status'] == 'FAIL' for r in res)
        md = [f'# {self.suite.name}  ({time.ctime()})', '',
              f'Profile: {desc}. Total {total:.1f} s. Checks: {n_pass} PASS, {n_fail} FAIL.', '',
              '| line | step | status | s | note |', '|---|---|---|---|---|']
        md += [f'| {r["line"]} | `{r["step"][:80]}` | {r["status"]} | {r["secs"]} | {r["note"].replace("|", "/")[:200]} |'
               for r in res]
        (self.out / 'results.md').write_text('\n'.join(md) + '\n')
        (self.out / 'results.json').write_text(json.dumps({'suite': str(self.suite), 'profile': desc, 'total_s': total,
                                                           'steps': res}, indent=1))
        single = [(n, p) for n, p in self.shots if '/' not in n]
        html = ['<!doctype html><meta charset="utf-8"><title>' + self.suite.name + '</title>',
                '<style>body{font:13px sans-serif;background:#222;color:#ddd}figure{display:inline-block;margin:6px}'
                'img{width:400px;border:1px solid #555}</style>', f'<h3>{self.suite.name}: {desc}</h3>']
        html += [f'<figure><img src="{p.relative_to(self.out)}"><figcaption>{n}</figcaption></figure>' for n, p in self.shots]
        (self.out / 'sheet.html').write_text('\n'.join(html))
        try:
            contact_sheet(single, self.out / 'sheet.png')
        except Exception as ex:   # noqa: BLE001
            print('contact sheet:', ex)
        say(f'{n_pass} PASS, {n_fail} FAIL, {total:.0f} s -> {self.out}/results.md')


# ---------------------------------------------------------------- install once per package
def check_install_log(d):
    """(boot gate a) the after-script's own lines in the install log (src/boot/full_after.sh): the radio's
    script first with status 0, the free-space check, our files installed; never "NOT installed"."""
    txt = (d / 'install-console.log').read_bytes().replace(b'\r', b'').decode(errors='replace')
    need = ["WCPFULL: the radio's after_app_update.sh ended with status 0", 'WCPFULL: free on the root file system',
            'WCPFULL: installed: /opt/wcp and the two launch.sh lines']
    miss = [n for n in need if n not in txt] + (['(a "NOT installed" line)'] if 'WCPFULL: NOT installed' in txt else [])
    if miss:
        sys.exit(f'install: the install log ({d}/install-console.log) lacks or has: ' + '; '.join(miss))
    say("install log: the radio's after-script ended with status 0, the free-space check ran, our files installed")


def check_native_install(d):
    """(s11) native on at the install, VW's /opt/hmi changed on flash, its SHA-256 = the patch's result line
    (TEST-HMI, printed by reboot-stub.sh)."""
    txt = (d / 'install-console.log').read_bytes().replace(b'\r', b'').decode(errors='replace')
    miss = []
    if "WCPFULL: native screen ON: VW's /opt/hmi is CHANGED on flash" not in txt:
        miss.append('no "native screen ON: VW\'s /opt/hmi is CHANGED on flash" line')
    if not re.search(r'^TEST-CHG \+ [0-9a-f]{32} opt/hmi$', txt, re.M):
        miss.append('no TEST-CHG + line for opt/hmi')
    m = re.search(r'^TEST-HMI sha256 ([0-9a-f]{64}) patch (.*)$', txt, re.M)
    if not m:
        miss.append('no TEST-HMI line with a SHA-256 (no hmi.patch installed, or no sha256sum)')
    elif m.group(1) not in re.findall(r'\b(?:opt)?result ([0-9a-f]{64})\b', m.group(2)):
        miss.append(f'/opt/hmi sha256 {m.group(1)[:16]} is not the patch\'s result ({m.group(2).strip()[:160]})')
    if miss:
        sys.exit(f'install: native check ({d}/install-console.log): ' + '; '.join(miss))
    say("native check: VW's /opt/hmi changed on flash, its SHA-256 is the patch's result line")


def install(pkg, force=False, console_only=None, expect_native=False, release_docker=lambda: None):
    """console_only=<folder>: the install console and its checks only, kept in that folder; nothing written under
    states/ (s11 runs beside the main install). release_docker: called once no Docker call is left."""
    pkg = Path(pkg)
    ps = sha(pkg)
    d = Path(console_only) if console_only else state_dir(ps)
    if console_only:
        force = True
    if (d / 'installed-state.tar').exists() and not force:
        say(f'already installed once: {d}/installed-state.tar')
        check_install_log(d)
        if expect_native:
            check_native_install(d)
        return
    vol = LAYER_ENV['RCD330_LAYER_VOL']
    host = os.environ.get('RCD330_EMU_PKG_HOST') == '1'   # the package from this Mac file, not from the volume
    if host:
        say(f'package from the Mac file {pkg} ({ps[:12]}), RCD330_EMU_PKG_HOST=1')
    else:
        with DockerJob('install: package check'):
            r = subprocess.run(['docker', 'run', '--rm', '-v', f'{vol}:/b:ro', 'alpine:3', 'sha256sum', f'/b/packages/{pkg.name}'],
                               capture_output=True, text=True)
        if not r.stdout.startswith(ps):
            sys.exit(f'the build volume {vol} holds another {pkg.name} ({r.stdout[:12] or r.stderr.strip()}), not {ps[:12]}')
    # RCD330_EMU_SEED=<state.tar>: install over that starting state instead of the stock seed (e.g. the stock seed
    # plus /pss2/wcpui/nativeui-off with patch=<this package's hmi.patch sha256>, so the kept state has VW's hmi: a changed
    # /opt/hmi is rebuilt by make_state.py, but its hmi.rec then does not match it in the next boot)
    seed = Path(os.environ['RCD330_EMU_SEED']) if os.environ.get('RCD330_EMU_SEED') else CACHE / 'seed-state.tar'
    if not seed.is_file():
        sys.exit(f'install: no starting state {seed}: give one with RCD330_EMU_SEED=<state.tar>')
    if seed != CACHE / 'seed-state.tar':
        say(f'starting state {seed} ({sha(seed, 12)}), RCD330_EMU_SEED')
    e = dict(os.environ, **LAYER_ENV, UT_OPTFS='33', NATIVE_FORCE='1')   # (see docker_layer)
    d.mkdir(parents=True, exist_ok=True)
    t_layer = t_inst = None
    if force or not re.search(rb'^TEST END', (d / 'install-console.log').read_bytes() if (d / 'install-console.log').exists()
                              else b'', re.M):
        shutil.copyfile(seed, CACHE / 'update-state.tar')
        t0 = time.time()
        if host:   # emu.sh's own Docker step, with the package from the native cache (a clone of the Mac file)
            hp = CACHE / 'emu-fast-pkg'
            # on the stick under the release name: wcp-rescue's update_info.ini (rescue.steps) names that file
            sn = pkg.name if pkg.name.startswith('std_plus_pss-') else PKG_DEFAULT.name
            shutil.rmtree(hp, ignore_errors=True)
            hp.mkdir()
            try:
                subprocess.run(['cp', '-c', '-p', str(pkg), str(hp / sn)], check=True)
                if sha(hp / sn) != ps:
                    sys.exit(f'{pkg} changed while copying')
                with DockerJob('install: update layer'):
                    r = subprocess.run(['bash', '-c', 'set -euo pipefail; ROOT=$1; shift; . "$ROOT/tests/emulator/native.sh"; '
                                        'native_in_docker "$@"', 'emu-fast', str(REPO), 'tests/emulator/update-test/emu.sh',
                                        'layer', 'flash', f'/native-cache/emu-fast-pkg/{sn}', '/native-cache/update-state.tar'],
                                       env=e, cwd=REPO, capture_output=True, text=True)
            finally:
                shutil.rmtree(hp, ignore_errors=True)
        else:
            with DockerJob('install: update layer'):
                r = subprocess.run([str(REPO / 'tests/emulator/update-test/emu.sh'), 'layer', 'flash', pkg.name, '--state',
                                    '--native'], env=e, cwd=REPO, capture_output=True, text=True)
        if r.returncode:
            sys.exit(f'layer flash failed:\n{r.stdout[-2000:]}{r.stderr[-2000:]}')
        t_layer = time.time() - t0
        say(f'update layer + stick built in {t_layer:.0f} s')
        if host:   # no Docker call after this one (the volume's package is not read again)
            release_docker()
        emu = Emu(mem=1536, usb=CACHE / 'update-stick.img')
        log = Log()
        emu.start()
        m = log.wait(r'^TEST END', 0, 900)
        t_inst = time.time() - emu.t_start
        emu.stop()
        if not m:
            sys.exit('no TEST END within 15 min (console: ' + str(CONSOLE) + ')')
        # the stick this install used, kept with the state for update-menu.steps (stick=update): the
        # guard puts the native cache's copy back at the end of the command
        if not console_only:
            subprocess.run(['cp', '-c', '-p', str(CACHE / 'update-stick.img'), str(d / 'update-stick.img')], check=True)
        say(f"installed by the radio's updater in {t_inst:.0f} s (QEMU start to TEST END)")
        shutil.copyfile(CONSOLE, d / 'install-console.log')
    if console_only:
        (d / 'manifest.json').write_text(json.dumps({'package': pkg.name, 'sha256': ps, 'seed': str(seed),
                                                     'seed_sha256': sha(seed), 'installed': time.ctime(),
                                                     'console_only': True, 'layer_s': t_layer and round(t_layer),
                                                     'install_s': t_inst and round(t_inst)}, indent=1))
    check_install_log(d)
    if expect_native:
        check_native_install(d)
    if console_only:
        say(f'console only: {d}/install-console.log (no installed state kept)')
        return
    shutil.copyfile(seed, CACHE / 'update-state.tar')
    shutil.copyfile(seed, CACHE / 'update-state.before.tar')
    tl = Path(tempfile.mkdtemp(prefix='rcd330-emufast-')) / 'install-console.log'   # (emu.sh state: no spaces)
    shutil.copyfile(d / 'install-console.log', tl)
    if host:   # emu.sh state's Mac side (make_state.py), with this package file instead of build/packages/<name>
        shutil.copyfile(CACHE / 'update-state.tar', CACHE / 'update-state.before.tar')
        with open(tl) as fi:
            r = subprocess.run(['python3', '-I', str(REPO / 'tests/emulator/update-test/make_state.py'), str(pkg),
                                str(CACHE / 'update-state.tar'), str(CACHE / 'update-state.before.tar')],
                               stdin=fi, env=e, cwd=REPO, capture_output=True, text=True)
    else:
        r = subprocess.run([str(REPO / 'tests/emulator/update-test/emu.sh'), 'state', pkg.name, str(tl),
                            '--state', '--native'], env=e, cwd=REPO, capture_output=True, text=True)
    shutil.rmtree(tl.parent, ignore_errors=True)
    if r.returncode:
        sys.exit(f'state failed:\n{r.stdout[-2000:]}{r.stderr[-2000:]}')
    shutil.copyfile(CACHE / 'update-state.tar', d / 'installed-state.tar')
    txt = (d / 'install-console.log').read_bytes().replace(b'\r', b'').decode(errors='replace')
    chg = re.findall(r'^TEST-CHG ([+-]) ([0-9a-f]{32}) (\S+)$', txt, re.M)
    (d / 'installed-files.md5').write_text(''.join(f'{s} {h} {p}\n' for s, h, p in chg))
    (d / 'manifest.json').write_text(json.dumps({'package': pkg.name, 'sha256': ps, 'installed': time.ctime(),
                                                 'layer_s': t_layer and round(t_layer), 'install_s': t_inst and round(t_inst),
                                                 'changed_files': len(chg), 'state_sha256': sha(d / 'installed-state.tar')},
                                                indent=1))
    say(f'kept: {d}/installed-state.tar ({len(chg)} changed files in the install report)')


def verify_install(pkg):
    """Boot the kept state and compare each file the real install changed (md5 in the radio) with the install report."""
    ps = sha(Path(pkg))
    d = state_dir(ps)
    chg = [l.split() for l in (d / 'installed-files.md5').read_text().split('\n') if l]
    desc, _, _ = compose('installed', {'pkg': str(pkg), 'ui': 'off', 'ramdisk': '0'})
    emu = Emu(mem=1536)
    emu.start()
    try:
        if not emu.guest.wait(120):
            sys.exit('no shell')
        # a normal start rewrites some files (launch.sh lines stay); compare right after the shell answers
        want = {p: h for s, h, p in chg if s == '+'}
        gone = [p for s, h, p in chg if s == '-' and p not in want]
        files = ' '.join('/' + p for p in want)
        rc, out = emu.guest.run(f'/opt/dbg/busybox md5sum {files} 2>&1; for f in {" ".join("/" + p for p in gone)}; do '
                                f'[ -e $f ] && echo "STILL $f"; done; true', timeout=120)
        got = dict((l.split()[1].lstrip('/'), l.split()[0]) for l in out.decode().split('\n') if re.match(r'^[0-9a-f]{32} ', l))
        bad = [p for p in want if got.get(p) != want[p]]
        still = re.findall(r'^STILL (\S+)', out.decode(), re.M)
    finally:
        emu.stop()
    rep = (f'verify-install {Path(pkg).name} {ps[:12]}: {len(want) - len(bad)}/{len(want)} files equal to the real install'
           f'{"; differ: " + ", ".join(bad) if bad else ""}; files the install removed that exist again after the start '
           f'(made again during the start; rcS copies /pss1/stdplus.ini from /opt): {len(still)} {" ".join(still)}')
    (d / 'verify.txt').write_text(rep + '\n')
    say(rep)
    return not bad


def compare(ra, rb, name, start_rx=None):
    """Two runs' frame series (same suite, e.g. add-on on and off): every distinct frame of run A is matched against
    all frames of run B (identical, or how many pixel rows differ from the closest one). Writes
    <runA>/compare-<name>.md and .html (side by side)."""
    def load(r):
        d = Path(r) / 'frames' / name
        t = [l.split() for l in (d / 'times.txt').read_text().split('\n')[1:] if l]
        return d, t, [read_png(d / f'{f}.png')[2] for f, _, _ in t]
    da, ta, fa = load(ra)
    db, tb, fb = load(rb)

    def rows(x, y):
        return sum(1 for k in range(480) if x[k * 2400:(k + 1) * 2400] != y[k * 2400:(k + 1) * 2400])
    md = [f'# frames "{name}": {Path(ra).name} vs {Path(rb).name}', '',
          '| A frame | ms | same as a B frame? | rows differing from the closest B frame |', '|---|---|---|---|']
    same_n = 0
    for (f, ms, _), x in zip(ta, fa):
        eq = [tb[k][0] for k, y in enumerate(fb) if y == x]
        if eq:
            same_n += 1
            md.append(f'| {f} | {ms} | yes ({eq[0]}) | 0 |')
        else:
            best = min(((rows(x, y), tb[k][0]) for k, y in enumerate(fb)), default=(480, '-'))
            md.append(f'| {f} | {ms} | no | {best[0]} (B {best[1]}) |')
    md.insert(2, f'{same_n} of {len(fa)} distinct frames of A also appear in B; B has {len(fb)} distinct frames.')
    md.insert(3, '')
    out = Path(ra) / f'compare-{name}.md'
    out.write_text('\n'.join(md) + '\n')
    html = ['<!doctype html><meta charset="utf-8"><style>body{font:12px sans-serif;background:#222;color:#ddd}'
            'td{vertical-align:top}img{width:320px}</style><table><tr>']
    for r, d, t in ((ra, da, ta), (rb, db, tb)):
        html.append(f'<td><b>{Path(r).name}</b><br>' + ''.join(
            f'<div>{f} at {ms} ms ({rc} rows)<br><img src="{os.path.relpath(d / (f + ".png"), out.parent)}"></div>'
            for f, ms, rc in t) + '</td>')
    html.append('</tr></table>')
    out.with_suffix('.html').write_text('\n'.join(html))
    print('\n'.join(md))
    say(f'{out}')


def main(a):
    # Ctrl-C stops the run cleanly, also when started in the background by a script (SIGINT ignored there)
    signal.signal(signal.SIGINT, signal.default_int_handler)
    if not a or a[0] in ('-h', '--help'):
        sys.exit(__doc__)
    if a[0] == 'snap':
        sd = OUT / 'snapshots'
        if a[1:] == ['list']:
            for d in sorted(sd.glob('*')) if sd.exists() else []:
                m = json.loads((d / 'manifest.json').read_text()) if (d / 'manifest.json').exists() else {}
                size = sum(f.stat().st_size for f in d.iterdir()) >> 20
                print(f'{d.name}  {size} MiB  uptime {m.get("uptime", 0):.0f} s  {m.get("profile", "")}  {m.get("taken", "")}')
        elif a[1:] == ['clean']:
            if INSTANCE != '1':
                sys.exit('snap clean: the snapshots are shared by all instances; only on instance 1 (with nothing running)')
            shutil.rmtree(sd, ignore_errors=True)
            print('snapshots removed')
        return 0
    if a[0] == 'reclone':   # (instance >= 2) its native dir cloned again from instance 1's
        if INSTANCE == '1':
            sys.exit('reclone: only with RCD330_EMU_INSTANCE >= 2')
        if LOCK.exists():
            sys.exit(f'{LOCK} is held')
        LOCK.mkdir()
        try:
            (LOCK / 'owner').write_text(f'emu-fast.py reclone pid {os.getpid()} {time.ctime()}\n')
            if qemu_pids():
                sys.exit('a QEMU of this instance runs')
            clone_native(fresh=True)
        finally:
            shutil.rmtree(LOCK, ignore_errors=True)
        return 0
    if a[0] == 'compare':
        fr = a[a.index('--from') + 1] if '--from' in a else None
        compare(a[1], a[2], a[3], fr)
        return 0
    release_docker = lambda: None   # noqa: E731
    if a[0] == 'install':   # lock order: Docker first, then the emulator lock (every instance)
        release_docker = docker_lock_first('install')
    done = []

    def release_once():
        if not done:
            done.append(1)
            release_docker()
    try:
        return session_cmd(a, release_once)
    finally:
        release_once()


def session_cmd(a, release_docker=lambda: None):
    with Session(keep_lock='--keep' in a):
        if a[0] == 'install':
            if '--console-only' in a and '--out' not in a:
                sys.exit('install --console-only needs --out <folder>')
            install(a[1] if len(a) > 1 and not a[1].startswith('-') else PKG_DEFAULT, '--force' in a,
                    console_only=a[a.index('--out') + 1] if '--console-only' in a else None,
                    expect_native='--expect-native' in a, release_docker=release_docker)
            return 0
        if a[0] == 'verify-install':
            return 0 if verify_install(a[1] if len(a) > 1 else PKG_DEFAULT) else 1
        if a[0] == 'run':
            suite = Path(a[1]).resolve()
            out = Path(a[a.index('--out') + 1]) if '--out' in a else OUT / 'runs' / f'{suite.stem}{RUN_TAG}-{time.strftime("%Y%m%d-%H%M%S")}'
            ov = dict(a[k + 1].split('=', 1) for k in range(len(a) - 1) if a[k] == '--opt')
            if ov and '--out' not in a:
                # a path value (extra=build/emu-fast/seeds/bp) names the run by its
                # last part: with_name refuses a "/" in a name
                out = out.with_name(out.name.replace(suite.stem, suite.stem + '-' + '-'.join(
                    f'{k}{Path(v).name if "/" in v else v}' for k, v in ov.items()), 1))
            r = Runner(suite, out, fresh='--fresh' in a, snapshots='--no-snapshot' not in a, keep='--keep' in a, opts=ov)
            return 0 if r.run() else 1
    sys.exit(__doc__)


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
