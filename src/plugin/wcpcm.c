/*
 * wcpcm.so: the dongle filter for the radio's connect_mgr (bound starts: a test boot, every start in normal mode).
 * Run on the real radio: the car logs show it loaded into connect_mgr and the dongle hidden from it.
 * See docs/dongles.md "The dongle as an Android phone" and src/plugin/wcpbind.c ("cm").
 *
 * Why: connect_mgr treats every USB device that is not an Apple one and not a plain storage device as a possible
 * Android / MirrorLink phone. The Wi-Fi + Bluetooth dongle is such a device: the radio showed it as a phone tile
 * ("802.11ac NIC", Android Auto + MirrorLink), sent it Android accessory requests and could, from the Android Auto
 * path, ask for a USB power reset of the port.
 *
 * How: connect_mgr reads <device>/device/idVendor through fopen() first, for every device it looks at (the scan
 * at its start and every "add" hotplug event); when that open fails it drops the device silently. This library,
 * preloaded into connect_mgr only (wcpbind cm puts a small start script in front of it), makes exactly that open
 * fail for the vendor:product pairs our 8821cu driver lists, and for nothing else. Every other fopen() is the
 * C library's, unchanged. Cable iPhones, Android phones and USB sticks never match.
 *
 * Second guard: every USB access connect_mgr makes to a device (Android accessory and MirrorLink requests, its
 * libusb port reset for the screen's request 130:7, the iPhone role-switch request for 130:8) opens the device with
 * libusb_open_device_with_vid_pid() (its only two open calls). For our IDs that open returns "no device" here, so
 * connect_mgr can never send the dongle a request even if it learned of it some other way.
 *
 * Third job: connect_mgr's answers to the HMI's name and serial requests (VMF 201:3, 201:4) during wcpd's
 * wireless start. Seen in car logs: with no such device on USB any more, connect_mgr still answered with the name and
 * serial of a device it had seen earlier in that start (a USB stick's serial, the name "iPhone"); the HMI looked that
 * serial up in its phone list, did not find it and began to open its "New device detected" page, until wcpd's own
 * serial came 0.3 s later (the page half drawn, then gone). Without such an earlier device connect_mgr answers
 * with an empty name and serial, and nothing shows. So, ONLY while a running wcpd's wireless flag is there
 * (WCP_TMP/wireless-session with a live pid) and nothing on USB could be a phone (no Apple device, no usb0 link, every
 * USB device a hub, our dongle or plain USB storage), these two answers go out empty. A cable iPhone
 * or any other device, no flag, or anything unreadable: the answer goes out unchanged (stock). connect_mgr sends
 * through libvmf_client's nw_vmf_send_basic (packet as src/wcp-vmf/wcp-vmf.c: [0] 2, [0x14] group, [0x15] id, u16 LE
 * length at 0x18, payload from 0x1a); this library's copy of that function is the only way in.
 *
 * Fail-safe: inert (pure hand-through) unless the running program is the copy wcpbind cm made
 * (/proc/self/exe = CM_EXE); takes itself out of LD_PRELOAD at load, so what connect_mgr starts (sh, adb) runs
 * without it; any read problem = not hidden (stock behaviour). Log: a few lines in /tmp/wcp/wcpbind.log (RAM,
 * copied to the card as wcp-bind.txt during the test), at most LOG_MAX bytes.
 */
#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include <dirent.h>
#include <dlfcn.h>
#include <errno.h>
#include <signal.h>
#include <fcntl.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#ifndef WCP_TMP
#define WCP_TMP "/tmp/wcp"
#endif
#ifndef WCP_SYS
#define WCP_SYS "/sys"
#endif
#ifndef CM_EXE
#define CM_EXE WCP_TMP "/stock/connect_mgr"
#endif
#define SELF "/opt/wcp/plugin/wcpcm.so"
#define LOG WCP_TMP "/wcpbind.log"
#define LOG_MAX (1024 * 1024)
#define SUFFIX "/device/idVendor"
#define MARK "WCPCM-FILTER-1"

/* The exact vendor:product pairs of our 8821cu driver (kernel/patches, its USB ID table). src/plugin/build.sh checks
 * this list against the aliases of the 8821cu.ko that goes into the package. */
static const unsigned short ids[][2] = {
    {0x0bda, 0x8811}, {0x0bda, 0xb820}, {0x0bda, 0xb82b}, {0x0bda, 0xc811}, {0x0bda, 0xc820},
    {0x0bda, 0xc821}, {0x0bda, 0xc82a}, {0x0bda, 0xc82b}, {0x2001, 0x331d},
};
__attribute__((used)) static const char mark[] = MARK " " CM_EXE;

static int ours(long v, long p);
static int active; /* 1 only inside the copy of connect_mgr that wcpbind cm made */
static FILE *(*real_fopen)(const char *, const char *);

static void say(const char *fmt, ...)
{
    char line[300], out[400], up[32] = "?";
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(line, sizeof line, fmt, ap);
    va_end(ap);
    int fd = open("/proc/uptime", O_RDONLY);
    if (fd >= 0) {
        int n = read(fd, up, sizeof up - 1);
        up[n > 0 ? n : 0] = 0;
        char *sp = strchr(up, ' ');
        if (sp)
            *sp = 0;
        close(fd);
    }
    int n = snprintf(out, sizeof out, "%s [%d] wcpcm: %s\n", up, (int)getpid(), line);
    if (n > (int)sizeof out - 1)
        n = sizeof out - 1;
    fd = open(LOG, O_WRONLY | O_APPEND | O_CREAT, 0644);
    if (fd < 0)
        return;
    off_t size = lseek(fd, 0, SEEK_END);
    if (size >= 0 && size + n < LOG_MAX && write(fd, out, n) == n)
        fsync(fd);
    close(fd);
}

/* LD_PRELOAD without our own entry (the rest kept as it was; unset if nothing is left) */
static void drop_self(void)
{
    const char *v = getenv("LD_PRELOAD");
    if (!v)
        return;
    char rest[512];
    size_t o = 0;
    const char *p = v;
    while (*p) {
        while (*p == ' ' || *p == ':')
            p++;
        const char *e = p;
        while (*e && *e != ' ' && *e != ':')
            e++;
        size_t len = (size_t)(e - p);
        if (len && !(len == strlen(SELF) && !strncmp(p, SELF, len))) {
            if (o + len + 2 > sizeof rest)
                return; /* too long to rewrite: leave it (we stay inert in children anyway) */
            if (o)
                rest[o++] = ' ';
            memcpy(rest + o, p, len);
            o += len;
        }
        p = e;
    }
    rest[o] = 0;
    if (o)
        setenv("LD_PRELOAD", rest, 1);
    else
        unsetenv("LD_PRELOAD");
}

__attribute__((constructor)) static void init(void)
{
    char exe[256];
    ssize_t n = readlink("/proc/self/exe", exe, sizeof exe - 1);
    exe[n > 0 ? n : 0] = 0;
    real_fopen = (FILE * (*)(const char *, const char *)) dlsym(RTLD_NEXT, "fopen");
    if (n > 0 && !strcmp(exe, CM_EXE) && real_fopen) {
        drop_self();
        active = 1;
        say("on in connect_mgr (pid %d): devices %04x:%04x and %d more are hidden from it", (int)getpid(), ids[0][0],
            ids[0][1], (int)(sizeof ids / sizeof ids[0]) - 1);
    }
}

/* the hex number in a small sysfs file, or -1 */
static long hexfile(const char *path)
{
    char b[16];
    int fd = open(path, O_RDONLY);
    if (fd < 0)
        return -1;
    int n = read(fd, b, sizeof b - 1);
    close(fd);
    if (n <= 0)
        return -1;
    b[n] = 0;
    long v = 0; /* exactly 4 hex digits, then a newline or the end (no strtol: C23 header redirect) */
    for (int i = 0; i < 4; i++) {
        char c = b[i];
        int d = c >= '0' && c <= '9' ? c - '0' : c >= 'a' && c <= 'f' ? c - 'a' + 10 : c >= 'A' && c <= 'F' ? c - 'A' + 10 : -1;
        if (d < 0)
            return -1;
        v = v * 16 + d;
    }
    if (b[4] && b[4] != '\n')
        return -1;
    return v;
}

static int hide(const char *path)
{
    size_t len = strlen(path), sl = strlen(SUFFIX);
    if (len <= sl || len > 400 || strcmp(path + len - sl, SUFFIX))
        return 0;
    char pp[420];
    memcpy(pp, path, len - sl);
    strcpy(pp + len - sl, "/device/idProduct");
    long v = hexfile(path), p = hexfile(pp);
    if (v < 0 || p < 0)
        return 0;
    if (ours(v, p)) {
        say("hidden from connect_mgr: %04lx:%04lx (%.*s)", v, p, (int)(len - sl), path);
        return 1;
    }
    say("passed to connect_mgr: %04lx:%04lx", v, p);
    return 0;
}

static int ours(long v, long p)
{
    for (unsigned i = 0; i < sizeof ids / sizeof ids[0]; i++)
        if (ids[i][0] == v && ids[i][1] == p)
            return 1;
    return 0;
}

/* libusb_device_handle *libusb_open_device_with_vid_pid(libusb_context *, uint16_t, uint16_t) (libusb-1.0.so.0,
 * loaded by connect_mgr itself; not linked here) */
__attribute__((visibility("default"))) void *libusb_open_device_with_vid_pid(void *ctx, unsigned short v, unsigned short p)
{
    static void *(*real)(void *, unsigned short, unsigned short);
    if (active && ours(v, p)) {
        say("refused connect_mgr's USB open of %04x:%04x (no requests to the dongle)", v, p);
        return 0;
    }
    if (!real)
        real = (void *(*)(void *, unsigned short, unsigned short))dlsym(RTLD_NEXT, "libusb_open_device_with_vid_pid");
    return real ? real(ctx, v, p) : 0;
}

__attribute__((visibility("default"))) FILE *fopen(const char *path, const char *mode)
{
    if (!real_fopen) { /* called before our constructor (another library's): find the C library's now */
        real_fopen = (FILE * (*)(const char *, const char *)) dlsym(RTLD_NEXT, "fopen");
        if (!real_fopen) {
            errno = ENOSYS;
            return 0;
        }
    }
    if (active && path && hide(path)) {
        errno = ENOENT;
        return 0;
    }
    return real_fopen(path, mode);
}

/* ---- connect_mgr's name and serial answers during wcpd's wireless start (see the top) ---- */
static int small(const char *path, char *b, int size)
{
    int fd = open(path, O_RDONLY);
    if (fd < 0)
        return -1;
    int n = read(fd, b, size - 1);
    close(fd);
    if (n < 0)
        return -1;
    b[n] = 0;
    return n;
}

/* wcpd's flag (pid=<n> line) and that pid alive */
static int flag_live(void)
{
    char b[256];
    if (small(WCP_TMP "/wireless-session", b, sizeof b) <= 0)
        return 0;
    char *q = strstr(b, "pid=");
    if (!q || (q != b && q[-1] != '\n'))
        return 0;
    long pid = 0;
    for (q += 4; *q >= '0' && *q <= '9' && pid < 100000000; q++)
        pid = pid * 10 + (*q - '0');
    return pid > 1 && (kill((pid_t)pid, 0) == 0 || errno == EPERM);
}

/* usb0 (wired CarPlay's network) with a link, as src/plugin/wcpdev.c: absent or unknown/down/lowerlayerdown/notpresent =
 * no link; unreadable = link (the safe side) */
static int usb0_link(void)
{
    char st[24];
    if (access(WCP_SYS "/class/net/usb0", F_OK) != 0)
        return 0;
    if (small(WCP_SYS "/class/net/usb0/operstate", st, sizeof st) <= 0)
        return 1;
    st[strcspn(st, "\n")] = 0;
    return !(!strcmp(st, "unknown") || !strcmp(st, "down") || !strcmp(st, "lowerlayerdown") || !strcmp(st, "notpresent"));
}

/* 0 = nothing on USB could be a phone (only hubs, our dongle, plain USB storage), else 1 with what in why */
static int maybe_phone(char *why, int wsize)
{
    DIR *d = opendir(WCP_SYS "/bus/usb/devices");
    if (!d) {
        snprintf(why, wsize, "USB devices unreadable");
        return 1;
    }
    struct dirent *de;
    int r = 0;
    while (!r && (de = readdir(d))) {
        const char *n = de->d_name;
        if (n[0] == '.' || strlen(n) > 64 || strchr(n, ':'))
            continue; /* interfaces (1-1:1.0) are looked at through their device */
        char p[340], c[8];
        snprintf(p, sizeof p, WCP_SYS "/bus/usb/devices/%s/idVendor", n);
        if (access(p, F_OK) != 0)
            continue;
        long v = hexfile(p);
        snprintf(p, sizeof p, WCP_SYS "/bus/usb/devices/%s/idProduct", n);
        long pr = hexfile(p);
        if (v < 0 || pr < 0) {
            snprintf(why, wsize, "USB device %s unreadable", n);
            r = 1;
        } else if (v == 0x05ac) {
            snprintf(why, wsize, "Apple USB device %04lx:%04lx", v, pr);
            r = 1;
        } else if (ours(v, pr))
            continue;
        else {
            snprintf(p, sizeof p, WCP_SYS "/bus/usb/devices/%s/bDeviceClass", n);
            if (small(p, c, sizeof c) >= 2 && !strncmp(c, "09", 2))
                continue; /* a hub */
            snprintf(p, sizeof p, WCP_SYS "/bus/usb/devices/%s/%s:1.0/bInterfaceClass", n, n);
            if (small(p, c, sizeof c) >= 2 && !strncmp(c, "08", 2))
                continue; /* USB storage (a stick, a card reader) */
            snprintf(why, wsize, "USB device %04lx:%04lx (not storage)", v, pr);
            r = 1;
        }
    }
    closedir(d);
    return r;
}

#define VMF_HDR 0x1a
#define VMF_BLANK_MAX 64 /* the two answers carry 20 (name) and 50 (serial) bytes */
/* int nw_vmf_send_basic(char handle, const void *packet) (libvmf_client.so, connect_mgr's own; not linked here) */
__attribute__((visibility("default"))) int nw_vmf_send_basic(char h, const void *pkt)
{
    static int (*real)(char, const void *);
    if (!real)
        real = (int (*)(char, const void *))dlsym(RTLD_NEXT, "nw_vmf_send_basic");
    if (!real)
        return -1;
    const unsigned char *k = pkt;
    if (!active || !k || k[0] != 2 || k[0x14] != 201 || (k[0x15] != 3 && k[0x15] != 4))
        return real(h, pkt);
    unsigned len = k[0x18] | (unsigned)k[0x19] << 8;
    char why[96] = "";
    int empty = 1;
    for (unsigned i = 0; i < len && i < VMF_BLANK_MAX; i++)
        if (k[VMF_HDR + i])
            empty = 0;
    if (empty || len > VMF_BLANK_MAX)
        return real(h, pkt); /* nothing to take out (or not the size these answers have) */
    if (!flag_live())
        return real(h, pkt); /* no wireless start: stock, not logged (cable devices) */
    if (usb0_link())
        snprintf(why, sizeof why, "usb0 has a link (cable CarPlay)");
    if (why[0] || maybe_phone(why, sizeof why)) {
        say("connect_mgr's %s answer during a wireless start sent unchanged: %s", k[0x15] == 4 ? "serial" : "name", why);
        return real(h, pkt);
    }
    /* a copy with the same header and length, and an empty (all zero) text, as connect_mgr sends without a device */
    unsigned char b[0x2a0];
    memset(b, 0, sizeof b);
    memcpy(b, k, VMF_HDR);
    say("connect_mgr's %s answer during a wireless start sent empty (an earlier device's, nothing on USB is a phone)",
        k[0x15] == 4 ? "serial" : "name");
    return real(h, b);
}
