/*
 * Dual-mode CarPlay device plug-in for the RCD 330 "Noname" 187B (analysed on its CarPlay 210.81).
 * See docs/dual-mode-plugin.md. NOT RUN ON THE REAL RADIO YET.
 *
 * It is installed in place of /opt/lib/libCarPlayPlatformDevice.so with a bind mount (src/plugin/wcpbind.c);
 * the stock file stays untouched on flash and is reachable under ORIG_PATH (a second bind mount).
 *
 * Rule 1, always: every call goes to the stock plug-in with the same arguments, and its return value
 * comes back unchanged. The caller gets the stock plug-in's own handle. Nothing is filtered, delayed or
 * reordered. Events from the stock plug-in reach carplayd unchanged: with events=1 (default, for the
 * car logs) they pass through a logging relay that calls carplayd's callback with the same
 * event, value and context in the same thread before returning; with events=0 the stock plug-in gets
 * carplayd's callback and context directly.
 *
 * Rule 2, wireless only: after a forwarded CarPlayDeviceActivateNetwork(h, x, 1) that returned 0 and was
 * not the first such call for this handle (the first is made inside CarPlayDeviceCreate), the wrapper
 * ADDS one callback, "network ready" (event 0x1004), as the emulator stand-in devshim does. Only when
 * all of these hold at that moment (wireless_ok below):
 *   - WCP_TMP/wireless-session exists, was written in the last FLAG_MAX_AGE seconds (by /proc/uptime),
 *     and names a live process (the translator) and a network interface that exists (the Wi-Fi dongle);
 *   - usb0 (wired CarPlay's network) is not in use: absent, or its operstate is unknown, down, lowerlayerdown
 *     or notpresent (seen on a real radio: usb0 exists from boot with operstate "unknown" and no cable, and is
 *     "up" during a cable session; unreadable or any other state counts as in use);
 *   - no Apple USB device (vendor 05ac) is present (and USB is readable).
 * Any doubt or error: no event, i.e. exactly the stock behaviour. A second 0x1004 (if the stock code also
 * sent one) is dropped by libCarPlayDevice's state machine (SM3 state 1 has no entry for it).
 *
 * Not done on purpose: no constructor (carplay_App also loads this file, as a DT_NEEDED it never calls),
 * no threads, no handle wrapping, no other events, no exported symbols beyond the 11 that
 * libCarPlayPlatform.so looks up (the stock plug-in resolves its own Device* and gb* symbols through the
 * global scope first; we must not shadow them). The Bonjour swap in libCarPlayPlatform.so is left alone (its
 * Start/StopBonjour do nothing); carplayd's real record comes from libAirPlay.so ("bonjour" block below).
 *
 * Log and settings (carplayd's environment is not ours): WCP_ETC/plugin.conf (installed, read at boot), then
 * WCP_TMP/plugin.conf (written by run.sh later) overriding it, lines
 *   log=<absolute file>   default WCP_TMP/devplugin.log (RAM); e.g. the SD card's wcp-plugin.txt
 *   events=0|1            default 1: log every callback event through the relay (chosen at Init, i.e. at boot)
 *   screenfps=0|1         default 1: the screen frame counter below (chosen at the first Init, i.e. at boot)
 * re-read at every Init and ActivateNetwork. The log stops at LOG_MAX; important lines are fsync'ed.
 *
 * Screen frame counter (measurement only, cable and wireless alike): at the first Init inside carplayd the
 * wrapper points libAirPlaySupport.so's import slot (GOT) for CarPlayScreenProcessData at a counter that calls the
 * real function (looked up with dlsym, never the slot's old value) with the same arguments and returns its value
 * unchanged. That call hands one whole video frame to the radio's screen plug-in (on the radio the call feeds the
 * hardware decoder; how much of decoding and display it waits for is not established). Every 2 s with frames, one line goes to WCP_TMP/screen.log (RAM; run.sh copies it to the card as
 * wcp-screen.txt): frames per second, the longest gap between two frames, the time spent inside the call; a run
 * summary every 30 s, after 3 s without frames and at ActivateNetwork(off) (the session's end). Found by
 * symbol name at run time (no addresses). Installed only when everything checks out: carplayd, the slot found and
 * writable, the real function in libCarPlayPlatform.so and the same as the global lookup, the slot unbound or
 * already pointing at it, this file pinned in memory. Any doubt: no counter (one line in the plug-in log).
 * On by default (although it puts our code into the stock cable path). Off: screenfps=0 here, or
 * the card file wcp-noscreenfps stored with wcp-normal (/pss2/wcp/opts).
 * The same counter keeps gap histograms (lines "sgaps ...", every 10 s with frames and as totals at each run end
 * and the session end; docs/translator.md "Gap lines"): arrival gaps by frame size, the lead time value, and the
 * step of the display time it implies (frame time + lead). Same bins as wcpd's "gaps:" lines.
 * Lines "smotion ...": the 2-s windows in motion only (300 kB/s or more, as wcpd's), cable and wireless alike.
 */
#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include <dirent.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <link.h>
#include <pthread.h>
#include <signal.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/syscall.h>
#include <time.h>
#include <unistd.h>

#define EXPORT __attribute__((visibility("default")))

#ifndef ORIG_PATH
#define ORIG_PATH "/tmp/wcp/stock/libCarPlayPlatformDevice.so"
#endif
#ifndef WCP_TMP /* overridden only by the build-machine test (src/plugin/test) */
#define WCP_TMP "/tmp/wcp"
#endif
#ifndef WCP_SYS
#define WCP_SYS "/sys"
#endif
#define FLAG_PATH WCP_TMP "/wireless-session"
#ifndef WCP_ETC
#define WCP_ETC "/opt/wcp/plugin"
#endif
#ifndef WCP_PSS2
#define WCP_PSS2 "/pss2"
#endif
#define CONF_BASE WCP_ETC "/plugin.conf" /* installed with the package: the boot-time setting */
#define CONF_PATH WCP_TMP "/plugin.conf" /* written by run.sh later; overrides the base file */
#define LOG_DEFAULT WCP_TMP "/devplugin.log"
#define LOG_MAX (1024 * 1024)
#define SCREEN_LOG WCP_TMP "/screen.log"
#define SCREEN_OFF WCP_PSS2 "/wcp/opts/wcp-noscreenfps" /* the card file, stored with wcp-normal */
#define SCREEN_LOG_MAX (2 * 1024 * 1024) /* normal mode: run.sh trims it at 512 KiB anyway */
#define FLAG_MAX_AGE 60 /* seconds between the translator writing the flag and CarPlayStart */
#define EV_NETWORK_READY 0x1004
#define MAX_HANDLES 8

/* wcpbind looks for this marker (in the file bytes) to tell the wrapper from the stock file. Not exported. */
static const char wcpdev_marker[] __attribute__((used)) = "WCPDEV-WRAPPER-1 " ORIG_PATH;

typedef uint32_t u32;
typedef void (*cb_t)(void *ctx, u32 event, u32 value);
typedef int (*init_t)(void **out, const void *cfg, const char *ifname, cb_t cb, void *ctx);
/* libCarPlayPlatform.so calls every other slot with r0..r3 only (push {r3,lr}; blx), so forwarding the
 * four argument registers unchanged is exact whatever the real argument count (0..4). A register is a
 * uintptr_t (32 bits on the radio; 64 in the build-machine test, where pointers are 64 bits). */
typedef uintptr_t w;
typedef int (*fn4_t)(w, w, w, w);

enum { F_DEINIT, F_GETINFO, F_GETUSBMODE, F_SETUSBMODE, F_ACTNET, F_STARTBJ, F_STOPBJ, F_OPENIAP2,
       F_CLOSEIAP2, F_ROLESWITCH, F_N };
static const char *const fn_names[F_N] = {
    "CarPlayPlatformDeviceDeInit", "CarPlayDeviceGetInfo", "CarPlayDeviceGetUSBMode",
    "CarPlayDeviceSetUSBMode", "CarPlayDeviceActivateNetwork", "CarPlayDeviceStartBonjour",
    "CarPlayDeviceStopBonjour", "CarPlayDeviceOpenIAP2", "CarPlayDeviceCloseIAP2",
    "CarPlayDeviceSendRoleSwitchCmd",
};

static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;    /* stock symbols and the handle table */
static pthread_mutex_t loglock = PTHREAD_MUTEX_INITIALIZER; /* log path and writes */
static init_t r_init;
static fn4_t r_fn[F_N];
static char log_path[200] = LOG_DEFAULT;
static int events_on = 1;
static int screen_on = 1;

/* One entry per device object. Entries are static and never freed: the relay context handed to the
 * stock plug-in stays valid for the life of the process. cb/ctx are set before the stock Init and
 * not changed while the entry is in use. */
static struct ent {
    int used;
    void *h;  /* the stock handle (0 until Init returned) */
    cb_t cb;  /* carplayd's callback and context */
    void *ctx;
    int on_calls;
} tab[MAX_HANDLES];

/* ---------- small helpers (no stdio streams kept open, nothing allocated) ---------- */

static int read_small(const char *path, char *buf, int size)
{
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0)
        return -1;
    int n = read(fd, buf, size - 1);
    close(fd);
    if (n < 0)
        return -1;
    buf[n] = 0;
    return n;
}

/* Decimal digits at *pp (no sign); advances *pp. Own parser: Ubuntu's headers turn strtol into
 * __isoc23_strtol, which the radio's glibc 2.13 lacks. */
static long parse_ul(const char **pp)
{
    long v = 0;
    const char *p = *pp;
    while (*p >= '0' && *p <= '9' && v < 100000000L)
        v = v * 10 + (*p++ - '0');
    *pp = p;
    return v;
}

static long uptime_cs(void) /* /proc/uptime in 1/100 s, -1 on error */
{
    char b[64];
    if (read_small("/proc/uptime", b, sizeof b) <= 0)
        return -1;
    long s = 0, f = 0;
    char *p = b;
    while (*p >= '0' && *p <= '9')
        s = s * 10 + (*p++ - '0');
    if (*p == '.') {
        p++;
        for (int i = 0; i < 2; i++)
            f = f * 10 + ((*p >= '0' && *p <= '9') ? (*p++ - '0') : 0);
    }
    return s * 100 + f;
}

/* imp = 1: fsync after the line (mode decisions, events, errors). Never called with `lock` held. */
static void vlog(int imp, const char *fmt, va_list ap)
{
    char line[400];
    long t = uptime_cs();
    int n = snprintf(line, sizeof line, "%ld.%02ld %d:%lx ", t / 100, t % 100, (int)getpid(),
                     (unsigned long)pthread_self() & 0xffff);
    n += vsnprintf(line + n, sizeof line - n - 1, fmt, ap);
    if (n > (int)sizeof line - 2)
        n = sizeof line - 2;
    line[n++] = '\n';
    pthread_mutex_lock(&loglock);
    int fd = open(log_path, O_WRONLY | O_APPEND | O_CREAT | O_CLOEXEC, 0644);
    if (fd < 0 && strcmp(log_path, LOG_DEFAULT)) /* SD card gone? fall back to RAM */
        fd = open(LOG_DEFAULT, O_WRONLY | O_APPEND | O_CREAT | O_CLOEXEC, 0644);
    if (fd >= 0) {
        off_t size = lseek(fd, 0, SEEK_END);
        if (size >= 0 && size < LOG_MAX) {
            if (size + n >= LOG_MAX) {
                static const char full[] = "(log full)\n";
                memcpy(line, full, sizeof full - 1);
                n = sizeof full - 1;
            }
            if (write(fd, line, n) == n && imp)
                fsync(fd);
        }
        close(fd);
    }
    pthread_mutex_unlock(&loglock);
}
static void say(const char *fmt, ...) { va_list ap; va_start(ap, fmt); vlog(0, fmt, ap); va_end(ap); }
static void note(const char *fmt, ...) { va_list ap; va_start(ap, fmt); vlog(1, fmt, ap); va_end(ap); }

static void conf_file(const char *path, char *logp, int logsize, int *ev, int *sfps)
{
    char b[512], *save = 0;
    if (read_small(path, b, sizeof b) <= 0)
        return;
    for (char *l = strtok_r(b, "\r\n", &save); l; l = strtok_r(0, "\r\n", &save)) {
        if (!strncmp(l, "log=", 4) && l[4] == '/' && (int)strlen(l + 4) < logsize)
            snprintf(logp, logsize, "%s", l + 4);
        else if (!strncmp(l, "events=", 7))
            *ev = l[7] != '0';
        else if (!strncmp(l, "screenfps=", 10))
            *sfps = l[10] != '0';
    }
}

static void load_conf(void)
{
    char newlog[200] = LOG_DEFAULT;
    int ev = 1, sfps = 1;
    conf_file(CONF_BASE, newlog, sizeof newlog, &ev, &sfps);
    conf_file(CONF_PATH, newlog, sizeof newlog, &ev, &sfps);
    pthread_mutex_lock(&loglock);
    int changed = strcmp(newlog, log_path) != 0;
    memcpy(log_path, newlog, sizeof log_path);
    events_on = ev;
    screen_on = sfps;
    pthread_mutex_unlock(&loglock);
    if (changed)
        note("log now at %s (events=%d); stock plug-in %s", newlog, ev, ORIG_PATH);
}

/* ---------- the stock plug-in ---------- */

/* Our own address, to refuse loading ourselves (e.g. if ORIG_PATH pointed at the bound path). A hidden
 * alias, because &CarPlayPlatformDeviceInit could resolve to libCarPlayPlatform.so's same-named export. */
EXPORT int CarPlayPlatformDeviceInit(void **, const void *, const char *, cb_t, void *);
extern int self_init(void **, const void *, const char *, cb_t, void *)
    __attribute__((alias("CarPlayPlatformDeviceInit"), visibility("hidden")));

static int resolve(void) /* 1 = ready */
{
    char err[240] = "";
    pthread_mutex_lock(&lock);
    if (!r_init) {
        /* same flags as libCarPlayPlatform.so's own dlopen (1 = RTLD_LAZY, local scope) */
        void *h = dlopen(ORIG_PATH, RTLD_LAZY);
        if (!h) {
            const char *e = dlerror();
            snprintf(err, sizeof err, "cannot load the stock plug-in %s: %s", ORIG_PATH, e ? e : "?");
        } else {
            init_t i = (init_t)dlsym(h, "CarPlayPlatformDeviceInit");
            fn4_t f[F_N];
            for (int k = 0; k < F_N; k++)
                if (!(f[k] = (fn4_t)dlsym(h, fn_names[k])) && !err[0])
                    snprintf(err, sizeof err, "stock plug-in lacks %s", fn_names[k]);
            if (!i || (void *)i == (void *)self_init)
                snprintf(err, sizeof err, "%s is not the stock plug-in (Init %s)", ORIG_PATH, i ? "is our own" : "missing");
            if (!err[0]) {
                memcpy(r_fn, f, sizeof r_fn);
                __sync_synchronize();
                r_init = i;
            } else {
                dlclose(h); /* retried at the next Init */
            }
        }
    }
    int ok = r_init != 0;
    pthread_mutex_unlock(&lock);
    if (err[0])
        note("ERROR: %s", err);
    return ok;
}

/* ---------- per-handle side table ---------- */

static struct ent *ent_new(cb_t cb, void *ctx)
{
    struct ent *e = 0;
    pthread_mutex_lock(&lock);
    for (int i = 0; i < MAX_HANDLES && !e; i++)
        if (!tab[i].used) {
            e = &tab[i];
            e->used = 1;
            e->h = 0;
            e->cb = cb;
            e->ctx = ctx;
            e->on_calls = 0;
        }
    pthread_mutex_unlock(&lock);
    return e;
}

static void ent_free(struct ent *e)
{
    pthread_mutex_lock(&lock);
    e->used = 0;
    e->h = 0; /* cb/ctx kept: a late relay call still reaches carplayd */
    pthread_mutex_unlock(&lock);
}

static void ent_drop_handle(void *h)
{
    pthread_mutex_lock(&lock);
    for (int i = 0; i < MAX_HANDLES; i++)
        if (tab[i].used && tab[i].h == h) {
            tab[i].used = 0;
            tab[i].h = 0;
        }
    pthread_mutex_unlock(&lock);
}

/* Counts an on-call; copies cb/ctx out. Returns the count, 0 if the handle is unknown. */
static int ent_count_on(void *h, cb_t *cb, void **ctx)
{
    int n = 0;
    pthread_mutex_lock(&lock);
    for (int i = 0; i < MAX_HANDLES; i++)
        if (tab[i].used && tab[i].h == h) {
            n = ++tab[i].on_calls;
            *cb = tab[i].cb;
            *ctx = tab[i].ctx;
            break;
        }
    pthread_mutex_unlock(&lock);
    return n;
}

static const char *ev_name(u32 e)
{
    switch (e) {
    case 0x1001: return "detached/role-switch-sent";
    case 0x1002: return "role-switch-done";
    case 0x1003: return "role-switch-failed";
    case 0x1004: return "network-ready";
    case 0x1005: return "network-error";
    case 0x1008: return "iap2-auth-ok";
    case 0x1009: return "iap2-auth-failed";
    case 0x100a: return "iap2-identified";
    case 0x100b: return "iap2-ident-failed";
    default: return "?";
    }
}

/* events=1: the stock plug-in calls this instead of carplayd's callback; same thread, same arguments. */
static void relay(void *ectx, u32 event, u32 value)
{
    struct ent *e = ectx;
    note("event 0x%x %s value %u from the stock plug-in (handle %p)", event, ev_name(event), value, e->h);
    e->cb(e->ctx, event, value);
}

/* ---------- skip the second video encryption ("skipenc"; wireless only) ----------
 *
 * Over Wi-Fi the translator (wcpd) opens each screen video frame from the iPhone (ChaCha20-Poly1305) and, without this,
 * encrypts it again with the radio's own AES-128-CTR stream key, which carplayd (libAirPlay.so) then decrypts. That
 * second encryption costs the one core twice. Here the wrapper, already inside carplayd, points libAirPlay.so's three
 * import slots (GOT) for AES_CTR_Init / AES_CTR_Update / AES_CTR_Final at the se_h_* functions below. Found by symbol
 * name at run time (no addresses). Every call goes to the real function of libAirPlaySupport.so with the same
 * arguments, except for the one stream the translator named:
 *   1. wcpd writes WCP_TMP/skipenc-key (key=<screen key + IV, hex>, nonce=<random>) before the screen SETUP;
 *   2. AES_CTR_Init (inside that SETUP) runs the real init, then tags the context only if key and IV are exactly
 *      those, and writes WCP_TMP/skipenc-ack (the same key and nonce, our pid);
 *   3. wcpd reads the ack after the SETUP reply; only if it matches does it write WCP_TMP/skipenc-go (the same nonce)
 *      and then send that stream's video plain; otherwise it re-wraps as before and writes no go file;
 *   4. the first AES_CTR_Update of a tagged context reads the go file: the same nonce -> this stream's updates leave
 *      the (plain) bytes as they are; anything else -> untagged, the real decrypt (its keystream has not moved, so this
 *      is exact). A plain H.264 check of the first bytes is logged only (never decides).
 *   5. AES_CTR_Final untags. Final and every Init re-decide, so a reused context is never stale.
 * Installed only at a WIRELESS decision (ActivateNetwork) whose flag file carries "skipenc=1" (wcpd writes it unless
 * the card says wcp-noskipenc), only in carplayd, only when all three slots are found, writable (no RELRO, not bound
 * at load time) and unbound or pointing at a function of the same name, the real functions come from
 * libAirPlaySupport.so, and this file is pinned in memory. All three or none. Put back (reverse order) at the next
 * stock decision (a cable) once no context is tagged, else at the Final of the last tagged one. A cable iPhone's
 * stream key comes from its own stream ID and master key and never equals the published one. Any doubt: not
 * installed, the stock path. Log lines start with "skipenc:". */

#include <link.h> /* dl_iterate_phdr, ElfW (here, to keep this block in one place) */

#define SE_KEY WCP_TMP "/skipenc-key"
#define SE_ACK WCP_TMP "/skipenc-ack"
#define SE_GO WCP_TMP "/skipenc-go"
#ifndef SE_PROC /* the build-machine test names its own process */
#define SE_PROC "carplayd"
#endif
#define SE_LIB "libAirPlay.so"
#define SE_SUPPORT "libAirPlaySupport.so"
#define SE_CTX 4 /* tagged contexts at once (one screen stream; spare entries for a SETUP racing a stop) */
#define SE_HEX 65 /* 32 bytes in hex + NUL */
#define SE_NONCE 33

#if defined(__arm__)
#define SE_JUMP_SLOT 22 /* R_ARM_JUMP_SLOT */
#elif defined(__aarch64__)
#define SE_JUMP_SLOT 1026 /* R_AARCH64_JUMP_SLOT */
#elif defined(__x86_64__)
#define SE_JUMP_SLOT 7 /* R_X86_64_JUMP_SLOT */
#endif
#if UINTPTR_MAX == 0xffffffffU
#define SE_RSYM(i) ((i) >> 8)
#define SE_RTYPE(i) ((i) & 0xff)
#else
#define SE_RSYM(i) ((i) >> 32)
#define SE_RTYPE(i) ((i) & 0xffffffff)
#endif

typedef int (*se_init_t)(void *, const uint8_t *, const uint8_t *);
typedef int (*se_update_t)(void *, const void *, size_t, void *);
typedef int (*se_final_t)(void *); /* the callers ignore its value; passed back unchanged */

enum { SE_INIT, SE_UPDATE, SE_FINAL, SE_N };
static const char *const se_names[SE_N] = { "AES_CTR_Init", "AES_CTR_Update", "AES_CTR_Final" };
static void *se_real[SE_N];   /* libAirPlaySupport.so's own functions */
static void **se_slot[SE_N];  /* libAirPlay.so's import slots */
static void *se_saved[SE_N];  /* what the slots held before */
static int se_on;             /* slots point at us (se_lock) */
static int se_pending;        /* put back once no context is tagged (se_lock) */
static pthread_mutex_t se_lock = PTHREAD_MUTEX_INITIALIZER;
static struct se_ent {
    void *ctx;                /* 0 = free; atomic: read without the lock by se_h_update */
    int st;                   /* 1 = tagged, go file not read yet; 2 = plain confirmed */
    char nonce[SE_NONCE];
    unsigned long long plain, bytes;
} se_tab[SE_CTX];
static int se_ntag;           /* tagged entries; atomic */
static unsigned long se_real_upd; /* real updates while installed (statistics only, not atomic) */

static void se_hex(char *out, const uint8_t *b, int n)
{
    static const char d[] = "0123456789abcdef";
    for (int i = 0; i < n; i++) {
        out[2 * i] = d[b[i] >> 4];
        out[2 * i + 1] = d[b[i] & 15];
    }
    out[2 * n] = 0;
}

/* value of "name=" in a small key=value file (copied up to size-1 characters, only [0-9a-z]); 1 = found */
static int se_field(const char *text, const char *name, char *out, int size)
{
    int ln = strlen(name);
    for (const char *p = text; p && *p; p = strchr(p, '\n') ? strchr(p, '\n') + 1 : 0) {
        if (strncmp(p, name, ln) || p[ln] != '=')
            continue;
        int n = 0;
        for (const char *q = p + ln + 1; ((*q >= '0' && *q <= '9') || (*q >= 'a' && *q <= 'z')) && n < size - 1; q++)
            out[n++] = *q;
        out[n] = 0;
        return n > 0;
    }
    return 0;
}

static int se_write(const char *path, const char *text) /* temporary name + rename: never half a file */
{
    char tmp[160];
    snprintf(tmp, sizeof tmp, "%s.new", path);
    int fd = open(tmp, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0644);
    if (fd < 0)
        return -1;
    int n = strlen(text), ok = write(fd, text, n) == n;
    close(fd);
    if (!ok || rename(tmp, path) != 0) {
        unlink(tmp);
        return -1;
    }
    return 0;
}

/* --- finding the slots (no addresses in our code: the dynamic section, by symbol name) --- */

struct se_find {
    int found;
    const char *why;
    uintptr_t lo, hi;      /* the library's mapped range */
    void **slot[SE_N];
};

static uintptr_t se_ptr(struct se_find *f, uintptr_t base, uintptr_t v)
{
    /* ld.so may have relocated the dynamic section's pointers in place (glibc on ARM does): take the value if it lies
     * in the library, else add the load address */
    if (v >= f->lo && v < f->hi)
        return v;
    return (base + v >= f->lo && base + v < f->hi) ? base + v : 0;
}

static int se_phdr(struct dl_phdr_info *in, size_t size, void *arg)
{
    struct se_find *f = arg;
    const char *nm = in->dlpi_name ? in->dlpi_name : "";
    size_t ln = strlen(nm), lw = strlen(SE_LIB);
    if (ln < lw || strcmp(nm + ln - lw, SE_LIB) || (ln > lw && nm[ln - lw - 1] != '/'))
        return 0;
    f->found = 1;
#ifndef SE_JUMP_SLOT
    f->why = "unsupported processor";
    return 1;
#else
    uintptr_t base = in->dlpi_addr, rlo = 0, rhi = 0, wlo[4], whi[4];
    int nw = 0;
    const ElfW(Dyn) *dyn = 0;
    f->lo = UINTPTR_MAX;
    f->hi = 0;
    for (int i = 0; i < in->dlpi_phnum; i++) {
        const ElfW(Phdr) *p = &in->dlpi_phdr[i];
        uintptr_t a = base + p->p_vaddr, b = a + p->p_memsz;
        if (p->p_type == PT_LOAD) {
            if (a < f->lo)
                f->lo = a;
            if (b > f->hi)
                f->hi = b;
            if ((p->p_flags & PF_W) && nw < 4) {
                wlo[nw] = a;
                whi[nw++] = b;
            }
        } else if (p->p_type == PT_DYNAMIC) {
            dyn = (const ElfW(Dyn) *)a;
        } else if (p->p_type == PT_GNU_RELRO) {
            rlo = a;
            rhi = b;
        }
    }
    if (!dyn) {
        f->why = "no dynamic section";
        return 1;
    }
    uintptr_t jmprel = 0, pltsz = 0, symtab = 0, strtab = 0;
    long pltrel = DT_REL;
    for (const ElfW(Dyn) *d = dyn; d->d_tag != DT_NULL; d++) {
        switch (d->d_tag) {
        case DT_JMPREL: jmprel = d->d_un.d_ptr; break;
        case DT_PLTRELSZ: pltsz = d->d_un.d_val; break;
        case DT_PLTREL: pltrel = d->d_un.d_val; break;
        case DT_SYMTAB: symtab = d->d_un.d_ptr; break;
        case DT_STRTAB: strtab = d->d_un.d_ptr; break;
        case DT_BIND_NOW: f->why = "bound at load time (BIND_NOW)"; return 1;
        case DT_FLAGS: if (d->d_un.d_val & DF_BIND_NOW) { f->why = "bound at load time (DF_BIND_NOW)"; return 1; } break;
        case DT_FLAGS_1: if (d->d_un.d_val & DF_1_NOW) { f->why = "bound at load time (DF_1_NOW)"; return 1; } break;
        }
    }
    jmprel = se_ptr(f, base, jmprel);
    symtab = se_ptr(f, base, symtab);
    strtab = se_ptr(f, base, strtab);
    if (!jmprel || !symtab || !strtab || !pltsz) {
        f->why = "no import table";
        return 1;
    }
    size_t es = pltrel == DT_RELA ? sizeof(ElfW(Rela)) : sizeof(ElfW(Rel));
    for (uintptr_t off = 0; off + es <= pltsz; off += es) {
        const ElfW(Rel) *r = (const ElfW(Rel) *)(jmprel + off); /* r_offset, r_info lead both forms */
        if (SE_RTYPE(r->r_info) != SE_JUMP_SLOT)
            continue;
        const ElfW(Sym) *s = (const ElfW(Sym) *)symtab + SE_RSYM(r->r_info);
        const char *sn = (const char *)strtab + s->st_name;
        for (int k = 0; k < SE_N; k++) {
            if (strcmp(sn, se_names[k]))
                continue;
            uintptr_t a = base + r->r_offset;
            int ok = 0;
            for (int j = 0; j < nw; j++)
                ok |= a >= wlo[j] && a + sizeof(void *) <= whi[j];
            if (!ok || (a >= rlo && a < rhi)) {
                f->why = "an import slot is not writable (RELRO or not in a writable segment)";
                return 1;
            }
            f->slot[k] = (void **)a;
        }
    }
    for (int k = 0; k < SE_N; k++)
        if (!f->slot[k]) {
            f->why = "an AES_CTR import slot is missing";
            return 1;
        }
    return 1;
#endif
}

/* The real functions, the slots, and whether the slots hold what we expect; 0 = ready, else why not. */
static const char *se_prepare(void)
{
    char comm[32] = "";
    if (read_small("/proc/self/comm", comm, sizeof comm) <= 0)
        return "cannot read the process name";
    comm[strcspn(comm, "\n")] = 0;
    if (strcmp(comm, SE_PROC))
        return "not inside " SE_PROC;
    /* pinned: the slots will point into this file */
    Dl_info me;
    if (!dladdr((void *)se_hex, &me) || !me.dli_fname)
        return "cannot name this file";
    void *self = dlopen(me.dli_fname, RTLD_LAZY | RTLD_NOLOAD | RTLD_NODELETE);
    if (!self || dlsym(self, "CarPlayPlatformDeviceInit") != (void *)self_init)
        return "cannot pin this file in memory";
    void *aps = dlopen(SE_SUPPORT, RTLD_LAZY | RTLD_NOLOAD);
    if (!aps)
        return SE_SUPPORT " is not loaded";
    for (int k = 0; k < SE_N; k++) {
        Dl_info di;
        void *f = dlsym(aps, se_names[k]);
        const char *fn = (f && dladdr(f, &di) && di.dli_fname) ? di.dli_fname : "";
        size_t ln = strlen(fn), lw = strlen(SE_SUPPORT);
        if (ln < lw || strcmp(fn + ln - lw, SE_SUPPORT))
            return "a real AES_CTR function is not in " SE_SUPPORT;
        se_real[k] = f;
    }
    struct se_find fd;
    memset(&fd, 0, sizeof fd);
    dl_iterate_phdr(se_phdr, &fd);
    if (!fd.found)
        return SE_LIB " is not loaded";
    if (fd.why)
        return fd.why;
    for (int k = 0; k < SE_N; k++) {
        /* unbound (lazy stub inside libAirPlay.so), already bound to the real one, or a function of the same name
         * (an interposer such as the emulator's tracer: bypassed while we are on, given back afterwards) */
        uintptr_t v = (uintptr_t)__atomic_load_n(fd.slot[k], __ATOMIC_RELAXED);
        Dl_info di;
        int ok = (v >= fd.lo && v < fd.hi) || (void *)v == se_real[k] ||
                 (dladdr((void *)v, &di) && di.dli_sname && !strcmp(di.dli_sname, se_names[k]));
        if (!ok)
            return "an AES_CTR slot points somewhere unexpected";
        se_slot[k] = fd.slot[k];
        se_saved[k] = (void *)v;
    }
    return 0;
}

static int se_h_init(void *ctx, const uint8_t *key, const uint8_t *iv);
static int se_h_update(void *ctx, const void *src, size_t len, void *dst);
static int se_h_final(void *ctx);

static void se_restore_locked(const char *why) /* se_lock held */
{
    if (!se_on)
        return;
    /* reverse order of the install: Init first, so no new stream gets tagged */
    __atomic_store_n(se_slot[SE_INIT], se_saved[SE_INIT], __ATOMIC_SEQ_CST);
    __atomic_store_n(se_slot[SE_FINAL], se_saved[SE_FINAL], __ATOMIC_SEQ_CST);
    __atomic_store_n(se_slot[SE_UPDATE], se_saved[SE_UPDATE], __ATOMIC_SEQ_CST);
    se_on = 0;
    se_pending = 0;
    note("skipenc: hook off, libAirPlay's AES_CTR slots given back (%s); real updates while on: %lu", why, se_real_upd);
}

/* ActivateNetwork decided WIRELESS: on if the translator's flag asks for it. */
static void se_wireless(void)
{
    char b[256];
    int want = read_small(FLAG_PATH, b, sizeof b) > 0 && (strstr(b, "\nskipenc=1") || !strncmp(b, "skipenc=1", 9));
    pthread_mutex_lock(&se_lock);
    if (!want) {
        if (se_on && !__atomic_load_n(&se_ntag, __ATOMIC_SEQ_CST))
            se_restore_locked("the translator did not ask for it this time");
        pthread_mutex_unlock(&se_lock);
        say("skipenc: not asked for by the translator (wcp-noskipenc, or an older wcpd): video decrypted as before");
        return;
    }
    if (se_on) {
        se_pending = 0;
        pthread_mutex_unlock(&se_lock);
        say("skipenc: hook already on");
        return;
    }
    const char *why = se_prepare();
    if (!why) {
        /* Update and Final first, Init last: a stream is tagged only once all three are ours */
        __atomic_store_n(se_slot[SE_UPDATE], (void *)se_h_update, __ATOMIC_SEQ_CST);
        __atomic_store_n(se_slot[SE_FINAL], (void *)se_h_final, __ATOMIC_SEQ_CST);
        __atomic_store_n(se_slot[SE_INIT], (void *)se_h_init, __ATOMIC_SEQ_CST);
        se_on = 1;
        se_pending = 0;
        se_real_upd = 0;
    }
    pthread_mutex_unlock(&se_lock);
    if (why)
        note("skipenc: hook NOT installed (%s): video decrypted as before, wcpd re-wraps", why);
    else
        note("skipenc: hook on (libAirPlay's AES_CTR_Init/Update/Final slots; the real functions of %s)", SE_SUPPORT);
}

/* ActivateNetwork decided stock (a cable, or no wireless flag): slots back as soon as nothing is tagged. */
static void se_stock(const char *why)
{
    pthread_mutex_lock(&se_lock);
    if (se_on) {
        if (__atomic_load_n(&se_ntag, __ATOMIC_SEQ_CST)) {
            se_pending = 1;
            pthread_mutex_unlock(&se_lock);
            note("skipenc: stock decision (%s) while a wireless stream is tagged: slots go back at its end", why);
            return;
        }
        se_restore_locked(why);
    }
    pthread_mutex_unlock(&se_lock);
}

static void se_untag_locked(struct se_ent *e) /* se_lock held */
{
    __atomic_store_n(&e->ctx, (void *)0, __ATOMIC_SEQ_CST);
    e->st = 0;
    __atomic_sub_fetch(&se_ntag, 1, __ATOMIC_SEQ_CST);
}

static int se_h_init(void *ctx, const uint8_t *key, const uint8_t *iv)
{
    int r = ((se_init_t)se_real[SE_INIT])(ctx, key, iv);
    char k[SE_HEX], b[256], fk[SE_HEX] = "", fn[SE_NONCE] = "", line[200];
    uint8_t kv[32];
    memcpy(kv, key, 16);
    memcpy(kv + 16, iv, 16);
    se_hex(k, kv, 32);
    int pub = read_small(SE_KEY, b, sizeof b) > 0 && se_field(b, "key", fk, sizeof fk) && se_field(b, "nonce", fn, sizeof fn);
    int match = r == 0 && pub && !strcmp(fk, k);
    const char *what;
    pthread_mutex_lock(&se_lock);
    for (int i = 0; i < SE_CTX; i++) /* every Init decides again */
        if (se_tab[i].ctx == ctx && ctx)
            se_untag_locked(&se_tab[i]);
    struct se_ent *e = 0;
    if (match && se_on)
        for (int i = 0; i < SE_CTX && !e; i++)
            if (!se_tab[i].ctx)
                e = &se_tab[i];
    if (e) {
        e->st = 1;
        memcpy(e->nonce, fn, sizeof e->nonce);
        e->plain = e->bytes = 0;
        __atomic_add_fetch(&se_ntag, 1, __ATOMIC_SEQ_CST);
        __atomic_store_n(&e->ctx, ctx, __ATOMIC_SEQ_CST);
        snprintf(line, sizeof line, "key=%s\nnonce=%s\npid=%d\n", k, fn, (int)getpid());
        if (se_write(SE_ACK, line) != 0) {
            se_untag_locked(e);
            e = 0;
            what = "the translator's stream, but the acknowledgement cannot be written: real decrypt";
        } else {
            what = "the translator's stream: tagged, acknowledgement written (plain once wcpd confirms)";
        }
    } else {
        what = !match ? (pub ? "not the translator's stream (cable or other): real decrypt"
                             : "no key published by the translator: real decrypt")
                      : "the translator's stream, but no free entry: real decrypt";
    }
    if (se_pending && !__atomic_load_n(&se_ntag, __ATOMIC_SEQ_CST))
        se_restore_locked("a stock decision came earlier");
    pthread_mutex_unlock(&se_lock);
    note("skipenc: AES_CTR_Init ctx=%p -> %d: %s", ctx, r, what);
    return r;
}

/* The first update of a tagged stream: does wcpd confirm it sends this stream plain? 2 = plain, 0 = real decrypt. */
static int se_first(struct se_ent *e, void *ctx, const uint8_t *p, size_t len)
{
    char b[256], gn[SE_NONCE] = "", h[20];
    int go = read_small(SE_GO, b, sizeof b) > 0 && se_field(b, "nonce", gn, sizeof gn) && !strcmp(gn, e->nonce);
    /* log only: a plain H.264 access unit starts with a 4-byte big-endian NAL length and a NAL header (forbidden
     * bit 0, type 1..23) */
    int h264 = 0;
    if (len >= 5) {
        uint32_t n = (uint32_t)p[0] << 24 | (uint32_t)p[1] << 16 | (uint32_t)p[2] << 8 | p[3];
        h264 = n >= 1 && n <= len - 4 && !(p[4] & 0x80) && (p[4] & 0x1f) >= 1 && (p[4] & 0x1f) <= 23;
    }
    se_hex(h, p, len < 8 ? (int)len : 8);
    int st;
    pthread_mutex_lock(&se_lock);
    if (__atomic_load_n(&e->ctx, __ATOMIC_SEQ_CST) != ctx) {
        st = 0; /* untagged meanwhile */
    } else if (go) {
        st = e->st = 2;
    } else {
        se_untag_locked(e);
        st = 0;
        if (se_pending && !__atomic_load_n(&se_ntag, __ATOMIC_SEQ_CST))
            se_restore_locked("a stock decision came earlier");
    }
    pthread_mutex_unlock(&se_lock);
    note("skipenc: first video frame of ctx=%p (%lu bytes, starts %s, %s): %s", ctx, (unsigned long)len, h,
         h264 ? "looks like plain H.264" : "does not look like plain H.264",
         st == 2 ? "wcpd confirmed: left plain (no decrypt)" : "no confirmation from wcpd: real decrypt");
    return st;
}

static int se_h_update(void *ctx, const void *src, size_t len, void *dst)
{
    if (ctx && __atomic_load_n(&se_ntag, __ATOMIC_RELAXED)) {
        for (int i = 0; i < SE_CTX; i++) {
            struct se_ent *e = &se_tab[i];
            if (__atomic_load_n(&e->ctx, __ATOMIC_ACQUIRE) != ctx)
                continue;
            int st = e->st == 1 ? se_first(e, ctx, src, len) : e->st;
            if (st == 2) {
                if (dst != src && len)
                    memmove(dst, src, len);
                e->plain++;
                e->bytes += len;
                return 0;
            }
            break;
        }
    }
    se_real_upd++;
    return ((se_update_t)se_real[SE_UPDATE])(ctx, src, len, dst);
}

static int se_h_final(void *ctx)
{
    unsigned long long n = 0, by = 0;
    int was = 0;
    pthread_mutex_lock(&se_lock);
    for (int i = 0; i < SE_CTX; i++)
        if (ctx && se_tab[i].ctx == ctx) {
            was = se_tab[i].st;
            n = se_tab[i].plain;
            by = se_tab[i].bytes;
            se_untag_locked(&se_tab[i]);
        }
    if (was && se_pending && !__atomic_load_n(&se_ntag, __ATOMIC_SEQ_CST))
        se_restore_locked("the wireless stream ended after a stock decision");
    pthread_mutex_unlock(&se_lock);
    if (was)
        note("skipenc: AES_CTR_Final ctx=%p: the translator's stream ended: %llu video frames (%llu bytes) left plain",
             ctx, n, by);
    return ((se_final_t)se_real[SE_FINAL])(ctx);
}

/* ---------- is a wireless session wanted right now? ---------- */

static int apple_usb_present(void)
{
    DIR *d = opendir(WCP_SYS "/bus/usb/devices");
    if (!d)
        return 1; /* cannot tell: assume yes (stay stock) */
    struct dirent *de;
    int found = 0;
    while (!found && (de = readdir(d))) {
        if (de->d_name[0] == '.' || strlen(de->d_name) > 64)
            continue;
        char p[320], v[16];
        snprintf(p, sizeof p, WCP_SYS "/bus/usb/devices/%s/idVendor", de->d_name);
        if (read_small(p, v, sizeof v) >= 4 && !strncmp(v, "05ac", 4))
            found = 1;
    }
    closedir(d);
    return found;
}

static int ifname_ok(const char *s)
{
    int n = 0;
    for (; s[n]; n++)
        if (!((s[n] >= 'a' && s[n] <= 'z') || (s[n] >= 'A' && s[n] <= 'Z') || (s[n] >= '0' && s[n] <= '9') ||
              s[n] == '_' || s[n] == '-' || s[n] == '.'))
            return 0;
    return n > 0 && n < 16 && strcmp(s, ".") && strcmp(s, "..");
}

/* usb0 is wired CarPlay's network. It counts as in use unless it is absent or its operstate says no link:
 * unknown (the car: from boot, no cable), down, lowerlayerdown, notpresent. A cable session shows "up" (seen
 * on a real radio). Unreadable, or any other state: in use (the safe side). */
static int usb0_in_use(void)
{
    char st[24] = "";
    if (access(WCP_SYS "/class/net/usb0", F_OK) != 0)
        return 0;
    if (read_small(WCP_SYS "/class/net/usb0/operstate", st, sizeof st) <= 0)
        return 1;
    st[strcspn(st, "\n")] = 0;
    return !(strcmp(st, "unknown") == 0 || strcmp(st, "down") == 0 || strcmp(st, "lowerlayerdown") == 0 ||
             strcmp(st, "notpresent") == 0);
}

/* Flag file, written by the translator side (src/plugin/wcp-radio-hook.sh), one key=value per line:
 *   pid=<translator pid>   if=<Wi-Fi interface>   up=<seconds from /proc/uptime when written>
 * Returns 0 if a wireless session is wanted, else the reason why not (logged). */
static const char *wireless_ok(char *detail, int dsize)
{
    char b[256], ifn[32] = "", p[160], *save = 0;
    long pid = 0, up = -1;
    detail[0] = 0;
    if (read_small(FLAG_PATH, b, sizeof b) <= 0)
        return "no wireless flag";
    for (char *l = strtok_r(b, "\r\n", &save); l; l = strtok_r(0, "\r\n", &save)) {
        const char *q = l;
        if (!strncmp(l, "pid=", 4)) {
            q += 4;
            pid = parse_ul(&q);
        } else if (!strncmp(l, "if=", 3))
            snprintf(ifn, sizeof ifn, "%s", l + 3);
        else if (!strncmp(l, "up=", 3)) {
            q += 3;
            long sec = parse_ul(&q), f = 0;
            if (*q == '.') { /* the hook writes 2 decimals, as /proc/uptime */
                q++;
                for (int i = 0; i < 2; i++)
                    f = f * 10 + ((*q >= '0' && *q <= '9') ? (*q++ - '0') : 0);
            }
            up = sec * 100 + f;
        }
    }
    long now = uptime_cs();
    snprintf(detail, dsize, "flag pid=%ld if=%s age=%lds", pid, ifn, (up >= 0 && now >= 0) ? (now - up) / 100 : -1);
    if (up < 0 || now < 0 || now < up || now - up > FLAG_MAX_AGE * 100L)
        return "wireless flag stale or without time";
    if (pid <= 1 || (kill((pid_t)pid, 0) != 0 && errno != EPERM))
        return "wireless flag: translator not running";
    if (!ifname_ok(ifn))
        return "wireless flag: bad interface name";
    snprintf(p, sizeof p, WCP_SYS "/class/net/%s", ifn);
    if (access(p, F_OK) != 0)
        return "Wi-Fi interface missing (dongle out?)";
    if (usb0_in_use())
        return "usb0 in use (wired CarPlay network; operstate not unknown/down)";
    if (apple_usb_present())
        return "Apple USB device present (or USB unreadable)";
    return 0;
}

/* What the car shows at decision time, for the logs: usb0 and its operstate, any Apple USB device. */
static void observe(char *o, int size)
{
    char st[16] = "";
    int usb0 = access(WCP_SYS "/class/net/usb0", F_OK) == 0;
    if (usb0 && read_small(WCP_SYS "/class/net/usb0/operstate", st, sizeof st) > 0)
        st[strcspn(st, "\n")] = 0;
    snprintf(o, size, "[usb0=%s%s%s apple05ac=%s]", usb0 ? "yes" : "no", usb0 ? " oper=" : "", usb0 ? st : "",
             apple_usb_present() ? "yes" : "no");
}

/* ---------- screen frame counter (see the header) ---------- */

/* libAirPlaySupport.so -> libCarPlayPlatform.so: CarPlayScreenProcessData(screen, frame, length, uint64 lead time).
 * On the radio (ARM EABI) that is r0..r2 plus the 64-bit value in two stack words (r3 unused): forwarding the four
 * argument registers and two stack words is exact. On a 64-bit build machine (src/plugin/test) the same six words are
 * six registers, of which the real function reads four. The frame buffer belongs to the callee (the screen plug-in
 * frees it): it is never touched here, only its length counted. */
typedef int (*scr_t)(w, w, w, w, w, w);
static scr_t s_real;
static pthread_mutex_t slock = PTHREAD_MUTEX_INITIALIZER;
#define SCR_WIN_US 2000000ULL   /* one line per 2 s with frames */
#define SCR_PAUSE_US 3000000ULL /* no frame for 3 s: the run of frames ended (an idle picture still sends some) */
#define SCR_SUM_WINS 15         /* a run summary every 15 windows (30 s) and at each pause */
static struct {
    uint64_t w0, last;                   /* window start, last frame (us, monotonic) */
    uint32_t n, err, nolead, gap_max, in_max;
    uint64_t bytes, in_sum, lead_sum;
    uint64_t total;                      /* frames since carplayd started */
    uint64_t r0, rn;                     /* this run: start time, frames */
    uint32_t r_win, r_slow, r_worst10;   /* windows, windows under 50 fps, worst window in 1/10 fps (+1, 0 = none) */
    uint64_t r_bn, r_bd;                 /* busy windows (20 fps or more): their frames and time (us) */
    const char *src_win, *src_run;       /* cable/wireless, looked at when the window or the run began */
} sc;

static uint64_t mono_us(void) /* raw syscall: the radio's glibc 2.13 keeps clock_gettime in librt */
{
    struct timespec ts;
    if (syscall(SYS_clock_gettime, CLOCK_MONOTONIC, &ts) != 0)
        return 0;
    return (uint64_t)ts.tv_sec * 1000000ULL + (uint64_t)ts.tv_nsec / 1000;
}

static void slog(const char *fmt, ...) /* one line to SCREEN_LOG (RAM), no fsync */
{
    char line[448];
    long t = uptime_cs();
    int n = snprintf(line, sizeof line, "%ld.%02ld ", t / 100, t % 100);
    va_list ap;
    va_start(ap, fmt);
    n += vsnprintf(line + n, sizeof line - n - 1, fmt, ap);
    va_end(ap);
    if (n > (int)sizeof line - 2)
        n = sizeof line - 2;
    line[n++] = '\n';
    int fd = open(SCREEN_LOG, O_WRONLY | O_APPEND | O_CREAT | O_CLOEXEC, 0644);
    if (fd < 0)
        return;
    off_t size = lseek(fd, 0, SEEK_END);
    if (size >= 0 && size + n <= SCREEN_LOG_MAX && write(fd, line, n) != n) {
        /* nothing to do: a lost line */
    }
    close(fd);
}

/* "wireless" while our wireless session flag is there (one access() per 2 s) */
static const char *scr_src(void) { return access(FLAG_PATH, F_OK) == 0 ? "wireless" : "cable"; }

/* fps in 1/10 for n frames in d us */
static uint32_t fps10(uint64_t n, uint64_t d) { return d ? (uint32_t)((n * 10000000ULL + d / 2) / d) : 0; }

static void tf_window(uint64_t d_us); /* touch counters and carplayd's thread CPU, wireless only */

/* gap histograms (slock held). Gap bins <25, 25-40, 40-48, 48-56, 56-70, 70-100, >=100 ms; size classes
 * s <10 KB, m 10-30 KB, b >=30 KB; lead bins <0, 0-10, 10-25, 25-50, 50-75, 75-100, >=100 ms. The lead value is
 * taken as ns until display (assumed, not established); dstep = the step of frame time + lead between two frames
 * that both had one, dback = such steps that went backwards. */
#define SG_N 7
#ifndef SG_WINS
#define SG_WINS 5 /* 2-s windows per line */
#endif
struct sgc {
    uint32_t n, nolead, dback;
    uint32_t arr[3][SG_N], lead[SG_N], dstep[SG_N];
};
static struct sgc sg_w, sg_t;       /* this line's counts, the session's */
static const char *sg_src;          /* the source the session's counts belong to */
static uint32_t sg_wins;            /* windows in sg_w */
static uint64_t sg_pt0;             /* previous frame of the run: its time (us) and lead (ns, 0 = none) */
static uint64_t sg_plead;
static const uint32_t sg_gap_us[SG_N - 1] = {25000, 40000, 48000, 56000, 70000, 100000};
static const int64_t sg_lead_us[SG_N - 1] = {0, 10000, 25000, 50000, 75000, 100000};

static unsigned sg_gap_bin(uint64_t us)
{
    unsigned i = 0;
    while (i < SG_N - 1 && us >= sg_gap_us[i])
        i++;
    return i;
}

static unsigned sg_lead_bin(int64_t us)
{
    unsigned i = 0;
    while (i < SG_N - 1 && us >= sg_lead_us[i])
        i++;
    return i;
}

static unsigned sg_size(uint64_t len) { return len < 10240 ? 0 : len < 30720 ? 1 : 2; }

/* one frame: t0 its hand-over time (us), gap since the previous frame of the run (0 = first), lead in ns */
static void sg_frame(uint64_t t0, uint64_t gap, uint64_t len, uint64_t lead)
{
    sg_w.n++;
    if (gap)
        sg_w.arr[sg_size(len)][sg_gap_bin(gap)]++;
    if (!lead) {
        sg_w.nolead++;
    } else {
        sg_w.lead[sg_lead_bin((int64_t)lead / 1000)]++;
        if (gap && sg_plead) {
            int64_t step = (int64_t)(t0 - sg_pt0) * 1000 + ((int64_t)lead - (int64_t)sg_plead);
            if (step < 0)
                sg_w.dback++;
            else
                sg_w.dstep[sg_gap_bin((uint64_t)step / 1000)]++;
        }
    }
    sg_pt0 = t0;
    sg_plead = lead;
}

static void sg_add(struct sgc *t, const struct sgc *w)
{
    t->n += w->n;
    t->nolead += w->nolead;
    t->dback += w->dback;
    for (int i = 0; i < SG_N; i++) {
        for (int k = 0; k < 3; k++)
            t->arr[k][i] += w->arr[k][i];
        t->lead[i] += w->lead[i];
        t->dstep[i] += w->dstep[i];
    }
}

#define SG_B "%u/%u/%u/%u/%u/%u/%u"
#define SG_V(a) (a)[0], (a)[1], (a)[2], (a)[3], (a)[4], (a)[5], (a)[6]
static void sg_print(const char *src, const char *what, const struct sgc *c)
{
    slog("sgaps %s%s n=%u arr_s=" SG_B " arr_m=" SG_B " arr_b=" SG_B " lead=" SG_B " dstep=" SG_B " dback=%u nolead=%u",
         src ? src : "?", what, c->n, SG_V(c->arr[0]), SG_V(c->arr[1]), SG_V(c->arr[2]), SG_V(c->lead),
         SG_V(c->dstep), c->dback, c->nolead);
}

/* the counts so far into a line and the session's totals */
static void sg_flush(const char *src)
{
    if (sg_w.n) {
        sg_print(src, "", &sg_w);
        sg_add(&sg_t, &sg_w);
    }
    memset(&sg_w, 0, sizeof sg_w);
    sg_wins = 0;
}

/* a run ended (pause) or the session ended: its totals */
static void sg_end(const char *src, int session)
{
    sg_flush(src);
    if (sg_t.n)
        sg_print(sg_src, session ? " total session" : " total so-far", &sg_t);
    if (session) {
        memset(&sg_t, 0, sizeof sg_t);
        sg_src = 0;
    }
}

/* Motion-only fps (slock held): 2-s windows (1.5 s or longer) of MOTION_KBS or more, per session, as wcpd's motion test by bytes.
 * A line every SG_WINS windows when new motion windows came, and at each run end and the session end. */
#define MOTION_KBS 300
#define MO_MAX 4096
static uint16_t mo_fps10[MO_MAX];
static uint32_t mo_n, mo_slow, mo_said; /* windows kept, under 50 fps, mo_n at the last line */
static const char *mo_src;

static int u16cmp(const void *a, const void *b) { return (int)*(const uint16_t *)a - (int)*(const uint16_t *)b; }

static void mo_window(const char *src, uint32_t f10, uint64_t kbs)
{
    if (mo_src && src && strcmp(mo_src, src)) /* another source: a new session's counts */
        mo_n = mo_slow = mo_said = 0;
    mo_src = src;
    if (kbs < MOTION_KBS)
        return;
    if (mo_n < MO_MAX)
        mo_fps10[mo_n++] = f10 > 0xffff ? 0xffff : (uint16_t)f10;
    if (f10 < 500)
        mo_slow++;
}

static void mo_print(const char *what, int session)
{
    if (mo_n && mo_n != mo_said) {
        static uint16_t v[MO_MAX];
        memcpy(v, mo_fps10, mo_n * sizeof v[0]);
        qsort(v, mo_n, sizeof v[0], u16cmp);
        uint32_t med = v[mo_n / 2], low = v[0], q = v[mo_n / 4];
        slog("smotion %s%s windows=%u (2 s, %u kB/s or more) fps median %u.%u lowest %u.%u lower quarter %u.%u; "
             "under 50 fps %u (%u%%)",
             mo_src ? mo_src : "?", what, mo_n, MOTION_KBS, med / 10, med % 10, low / 10, low % 10, q / 10, q % 10,
             mo_slow, mo_slow * 100 / mo_n);
        mo_said = mo_n;
    }
    if (session)
        mo_n = mo_slow = mo_said = 0;
}

static void scr_window(uint64_t end) /* slock held */
{
    uint64_t d = end > sc.w0 ? end - sc.w0 : 0;
    if (!sc.n || !d)
        return;
    uint32_t f = fps10(sc.n, d);
    slog("screen %s fps=%u.%u frames=%u in %llu.%02llus kB/s=%llu gap_max=%ums in_avg=%llu.%llums in_max=%u.%ums "
         "lead_avg=%llums nolead=%u err=%u total=%llu",
         sc.src_win ? sc.src_win : "?", f / 10, f % 10, sc.n, (unsigned long long)(d / 1000000), (unsigned long long)(d % 1000000 / 10000),
         (unsigned long long)(sc.bytes * 1000 / d), sc.gap_max / 1000, (unsigned long long)(sc.in_sum / sc.n / 1000),
         (unsigned long long)(sc.in_sum / sc.n % 1000 / 100), sc.in_max / 1000, sc.in_max % 1000 / 100,
         (unsigned long long)(sc.n > sc.nolead ? sc.lead_sum / (sc.n - sc.nolead) / 1000000 : 0), sc.nolead, sc.err,
         (unsigned long long)sc.total);
    mo_window(sc.src_win, f, d >= 1500000 ? sc.bytes * 1000 / d : 0); /* a short last window is no sample */
    if (++sg_wins >= SG_WINS) {
        sg_flush(sc.src_win);
        mo_print(" so-far", 0);
    }
    if (sc.src_win && !strcmp(sc.src_win, "wireless"))
        tf_window(d);
    sc.r_win++;
    if (f < 500)
        sc.r_slow++;
    if (!sc.r_worst10 || f + 1 < sc.r_worst10)
        sc.r_worst10 = f + 1;
    if (f >= 200) {
        sc.r_bn += sc.n;
        sc.r_bd += d;
    }
    sc.n = sc.err = sc.nolead = sc.gap_max = sc.in_max = 0;
    sc.bytes = sc.in_sum = sc.lead_sum = 0;
}

static void scr_summary(const char *what, uint64_t end) /* slock held */
{
    uint64_t d = end > sc.r0 ? end - sc.r0 : 0;
    if (!sc.rn || !d || !sc.r_win)
        return;
    uint32_t f = fps10(sc.rn, d), wst = sc.r_worst10 ? sc.r_worst10 - 1 : 0, fb = fps10(sc.r_bn, sc.r_bd);
    slog("screen %s run %s: %llu frames in %llu.%llu s = %u.%u fps average; busy 2-s windows (20 fps or more) %u.%u fps "
         "average; worst window %u.%u fps; windows under 50 fps: %u of %u",
         sc.src_run ? sc.src_run : "?", what, (unsigned long long)sc.rn, (unsigned long long)(d / 1000000),
         (unsigned long long)(d % 1000000 / 100000), f / 10, f % 10, fb / 10, fb % 10,
         wst / 10, wst % 10, sc.r_slow, sc.r_win);
}

static void scr_count(uint64_t t0, uint64_t t1, uint64_t len, uint64_t lead_ns, int r)
{
    if (!t0 || !t1)
        return;
    pthread_mutex_lock(&slock);
    if (sc.last && t0 >= sc.last && t0 - sc.last >= SCR_PAUSE_US) { /* a pause ended the last run */
        scr_window(sc.last);
        scr_summary("ended", sc.last);
        sg_end(sc.src_win, 0);
        mo_print(" so-far", 0);
        slog("screen pause: no frame for %llu.%llu s", (unsigned long long)((t0 - sc.last) / 1000000),
             (unsigned long long)((t0 - sc.last) % 1000000 / 100000));
        sc.last = 0;
    }
    if (!sc.last) { /* the first frame of a run */
        sc.w0 = sc.r0 = t0;
        sc.rn = sc.r_win = sc.r_slow = sc.r_worst10 = 0;
        sc.r_bn = sc.r_bd = 0;
        sc.src_run = sc.src_win = scr_src();
        slog("screen %s frames start (total so far %llu)", sc.src_run, (unsigned long long)sc.total);
        if (sg_src && strcmp(sg_src, sc.src_run)) /* another source: a new session's counts */
            memset(&sg_t, 0, sizeof sg_t);
        sg_src = sc.src_run;
    } else if (t0 - sc.w0 >= SCR_WIN_US) {
        scr_window(t0);
        if (sc.r_win % SCR_SUM_WINS == 0)
            scr_summary("so far", t0);
        sc.w0 = t0;
        sc.src_win = scr_src();
    }
    if (sc.last && t0 > sc.last && t0 - sc.last > sc.gap_max)
        sc.gap_max = (uint32_t)(t0 - sc.last);
    sg_frame(t0, sc.last && t0 > sc.last ? t0 - sc.last : 0, len, lead_ns);
    uint64_t in = t1 >= t0 ? t1 - t0 : 0;
    sc.n++;
    sc.rn++;
    sc.total++;
    sc.bytes += len;
    sc.in_sum += in;
    if (in > sc.in_max)
        sc.in_max = in > 0xffffffffULL ? 0xffffffffU : (uint32_t)in;
    if (lead_ns)
        sc.lead_sum += lead_ns;
    else
        sc.nolead++;
    if (r)
        sc.err++;
    sc.last = t0;
    pthread_mutex_unlock(&slock);
}

/* the end of a session (ActivateNetwork off): the open window and the run summary now, not at the next frame */
static void screen_flush(const char *why)
{
    if (!s_real)
        return;
    pthread_mutex_lock(&slock);
    if (sc.last) {
        scr_window(sc.last);
        scr_summary("ended", sc.last);
        sg_end(sc.src_win, 1);
        mo_print(" total session", 1);
        slog("screen frames stopped (%s); total %llu", why, (unsigned long long)sc.total);
        sc.last = 0;
    } else if (sg_t.n) {
        sg_print(sg_src, " total session", &sg_t);
        memset(&sg_t, 0, sizeof sg_t);
        sg_src = 0;
    }
    if (mo_n) {
        mo_said = 0;
        mo_print(" total session", 1);
    }
    pthread_mutex_unlock(&slock);
}

static int scr_hook(w a, w b, w c, w d, w e, w f)
{
    uint64_t t0 = mono_us();
    int r = s_real(a, b, c, d, e, f);
    uint64_t t1 = mono_us();
#if UINTPTR_MAX == 0xffffffffU
    uint64_t lead = (uint64_t)e | ((uint64_t)f << 32); /* the stack words, little-endian */
#else
    uint64_t lead = d;
#endif
    scr_count(t0, t1, c, lead, r);
    return r;
}

#if defined(__arm__)
#define SCR_JUMP_SLOT 22 /* R_ARM_JUMP_SLOT */
#elif defined(__aarch64__)
#define SCR_JUMP_SLOT 1026 /* R_AARCH64_JUMP_SLOT */
#elif defined(__x86_64__)
#define SCR_JUMP_SLOT 7 /* R_X86_64_JUMP_SLOT */
#endif
#if UINTPTR_MAX == 0xffffffffU
#define SCR_RSYM(i) ((i) >> 8)
#define SCR_RTYPE(i) ((i) & 0xff)
#else
#define SCR_RSYM(i) ((i) >> 32)
#define SCR_RTYPE(i) ((i) & 0xffffffff)
#endif

struct scr_find {
    const char *lib, *sym;
    int found;
    void **slot;
    const char *why;
    uintptr_t lo, hi, xlo, xhi; /* the library's mapped range, and the executable part (PLT) */
    int main_prog;              /* lib is ignored: the main program (dl_iterate_phdr's first entry) */
};

static int scr_in(struct scr_find *f, uintptr_t a, uintptr_t len) { return a >= f->lo && a < f->hi && len <= f->hi - a; }

/* ld.so may have relocated the dynamic section's pointers in place (glibc on ARM does): take the value if it lies in
 * the library, else add the load address. */
static uintptr_t scr_ptr(struct scr_find *f, uintptr_t base, uintptr_t v)
{
    if (scr_in(f, v, 1))
        return v;
    return scr_in(f, base + v, 1) ? base + v : 0;
}

static int scr_phdr(struct dl_phdr_info *in, size_t size, void *arg)
{
    struct scr_find *f = arg;
    const char *nm = in->dlpi_name ? in->dlpi_name : "";
    if (f->main_prog) { /* the first entry is the program itself, with an empty name */
        if (nm[0]) {
            f->found = 1;
            f->why = "the first loaded object is not the main program";
            return 1;
        }
    } else {
        size_t ln = strlen(nm), lw = strlen(f->lib);
        if (ln < lw || strcmp(nm + ln - lw, f->lib) || (ln > lw && nm[ln - lw - 1] != '/'))
            return 0;
    }
    f->found++;
    if (f->found > 1) {
        f->why = "library mapped twice";
        return 1;
    }
    uintptr_t base = in->dlpi_addr;
    const ElfW(Phdr) *dynp = 0;
    f->lo = ~(uintptr_t)0;
    f->hi = 0;
    for (int i = 0; i < in->dlpi_phnum; i++) {
        const ElfW(Phdr) *p = &in->dlpi_phdr[i];
        if (p->p_type == PT_LOAD) {
            uintptr_t a = base + p->p_vaddr, e = a + p->p_memsz;
            if (a < f->lo)
                f->lo = a;
            if (e > f->hi)
                f->hi = e;
            if (p->p_flags & PF_X) {
                f->xlo = a;
                f->xhi = e;
            }
        } else if (p->p_type == PT_DYNAMIC)
            dynp = p;
    }
    if (!dynp || f->hi <= f->lo) {
        f->why = "no dynamic section";
        return 1;
    }
    uintptr_t strtab = 0, symtab = 0, jmprel = 0, strsz = 0, pltsz = 0, syment = sizeof(ElfW(Sym));
    long pltrel = 0;
    for (const ElfW(Dyn) *d = (const ElfW(Dyn) *)(base + dynp->p_vaddr); d->d_tag != DT_NULL; d++)
        switch (d->d_tag) {
        case DT_STRTAB: strtab = scr_ptr(f, base, d->d_un.d_ptr); break;
        case DT_SYMTAB: symtab = scr_ptr(f, base, d->d_un.d_ptr); break;
        case DT_JMPREL: jmprel = scr_ptr(f, base, d->d_un.d_ptr); break;
        case DT_STRSZ: strsz = d->d_un.d_val; break;
        case DT_PLTRELSZ: pltsz = d->d_un.d_val; break;
        case DT_PLTREL: pltrel = (long)d->d_un.d_val; break;
        case DT_SYMENT: syment = d->d_un.d_val; break;
        }
    uintptr_t relsz = pltrel == DT_REL ? sizeof(ElfW(Rel)) : pltrel == DT_RELA ? sizeof(ElfW(Rela)) : 0;
    if (!strtab || !symtab || !jmprel || !strsz || !pltsz || !relsz || syment != sizeof(ElfW(Sym)) ||
        !scr_in(f, jmprel, pltsz) || !scr_in(f, strtab, strsz)) {
        f->why = "dynamic section not as expected";
        return 1;
    }
    size_t sl = strlen(f->sym);
    for (uintptr_t o = 0; o + relsz <= pltsz; o += relsz) {
        const ElfW(Rel) *r = (const ElfW(Rel) *)(jmprel + o); /* Rela starts the same way */
        uintptr_t k = SCR_RSYM((uintptr_t)r->r_info);
        if (SCR_RTYPE((uintptr_t)r->r_info) != SCR_JUMP_SLOT || !k)
            continue;
        const ElfW(Sym) *sy = (const ElfW(Sym) *)(symtab + k * sizeof(ElfW(Sym)));
        if (!scr_in(f, (uintptr_t)sy, sizeof *sy) || sy->st_name >= strsz || strsz - sy->st_name <= sl)
            continue;
        if (memcmp((const char *)strtab + sy->st_name, f->sym, sl + 1))
            continue;
        uintptr_t a = base + r->r_offset;
        if (!scr_in(f, a, sizeof(void *)) || (a & (sizeof(void *) - 1))) {
            f->why = "import slot outside the library";
            return 1;
        }
        /* writable without mprotect: inside a writable LOAD segment, not inside RELRO */
        int wr = 0;
        for (int i = 0; i < in->dlpi_phnum; i++) {
            const ElfW(Phdr) *p = &in->dlpi_phdr[i];
            uintptr_t pa = base + p->p_vaddr, pe = pa + p->p_memsz;
            if (a >= pa && a < pe) {
                if (p->p_type == PT_LOAD && (p->p_flags & PF_W))
                    wr |= 1;
                if (p->p_type == PT_GNU_RELRO)
                    wr |= 2;
            }
        }
        if (wr != 1) {
            f->why = wr & 2 ? "import slot read-only after start (RELRO)" : "import slot not writable";
            return 1;
        }
        f->slot = (void **)a;
        return 1;
    }
    f->why = "no import slot for the symbol";
    return 1;
}

static int scr_done;

static void screen_install(void)
{
    char why[200] = "", comm[32] = "";
    const char *how = "";
    pthread_mutex_lock(&lock);
    int first = !scr_done;
    scr_done = 1;
    pthread_mutex_unlock(&lock);
    if (!first)
        return;
    pthread_mutex_lock(&loglock);
    int on = screen_on;
    pthread_mutex_unlock(&loglock);
    if (read_small("/proc/self/comm", comm, sizeof comm) > 0)
        comm[strcspn(comm, "\n")] = 0;
#ifndef SCR_JUMP_SLOT
    snprintf(why, sizeof why, "not built for this processor");
#else
    if (!on)
        snprintf(why, sizeof why, "off (screenfps=0 in plugin.conf)");
    else if (access(SCREEN_OFF, F_OK) == 0)
        snprintf(why, sizeof why, "off (wcp-noscreenfps stored with wcp-normal)");
    else if (strcmp(comm, "carplayd"))
        snprintf(why, sizeof why, "not inside carplayd (%s)", comm[0] ? comm : "?");
    if (!why[0]) {
        struct scr_find f = {"libAirPlaySupport.so", "CarPlayScreenProcessData", 0, 0, 0, 0, 0, 0, 0, 0};
        dl_iterate_phdr(scr_phdr, &f);
        void *ph = dlopen("libCarPlayPlatform.so", RTLD_LAZY | RTLD_NOLOAD);
        void *real = ph ? dlsym(ph, f.sym) : 0;
        void *glob = dlsym(RTLD_DEFAULT, f.sym);
        Dl_info me, ri;
        void *pin = 0;
        if (!f.found)
            snprintf(why, sizeof why, "%s not loaded", f.lib);
        else if (!f.slot)
            snprintf(why, sizeof why, "%s: %s", f.lib, f.why ? f.why : "?");
        else if (!real)
            snprintf(why, sizeof why, "%s not found in libCarPlayPlatform.so", f.sym);
        else if (real != glob)
            snprintf(why, sizeof why, "%s is taken from another library first (%p, not %p)", f.sym, glob, real);
        else if (real == (void *)scr_hook)
            snprintf(why, sizeof why, "already counting");
        else if (!dladdr(real, &ri) || !ri.dli_fname || !strstr(ri.dli_fname, "libCarPlayPlatform.so"))
            snprintf(why, sizeof why, "%s does not lie in libCarPlayPlatform.so", f.sym);
        else {
            void *cur = *(void *volatile *)f.slot;
            if (cur == real)
                how = "bound";
            else if ((uintptr_t)cur >= f.xlo && (uintptr_t)cur < f.xhi)
                how = "not bound yet";
            else
                snprintf(why, sizeof why, "import slot points elsewhere (%p): someone else hooks it", cur);
        }
        /* keep this file mapped for good (libCarPlayPlatform.so never unloads it; this makes sure) */
        if (!why[0] && (!dladdr((void *)scr_hook, &me) || !me.dli_fname ||
                        !(pin = dlopen(me.dli_fname, RTLD_LAZY | RTLD_NOLOAD | RTLD_NODELETE))))
            snprintf(why, sizeof why, "cannot pin the plug-in in memory");
        if (!why[0]) {
            s_real = (scr_t)real;
            __sync_synchronize();
            *(void *volatile *)f.slot = (void *)scr_hook; /* one aligned word: atomic */
            __sync_synchronize();
            note("screen counter ON: %s's import slot for %s (%s) -> counter -> libCarPlayPlatform.so; lines every 2 s "
                 "with frames in %s",
                 f.lib, f.sym, how, SCREEN_LOG);
            slog("screen counter on in carplayd (pid %d): one line per 2 s with frames; src cable = no wireless "
                 "session flag",
                 (int)getpid());
        }
        (void)pin; /* the extra reference is kept on purpose */
        if (ph)
            dlclose(ph); /* NOLOAD: only drops the reference just taken */
    }
#endif
    if (why[0])
        note("screen counter not installed: %s", why);
}

/* ---------- the touch shortcut ("touchfast"; wireless only) ----------
 *
 * Without it, over Wi-Fi every touch report is built into a request by carplayd's main thread (a dictionary, a binary
 * plist, an HTTP request), sent to the translator (wcpd) over loopback TCP, and the iPhone's answer parsed again; about
 * 2-2.6 ms of carplayd's CPU per report, measured on the radio. Here the wrapper points carplayd's own
 * import slot (GOT) for HIDDevicePostReport, found by symbol name at run time (no addresses), at tf_hook. wcpd
 * (src/wcpd/src/translate/touchfast.rs) builds the same request from carplayd's own earlier requests and sends it.
 *   - Installed only at a WIRELESS decision (ActivateNetwork) whose flag file has "touchfast=on|shadow|off" (wcpd
 *     writes it; an older wcpd: nothing), only in carplayd, only when the slot is found, writable, and unbound or
 *     bound to libAirPlaySupport.so's own function. Given back at the next stock decision (a cable): a cable session
 *     never runs through it.
 *   - on/shadow: one connection per wireless decision to wcpd's abstract SOCK_SEQPACKET socket "wcp-touchfast" with a
 *     hello carrying the flag's nonce. Per report, under one lock (so the numbering is the order carplayd queues them):
 *     a device + length wcpd said is "live" (on only) -> sent to wcpd, return 0 (what the real function returns once
 *     it has queued the report); anything else -> a numbered notice to wcpd, then the real function. Every send is
 *     MSG_DONTWAIT | MSG_NOSIGNAL: nothing here ever waits or raises a signal in carplayd.
 *   - Any failure (a send, the real call, wcpd's stop, a report over 255 bytes, more than 32 devices) -> "sticky
 *     stock": the real function for this report and every later one until the next wireless decision. Never a
 *     report dropped, never one sent twice.
 *   - off (card wcp-notouchfast): the hook only counts and times (no socket): the before/after drive.
 *   - Measurement (all three modes): reports, fast/stock, the hand-off's own thread CPU (CLOCK_THREAD_CPUTIME_ID
 *     around our send or the real call), and every 2-s screen window the CPU time of each carplayd thread (main,
 *     gcd-work, gcd-select, screen, audio, rest; per-thread CPU clocks) as one "cpu" line in WCP_TMP/screen.log.
 *     No file is written from the hook itself. Log lines start with "touchfast:". */

#include <stddef.h>
#include <sys/socket.h>
#include <sys/un.h>

#define TF_SOCK "wcp-touchfast"
#define TF_HDR 16
#define TF_MAXR 255
#define TF_DEVS 32
#define TF_LIVE 64
enum { TFK_HELLO = 1, TFK_FAST = 2, TFK_NOTICE = 3, TFK_OFF = 4, TFK_LIVE = 0x11, TFK_STOP = 0x12 };
enum { TFM_OFF = 0, TFM_ON = 1, TFM_SHADOW = 2 };

typedef int (*tf_post_t)(void *, const void *, size_t);
static tf_post_t tf_real;         /* libAirPlaySupport.so's HIDDevicePostReport */
static void **tf_slot;            /* carplayd's import slot for it */
static void *tf_saved;            /* what the slot held before */
static int tf_on;                 /* the slot points at tf_hook (tf_mu) */
static pthread_mutex_t tf_mu = PTHREAD_MUTEX_INITIALIZER;
static int tf_mode;               /* TFM_* of the latest wireless decision (tf_mu) */
static int tf_fd = -1;            /* the connection to wcpd (tf_mu) */
static uint32_t tf_seq;           /* the next message number (tf_mu) */
static const char *tf_broken;     /* sticky stock: why (tf_mu); 0 = not */
static int tf_said_broken;        /* logged from the window (screen thread) */
static void *tf_dev[TF_DEVS];     /* device -> id (index + 1), for the life of carplayd */
static int tf_ndev;
static struct { uint32_t dev; uint32_t len; } tf_live[TF_LIVE];
static int tf_nlive;
/* counters: the session's (since the wireless decision) and the window's; atomics written under tf_mu */
static unsigned long tf_posts, tf_nfast, tf_nstock, tf_w_posts, tf_w_fast, tf_w_stock;
static unsigned long long tf_w_fast_ns, tf_w_stock_ns, tf_w_max_ns;
static uint32_t tf_fnv = 0x811c9dc5u; /* FNV-1a 32 over [length][bytes] of every report posted (the fake iPhone's) */

static uint64_t tf_thread_ns(void) /* this thread's CPU time (raw syscall: glibc 2.13 keeps clock_gettime in librt) */
{
    struct timespec ts;
    if (syscall(SYS_clock_gettime, CLOCK_THREAD_CPUTIME_ID, &ts) != 0)
        return 0;
    return (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
}

static int tf_send(int kind, uint32_t dev, const void *p, size_t len) /* tf_mu held; 0 = sent whole */
{
    unsigned char b[TF_HDR + TF_MAXR + 1];
    if (tf_fd < 0 || len > TF_MAXR + 1)
        return -1;
    memcpy(b, "WTF1", 4);
    b[4] = (unsigned char)kind;
    b[5] = 0;
    b[6] = (unsigned char)(len & 0xff);
    b[7] = (unsigned char)(len >> 8);
    uint32_t q = tf_seq++;
    for (int i = 0; i < 4; i++) {
        b[8 + i] = (unsigned char)(q >> (8 * i));
        b[12 + i] = (unsigned char)(dev >> (8 * i));
    }
    if (len)
        memcpy(b + TF_HDR, p, len);
    ssize_t n = send(tf_fd, b, TF_HDR + len, MSG_DONTWAIT | MSG_NOSIGNAL);
    return n == (ssize_t)(TF_HDR + len) ? 0 : -1;
}

static void tf_break(const char *why) /* tf_mu held: sticky stock until the next wireless decision */
{
    if (tf_broken)
        return;
    tf_broken = why;
    if (tf_fd >= 0)
        tf_send(TFK_OFF, 0, why, strlen(why) > 100 ? 100 : strlen(why)); /* best effort */
}

static void tf_control(void) /* tf_mu held: wcpd's LIVE / STOP messages, never waits */
{
    unsigned char b[256];
    while (tf_fd >= 0 && !tf_broken) {
        ssize_t n = recv(tf_fd, b, sizeof b, MSG_DONTWAIT);
        if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR))
            return;
        if (n <= 0) {
            tf_break("wcpd closed the connection");
            return;
        }
        if (n < TF_HDR || memcmp(b, "WTF1", 4)) {
            tf_break("a bad message from wcpd");
            return;
        }
        uint32_t dev = b[12] | (uint32_t)b[13] << 8 | (uint32_t)b[14] << 16 | (uint32_t)b[15] << 24;
        uint32_t len = b[6] | (uint32_t)b[7] << 8;
        if (b[4] == TFK_LIVE && tf_nlive < TF_LIVE)
            tf_live[tf_nlive].dev = dev, tf_live[tf_nlive++].len = len;
        else if (b[4] == TFK_STOP)
            tf_break("wcpd stopped it");
    }
}

static int tf_is_live(uint32_t dev, size_t len)
{
    for (int i = 0; i < tf_nlive; i++)
        if (tf_live[i].dev == dev && tf_live[i].len == len)
            return 1;
    return 0;
}

static uint32_t tf_dev_id(void *dev) /* 0 = table full */
{
    for (int i = 0; i < tf_ndev; i++)
        if (tf_dev[i] == dev)
            return (uint32_t)i + 1;
    if (tf_ndev >= TF_DEVS)
        return 0;
    tf_dev[tf_ndev++] = dev;
    return (uint32_t)tf_ndev;
}

static int tf_hook(void *dev, const void *p, size_t len)
{
    uint64_t c0 = tf_thread_ns();
    pthread_mutex_lock(&tf_mu);
    tf_posts++;
    tf_w_posts++;
    if (p && len <= TF_MAXR) {
        unsigned char l = (unsigned char)len;
        tf_fnv = (tf_fnv ^ l) * 0x01000193u;
        for (size_t i = 0; i < len; i++)
            tf_fnv = (tf_fnv ^ ((const unsigned char *)p)[i]) * 0x01000193u;
    }
    int fast = 0;
    if (tf_fd >= 0 && !tf_broken)
        tf_control(); /* wcpd's LIVE / STOP first: a stop read here already applies to this report */
    if (tf_fd >= 0 && !tf_broken) {
        uint32_t id = tf_dev_id(dev);
        if (!p || !len || len > TF_MAXR || !id) {
            tf_break(!id ? "more HID devices than the table holds" : "a report longer than 255 bytes (or empty)");
        } else if (tf_mode == TFM_ON && tf_is_live(id, len)) {
            if (tf_send(TFK_FAST, id, p, len) == 0)
                fast = 1;
            else
                tf_break(errno == EAGAIN || errno == EWOULDBLOCK ? "the socket to wcpd was full" : "a send to wcpd failed");
        } else if (tf_send(TFK_NOTICE, id, p, len) != 0) {
            tf_break(errno == EAGAIN || errno == EWOULDBLOCK ? "the socket to wcpd was full" : "a notice to wcpd failed");
        }
    }
    int r = 0;
    if (fast) {
        tf_nfast++;
        tf_w_fast++;
    } else {
        r = tf_real(dev, p, len); /* the stock path, still in the same order (under tf_mu) */
        tf_nstock++;
        tf_w_stock++;
        if (r != 0 && tf_fd >= 0 && !tf_broken)
            tf_break("the real HIDDevicePostReport failed after its notice");
    }
    uint64_t c1 = tf_thread_ns();
    uint64_t d = c1 >= c0 ? c1 - c0 : 0;
    if (fast)
        tf_w_fast_ns += d;
    else
        tf_w_stock_ns += d;
    if (d > tf_w_max_ns)
        tf_w_max_ns = d;
    pthread_mutex_unlock(&tf_mu);
    return r;
}

/* The slot and the real function; 0 = ready, else why not. */
static const char *tf_prepare(char *why, int wsize)
{
    char comm[32] = "";
    if (read_small("/proc/self/comm", comm, sizeof comm) <= 0)
        return "cannot read the process name";
    comm[strcspn(comm, "\n")] = 0;
    if (strcmp(comm, SE_PROC))
        return "not inside " SE_PROC;
#ifndef SCR_JUMP_SLOT
    return "not built for this processor";
#else
    Dl_info me;
    if (!dladdr((void *)tf_hook, &me) || !me.dli_fname || !dlopen(me.dli_fname, RTLD_LAZY | RTLD_NOLOAD | RTLD_NODELETE))
        return "cannot pin this file in memory";
    void *aps = dlopen(SE_SUPPORT, RTLD_LAZY | RTLD_NOLOAD);
    void *real = aps ? dlsym(aps, "HIDDevicePostReport") : 0;
    Dl_info ri;
    const char *fn = (real && dladdr(real, &ri) && ri.dli_fname) ? ri.dli_fname : "";
    size_t ln = strlen(fn), lw = strlen(SE_SUPPORT);
    if (!real || ln < lw || strcmp(fn + ln - lw, SE_SUPPORT))
        return "HIDDevicePostReport not found in " SE_SUPPORT;
    struct scr_find f;
    memset(&f, 0, sizeof f);
    f.lib = "";
    f.sym = "HIDDevicePostReport";
    f.main_prog = 1;
    dl_iterate_phdr(scr_phdr, &f);
    if (!f.found || !f.slot) {
        snprintf(why, wsize, "carplayd's import slot: %s", f.why ? f.why : "not found");
        return why;
    }
    void *cur = *(void *volatile *)f.slot;
    if (cur != real && !((uintptr_t)cur >= f.xlo && (uintptr_t)cur < f.xhi)) {
        snprintf(why, wsize, "the import slot points elsewhere (%p): someone else hooks it", cur);
        return why;
    }
    tf_real = (tf_post_t)real;
    tf_slot = f.slot;
    tf_saved = cur;
    return 0;
#endif
}

static void tf_close_locked(void)
{
    if (tf_fd >= 0)
        close(tf_fd);
    tf_fd = -1;
}

/* ActivateNetwork decided WIRELESS. */
static void tf_wireless(void)
{
    char b[256], mode[16] = "", nonce[40] = "", why[160] = "";
    if (read_small(FLAG_PATH, b, sizeof b) <= 0)
        b[0] = 0;
    int have = se_field(b, "touchfast", mode, sizeof mode);
    se_field(b, "tfnonce", nonce, sizeof nonce);
    if (!have) {
        say("touchfast: not asked for by the translator (an older wcpd): touch reports as before");
        return;
    }
    int m = !strcmp(mode, "on") ? TFM_ON : !strcmp(mode, "shadow") ? TFM_SHADOW : TFM_OFF;
    pthread_mutex_lock(&tf_mu);
    const char *no = tf_on ? 0 : tf_prepare(why, sizeof why);
    if (!no && !tf_on) {
        __atomic_store_n(tf_slot, (void *)tf_hook, __ATOMIC_SEQ_CST);
        tf_on = 1;
    }
    tf_close_locked();
    tf_mode = m;
    tf_broken = 0;
    tf_said_broken = 0;
    tf_nlive = 0;
    tf_ndev = 0; /* device ids per wireless decision (wcpd learns per connection) */
    tf_seq = 1;
    tf_posts = tf_nfast = tf_nstock = 0;
    tf_fnv = 0x811c9dc5u;
    const char *conn = "no connection (mode off: counting only)";
    if (!no && m != TFM_OFF) {
        /* non-blocking from the start: connect() to a full backlog fails at once instead of waiting under tf_mu */
        int fd = socket(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC | SOCK_NONBLOCK, 0);
        struct sockaddr_un a;
        memset(&a, 0, sizeof a);
        a.sun_family = AF_UNIX;
        memcpy(a.sun_path + 1, TF_SOCK, sizeof TF_SOCK - 1);
        socklen_t al = (socklen_t)(offsetof(struct sockaddr_un, sun_path) + 1 + sizeof TF_SOCK - 1);
        unsigned char h[64];
        uint32_t pid = (uint32_t)getpid();
        memcpy(h, &pid, 4);
        size_t nl = strlen(nonce);
        memcpy(h + 4, nonce, nl);
        if (fd < 0 || connect(fd, (struct sockaddr *)&a, al) != 0) {
            conn = "cannot connect to wcpd's socket: touch reports as before";
            if (fd >= 0)
                close(fd);
        } else {
            tf_fd = fd;
            if (tf_send(TFK_HELLO, 0, h, 4 + nl) != 0) {
                conn = "the hello to wcpd failed: touch reports as before";
                tf_close_locked();
            } else {
                conn = "connected to wcpd";
            }
        }
    }
    pthread_mutex_unlock(&tf_mu);
    if (no)
        note("touchfast: hook NOT installed (%s): touch reports as before", no);
    else
        note("touchfast: hook on (carplayd's HIDDevicePostReport slot), mode %s; %s", mode, conn);
}

/* ActivateNetwork decided stock (a cable, or no wireless flag): the slot goes back. */
static void tf_stock(const char *why)
{
    pthread_mutex_lock(&tf_mu);
    int was = tf_on;
    if (tf_on) {
        __atomic_store_n(tf_slot, tf_saved, __ATOMIC_SEQ_CST);
        tf_on = 0;
    }
    tf_close_locked();
    pthread_mutex_unlock(&tf_mu);
    if (was)
        note("touchfast: hook off, carplayd's HIDDevicePostReport slot given back (%s)", why);
}

/* ActivateNetwork(off): the session's numbers; the connection closes and the slot goes back (the next session starts
 * stock; only a wireless decision puts the hook in again). */
static void tf_session_end(void)
{
    pthread_mutex_lock(&tf_mu);
    int on = tf_on;
    if (tf_on) {
        __atomic_store_n(tf_slot, tf_saved, __ATOMIC_SEQ_CST);
        tf_on = 0;
    }
    unsigned long n = tf_posts, f = tf_nfast, s = tf_nstock;
    uint32_t h = tf_fnv;
    const char *br = tf_broken;
    int m = tf_mode;
    tf_close_locked();
    pthread_mutex_unlock(&tf_mu);
    if (on)
        note("touchfast: session end, slot given back (mode %s): posted %lu reports fnv1a %08x; %lu sent by wcpd, %lu through carplayd%s%s",
             m == TFM_ON ? "on" : m == TFM_SHADOW ? "shadow" : "off", n, h, f, s, br ? "; stopped: " : "", br ? br : "");
}

/* ---- carplayd's thread CPU per 2-s screen window (screen thread, slock held; wireless sessions only) ---- */

enum { TC_MAIN, TC_GCD, TC_SEL, TC_SCR, TC_AUD, TC_OTHER, TC_N };
static struct { int tid; int cls; uint64_t ns; } tf_thr[96];
static int tf_nthr;

static int tf_cls(int tid)
{
    char p[64], c[32] = "";
    if (tid == (int)getpid())
        return TC_MAIN;
    snprintf(p, sizeof p, "/proc/self/task/%d/comm", tid);
    if (read_small(p, c, sizeof c) <= 0)
        return TC_OTHER;
    if (!strncmp(c, "gcd-work", 8))
        return TC_GCD;
    if (!strncmp(c, "gcd-select", 10))
        return TC_SEL;
    if (!strncmp(c, "AirPlayScreen", 13))
        return TC_SCR;
    if (strstr(c, "Audio"))
        return TC_AUD;
    return TC_OTHER;
}

static void tf_window(uint64_t d_us)
{
    if (!__atomic_load_n(&tf_on, __ATOMIC_RELAXED))
        return; /* not installed: no wireless decision of a touchfast wcpd yet */
    uint64_t sum[TC_N] = {0};
    DIR *dir = opendir("/proc/self/task");
    struct dirent *de;
    while (dir && (de = readdir(dir))) {
        if (de->d_name[0] < '0' || de->d_name[0] > '9')
            continue;
        const char *q = de->d_name;
        int tid = (int)parse_ul(&q);
        struct timespec ts;
        clockid_t cid = (clockid_t)((~(unsigned)tid << 3) | 6); /* CPUCLOCK_PERTHREAD | CPUCLOCK_SCHED */
        if (syscall(SYS_clock_gettime, cid, &ts) != 0)
            continue;
        uint64_t ns = (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
        int k;
        for (k = 0; k < tf_nthr && tf_thr[k].tid != tid; k++)
            ;
        if (k == tf_nthr) {
            if (tf_nthr >= (int)(sizeof tf_thr / sizeof tf_thr[0]))
                continue;
            tf_thr[k].tid = tid;
            tf_thr[k].cls = tf_cls(tid);
            tf_thr[k].ns = ns; /* first sight: counted from the next window on */
            tf_nthr++;
            continue;
        }
        sum[tf_thr[k].cls] += ns >= tf_thr[k].ns ? ns - tf_thr[k].ns : 0;
        tf_thr[k].ns = ns;
    }
    if (dir)
        closedir(dir);
    pthread_mutex_lock(&tf_mu);
    unsigned long n = tf_w_posts, f = tf_w_fast, s = tf_w_stock;
    unsigned long long fns = tf_w_fast_ns, sns = tf_w_stock_ns, mx = tf_w_max_ns;
    tf_w_posts = tf_w_fast = tf_w_stock = 0;
    tf_w_fast_ns = tf_w_stock_ns = tf_w_max_ns = 0;
    const char *br = tf_broken;
    int m = tf_mode;
    int link = tf_fd >= 0;
    pthread_mutex_unlock(&tf_mu);
    uint64_t tot = 0;
    for (int i = 0; i < TC_N; i++)
        tot += sum[i];
#define TF_MS(x) (unsigned)((x) / 1000000), (unsigned)((x) / 100000 % 10)
    slog("cpu wireless %llu.%02llus carplayd ms: main=%u.%u gcd-work=%u.%u gcd-select=%u.%u screen=%u.%u audio=%u.%u "
         "other=%u.%u all=%u.%u (%u%% of the core); touch reports=%lu (%lu.%lu/s) fast=%lu stock=%lu hand-off us "
         "fast=%llu stock=%llu max=%llu; main us per report=%llu; touchfast %s%s",
         (unsigned long long)(d_us / 1000000), (unsigned long long)(d_us % 1000000 / 10000), TF_MS(sum[TC_MAIN]),
         TF_MS(sum[TC_GCD]), TF_MS(sum[TC_SEL]), TF_MS(sum[TC_SCR]), TF_MS(sum[TC_AUD]), TF_MS(sum[TC_OTHER]),
         TF_MS(tot), d_us ? (unsigned)(tot / 10 / d_us) : 0, n, d_us ? (unsigned long)(n * 1000000ULL / d_us) : 0UL,
         d_us ? (unsigned long)(n * 10000000ULL / d_us % 10) : 0UL, f, s, f ? fns / f / 1000 : 0, s ? sns / s / 1000 : 0, mx / 1000,
         n ? (unsigned long long)(sum[TC_MAIN] / n / 1000) : 0,
         m == TFM_ON ? "on" : m == TFM_SHADOW ? "shadow" : "off", br ? " (stopped)" : link ? "" : m == TFM_OFF ? "" : " (no connection)");
#undef TF_MS
    if (br && !tf_said_broken) {
        tf_said_broken = 1;
        slog("touchfast: stopped for this session, every touch report through carplayd: %s", br);
    }
}

/* ---------- carplayd's own Bonjour record kept off the Wi-Fi ("bonjour"; wireless only) ----------
 *
 * carplayd's AirPlay server (libAirPlay.so) registers its "_airplay._tcp." record through its own import slot (GOT) for
 * DNSServiceRegister, with interface index 0 = every interface, because the device plug-in gets no interface name (the
 * car: "Init ifname=(null)"). During a wireless session that put carplayd's record, with carplayd's port, on our Wi-Fi
 * next to the translator's own (a second AirPlay receiver at our address). Here, at a WIRELESS decision whose flag file
 * carries "bjlocal=1" (wcpd writes it unless the card switch wcp-bjstock is set; an older wcpd: nothing), the wrapper
 * points that slot at bj_hook, found by symbol name at run time (no addresses). The rules are in bjrule.h:
 *   - "_airplay._tcp." on every interface -> LocalOnly (never sent on any interface; the translator dials carplayd at
 *     127.0.0.1 and nothing on the radio browses for the record); any other type or a named interface: unchanged;
 *   - LocalOnly refused for its index (BadParam, BadInterfaceIndex, Unsupported) -> the same call again with
 *     libAirPlay's own index: the stock behaviour, never carplayd without a record because of us; logged ("fallback").
 *     Any other error (e.g. the mDNS daemon not running) goes back to libAirPlay as it is (it retries by itself);
 *   - one line per register call: name, type, port, flags, TXT size, the interface before -> after, the result.
 * The slot goes back AT ONCE at every other exit of CarPlayDeviceActivateNetwork (off, the early stock exit, the stock
 * decision), at a WIRELESS decision whose flag does not ask for it, and at DeInit: a cable session registers through
 * the real function with libAirPlay's own arguments (carplayd registers only at its server start, which comes after that
 * session's own decision; it deregisters at the stop, before the off). That order is VW's carplayd: CarPlayStop stops
 * the AirPlay server (and its record) before it deactivates the device; WCPFULL always installs the update's carplayd and
 * libAirPlay, so it holds wherever this file runs. bj_live ("a LocalOnly record may stand") is cleared at every off on
 * that basis; if the order ever differed, the worst is a false WARNING. The one known way to a stock decision with no
 * off in between: a network-error (0x1005) or role-switch (0x1001) event while the hook is on (both relayed with their
 * own "event 0x..." line; neither ever seen on the car); then carplayd's server stays started and its LocalOnly record
 * stands into the cable session: logged once as a WARNING (here and in the screen log), not repaired.
 * Installed only in carplayd, only when the slot is found inside a writable segment outside RELRO, holds either the
 * lazy stub or the real function already (a slot bound at load time passes only that way), the real function is the
 * global DNSServiceRegister from a file named libdns_sd.so, and this file is pinned in memory. Any doubt: not
 * installed, the stock path (one line). Log lines start with "bonjour:". The plug-in log alone cannot tell whether the
 * record really stays off the Wi-Fi: wcpd logs carplayd's record (at most once a minute) if it still sees it there. */

#include "bjrule.h"

static bj_reg_t bj_real;          /* the global DNSServiceRegister (libdns_sd.so); set before the slot is written */
static void **bj_slot;            /* libAirPlay.so's import slot for it */
static void *bj_saved;            /* what the slot held before */
static int bj_on;                 /* the slot points at bj_hook (bj_mu; read atomically by the hook) */
static int bj_live;               /* a LocalOnly registration went through since the last off (atomic) */
/* since the install (atomic): register calls through the hook, LocalOnly registrations the daemon accepted, fallbacks */
static unsigned bj_n, bj_nlocal, bj_nfall;
static char bj_path[160];         /* where the real function lies, for the lines (bj_mu) */
static pthread_mutex_t bj_mu = PTHREAD_MUTEX_INITIALIZER;

static int32_t bj_hook(void **ref, uint32_t flags, uint32_t idx, const char *name, const char *regtype,
                       const char *domain, const char *host, uint16_t port, uint16_t txtlen, const void *txt, void *cb,
                       void *ctx)
{
    /* no lock across the real call (it waits for the mDNS daemon's answer): an off must never wait behind it */
    bj_reg_t real = __atomic_load_n(&bj_real, __ATOMIC_ACQUIRE);
    int on = __atomic_load_n(&bj_on, __ATOMIC_ACQUIRE);
    struct bj_res o;
    int32_t r = bj_call(real, on, &o, ref, flags, idx, name, regtype, domain, host, port, txtlen, txt, cb, ctx);
    __atomic_add_fetch(&bj_n, 1, __ATOMIC_RELAXED);
    if (o.rewrote && !o.fellback && r == 0) {
        __atomic_add_fetch(&bj_nlocal, 1, __ATOMIC_RELAXED);
        __atomic_store_n(&bj_live, 1, __ATOMIC_SEQ_CST);
    }
    if (o.fellback)
        __atomic_add_fetch(&bj_nfall, 1, __ATOMIC_RELAXED);
    const uint8_t *pb = (const uint8_t *)&port; /* network byte order: the high byte first in memory */
    unsigned hport = (unsigned)pb[0] << 8 | pb[1];
    char what[200];
    if (o.fellback)
        snprintf(what, sizeof what, "every interface -> LocalOnly: %d (refused) -> every interface again (fallback, "
                 "as before LocalOnly): %d%s", (int)o.first, (int)r,
                 r == 0 ? " (carplayd's record on every interface, also on the Wi-Fi)" : " (not registered either)");
    else if (o.rewrote)
        snprintf(what, sizeof what, "every interface -> LocalOnly: %d%s", (int)r,
                 r == 0 ? " (LocalOnly accepted by the mDNS daemon)"
                        : " (not registered; no fallback for this error, libAirPlay tries again by itself)");
    else
        snprintf(what, sizeof what, "interface %u passed through unchanged%s: %d", (unsigned)idx,
                 on ? (bj_is_airplay(regtype) ? " (a named interface)" : " (another type)") : " (hook being given back)",
                 (int)r);
    note("bonjour: DNSServiceRegister \"%.40s\" %.40s port %u (flags 0x%x, TXT %u bytes%s%.40s): %s", name ? name : "",
         regtype ? regtype : "(null)", hport, (unsigned)flags, (unsigned)txtlen, domain && domain[0] ? ", domain " : "",
         domain && domain[0] ? domain : "", what);
    return r;
}

/* The slot and the real function; 0 = ready, else why not (in why[] when it needs details). bj_mu held. */
static const char *bj_prepare(char *why, int wsize, const char **how)
{
    char comm[32] = "";
    if (read_small("/proc/self/comm", comm, sizeof comm) <= 0)
        return "cannot read the process name";
    comm[strcspn(comm, "\n")] = 0;
    if (strcmp(comm, SE_PROC))
        return "not inside " SE_PROC;
#ifndef SCR_JUMP_SLOT
    return "not built for this processor";
#else
    /* pinned: the slot will point into this file (the same check as skipenc's se_prepare) */
    Dl_info me;
    if (!dladdr((void *)bj_hook, &me) || !me.dli_fname)
        return "cannot name this file";
    void *self = dlopen(me.dli_fname, RTLD_LAZY | RTLD_NOLOAD | RTLD_NODELETE);
    if (!self || dlsym(self, "CarPlayPlatformDeviceInit") != (void *)self_init)
        return "cannot pin this file in memory";
    /* the function libAirPlay's lazy slot would bind to: the global lookup (carplayd and libAirPlay.so both need
     * libdns_sd.so, so it is in the global scope); it must come from a file named libdns_sd.so (an interposer: refused) */
    void *real = dlsym(RTLD_DEFAULT, "DNSServiceRegister");
    Dl_info ri;
    const char *fn = (real && dladdr(real, &ri) && ri.dli_fname) ? ri.dli_fname : "";
    if (!real) {
        snprintf(why, wsize, "no global DNSServiceRegister (libdns_sd.so not loaded?)");
        return why;
    }
    if (!bj_basename_is(fn, "libdns_sd.so")) {
        snprintf(why, wsize, "the global DNSServiceRegister lies in %.100s, not in a file named libdns_sd.so",
                 fn[0] ? fn : "(unknown file)");
        return why;
    }
    struct scr_find f;
    memset(&f, 0, sizeof f);
    f.lib = SE_LIB;
    f.sym = "DNSServiceRegister";
    dl_iterate_phdr(scr_phdr, &f);
    if (!f.found)
        return SE_LIB " is not loaded";
    if (!f.slot) {
        snprintf(why, wsize, SE_LIB "'s import slot for DNSServiceRegister: %s", f.why ? f.why : "not found");
        return why;
    }
    void *cur = *(void *volatile *)f.slot;
    if (cur == real)
        *how = "bound";
    else if ((uintptr_t)cur >= f.xlo && (uintptr_t)cur < f.xhi)
        *how = "not bound yet";
    else {
        snprintf(why, wsize, "the import slot points elsewhere (%p): someone else hooks it", cur);
        return why;
    }
    bj_slot = f.slot;
    bj_saved = cur;
    __atomic_store_n(&bj_real, (bj_reg_t)real, __ATOMIC_RELEASE);
    snprintf(bj_path, sizeof bj_path, "%s", fn);
    return 0;
#endif
}

/* The slot back (bj_mu held); 1 = it was ours. */
static int bj_restore_locked(void)
{
    if (!bj_on)
        return 0;
    __atomic_store_n(bj_slot, bj_saved, __ATOMIC_SEQ_CST);
    __atomic_store_n(&bj_on, 0, __ATOMIC_SEQ_CST);
    return 1;
}

/* ActivateNetwork decided WIRELESS: the hook on if the translator's flag asks for it, else the slot back. */
static void bj_wireless(void)
{
    char b[256], why[200] = "";
    const char *how = "", *no = 0;
    int want = read_small(FLAG_PATH, b, sizeof b) > 0 && bj_flag_on(b);
    pthread_mutex_lock(&bj_mu);
    int act = bj_action(bj_on, BJ_EV_WIRELESS, want), was = 0;
    if (act == BJ_RESTORE)
        was = bj_restore_locked();
    else if (act == BJ_INSTALL && !(no = bj_prepare(why, sizeof why, &how))) {
        __atomic_store_n(&bj_n, 0, __ATOMIC_RELAXED);
        __atomic_store_n(&bj_nlocal, 0, __ATOMIC_RELAXED);
        __atomic_store_n(&bj_nfall, 0, __ATOMIC_RELAXED);
        __atomic_store_n(bj_slot, (void *)bj_hook, __ATOMIC_SEQ_CST);
        __atomic_store_n(&bj_on, 1, __ATOMIC_SEQ_CST);
    }
    char path[160];
    memcpy(path, bj_path, sizeof path);
    pthread_mutex_unlock(&bj_mu);
    if (!want)
        note("bonjour: not asked for by the translator (wcp-bjstock, or an older wcpd): carplayd's record on every "
             "interface as before%s", was ? "; libAirPlay's DNSServiceRegister slot given back" : "");
    else if (act == BJ_KEEP)
        note("bonjour: hook already on (no session end since the last wireless decision)");
    else if (no)
        note("bonjour: hook NOT installed (%s): carplayd's record on every interface as before, also on the Wi-Fi", no);
    else
        note("bonjour: hook on (libAirPlay's DNSServiceRegister slot, %s; the real function in %s): carplayd's "
             "_airplay record asked for LocalOnly until this session ends", how, path);
}

/* Any other exit (stock decision, the early stock exit, off, DeInit): the slot back at once. */
static void bj_back(int ev, const char *why)
{
    pthread_mutex_lock(&bj_mu);
    int was = bj_action(bj_on, ev, 0) == BJ_RESTORE ? bj_restore_locked() : 0;
    pthread_mutex_unlock(&bj_mu);
    /* off: carplayd stopped its server (and deregistered) just before, so no LocalOnly record stands any more */
    int live = ev == BJ_EV_OFF ? __atomic_exchange_n(&bj_live, 0, __ATOMIC_SEQ_CST) : __atomic_load_n(&bj_live, __ATOMIC_SEQ_CST);
    if (was)
        note("bonjour: hook off, libAirPlay's DNSServiceRegister slot given back (%s); register calls through the hook: "
             "%u, LocalOnly %u, fallback %u", why, __atomic_load_n(&bj_n, __ATOMIC_RELAXED),
             __atomic_load_n(&bj_nlocal, __ATOMIC_RELAXED), __atomic_load_n(&bj_nfall, __ATOMIC_RELAXED));
    if (bj_edge(ev, live) && __atomic_exchange_n(&bj_live, 0, __ATOMIC_SEQ_CST)) {
        note("bonjour: WARNING: a stock decision with no session end since a LocalOnly registration (only after a "
             "network-error 0x1005 or role-switch 0x1001 event, see the event lines): carplayd's record may stay "
             "LocalOnly until its server restarts (a cable iPhone may not find it); never seen on the car");
        slog("bonjour: WARNING: a stock decision with no session end since a LocalOnly registration: carplayd's record "
             "may stay LocalOnly (a cable iPhone may not find it); see the plug-in log");
    }
}

/* ---------- the 11 entry points ---------- */

EXPORT int CarPlayPlatformDeviceInit(void **out, const void *cfg, const char *ifname, cb_t cb, void *ctx)
{
    load_conf();
    screen_install(); /* once, at the first Init */
    if (!resolve())
        return -1; /* what libCarPlayPlatform.so itself returns when the plug-in cannot be loaded */
    pthread_mutex_lock(&loglock);
    int relay_on = events_on;
    pthread_mutex_unlock(&loglock);
    struct ent *e = ent_new(cb, ctx);
    int r = (e && relay_on) ? r_init(out, cfg, ifname, relay, e) : r_init(out, cfg, ifname, cb, ctx);
    void *h = (r == 0 && out) ? *out : 0;
    if (e) {
        if (h) {
            pthread_mutex_lock(&lock);
            e->h = h;
            pthread_mutex_unlock(&lock);
        } else {
            ent_free(e);
        }
    }
    note("Init ifname=%s -> %d handle=%p%s", ifname ? ifname : "(null)", r, h,
         !e ? " (handle table full: stock only, events not logged)" : (e && relay_on) ? " (events relayed)" : "");
    return r;
}

EXPORT int CarPlayPlatformDeviceDeInit(w a, w b, w c, w d)
{
    fn4_t f = r_fn[F_DEINIT];
    if (!f)
        return -1;
    int r = f(a, b, c, d);
    ent_drop_handle((void *)a);
    note("DeInit handle=%p -> %d", (void *)a, r);
    bj_back(BJ_EV_DEINIT, "DeInit"); /* bonjour: never seen on the car; the next handle starts stock */
    return r;
}

EXPORT int CarPlayDeviceActivateNetwork(w a, w b, w c, w d)
{
    fn4_t f = r_fn[F_ACTNET];
    if (!f)
        return -1;
    int r = f(a, b, c, d); /* the stock code runs first, always */
    void *h = (void *)a;
    cb_t cb = 0;
    void *ctx = 0;
    if (!c) {
        say("ActivateNetwork(off) handle=%p x=%lu -> %d", h, (unsigned long)b, r);
        screen_flush("session end: network off");
        tf_session_end(); /* touchfast: the session's numbers; its connection closes */
        bj_back(BJ_EV_OFF, "session end"); /* bonjour: carplayd deregistered just before (server stop) */
        return r;
    }
    load_conf();
    int n = ent_count_on(h, &cb, &ctx);
    if (n < 2 || r != 0 || !cb) {
        char obs[64];
        observe(obs, sizeof obs);
        say("ActivateNetwork(on) handle=%p x=%lu call %d -> %d: mode stock (%s) %s", h, (unsigned long)b, n, r,
            n == 0 ? "unknown handle" : n == 1 ? "first call, from CarPlayCreate" : "stock call failed", obs);
        tf_stock("not a wireless decision"); /* no-op unless a hook was left on */
        bj_back(BJ_EV_EARLY, "not a wireless decision"); /* bonjour: at once, before any server start */
        return r;
    }
    char detail[96], obs[64];
    const char *why = wireless_ok(detail, sizeof detail);
    observe(obs, sizeof obs);
    if (why) {
        note("ActivateNetwork(on) handle=%p call %d -> %d: mode stock (%s) %s %s", h, n, r, why, detail, obs);
        se_stock(why); /* skipenc: the slots go back (no-op if never on) */
        tf_stock(why); /* touchfast: carplayd's slot goes back (no-op if never on) */
        bj_back(BJ_EV_STOCK, why); /* bonjour: at once, so a cable session registers stock (no-op if never on) */
        return r;
    }
    note("ActivateNetwork(on) handle=%p call %d -> %d: mode WIRELESS (%s) %s; adding event 0x%x network-ready", h,
         n, r, detail, obs, EV_NETWORK_READY);
    se_wireless(); /* skipenc: before the event, so the hook is on before the screen SETUP */
    tf_wireless(); /* touchfast: carplayd's HIDDevicePostReport slot, if the translator asks for it */
    bj_wireless(); /* bonjour: before the event, so carplayd's server start registers through the hook */
    cb(ctx, EV_NETWORK_READY, 1);
    return r;
}

/* nullret: what libCarPlayPlatform.so returns for an empty slot (never reached after a good Init) */
#define FORWARD(name, idx, nullret)                                                                        \
    EXPORT int name(w a, w b, w c, w d)                                                                    \
    {                                                                                                      \
        fn4_t f = r_fn[idx];                                                                               \
        if (!f)                                                                                            \
            return (nullret);                                                                              \
        int r = f(a, b, c, d);                                                                             \
        say(#name " handle=%p %lx %lx -> %d", (void *)a, (unsigned long)b, (unsigned long)c, r);           \
        return r;                                                                                          \
    }
FORWARD(CarPlayDeviceGetInfo, F_GETINFO, -1)
FORWARD(CarPlayDeviceGetUSBMode, F_GETUSBMODE, 0)
FORWARD(CarPlayDeviceSetUSBMode, F_SETUSBMODE, -1)
FORWARD(CarPlayDeviceStartBonjour, F_STARTBJ, -1)
FORWARD(CarPlayDeviceStopBonjour, F_STOPBJ, -1)
FORWARD(CarPlayDeviceOpenIAP2, F_OPENIAP2, -1)
FORWARD(CarPlayDeviceCloseIAP2, F_CLOSEIAP2, -1)
FORWARD(CarPlayDeviceSendRoleSwitchCmd, F_ROLESWITCH, -1)
