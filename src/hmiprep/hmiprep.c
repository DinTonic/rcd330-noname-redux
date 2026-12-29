/*
 * hmiprep: the native screen's flash patch, start, verdict and restore (the changed hmi ON FLASH).
 * NOT RUN ON THE REAL RADIO YET.
 *
 * VW's own /opt/hmi on flash is changed (no RAM copy at a normal start: on a real radio the RAM copy took 4197 ms
 * against its limit, so the native screen never started that way). Safety:
 *   - undo data: before /opt/hmi is replaced, the stock bytes of every patch range, the program header this tool
 *     changes and the stock size are kept twice (/opt/wcpui/hmi.undo, /pss2/wcpui/hmi.undo, each ending with its own
 *     SHA-256), and PROVEN: the changed file + the undo give the known 5614 file's SHA-256 again, before any rename.
 *     The undo and the changed file are made on the radio from its own hmi: never shipped, never in the repository.
 *   - atomic replace: /opt/hmi.wcp-part written, fsync, read back = the patch's result line, the record written, then
 *     rename over /opt/hmi, sync. Any error: the .part removed, /opt/hmi untouched.
 *   - restore: a bad native start (crash, frozen, the link not working, a wrong SHA-256), the switch off (card
 *     wcp-nativeui-off, wcp-stockhmi) or a record that does not fit -> VW's bytes go back onto the flash the same way.
 *     A start that finds the changed file on flash but must not run it rebuilds VW's hmi in RAM from /opt/hmi + undo,
 *     checks the 5614 SHA-256 and binds it over /opt/hmi (pwr_agent waits up to /pss2/wcpui/hmi-restore-ms, default
 *     20 s, only in these starts); then the flash is restored in the background. If VW's bytes cannot be rebuilt, the
 *     changed hmi runs, the restore stays pending and is tried
 *     again at every start ("restore impossible", with the undo copies' reasons).
 *
 *   hmiprep go       from the pwr_agent line of launch.sh when /opt/wcpui/hmi.rec exists (first 30 s). Exit status:
 *                    0 = the changed hmi runs, 1 = VW's hmi runs (from flash, or rebuilt in RAM and bound), 5 = /opt/hmi
 *                    is neither, 6 = the changed hmi although a restore is due, 2/3 = no answer / error. (the
 *                    launch.sh line ignores it: pwr_agent starts right after hmiprep in every case.)
 *                    The child that did the work never binds after the limit (nor once its parent is gone) and stays
 *                    as the watcher of this start.
 *   hmiprep apply [install]   bring the flash to what the switches want (changed hmi with the current Phones-list
 *                    variant, or VW's); one at a time (lock); in the background at nice 19 unless "install". Honours
 *                    HMIPREP_ROOT (the install's tests only).
 *   hmiprep flash    one word: patched / stock / unknown / none (exit 0 / 1 / 2 / 3)
 *   hmiprep status   one line: switch, flash, restore, this start (run.sh, card logs)
 *   hmiprep check <patch> <stock hmi> [out]   the patch as hmiprep applies it (build machine)
 *   hmiprep peek <pid> <hex addr> <words>     read-only word dump of a process (the link's stats in hmi)
 *   hmiprep off      lazy-unmounts a bind of ours over /opt/hmi (tests)
 *
 * Files:
 *   /opt/wcpui/hmi.rec        "wcphmi 2 size= mtime= ino= sha= opt= var= patch=": the changed /opt/hmi as written
 *                             (written BEFORE the rename, with the .part's inode: rename keeps it)
 *   /opt/wcpui/hmi.undo, /pss2/wcpui/hmi.undo   the undo data (text: "hmiundo 1 <stock size> <changed size>",
 *                             "<hex offset> <hex stock bytes>" lines, "end <SHA-256 of everything before>")
 *   /pss2/wcpui/hmi-restore   a restore is due (one line, why); removed once VW's hmi is back on flash
 *   /pss2/wcpui/nativeui      native on (written by every WCPFULL install unless a mark below holds); removed by
 *                             a bad native start and by run.sh's card wcp-nativeui-off / wcp-stockhmi
 *   /pss2/wcpui/stockhmi      forced stock (older installs' mark; the install turns it into nativeui-off)
 *   /pss2/wcpui/hmi-bad       "patch=<SHA-256 of /opt/wcpui/hmi.patch> <why>": a bad native start; the install
 *                             keeps native off while it brings the same hmi.patch, another one clears it
 *   /pss2/wcpui/<name>        the switch of the patch's "opt <name>" lines (listoff: the Phones list off)
 *   /pss2/wcpui/hmi-state     "bad=<n> nv=<n> pend=<boot8|-> mode=<...> dr=<0|1>" (nv: native starts in a row that
 *                             ended before their verdict without drawing; dr: the pending start's hmi drew)
 *   /pss2/wcpui/hmi-history   the last 30 events
 *   /tmp/wcp-hmiprep.log      this start's log (RAM); /tmp/wcp-hmi/ our tmpfs for a RAM copy in a restore start
 * "The changed hmi is on flash" = /opt/hmi's size is the changed size (record or undo header), never the 5614 size;
 * inode and mtime say whether it is the very file the record describes (else it is treated as not wanted: restore).
 *
 * The verdict of a native start (decided outside hmi); a bad one restores the flash:
 *   bad, crash    hmi gone or a zombie, or no hmi process 30 s after the start
 *   bad, frozen   60 s after hmi's start: no drawing (GPU line, display interrupts >= 20, or the emulator's stand-in
 *                 /tmp/wcp-hmi-up) or hmi stopped (state T): restore pending at once; taken back if it draws later in
 *                 this start, else restored at 600 s (and at the next start)
 *   bad, link     run.sh wrote /tmp/wcp-link-bad after "good"
 *   bad, SHA-256  /opt/hmi is not the record's SHA-256 (checked at nice 19 after hmi started)
 *   good          60 s after hmi's start: alive and drawn
 *   no verdict    the start ended before its verdict. Counted only when hmi was
 *                 never seen drawing in it ("dr=1" in hmi-state once /tmp/wcp-hmi-up exists or the GPU interrupts
 *                 grew by NV_GPU since hmi's start): NV_LIM such native starts in a row = bad (VW's hmi from the next
 *                 start, hmi-bad patch=<sha>). A start in which the screen drew (a knob restart in the first minute)
 *                 is never counted and ends the row; so does any start that is not a native one.
 *
 * Calls mount(2) directly. Static (musl). Build: src/hmiprep/build.sh or src/wcp-multi/build.sh (bake in the size and
 * SHA-256 of the 5614 hmi from VW's update file; nothing of VW's is in this source).
 */
#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/mount.h>
#include <sys/resource.h>
#include <sys/stat.h>
#include <sys/statvfs.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#include "sha256.h"

#if !defined(HMI_SIZE) || !defined(HMI_SHA256)
#error "build with src/hmiprep/build.sh: HMI_SIZE, HMI_SHA256 (the 5614 hmi, from the owner's update file)"
#endif
/* the update's software the hmi comes from (5614 or 5624), named in the messages */
#ifndef HMI_FW
#define HMI_FW "5614"
#endif

/* ---- paths (under g_root: the test build always, the radio build only for "apply" with HMIPREP_ROOT) ---- */
#define P_STOCK "/opt/hmi"
#define P_PART "/opt/hmi.wcp-part"
#define P_OPT "/opt"
#define P_UIDIR "/opt/wcpui"
#define P_REC "/opt/wcpui/hmi.rec"
#define P_UNDO1 "/opt/wcpui/hmi.undo"
#define P_UNDO2 "/pss2/wcpui/hmi.undo"
#define P_RESTORE "/pss2/wcpui/hmi-restore"
#define P_STOCKHMI "/pss2/wcpui/stockhmi"
#define P_OLDREC "/pss2/wcpui/hmi-stock"    /* an earlier version's stat record of the RAM copy's source: removed */
#define P_DIR "/tmp/wcp-hmi"
#define P_COPY P_DIR "/hmi"
#define P_STATE "/pss2/wcpui/hmi-state"
#define P_HIST "/pss2/wcpui/hmi-history"
#define P_WAIT "/pss2/wcpui/hmi-wait-ms"
#define P_RWAIT "/pss2/wcpui/hmi-restore-ms"
#define P_PATCH "/opt/wcpui/hmi.patch"
#define P_NATIVEUI "/pss2/wcpui/nativeui"
#define P_OPTDIR "/pss2/wcpui/"
#define P_LOG "/tmp/wcp-hmiprep.log"
#define P_FLAG "/sysupdate/flag.ini"
#define P_HMIUP "/tmp/wcp-hmi-up"
#define P_LINKBAD "/tmp/wcp-link-bad"
#define P_LOCK "/tmp/wcp-hmiapply.lock"
#define P_RWLOCK "/tmp/wcp-rootrw.lock"     /* ONE lock for every root write window: run.sh's wopen/wclose too */
#define P_BAD "/pss2/wcpui/hmi-bad"         /* patch=<sha>: a bad native start: native off until a WCPFULL with another hmi.patch */
#define P_RESCUED "/pss2/wcpui/rescued"     /* run.sh's wcp-rescue armed the updater */
#define P_TMP "/tmp"

static const char *g_root = "";
static char g_pb[16][512];
static int g_pi;
static const char *P(const char *p) { char *b = g_pb[g_pi++ & 15]; snprintf(b, 512, "%s%s", g_root, p); return b; }
#ifdef HMIPREP_TEST
static double g_scale = 1.0;   /* HMIPREP_TEST_SCALE: all watch times multiplied by it */
#else
#define g_scale 1.0
#endif

enum { WAIT_DEF = 1500, WAIT_MIN = 200, WAIT_MAX = 3000, RWAIT_DEF = 8000, RWAIT_MIN = 5000, RWAIT_MAX = 30000,
       CHUNK = 256 * 1024, HIST_KEEP = 30, SLACK_KB = 2048 };
enum { VERDICT_S = 60, NOHMI_S = 30, LATE_MAX_S = 600, GONE_GRACE_S = 10, GPU_IRQ = 41, IPU_IRQ = 38, IPU_MIN = 20,
       NV_LIM = 2, NV_GPU = 20, FB_LIM = 3 };   /* NV_LIM never-drawn native starts = one VW start from RAM;
                                                 * FB_LIM such rounds, no native drawing between = bad; NV_GPU = drew */

static char g_boot[16] = "?";   /* first 8 characters of this boot's id */
static int g_logfd = -1;

/* ---- small helpers ---- */
static long long now_ms(void)
{
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (long long)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}
static volatile sig_atomic_t g_term;   /* the watcher got SIGTERM/SIGINT/SIGHUP: the system goes down */
static void on_term(int sig) { (void)sig; g_term = 1; }
static void sleep_ms(long ms) { if (ms < 1) ms = 1; struct timespec t = { ms / 1000, (ms % 1000) * 1000000L }; while (nanosleep(&t, &t) && errno == EINTR && !g_term) ; }
static int get(const char *path, char *b, size_t n)   /* whole small file, 0-terminated; 0 = ok */
{
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0) return -1;
    ssize_t k = 0, r;
    while ((size_t)k < n - 1 && (r = read(fd, b + k, n - 1 - k)) > 0) k += r;
    close(fd);
    b[k > 0 ? k : 0] = 0;
    return 0;
}
static int exists(const char *p) { return !access(p, F_OK); }
static double uptime(void)
{
    char b[64];
    if (get(P("/proc/uptime"), b, sizeof b)) return -1;
    return strtod(b, 0);
}
static void say(const char *fmt, ...)
{
    char b[700];
    va_list a;
    int n = snprintf(b, sizeof b, "%s up=%.2f pid=%d ", g_boot, uptime(), (int)getpid());
    va_start(a, fmt);
    n += vsnprintf(b + n, sizeof b - n, fmt, a);
    va_end(a);
    if (n > (int)sizeof b - 2) n = sizeof b - 2;
    b[n++] = '\n';
    if (g_logfd < 0) g_logfd = open(P(P_LOG), O_WRONLY | O_CREAT | O_APPEND | O_CLOEXEC, 0644);
    if (g_logfd >= 0) { struct stat s; if (!fstat(g_logfd, &s) && s.st_size < 256 * 1024) (void)!write(g_logfd, b, n); }
}
static int fsync_dir(const char *dir)
{
    int fd = open(dir, O_RDONLY | O_CLOEXEC);
    if (fd < 0) return -1;
    int r = fsync(fd);
    close(fd);
    return r;
}
static void dirof(const char *path, char *d, size_t n) { snprintf(d, n, "%s", path); char *s = strrchr(d, '/'); if (s && s != d) *s = 0; }
static int put_atomic_n(const char *path, const void *data, size_t n)   /* write .new, fsync, rename, fsync the folder */
{
    char t[600], d[600];
    snprintf(t, sizeof t, "%s.new", path);
    int fd = open(t, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0644);
    if (fd < 0) return -1;
    size_t k = 0;
    while (k < n) { ssize_t w = write(fd, (const char *)data + k, n - k); if (w <= 0) break; k += w; }
    int ok = k == n && !fsync(fd);
    close(fd);
    if (!ok || rename(t, path)) { unlink(t); return -1; }
    dirof(path, d, sizeof d);
    fsync_dir(d);
    return 0;
}
static int put_atomic(const char *path, const char *text) { return put_atomic_n(path, text, strlen(text)); }
/* one line into the history; the file keeps its last HIST_KEEP lines */
static void hist(const char *fmt, ...)
{
    static char old[HIST_KEEP * 420 + 1024], out[sizeof old + 500];
    char line[420];
    va_list a;
    int n = snprintf(line, sizeof line, "%s up=%.1f ", g_boot, uptime());
    va_start(a, fmt);
    vsnprintf(line + n, sizeof line - n, fmt, a);
    va_end(a);
    say("history: %s", line + n);
    old[0] = 0;
    get(P(P_HIST), old, sizeof old);
    int lines = 0;
    for (char *p = old; *p; p++) if (*p == '\n') lines++;
    char *s = old;
    while (lines >= HIST_KEEP) { char *e = strchr(s, '\n'); if (!e) break; s = e + 1; lines--; }
    snprintf(out, sizeof out, "%s%s\n", s, line);
    mkdir(P("/pss2/wcpui"), 0755);
    if (put_atomic(P(P_HIST), out)) say("could not write %s: %s", P_HIST, strerror(errno));
}

/* ---- the state ---- */
enum mode { M_NONE, M_CHANGED, M_RESTORE, M_STOCK, M_MISSED, M_FORCED, M_UNKNOWN };
static const char *mname[] = { "-", "changed", "stock-ram", "stock-flash", "stock-missed", "changed-forced", "unknown" };
struct state { int bad, nv; char pend[16]; int mode, dr, fb; };
static void st_load(struct state *s)
{
    char b[256], m[32] = "-", *p;
    memset(s, 0, sizeof *s);
    strcpy(s->pend, "-");
    if (get(P(P_STATE), b, sizeof b)) return;
    if ((p = strstr(b, "bad="))) s->bad = atoi(p + 4);
    if ((p = strstr(b, "nv="))) s->nv = atoi(p + 3);
    if ((p = strstr(b, "pend="))) sscanf(p + 5, "%15s", s->pend);
    if ((p = strstr(b, "mode="))) sscanf(p + 5, "%31s", m);
    if ((p = strstr(b, "dr="))) s->dr = atoi(p + 3) == 1;
    if ((p = strstr(b, "fb="))) s->fb = atoi(p + 3);
    for (int i = 0; i < (int)(sizeof mname / sizeof *mname); i++) if (!strcmp(m, mname[i])) s->mode = i;
    if (s->bad < 0 || s->bad > 999) s->bad = 0;
    if (s->nv < 0 || s->nv > 999) s->nv = 0;
    if (s->fb < 0 || s->fb > 999) s->fb = 0;
}
static void st_save(const struct state *s)
{
    char b[256];
    snprintf(b, sizeof b, "bad=%d nv=%d pend=%s mode=%s dr=%d fb=%d\n", s->bad, s->nv, s->pend, mname[s->mode], s->dr ? 1 : 0, s->fb);
    mkdir(P("/pss2/wcpui"), 0755);
    if (put_atomic(P(P_STATE), b)) say("could not write %s: %s", P_STATE, strerror(errno));
}

/* ---- update mode, exactly as rcS decides it (src/plugin/wcpbind.c) ---- */
static int in_update_mode(void)
{
    char b[512], *save = 0;
    if (get(P(P_FLAG), b, sizeof b)) return 0;
    for (char *l = strtok_r(b, "\r\n", &save); l; l = strtok_r(0, "\r\n", &save)) {
        while (*l == ' ' || *l == '\t') l++;
        char *e = l + strlen(l);
        while (e > l && (e[-1] == ' ' || e[-1] == '\t')) *--e = 0;
        if (!strcmp(l, "FLAG_UPDATE_HOST") || !strcmp(l, "FLAG_UPDATE_VIP") || !strcmp(l, "FLAG_UPDATE_HOST_ERROR")) return 1;
    }
    return 0;
}

/* ---- the patch: format ----
 * Lines (hex numbers without 0x; '#' comments):
 *   <off> <sha256 of the old bytes> <new bytes hex>        bytes: the range gets the new bytes
 *   copy <dst> <sha256 of the old dst bytes> <src> <len>    the range gets the STOCK bytes at src (no VW bytes in
 *                                                           the patch); applied before byte lines, which may then
 *                                                           change fields inside it
 *   segment <vaddr> <size> <r|rw|rx|rwx>                   at most one, before any line that uses it: a new loaded
 *                                                           segment, zero-filled, at file offset SEG_OFF = the stock
 *                                                           size rounded up to 4 KiB; hmiprep turns the stock PT_NOTE
 *                                                           program header into its PT_LOAD (nothing else may touch
 *                                                           that header)
 *   result <sha256>                                         the whole changed file's SHA-256 (checked by the watcher
 *                                                           after hmi started, at low priority; a mismatch = bad start)
 *   opt <name> <off> <sha256 of the old bytes> <new hex>    a byte line applied only when /pss2/wcpui/<name> is
 *                                                           absent (the default); all opt lines of a patch use one name
 *                                                           ([a-z0-9-], up to 16); with the file there they are left
 *                                                           out (checked for form only) and optresult is the result
 *   optresult <sha256>                                      the whole changed file's SHA-256 with the opt lines
 *                                                           left out; with opt lines, result and optresult both or
 *                                                           neither (neither: no hash check, as without opt lines)
 * "Old bytes" are always the stock file's bytes at that place (zeros inside the new segment), whatever other lines do.
 * Every range lies wholly inside the stock file or wholly inside the segment. Byte ranges never overlap each other;
 * copy ranges never overlap each other; a byte range may overlap a copy range only if it lies wholly inside it. */
enum { PK_BYTES, PK_COPY };
struct prange { int kind; long off; long len; long src; uint8_t old[32]; uint8_t *new; };
static struct prange *g_pr;
static int g_npr;
static long g_seg_va, g_seg_size, g_seg_off;   /* g_seg_size 0 = no new segment */
static int g_seg_flags;
static uint8_t g_result[32];
static int g_has_result;
/* opt lines: one switch name per patch; left out when /pss2/wcpui/<name> is there (check: HMIPREP_CHECK_OPT=off) */
static char g_opt_name[17];
static int g_opt_n, g_opt_off = -1;   /* opt lines in the patch; 1 = left out this time, 0 = applied, -1 = not decided yet */
static uint8_t g_optresult[32];
static int g_has_optresult;
/* the undo ranges: every range of the patch inside the stock file (byte, copy and opt lines, also opt lines left
 * out), so the undo data does not depend on the variant */
struct urange { long off, len; };
static struct urange *g_ur;
static int g_nur, g_capur;
static long g_note = -1;   /* the spare PT_NOTE header's file offset (seg_header) */
static int ur_add(long off, long len)
{
    if (off < 0 || len <= 0 || off + len > HMI_SIZE) return 0;   /* inside the new segment: nothing of VW's there */
    if (g_nur == g_capur) { g_capur = g_capur ? 2 * g_capur : 64; g_ur = realloc(g_ur, g_capur * sizeof *g_ur); if (!g_ur) return -1; }
    g_ur[g_nur].off = off; g_ur[g_nur].len = len; g_nur++;
    return 0;
}
static int opt_name_ok(const char *n)
{
    size_t k = strlen(n);
    if (k < 1 || k > 16) return 0;
    for (size_t i = 0; i < k; i++) if (!((n[i] >= 'a' && n[i] <= 'z') || (n[i] >= '0' && n[i] <= '9') || n[i] == '-')) return 0;
    return 1;
}
static int hexval(int c) { return c >= '0' && c <= '9' ? c - '0' : c >= 'a' && c <= 'f' ? c - 'a' + 10 : c >= 'A' && c <= 'F' ? c - 'A' + 10 : -1; }
static int unhex(const char *h, uint8_t *o, int max)
{
    int n = 0;
    while (h[0] && h[1] && hexval(h[0]) >= 0 && hexval(h[1]) >= 0) {
        if (n >= max) return -1;
        o[n++] = (uint8_t)(hexval(h[0]) << 4 | hexval(h[1]));
        h += 2;
    }
    return (*h && *h != '\n' && *h != ' ' && *h != '\r') ? -1 : n;
}
static long hexnum(const char *t, int *ok) { char *e; if (!t || !*t) { *ok = 0; return 0; } long v = strtol(t, &e, 16); if (*e && *e != '\r') *ok = 0; if (v < 0) *ok = 0; return v; }
static long out_size(void) { return g_seg_size ? g_seg_off + g_seg_size : HMI_SIZE; }
static int in_stock(long o, long n) { return o >= 0 && n > 0 && o + n <= HMI_SIZE; }
static int in_seg(long o, long n) { return g_seg_size && n > 0 && o >= g_seg_off && o + n <= g_seg_off + g_seg_size; }
static const char *g_patch_path;   /* "check" command: another file */
static int g_patch_loaded;        /* loaded once per process */
/* 0 = no patch file or a good one; -1 = a patch file that is not as expected (then no copy: stock) */
static int patch_load(char *why, size_t wn)
{
    static char b[1024 * 1024];
    struct stat st;
    const char *path = g_patch_path ? g_patch_path : P(P_PATCH);
    if (g_patch_loaded) return 0;
    if (stat(path, &st)) return 0;
    if (st.st_size >= (off_t)sizeof b) { snprintf(why, wn, "hmi.patch too big"); return -1; }
    if (get(path, b, sizeof b)) { snprintf(why, wn, "hmi.patch unreadable"); return -1; }
    int cap = 0, ln = 0;
    char *save = 0;
    for (char *l = strtok_r(b, "\n", &save); l; l = strtok_r(0, "\n", &save)) {
        ln++;
        if (*l == '#' || !*l || *l == '\r') continue;
        char *w[6] = { 0 }, *s2 = 0;
        int nw = 0;
        for (char *t = strtok_r(l, " \t", &s2); t && nw < 6; t = strtok_r(0, " \t", &s2)) w[nw++] = t;
        int ok = 1;
        if (!nw) continue;
        if (!strcmp(w[0], "segment")) {
            if (nw != 4 || g_seg_size || g_npr) { snprintf(why, wn, "hmi.patch line %d: segment: one only, before any range, 3 words", ln); return -1; }
            g_seg_va = hexnum(w[1], &ok); g_seg_size = hexnum(w[2], &ok);
            g_seg_flags = !strcmp(w[3], "r") ? 4 : !strcmp(w[3], "rw") ? 6 : !strcmp(w[3], "rx") ? 5 : !strcmp(w[3], "rwx") ? 7 : 0;
            g_seg_off = (HMI_SIZE + 0xfff) & ~0xfffL;
            if (!ok || !g_seg_flags || g_seg_size <= 0 || g_seg_size > 4 * 1024 * 1024 || (g_seg_va & 0xfff)) {
                snprintf(why, wn, "hmi.patch line %d: bad segment (vaddr 4 KiB aligned, size up to 4 MiB, flags r/rw/rx/rwx)", ln); return -1;
            }
            continue;
        }
        if (!strcmp(w[0], "result")) {
            if (nw != 2 || unhex(w[1], g_result, 32) != 32) { snprintf(why, wn, "hmi.patch line %d: bad result line", ln); return -1; }
            g_has_result = 1;
            continue;
        }
        if (!strcmp(w[0], "optresult")) {   /* the result with the opt lines left out */
            if (nw != 2 || unhex(w[1], g_optresult, 32) != 32) { snprintf(why, wn, "hmi.patch line %d: bad optresult line", ln); return -1; }
            g_has_optresult = 1;
            continue;
        }
        if (!strcmp(w[0], "opt")) {         /* opt <name> <off> <sha> <new>: a byte line under the switch <name> */
            if (nw != 5 || !opt_name_ok(w[1])) { snprintf(why, wn, "hmi.patch line %d: opt needs a name ([a-z0-9-], 1-16) and a byte line", ln); return -1; }
            if (g_opt_name[0] && strcmp(g_opt_name, w[1])) { snprintf(why, wn, "hmi.patch line %d: opt lines with two names (%s, %s)", ln, g_opt_name, w[1]); return -1; }
            if (!g_opt_name[0]) {
                char sw[64];
                snprintf(g_opt_name, sizeof g_opt_name, "%s", w[1]);
                snprintf(sw, sizeof sw, "%s%s", P_OPTDIR, g_opt_name);
                if (g_opt_off < 0) g_opt_off = !access(P(sw), F_OK);
            }
            g_opt_n++;
            if (g_opt_off) {                /* left out: its form is still checked */
                uint8_t o[32], *nb = malloc(strlen(w[4]) / 2 + 1);
                long k = nb ? unhex(w[4], nb, strlen(w[4]) / 2 + 1) : -1;
                free(nb);
                hexnum(w[2], &ok);
                long oo = hexnum(w[2], &ok);
                if (!ok || unhex(w[3], o, 32) != 32 || k <= 0) { snprintf(why, wn, "hmi.patch line %d: a bad opt line", ln); return -1; }
                if (ur_add(oo, k)) return -1;
                continue;
            }
            w[0] = w[2]; w[1] = w[3]; w[2] = w[4]; w[3] = w[4] = 0; nw = 3;   /* applied: an ordinary byte line */
        }
        if (g_npr == cap) { cap = cap ? 2 * cap : 64; g_pr = realloc(g_pr, cap * sizeof *g_pr); if (!g_pr) return -1; }
        struct prange *r = &g_pr[g_npr];
        memset(r, 0, sizeof *r);
        if (!strcmp(w[0], "copy")) {
            if (nw != 5) { snprintf(why, wn, "hmi.patch line %d: copy needs 4 words", ln); return -1; }
            r->kind = PK_COPY; r->off = hexnum(w[1], &ok); r->src = hexnum(w[3], &ok); r->len = hexnum(w[4], &ok);
            if (!ok || unhex(w[2], r->old, 32) != 32 || !in_stock(r->src, r->len)) { snprintf(why, wn, "hmi.patch line %d: bad copy", ln); return -1; }
        } else {
            if (nw != 3) { snprintf(why, wn, "hmi.patch line %d: a line without three words", ln); return -1; }
            r->kind = PK_BYTES; r->off = hexnum(w[0], &ok);
            r->new = malloc(strlen(w[2]) / 2 + 1);
            r->len = r->new ? unhex(w[2], r->new, strlen(w[2]) / 2 + 1) : -1;
            if (!ok || unhex(w[1], r->old, 32) != 32 || r->len <= 0) { snprintf(why, wn, "hmi.patch line %d: a bad line (range %d)", ln, g_npr); return -1; }
        }
        if (!in_stock(r->off, r->len) && !in_seg(r->off, r->len)) { snprintf(why, wn, "hmi.patch line %d: range outside the file and the segment", ln); return -1; }
        if (ur_add(r->off, r->len)) return -1;
        g_npr++;
    }
    /* overlaps (O(n^2): a few hundred ranges at most) */
    for (int i = 0; i < g_npr; i++)
        for (int j = i + 1; j < g_npr; j++) {
            struct prange *x = &g_pr[i], *y = &g_pr[j];
            if (x->off + x->len <= y->off || y->off + y->len <= x->off) continue;
            if (x->kind != y->kind) {
                struct prange *c = x->kind == PK_COPY ? x : y, *t = x->kind == PK_COPY ? y : x;
                if (t->off >= c->off && t->off + t->len <= c->off + c->len) continue;   /* a field inside a copied record */
            }
            snprintf(why, wn, "hmi.patch: ranges %d and %d overlap (at %lx and %lx)", i, j, x->off, y->off);
            return -1;
        }
    if (g_opt_n && g_has_result != g_has_optresult) { snprintf(why, wn, "hmi.patch: %d opt line(s): result and optresult go together (%s without the other)", g_opt_n, g_has_result ? "result" : "optresult"); return -1; }
    if (!g_opt_n && g_has_optresult) { snprintf(why, wn, "hmi.patch: an optresult line but no opt line"); return -1; }
    if (g_opt_n && g_opt_off && g_has_optresult) memcpy(g_result, g_optresult, 32);   /* the file as changed without them */
    say("patch: %d range(s)%s%s", g_npr, g_seg_size ? ", a new segment" : "", g_has_result ? ", result hash" : "");
    if (g_opt_n) say("patch: %d opt line(s) under /pss2/wcpui/%s: %s", g_opt_n, g_opt_name,
                     g_opt_off ? "LEFT OUT (the switch file is there)" : "applied (no switch file)");
    g_patch_loaded = 1;
    return 0;
}
/* the old bytes of every range (stock file, zeros in the segment) against their SHA-256; once, before the copy */
static int patch_verify(int src, char *why, size_t wn)
{
    for (int i = 0; i < g_npr; i++) {
        struct prange *r = &g_pr[i];
        uint8_t *o = calloc(1, r->len), d[32];
        struct sha256 s;
        if (!o) return -1;
        if (in_stock(r->off, r->len) && pread(src, o, r->len, r->off) != r->len) { free(o); snprintf(why, wn, "patch range %d unreadable", i); return -1; }
        sha256_init(&s); sha256_update(&s, o, r->len); sha256_final(&s, d);
        free(o);
        if (memcmp(d, r->old, 32)) { snprintf(why, wn, "patch range %d: the stock bytes are not as expected", i); return -1; }
    }
    return 0;
}
/* the program headers in the first chunk: the spare PT_NOTE becomes the new segment's PT_LOAD */
static uint32_t rd32(const uint8_t *p) { return p[0] | p[1] << 8 | p[2] << 16 | (uint32_t)p[3] << 24; }
static void wr32(uint8_t *p, uint32_t v) { p[0] = v; p[1] = v >> 8; p[2] = v >> 16; p[3] = v >> 24; }
static int seg_header(uint8_t *buf, long n, long *ph_at, char *why, size_t wn)
{
    if (n < 0x34 || memcmp(buf, "\177ELF\1\1", 6)) { snprintf(why, wn, "segment: not a 32-bit little-endian ELF"); return -1; }
    uint32_t phoff = rd32(buf + 0x1c);
    unsigned phes = buf[0x2a] | buf[0x2b] << 8, phn = buf[0x2c] | buf[0x2d] << 8;
    if (phes != 32 || phoff + phn * 32 > (uint32_t)n) { snprintf(why, wn, "segment: unexpected program headers"); return -1; }
    long note = -1, top = 0;
    for (unsigned i = 0; i < phn; i++) {
        uint8_t *h = buf + phoff + i * 32;
        uint32_t t = rd32(h);
        if (t == 4) { if (note >= 0) { snprintf(why, wn, "segment: more than one PT_NOTE"); return -1; } note = phoff + i * 32; }
        if (t == 1) { long e = (long)rd32(h + 8) + (long)rd32(h + 20); if (e > top) top = e; }
    }
    if (note < 0) { snprintf(why, wn, "segment: no spare PT_NOTE header"); return -1; }
    if (g_seg_va < ((top + 0xfff) & ~0xfffL)) { snprintf(why, wn, "segment: vaddr %lx overlaps hmi's own (up to %lx)", g_seg_va, top); return -1; }
    for (int i = 0; i < g_npr; i++)
        if (g_pr[i].off < note + 32 && g_pr[i].off + g_pr[i].len > note) { snprintf(why, wn, "segment: range %d touches the spare header (hmiprep owns it)", i); return -1; }
    uint8_t *h = buf + note;
    wr32(h, 1); wr32(h + 4, g_seg_off); wr32(h + 8, g_seg_va); wr32(h + 12, g_seg_va);
    wr32(h + 16, g_seg_size); wr32(h + 20, g_seg_size); wr32(h + 24, g_seg_flags); wr32(h + 28, 0x1000);
    *ph_at = note;
    g_note = note;
    return 0;
}
/* one chunk [off, off+n) of the output: copies first, then byte ranges */
static int patch_chunk(int src, uint8_t *buf, long off, long n, char *why, size_t wn)
{
    for (int pass = 0; pass < 2; pass++)
        for (int i = 0; i < g_npr; i++) {
            struct prange *r = &g_pr[i];
            if (r->kind != (pass ? PK_BYTES : PK_COPY) || r->off + r->len <= off || r->off >= off + n) continue;
            long a = r->off > off ? r->off : off, z = r->off + r->len < off + n ? r->off + r->len : off + n;
            if (r->kind == PK_BYTES) memcpy(buf + (a - off), r->new + (a - r->off), z - a);
            else if (pread(src, buf + (a - off), z - a, r->src + (a - r->off)) != z - a) { snprintf(why, wn, "copy range %d unreadable", i); return -1; }
        }
    return 0;
}

/* ---- images in memory (the radio has ~375 MB free; the stock hmi is ~10 MB) ---- */
static int tohex(const uint8_t *d, char *o) { for (int i = 0; i < 32; i++) sprintf(o + 2 * i, "%02x", d[i]); o[64] = 0; return 0; }
static void sha_buf(const uint8_t *b, long n, uint8_t d[32]) { struct sha256 s; sha256_init(&s); sha256_update(&s, b, n); sha256_final(&s, d); }
static int sha_hex_is(const uint8_t *b, long n, const char *hex) { uint8_t d[32]; char h[65]; sha_buf(b, n, d); tohex(d, h); return !strcmp(h, hex); }
static uint8_t *read_all(const char *path, long *n, long max, char *why, size_t wn)
{
    struct stat st;
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0 || fstat(fd, &st) || !S_ISREG(st.st_mode) || st.st_size > max) {
        snprintf(why, wn, "%s: %s", path, fd < 0 ? strerror(errno) : "not a file of the expected size");
        if (fd >= 0) close(fd);
        return 0;
    }
    uint8_t *b = malloc(st.st_size + 1);
    long k = 0;
    ssize_t r;
    while (b && k < st.st_size && (r = read(fd, b + k, st.st_size - k > CHUNK ? CHUNK : st.st_size - k)) > 0) k += r;
    close(fd);
    if (!b || k != st.st_size) { free(b); snprintf(why, wn, "%s: read %ld of %lld bytes", path, k, (long long)st.st_size); return 0; }
    *n = k;
    return b;
}

/* ---- the undo data: text, see the top ---- */
static char *undo_make(const uint8_t *stock, long changed, size_t *tn)
{
    size_t cap = 256 + (size_t)HMI_SIZE / 64, n = 0;
    long tot = 32;
    for (int i = 0; i < g_nur; i++) tot += g_ur[i].len;
    cap += (size_t)tot * 2 + (size_t)(g_nur + 2) * 24;
    char *t = malloc(cap);
    if (!t) return 0;
    n += snprintf(t + n, cap - n, "hmiundo 1 %ld %ld\n", (long)HMI_SIZE, changed);
    for (int i = -1; i < g_nur; i++) {
        long off = i < 0 ? g_note : g_ur[i].off, len = i < 0 ? 32 : g_ur[i].len;
        if (off < 0) continue;   /* no new segment: no header changed */
        n += snprintf(t + n, cap - n, "%lx ", off);
        for (long k = 0; k < len; k++) n += snprintf(t + n, cap - n, "%02x", stock[off + k]);
        t[n++] = '\n';
    }
    uint8_t d[32];
    char h[65];
    sha_buf((const uint8_t *)t, n, d); tohex(d, h);
    n += snprintf(t + n, cap - n, "end %s\n", h);
    *tn = n;
    return t;
}
/* the undo text's own form and hash; its header's changed size; 0 = good */
static int undo_check(const char *t, size_t n, long *changed, char *why, size_t wn)
{
    if (n < 80 || t[n - 1] != '\n') { snprintf(why, wn, "too short or cut"); return -1; }
    const char *e = t + n - 1;
    while (e > t && e[-1] != '\n') e--;   /* the last line */
    if (strncmp(e, "end ", 4) || t + n - e != 4 + 64 + 1) { snprintf(why, wn, "no end line"); return -1; }
    uint8_t d[32];
    char h[65];
    sha_buf((const uint8_t *)t, e - t, d); tohex(d, h);
    if (strncmp(e + 4, h, 64)) { snprintf(why, wn, "its SHA-256 line does not match (damaged)"); return -1; }
    long s = 0, c = 0;
    if (sscanf(t, "hmiundo 1 %ld %ld", &s, &c) != 2 || s != HMI_SIZE || c < HMI_SIZE) { snprintf(why, wn, "not for the " HMI_FW " hmi"); return -1; }
    if (changed) *changed = c;
    return 0;
}
/* writes the undo's stock bytes into img (the changed file, imgn bytes); the stock file is then img[0..HMI_SIZE) */
static int undo_apply(const char *t, size_t n, uint8_t *img, long imgn, char *why, size_t wn)
{
    long changed = 0;
    if (undo_check(t, n, &changed, why, wn)) return -1;
    if (imgn != changed) { snprintf(why, wn, "for a changed file of %ld bytes, not %ld", changed, imgn); return -1; }
    const char *p = strchr(t, '\n') + 1, *end = t + n;
    while (p < end && strncmp(p, "end ", 4)) {
        char *q;
        long off = strtol(p, &q, 16);
        if (*q != ' ' || off < 0) { snprintf(why, wn, "a bad line"); return -1; }
        q++;
        long k = 0;
        while (q + 1 < end && *q != '\n') {
            int a = hexval(q[0]), b = hexval(q[1]);
            if (a < 0 || b < 0 || off + k >= HMI_SIZE) { snprintf(why, wn, "a bad line at %lx", off); return -1; }
            img[off + k++] = (uint8_t)(a << 4 | b);
            q += 2;
        }
        if (q >= end || *q != '\n') { snprintf(why, wn, "a cut line"); return -1; }
        p = q + 1;
    }
    return 0;
}
static const char *undo_path(int i) { return P(i ? P_UNDO2 : P_UNDO1); }
/* the changed size from an undo header (first line only; -1 = none readable) */
static long undo_changed_size(void)
{
    for (int i = 0; i < 2; i++) {
        char b[96];
        long s, c;
        if (!get(undo_path(i), b, sizeof b) && sscanf(b, "hmiundo 1 %ld %ld", &s, &c) == 2 && s == HMI_SIZE && c > HMI_SIZE) return c;
    }
    return -1;
}
/* VW's 5614 bytes from the changed file in memory: copy 1, else copy 2; each proven by the 5614 SHA-256.
 * why gets both copies' reasons on failure */
static uint8_t *undo_rebuild(const uint8_t *img, long imgn, int *which, char *why, size_t wn)
{
    char r[2][200];
    for (int i = 0; i < 2; i++) {
        long tn = 0;
        char *t = (char *)read_all(undo_path(i), &tn, 8L << 20, r[i], sizeof r[i]);
        if (!t) { if (errno == ENOENT || strstr(r[i], "No such")) snprintf(r[i], sizeof r[i], "missing"); continue; }
        uint8_t *b = malloc(imgn);
        if (!b) { free(t); snprintf(r[i], sizeof r[i], "no memory"); continue; }
        memcpy(b, img, imgn);
        int bad = undo_apply(t, tn, b, imgn, r[i], sizeof r[i]);
        free(t);
        if (!bad && !sha_hex_is(b, HMI_SIZE, HMI_SHA256)) { bad = 1; snprintf(r[i], sizeof r[i], "VW's bytes rebuilt from it are not the " HMI_FW " file (SHA-256)"); }
        if (!bad) { uint8_t *nb = realloc(b, HMI_SIZE); *which = i + 1; return nb ? nb : b; }
        free(b);
    }
    snprintf(why, wn, "undo copy 1 (%s): %s; undo copy 2 (%s): %s", P_UNDO1, r[0], P_UNDO2, r[1]);
    return 0;
}

/* ---- the record of the changed /opt/hmi ---- */
struct rec { long long size, mtime; unsigned long long ino; char sha[65], opt[20], var[12]; long long psize, pmtime; unsigned long long pino; };
static int rec_read(struct rec *r)
{
    char b[512];
    memset(r, 0, sizeof *r);
    if (get(P(P_REC), b, sizeof b)) return -1;
    if (sscanf(b, "wcphmi 2 size=%lld mtime=%lld ino=%llu sha=%64s opt=%19s var=%11s patch=%lld.%lld.%llu",
               &r->size, &r->mtime, &r->ino, r->sha, r->opt, r->var, &r->psize, &r->pmtime, &r->pino) != 9) return -1;
    return r->size > HMI_SIZE && strlen(r->sha) == 64 ? 0 : -1;
}
static int rec_write(const struct rec *r)
{
    char b[512];
    snprintf(b, sizeof b, "wcphmi 2 size=%lld mtime=%lld ino=%llu sha=%s opt=%s var=%s patch=%lld.%lld.%llu\n",
             r->size, r->mtime, r->ino, r->sha, r->opt, r->var, r->psize, r->pmtime, r->pino);
    return put_atomic(P(P_REC), b);
}
static void patch_id(long long *s, long long *m, unsigned long long *i)
{
    struct stat st;
    *s = *m = 0; *i = 0;
    if (!stat(P(P_PATCH), &st)) { *s = st.st_size; *m = st.st_mtime; *i = st.st_ino; }
}
/* the variant the switches want for the record's opt name ("-" without opt lines) */
static const char *want_var(const struct rec *r)
{
    char sw[64];
    if (!strcmp(r->opt, "-")) return "-";
    snprintf(sw, sizeof sw, "%s%s", P_OPTDIR, r->opt);
    return exists(P(sw)) ? "left-out" : "applied";
}

/* ---- what is on flash ---- */
enum { F_NONE, F_STOCK, F_PATCHED, F_UNKNOWN };
static const char *fname[] = { "none", "stock", "patched", "unknown" };
struct flash { int cls, have_rec, ident; struct stat st; struct rec r; };
static void flash_look(struct flash *f)
{
    memset(f, 0, sizeof *f);
    f->have_rec = !rec_read(&f->r);
    const char *hp = P(P_STOCK);
#ifdef HMIPREP_TEST
    static char bb[600];   /* as on the radio: while our copy is bound, /opt/hmi shows the copy */
    if (!get(P("/test-bound"), bb, sizeof bb) && bb[0]) hp = bb;
#endif
    if (stat(hp, &f->st) || !S_ISREG(f->st.st_mode)) { f->cls = F_NONE; return; }
    if (f->st.st_size == HMI_SIZE) { f->cls = F_STOCK; return; }
    long us = (f->have_rec && f->st.st_size == f->r.size) ? -1 : undo_changed_size();
    if ((f->have_rec && f->st.st_size == f->r.size) || (us > 0 && f->st.st_size == us)) {
        f->cls = F_PATCHED;
        f->ident = f->have_rec && f->st.st_size == f->r.size && f->st.st_mtime == f->r.mtime && f->st.st_ino == f->r.ino;
        return;
    }
    f->cls = F_UNKNOWN;
}
/* the user's switches want the changed hmi (why: the reason when not) */
static int want_native(char *why, size_t wn)
{
    if (!exists(P(P_NATIVEUI))) { snprintf(why, wn, "native screen off (no /pss2/wcpui/nativeui)"); return 0; }
    if (exists(P(P_STOCKHMI))) { snprintf(why, wn, "forced stock (wcp-stockhmi)"); return 0; }
    if (exists(P(P_BAD))) { snprintf(why, wn, "a bad native start before (hmi-bad): a WCPFULL with another hmi.patch turns it on again"); return 0; }
    if (exists(P(P_RESCUED))) { snprintf(why, wn, "the rescue card was used (rescued): a WCPFULL with another hmi.patch turns it on again"); return 0; }
    if (exists(P(P_RESTORE))) {
        char b[200] = "";
        get(P(P_RESTORE), b, sizeof b);
        b[strcspn(b, "\r\n")] = 0;
        snprintf(why, wn, "restore pending (%s)", b[0] ? b : "no reason given");
        return 0;
    }
    if (!exists(P(P_PATCH))) { snprintf(why, wn, "no /opt/wcpui/hmi.patch"); return 0; }
    return 1;
}

/* ---- our bind over /opt/hmi (a restore start's RAM copy) ---- */
static int bound_now(dev_t dev, ino_t ino)
{
#ifdef HMIPREP_TEST
    char b[600];
    if (get(P("/test-bound"), b, sizeof b)) return 0;
    struct stat st;
    return !stat(b, &st) && st.st_dev == dev && st.st_ino == ino;
#else
    struct stat st;
    return !stat(P(P_STOCK), &st) && st.st_dev == dev && st.st_ino == ino;
#endif
}
static int is_bound(void)   /* something is mounted over /opt/hmi (another device than /opt) */
{
#ifdef HMIPREP_TEST
    return exists(P("/test-bound"));
#else
    struct stat a, b;
    return !stat(P(P_STOCK), &a) && !stat(P(P_OPT), &b) && a.st_dev != b.st_dev;
#endif
}
static int do_bind(char *why, size_t wn)
{
#ifdef HMIPREP_TEST
    if (getenv("HMIPREP_TEST_BINDFAIL")) { snprintf(why, wn, "bind: test failure"); return -1; }
    char b[600];
    snprintf(b, sizeof b, "%s", P(P_COPY));
    return put_atomic(P("/test-bound"), b);
#else
    if (mount(P(P_COPY), P(P_STOCK), 0, MS_BIND, 0)) { snprintf(why, wn, "bind over /opt/hmi: %s", strerror(errno)); return -1; }
    if (mount(0, P(P_STOCK), 0, MS_REMOUNT | MS_BIND | MS_RDONLY, 0)) say("read-only remount of the bind: %s (kept writable)", strerror(errno));
    return 0;
#endif
}
static void do_unbind(void)
{
#ifdef HMIPREP_TEST
    unlink(P("/test-bound"));
#else
    if (umount2(P(P_STOCK), MNT_DETACH)) say("umount /opt/hmi: %s", strerror(errno));
#endif
}

/* ---- the hmi process ---- */
static int alive_named(const char *name)   /* a live (not zombie) process with this name */
{
    DIR *d = opendir(P("/proc"));
    if (!d) return 0;
    struct dirent *e;
    int found = 0;
    char want[40];
    snprintf(want, sizeof want, "%s\n", name);
    while (!found && (e = readdir(d))) {
        char *x, p[600], c[64], b[512];
        long pid = strtol(e->d_name, &x, 10);
        if (*x || pid <= 0) continue;
        snprintf(p, sizeof p, "%s/%ld/comm", P("/proc"), pid);
        if (get(p, c, sizeof c) || strcmp(c, want)) continue;
        snprintf(p, sizeof p, "%s/%ld/stat", P("/proc"), pid);
        char *r = get(p, b, sizeof b) ? 0 : strrchr(b, ')');
        found = r && r[1] == ' ' && r[2] != 'Z' && r[2] != 'X';
    }
    closedir(d);
    return found;
}
static int find_hmi(void)   /* the oldest process named hmi; 0 = none */
{
    DIR *d = opendir(P("/proc"));
    if (!d) return 0;
    struct dirent *e;
    int best = 0;
    while ((e = readdir(d))) {
        char *x;
        long pid = strtol(e->d_name, &x, 10);
        if (*x || pid <= 0) continue;
        char p[600], c[64];
        snprintf(p, sizeof p, "%s/%ld/comm", P("/proc"), pid);
        if (get(p, c, sizeof c)) continue;
        if (strcmp(c, "hmi\n") && strcmp(c, "hmi")) continue;
        if (!best || pid < best) best = pid;
    }
    closedir(d);
    return best;
}
static char proc_state(int pid, double *start, long *ticks)
{
    char p[600], b[1024];
    snprintf(p, sizeof p, "%s/%d/stat", P("/proc"), pid);
    if (get(p, b, sizeof b)) return '?';
    char *r = strrchr(b, ')');
    if (!r || r[1] != ' ') return '?';
    char st = r[2];
    unsigned long long v[24] = { 0 };
    char *q = r + 3;
    for (int f = 4; f <= 22 && *q; f++) { while (*q == ' ') q++; v[f] = strtoull(q, &q, 10); }
    long hz = sysconf(_SC_CLK_TCK);
    if (hz <= 0) hz = 100;
    if (start) *start = (double)v[22] / hz;
    if (ticks) *ticks = (long)(v[14] + v[15]);
    return st;
}
static int exe_is(int pid, dev_t dev, ino_t ino)
{
    char p[600];
    struct stat st;
    snprintf(p, sizeof p, "%s/%d/exe", P("/proc"), pid);
    return !stat(p, &st) && st.st_dev == dev && st.st_ino == ino;
}
static int irqs(long *gpu_out, long *ipu_out)   /* the GPU and display interrupt counts (-1 = not found); 0 = read */
{
    static char b[16384];
    long gpu = -1, ipu = -1;
    *gpu_out = *ipu_out = -1;
    if (get(P("/proc/interrupts"), b, sizeof b)) return -1;
    for (char *l = b; l && *l; l = strchr(l, '\n'), l = l ? l + 1 : 0) {
        const char *q = l;
        while (*q == ' ') q++;
        unsigned irq = 0, d = 0;
        while (*q >= '0' && *q <= '9') { irq = irq * 10 + (unsigned)(*q - '0'); q++; d++; }
        if (!d || *q != ':' || (irq != GPU_IRQ && irq != IPU_IRQ)) continue;
        q++;
        while (*q == ' ') q++;
        long cnt = 0;
        for (d = 0; *q >= '0' && *q <= '9'; q++, d++) cnt = cnt * 10 + (*q - '0');
        if (!d) continue;
        if (irq == GPU_IRQ) gpu = cnt; else ipu = cnt;
    }
    *gpu_out = gpu; *ipu_out = ipu;
    return 0;
}
static int drawn(char *why, size_t wn)
{
    long gpu, ipu;
    if (exists(P(P_HMIUP))) { snprintf(why, wn, "/tmp/wcp-hmi-up"); return 1; }
    if (irqs(&gpu, &ipu)) { snprintf(why, wn, "no /proc/interrupts"); return 0; }
    snprintf(why, wn, "GPU interrupts %ld, display interrupts %ld", gpu, ipu);
    return gpu > 0 || ipu >= IPU_MIN;
}
/* hmi drew in this start: the emulator's/link's /tmp/wcp-hmi-up, or the GPU interrupts grew by NV_GPU since
 * hmi's start (gpu0; the display interrupts are left out: they count with any picture on the display) */
static int drew_since(long gpu0, char *why, size_t wn)
{
    long gpu, ipu;
    if (exists(P(P_HMIUP))) { snprintf(why, wn, "/tmp/wcp-hmi-up"); return 1; }
    if (irqs(&gpu, &ipu)) { snprintf(why, wn, "no /proc/interrupts"); return 0; }
    snprintf(why, wn, "GPU interrupts %ld (%ld at hmi's start)", gpu, gpu0);
    return gpu >= (gpu0 > 0 ? gpu0 : 0) + NV_GPU;
}

/* ---- the root file system's write window (the radio: read-only in normal mode, rw during an update) ---- */
static int g_rw_owned;
static long free_kb(void)
{
#ifdef HMIPREP_TEST
    if (getenv("HMIPREP_TEST_FREEKB")) return atol(getenv("HMIPREP_TEST_FREEKB"));
#endif
    struct statvfs v;
    if (statvfs(P(P_OPT), &v) || !v.f_blocks) return -1;
    return (long)((unsigned long long)v.f_bavail * v.f_frsize / 1024);
}
static int root_ro(void) { struct statvfs v; return !statvfs(P(P_OPT), &v) && (v.f_flag & ST_RDONLY); }
static int g_rwlk = -1;
static int rw_open(char *why, size_t wn)
{
    g_rw_owned = 0;
    if (g_rwlk < 0) {   /* the one root-write lock, run.sh's windows take it too; bounded wait (20 s) */
        int fd = open(P(P_RWLOCK), O_RDWR | O_CREAT | O_CLOEXEC, 0600), k = 0;
        if (fd < 0) say("root write lock %s: %s (going on without it)", P_RWLOCK, strerror(errno));
        while (fd >= 0 && flock(fd, LOCK_EX | LOCK_NB) && k++ < 200 && !g_term) sleep_ms(100);
        if (fd >= 0 && (k > 200 || g_term)) { close(fd); snprintf(why, wn, "the root write lock (%s) is held by another writer for 20 s", P_RWLOCK); return -1; }
        g_rwlk = fd;
    }
    if (!root_ro()) return 0;
    if (g_root[0]) { snprintf(why, wn, "the test root is read-only"); if (g_rwlk >= 0) close(g_rwlk); g_rwlk = -1; return -1; }
#ifdef HMIPREP_TEST
    snprintf(why, wn, "test: read-only"); if (g_rwlk >= 0) close(g_rwlk); g_rwlk = -1; return -1;
#endif
    if (mount(0, "/", 0, MS_REMOUNT, 0) || root_ro()) { snprintf(why, wn, "the root file system could not be made writable (%s)", strerror(errno)); if (g_rwlk >= 0) close(g_rwlk); g_rwlk = -1; return -1; }
    g_rw_owned = 1;
    say("root file system made writable");
    return 0;
}
static void rw_unlock(void) { if (g_rwlk >= 0) { close(g_rwlk); g_rwlk = -1; } }
static void rw_close(void)
{
    sync();
    if (!g_rw_owned) { rw_unlock(); return; }
    for (int i = 0; i < 40; i++) {
        if (!mount(0, "/", 0, MS_REMOUNT | MS_RDONLY, 0) && root_ro()) { g_rw_owned = 0; say("root file system read-only again"); rw_unlock(); return; }
        if (errno != EBUSY) break;
        sleep_ms(500);
    }
    hist("WARNING: the root file system stayed WRITABLE after our flash work (%s); it stays writable until the next restart", strerror(errno));
    g_rw_owned = 0;
    rw_unlock();
}

/* ---- the replace ---- */
/* writes n bytes as /opt/hmi.wcp-part (0755), fsync, reads it back: SHA-256 must be want (hex); st = its stat */
static int write_part(const uint8_t *b, long n, const char *want, struct stat *st, long long *ms_w, char *why, size_t wn)
{
    long long a = now_ms();
    unlink(P(P_PART));
    int fd = open(P(P_PART), O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0755);
    if (fd < 0) { snprintf(why, wn, "create %s: %s", P_PART, strerror(errno)); return -1; }
    long k = 0;
#ifdef HMIPREP_TEST
    if (getenv("HMIPREP_TEST_SLOWPART")) sleep_ms(atoi(getenv("HMIPREP_TEST_SLOWPART")));
#endif
    while (k < n) { ssize_t w = write(fd, b + k, n - k > CHUNK ? CHUNK : n - k); if (w <= 0) break; k += w; }
    int ok = k == n && !fchmod(fd, 0755) && !fsync(fd);
    int e = errno;
    close(fd);
    if (!ok) { unlink(P(P_PART)); snprintf(why, wn, "write %s: %s (%ld of %ld bytes)", P_PART, strerror(e), k, n); return -1; }
    long rn = 0;
    char w2[200];
    uint8_t *back = read_all(P(P_PART), &rn, n, w2, sizeof w2);
    int same = back && rn == n && sha_hex_is(back, n, want);
    free(back);
    if (!same) { unlink(P(P_PART)); snprintf(why, wn, "%s read back is not what was written (%s)", P_PART, back ? "SHA-256" : w2); return -1; }
    if (stat(P(P_PART), st)) { unlink(P(P_PART)); snprintf(why, wn, "stat %s: %s", P_PART, strerror(errno)); return -1; }
    *ms_w = now_ms() - a;
    return 0;
}
/* the .part over /opt/hmi (a bind of ours over it goes first, only while hmi runs from it) */
static int replace(char *why, size_t wn)
{
    if (is_bound()) { unlink(P(P_PART)); snprintf(why, wn, "something is still bound over /opt/hmi: not replaced"); return -1; }
    if (rename(P(P_PART), P(P_STOCK))) { int e = errno; unlink(P(P_PART)); snprintf(why, wn, "rename over /opt/hmi: %s", strerror(e)); return -1; }
    fsync_dir(P(P_OPT));
    sync();
    return 0;
}
static int undo_write(const char *t, size_t n, char *why, size_t wn)   /* both copies; at least one proven */
{
    char r[2][120];
    int ok = 0;
    mkdir(P(P_UIDIR), 0755);
    mkdir(P("/pss2/wcpui"), 0755);
    for (int i = 0; i < 2; i++) {
        long bn = 0;
        char *b = 0;
        r[i][0] = 0;
        if (put_atomic_n(undo_path(i), t, n)) { snprintf(r[i], sizeof r[i], "write: %s", strerror(errno)); continue; }
        b = (char *)read_all(undo_path(i), &bn, n, r[i], sizeof r[i]);
        if (b && (size_t)bn == n && !memcmp(b, t, n) && !undo_check(b, bn, 0, r[i], sizeof r[i])) { ok++; snprintf(r[i], sizeof r[i], "ok"); }
        else if (!r[i][0] || !strcmp(r[i], "ok")) snprintf(r[i], sizeof r[i], "read back differs");
        free(b);
    }
    snprintf(why, wn, "undo copy 1 %s, undo copy 2 %s", r[0], r[1]);
    return ok ? 0 : -1;
}

/* apply: the flash as the switches want it. 0 = as wanted (done or already), 1 = failed (flash unchanged or still
 * restorable), 3 = another apply runs, 4 = refused. res: one line for logs */
static int apply_run(const char *ctx, int install, char *res, size_t rn)
{
    char why[600] = "", w2[600] = "";
    int unbound = 0;
    long long t0 = now_ms(), ms_r = 0, ms_w = 0;
    int lk = open(P(P_LOCK), O_RDWR | O_CREAT | O_CLOEXEC, 0600);
    if (lk < 0 || flock(lk, LOCK_EX | LOCK_NB)) { snprintf(res, rn, "another flash job runs: nothing done"); if (lk >= 0) close(lk); return 3; }
    /* our RAM copy bound over /opt/hmi (a restore start): /opt/hmi would show the copy, not the flash file. Taken away
     * first (lazily: hmi keeps running from the copy), only once hmi runs; before that nothing is done now */
    if (is_bound()) {
        for (int i = 0; i < 300 && !find_hmi() && !g_term; i++) sleep_ms((long)(100 * g_scale));
        if (!find_hmi()) { snprintf(res, rn, "our RAM copy is bound over /opt/hmi and no hmi runs yet: nothing done now"); flock(lk, LOCK_UN); close(lk); return 1; }
        do_unbind();
        unbound = 1;
        say("our bind over /opt/hmi lazily unmounted before the flash job (hmi keeps running from the RAM copy)");
    }
    struct flash f;
    flash_look(&f);
    int want = want_native(w2, sizeof w2);
    /* outside the install the flash is only ever put back to VW's file, and only while hmi runs from
     * our RAM copy (a restore start): never a rename over a running /opt/hmi (its old inode would keep the root rw) */
    if (!install) {
        if (want) { want = 0; snprintf(w2, sizeof w2, "outside the install the flash only goes back to VW's file (a change takes effect at the next flash)"); }
        if (f.cls == F_PATCHED && !unbound) {
            snprintf(res, rn, "hmi runs from /opt/hmi's flash file: VW's file goes back only in a start that runs VW's hmi from RAM (the next start)");
            flock(lk, LOCK_UN); close(lk); say("apply (%s): %s", ctx, res); return 4;
        }
    }
    long fb0 = free_kb(), fb1;
    int rc = 1, act = 0;   /* act 1 = patch, 2 = restore, 3 = clean-up only */
    uint8_t *cur = 0, *stock = 0, *out = 0;
    char *ut = 0;
    size_t un = 0;
    long curn = 0, outn = 0;
    int which = 0;
    say("apply (%s): flash %s%s, wanted: %s%s%s; free %ld KiB", ctx, fname[f.cls], f.cls == F_PATCHED ? (f.ident ? " (the recorded file)" : " (NOT the recorded file)") : "",
        want ? "the changed hmi" : "VW's hmi", want ? "" : ": ", want ? "" : w2, fb0);
    if (f.cls == F_NONE || f.cls == F_UNKNOWN) { snprintf(res, rn, "/opt/hmi is %s (%lld bytes): neither VW's " HMI_FW " file nor ours, nothing done", f.cls == F_NONE ? "missing" : "unknown", (long long)f.st.st_size); rc = 4; goto out; }
    if (want) {
        g_opt_off = -1;
        if (patch_load(why, sizeof why)) { snprintf(res, rn, "hmi.patch refused: %s", why); rc = 4; goto out; }
        if (!g_has_result || (!g_npr && !g_seg_size)) { snprintf(res, rn, "hmi.patch has no ranges or no result line: nothing done"); rc = 4; goto out; }
        long long ps, pm; unsigned long long pi;
        patch_id(&ps, &pm, &pi);
        const char *var = g_opt_n ? (g_opt_off ? "left-out" : "applied") : "-";
        if (f.cls == F_PATCHED && f.ident && !strcmp(f.r.var, var) && f.r.psize == ps && f.r.pmtime == pm && f.r.pino == pi) act = 3;
        else act = 1;
    } else act = f.cls == F_PATCHED ? 2 : 3;
    if (act == 3) {   /* only leftovers: a .part, a stale record, a restore marker once VW's file is back */
        int part = exists(P(P_PART)), stale = f.cls == F_STOCK && (f.have_rec || exists(P(P_OLDREC))), rmark = f.cls == F_STOCK && exists(P(P_RESTORE));
        if (rmark) { unlink(P(P_RESTORE)); hist("restore done earlier: VW's hmi is on flash, restore marker removed"); }
        if (part || stale) {
            if (rw_open(why, sizeof why)) { snprintf(res, rn, "clean-up not done: %s", why); goto out; }
            if (part) unlink(P(P_PART));
            if (stale) { unlink(P(P_REC)); unlink(P(P_OLDREC)); }
            fsync_dir(P(P_OPT)); fsync_dir(P(P_UIDIR));
            rw_close();
        }
        snprintf(res, rn, "flash already as wanted (%s)%s%s", f.cls == F_PATCHED ? "the changed hmi" : "VW's hmi", part ? ", a left-over .part removed" : "", stale ? ", a stale record removed" : "");
        rc = 0;
        goto out;
    }
    /* VW's bytes in memory: from the flash (the 5614 file) or from the changed file + undo */
    long long a = now_ms();
    cur = read_all(P(P_STOCK), &curn, (long)HMI_SIZE + (8L << 20), why, sizeof why);
    if (!cur) { snprintf(res, rn, "read /opt/hmi: %s", why); goto out; }
    if (f.cls == F_STOCK) {
        if (!sha_hex_is(cur, curn, HMI_SHA256)) { snprintf(res, rn, "/opt/hmi has the " HMI_FW " size but not its SHA-256: not VW's known file, nothing done"); rc = 4; goto out; }
        stock = cur; cur = 0;
    } else {
        stock = undo_rebuild(cur, curn, &which, why, sizeof why);
        if (!stock) { snprintf(res, rn, "restore impossible: VW's bytes cannot be rebuilt: %s. Flash VW's " HMI_FW " update (card wcp-rescue if the screen stays black)", why); goto out; }
    }
    ms_r = now_ms() - a;
    if (act == 1) {
        g_seg_off = (HMI_SIZE + 0xfff) & ~0xfffL;
        outn = out_size();
        out = calloc(1, outn);
        long ph = -1;
        if (!out) { snprintf(res, rn, "no memory"); goto out; }
        memcpy(out, stock, HMI_SIZE);
        for (int i = 0; i < g_npr; i++) {   /* the old bytes of every range (stock, zeros in the segment) */
            struct prange *r = &g_pr[i];
            uint8_t *z = in_stock(r->off, r->len) ? 0 : calloc(1, r->len), d[32];
            sha_buf(z ? z : stock + r->off, r->len, d);
            free(z);
            if (memcmp(d, r->old, 32)) { snprintf(res, rn, "patch range %d: the stock bytes are not as expected: nothing done", i); rc = 4; goto out; }
        }
        if (g_seg_size && seg_header(out, outn, &ph, why, sizeof why)) { snprintf(res, rn, "%s", why); rc = 4; goto out; }
        for (int pass = 0; pass < 2; pass++)
            for (int i = 0; i < g_npr; i++) {
                struct prange *r = &g_pr[i];
                if (r->kind != (pass ? PK_BYTES : PK_COPY)) continue;
                if (r->kind == PK_BYTES) memcpy(out + r->off, r->new, r->len); else memcpy(out + r->off, stock + r->src, r->len);
            }
        char want_hex[65];
        tohex(g_result, want_hex);
        if (!sha_hex_is(out, outn, want_hex)) { snprintf(res, rn, "the changed hmi made here is not the patch's result: nothing done"); rc = 4; goto out; }
        /* the undo, proven before anything is renamed */
        ut = undo_make(stock, outn, &un);
        uint8_t *proof = ut ? malloc(outn) : 0;
        int proven = 0;
        if (proof) { memcpy(proof, out, outn); proven = !undo_apply(ut, un, proof, outn, why, sizeof why) && sha_hex_is(proof, HMI_SIZE, HMI_SHA256); free(proof); }
        if (!proven) { snprintf(res, rn, "the undo data does not give VW's file back (%s): nothing done", why[0] ? why : "SHA-256"); goto out; }
        long need = (outn + 1023) / 1024 + SLACK_KB;
        if (fb0 >= 0 && fb0 < need) { snprintf(res, rn, "not enough room on flash for the temporary file (free %ld KiB, needs %ld KiB): nothing done", fb0, need); rc = 4; goto out; }
        if (rw_open(why, sizeof why)) { snprintf(res, rn, "%s: nothing done", why); goto out; }
        struct stat pst;
        if (write_part(out, outn, want_hex, &pst, &ms_w, why, sizeof why)) { snprintf(res, rn, "%s: /opt/hmi untouched", why); rw_close(); goto out; }
        if (undo_write(ut, un, w2, sizeof w2)) { unlink(P(P_PART)); snprintf(res, rn, "no undo copy could be written (%s): /opt/hmi untouched", w2); rw_close(); goto out; }
        struct rec r = { 0 };
        r.size = pst.st_size; r.mtime = pst.st_mtime; r.ino = pst.st_ino;
        snprintf(r.sha, sizeof r.sha, "%s", want_hex);
        snprintf(r.opt, sizeof r.opt, "%s", g_opt_n ? g_opt_name : "-");
        snprintf(r.var, sizeof r.var, "%s", g_opt_n ? (g_opt_off ? "left-out" : "applied") : "-");
        patch_id(&r.psize, &r.pmtime, &r.pino);
        if (rec_write(&r)) { unlink(P(P_PART)); snprintf(res, rn, "the record could not be written: /opt/hmi untouched"); rw_close(); goto out; }
#ifdef HMIPREP_TEST
        if (getenv("HMIPREP_TEST_NORENAME")) { snprintf(res, rn, "test: stopped before the rename"); rw_close(); goto out; }
#endif
        if (replace(why, sizeof why)) { snprintf(res, rn, "%s: /opt/hmi untouched", why); rw_close(); goto out; }
        unlink(P(P_OLDREC));
        rw_close();
        fb1 = free_kb();
        hist("flash: the changed hmi written over /opt/hmi (%s; variant %s; %ld bytes; %s from %s; %s) in %lld ms (read %lld, write+check %lld); free %ld -> %ld KiB",
             ctx, r.var, outn, "VW's bytes", f.cls == F_STOCK ? "the flash" : (which == 1 ? "undo copy 1" : "undo copy 2"), w2, now_ms() - t0, ms_r, ms_w, fb0, fb1);
        snprintf(res, rn, "patched: the changed hmi on flash (variant %s) in %lld ms; %s; free %ld -> %ld KiB", r.var, now_ms() - t0, w2, fb0, fb1);
        rc = 0;
    } else {   /* restore */
        long need = (HMI_SIZE + 1023) / 1024 + SLACK_KB;
        if (fb0 >= 0 && fb0 < need) { snprintf(res, rn, "not enough room on flash for the temporary file (free %ld KiB, needs %ld KiB): restore not done", fb0, need); goto out; }
        if (rw_open(why, sizeof why)) { snprintf(res, rn, "%s: restore not done", why); goto out; }
        struct stat pst;
        if (write_part(stock, HMI_SIZE, HMI_SHA256, &pst, &ms_w, why, sizeof why)) { snprintf(res, rn, "%s: restore not done", why); rw_close(); goto out; }
#ifdef HMIPREP_TEST
        if (getenv("HMIPREP_TEST_NORENAME")) { snprintf(res, rn, "test: stopped before the rename"); rw_close(); goto out; }
#endif
        if (replace(why, sizeof why)) { snprintf(res, rn, "%s: restore not done", why); rw_close(); goto out; }
        unlink(P(P_REC)); unlink(P(P_OLDREC));
        fsync_dir(P(P_UIDIR));
        sync();
        rw_close();
        unlink(P(P_RESTORE));
        fb1 = free_kb();
        hist("flash: VW's hmi back on /opt/hmi (%s; from undo copy %d) in %lld ms (rebuild %lld, write+check %lld); free %ld -> %ld KiB",
             ctx, which, now_ms() - t0, ms_r, ms_w, fb0, fb1);
        snprintf(res, rn, "restored: VW's hmi on flash (undo copy %d) in %lld ms; free %ld -> %ld KiB", which, now_ms() - t0, fb0, fb1);
        rc = 0;
    }
out:
    if (unbound) {   /* the flash is not VW's file after all: the RAM copy goes back over it, so an hmi restart
                      * in this start never runs the changed file while VW's is wanted */
        struct flash g;
        char wb[300] = "";
        flash_look(&g);
        if (g.cls != F_STOCK) {
            if (exists(P(P_COPY)) && !do_bind(wb, sizeof wb)) hist("flash job did not end with VW's file: the RAM copy is bound over /opt/hmi again for this start");
            else hist("WARNING: flash job did not end with VW's file and the RAM copy could not be bound again (%s): an hmi restart in this start would run the changed hmi", wb[0] ? wb : "no RAM copy");
        }
    }
    if ((rc == 1 || rc == 4) && act == 1) {   /* the changed hmi could not be written: native off, so no start waits for it */
        unlink(P(P_NATIVEUI));
        if (f.cls == F_PATCHED) { mkdir(P("/pss2/wcpui"), 0755); put_atomic(P(P_RESTORE), "the changed hmi could not be rewritten"); }
        hist("native screen OFF: the flash job failed (%s)%s", res, f.cls == F_PATCHED ? "; VW's hmi goes back onto the flash (restore pending)" : "; VW's hmi stays on flash");
    }
    if (rc && rc != 3) { say("apply (%s): %s", ctx, res); if (rc == 1 || rc == 4) hist("flash job (%s) not done: %s", ctx, res); }
    else say("apply (%s): %s", ctx, res);
    free(cur); free(stock); free(out); free(ut);
    flock(lk, LOCK_UN);
    close(lk);
    return rc;
}

/* ---- the plan of a start (cheap: stat and small files only) ---- */
enum { PL_STOCK, PL_NATIVE, PL_RESTORE, PL_UNKNOWN };
static int plan(struct flash *f, char *why, size_t wn)
{
    char w[300];
    flash_look(f);
    if (in_update_mode()) { snprintf(why, wn, "update mode"); return f->cls == F_PATCHED ? PL_RESTORE : PL_STOCK; }
    if (f->cls == F_STOCK) {
        snprintf(why, wn, "%s", f->have_rec ? "/opt/hmi is VW's " HMI_FW " size: VW's file (the record is stale: a VW flash or a finished restore)" : "VW's file on flash");
        return PL_STOCK;
    }
    if (f->cls != F_PATCHED) { snprintf(why, wn, "/opt/hmi is %s (%lld bytes): neither VW's " HMI_FW " file nor the changed one", f->cls == F_NONE ? "missing" : "of an unknown size", (long long)f->st.st_size); return PL_UNKNOWN; }
    if (!want_native(w, sizeof w)) { snprintf(why, wn, "%s", w); return PL_RESTORE; }
    if (!f->ident) { snprintf(why, wn, "/opt/hmi is not the file the record describes (inode/mtime)"); return PL_RESTORE; }
    if (strcmp(f->r.var, want_var(&f->r))) say("Phones list setting changed (%s): the other variant takes effect at the next flash", f->r.opt);
    long long ps, pm; unsigned long long pi;
    patch_id(&ps, &pm, &pi);
    if (ps != f->r.psize || pm != f->r.pmtime || pi != f->r.pino) { snprintf(why, wn, "hmi.patch is not the one the flash was changed with"); return PL_RESTORE; }
    snprintf(why, wn, "the changed hmi on flash, as recorded");
    return PL_NATIVE;
}

/* ---- a restore start: VW's hmi rebuilt in RAM and bound (0 = bound) ---- */
struct prep { long long ms; int which; dev_t dev; ino_t ino; };
static int ram_stock(struct prep *pr, long long t0, int limit, pid_t parent, char *why, size_t wn)
{
    struct stat tmp, dir, cs;
    long n = 0;
    memset(pr, 0, sizeof *pr);
#ifdef HMIPREP_TEST
    if (getenv("HMIPREP_TEST_SLOW")) sleep_ms(atoi(getenv("HMIPREP_TEST_SLOW")));
#endif
    uint8_t *cur = read_all(P(P_STOCK), &n, (long)HMI_SIZE + (8L << 20), why, wn);
    if (!cur) return -1;
    uint8_t *stock = undo_rebuild(cur, n, &pr->which, why, wn);
    free(cur);
    if (!stock) return -1;
    if (mkdir(P(P_DIR), 0700) && errno != EEXIST) { free(stock); snprintf(why, wn, "mkdir %s: %s", P_DIR, strerror(errno)); return -1; }
    if (stat(P(P_TMP), &tmp) || stat(P(P_DIR), &dir)) { free(stock); snprintf(why, wn, "stat /tmp: %s", strerror(errno)); return -1; }
#ifndef HMIPREP_TEST
    if (dir.st_dev == tmp.st_dev && mount("tmpfs", P(P_DIR), "tmpfs", MS_NOSUID | MS_NODEV, "size=16m,mode=0700")) {
        free(stock); snprintf(why, wn, "mount tmpfs on %s: %s", P_DIR, strerror(errno)); return -1;
    }
#endif
    char part[600];
    snprintf(part, sizeof part, "%s.part", P(P_COPY));
    int fd = open(part, O_RDWR | O_CREAT | O_TRUNC | O_CLOEXEC, 0755);
    long k = 0;
    while (fd >= 0 && k < HMI_SIZE) { ssize_t w = write(fd, stock + k, HMI_SIZE - k); if (w <= 0) break; k += w; }
    free(stock);
    int ok = fd >= 0 && k == HMI_SIZE && !fchmod(fd, 0755) && !fstat(fd, &cs);
    if (fd >= 0) close(fd);
    long bn = 0;
    char w3[200];
    uint8_t *back = ok ? read_all(part, &bn, HMI_SIZE, w3, sizeof w3) : 0;
    ok = back && bn == HMI_SIZE && sha_hex_is(back, bn, HMI_SHA256);
    free(back);
    if (!ok || rename(part, P(P_COPY))) { unlink(part); snprintf(why, wn, "the RAM copy could not be written or read back"); return -1; }
    pr->dev = cs.st_dev; pr->ino = cs.st_ino;
    long long el = now_ms() - t0;
    if (getppid() != parent || el > limit - 100) { unlink(P(P_COPY)); snprintf(why, wn, "VW's hmi was ready in RAM only after %lld ms (limit %d ms): no late bind", el, limit); return -2; }
    if (do_bind(why, wn) || !bound_now(pr->dev, pr->ino)) { if (!why[0]) snprintf(why, wn, "the bind did not show at /opt/hmi"); do_unbind(); unlink(P(P_COPY)); return -1; }
    pr->ms = now_ms() - t0;
    return 0;
}

/* ---- the watcher ---- */
/* the SHA-256 of the installed hmi.patch: the file itself, else its line in /opt/wcp/MANIFEST.sha256 (never
 * an empty word); "unknown" only when neither can be read (the install then keeps the mark: native stays off) */
static void patch_sha(char ph[65])
{
    char e[200], m[8192];
    long n = 0;
    uint8_t d[32], *pb = read_all(P(P_PATCH), &n, 4L << 20, e, sizeof e);
    strcpy(ph, "unknown");
    if (pb) { sha_buf(pb, n, d); tohex(d, ph); free(pb); return; }
    if (get(P("/opt/wcp/MANIFEST.sha256"), m, sizeof m)) return;
    for (char *l = m; l && *l; l = strchr(l, '\n'), l = l ? l + 1 : 0) {
        char h[80], f[80];
        if (sscanf(l, "%79s %79s", h, f) == 2 && !strcmp(f, "ui/hmi.patch") && strlen(h) == 64 && strspn(h, "0123456789abcdef") == 64) { strcpy(ph, h); return; }
    }
}
static void mark_bad(const char *why)   /* the mark names the hmi.patch that failed: the install keeps native off for that same patch only */
{
    char ph[65], wb[700];
    patch_sha(ph);
    snprintf(wb, sizeof wb, "patch=%s %s\n", ph, why);
    mkdir(P("/pss2/wcpui"), 0755);
    put_atomic(P(P_BAD), wb);
}
static void restore_now(struct state *s, const char *why)
{
    s->bad++;
    s->nv = 0; s->fb = 0;
    strcpy(s->pend, "-");
    st_save(s);
    unlink(P(P_NATIVEUI));
    mkdir(P("/pss2/wcpui"), 0755);
    put_atomic(P(P_RESTORE), why);
    mark_bad(why);
    hist("verdict BAD (%s): the native screen is OFF until a WCPFULL with another hmi.patch (a reflash of this build keeps it off); the next start runs VW's hmi from RAM and puts VW's file back onto the flash (bad starts so far %d)", why, s->bad);
}
static void wait_hmi_then(int need_ms)   /* hmi up (at most 30 s), then need_ms more */
{
    for (int i = 0; i < 300 && !find_hmi() && !g_term; i++) sleep_ms((long)(100 * g_scale));
    sleep_ms((long)(need_ms * g_scale));
}
static void watch_native(struct state *s, struct flash *f, long long t0)
{
    int pid = 0;
    double hstart = 0;
    long ticks0 = 0, ticks = 0;
    int noted = 0;
    for (;;) {   /* no hmi yet: no verdict (screen may be off); counted at the next start if never drawn */
        pid = find_hmi();
        if (pid) break;
        if (g_term) { say("SIGTERM before hmi started: no verdict (counted at the next start as never drawn)"); return; }
        if (!noted && now_ms() - t0 > NOHMI_S * 1000 * g_scale) {
            noted = 1;
            hist("no hmi process 30 s after the start: no verdict (the screen may be off); if this start ends without drawing it counts as never drawn");
            if (getenv("HMIPREP_TEST_ONCE")) return;
        }
        sleep_ms((long)((noted ? 500 : 100) * g_scale));
    }
    char st = proc_state(pid, &hstart, &ticks0);
    int ours = exe_is(pid, f->st.st_dev, f->st.st_ino);
    say("hmi pid %d started at up=%.2f (state %c); %s", pid, hstart, st, ours ? "it runs the changed file from flash" : "it does NOT run the recorded file");
    if (!ours) {
        s->mode = M_MISSED; strcpy(s->pend, "-"); st_save(s);
        hist("hmi (pid %d, started at up=%.2f) is not the recorded /opt/hmi: no verdict", pid, hstart);
        return;
    }
    hist("hmi started at up=%.2f: the changed hmi from flash in use", hstart);
    long gpu0 = -1, ipu0;
    irqs(&gpu0, &ipu0);
    char dw[160];
    if (!s->dr && drew_since(gpu0, dw, sizeof dw)) {   /* before the SHA-256 pass (it takes a few seconds) */
        s->dr = 1; s->nv = 0; s->fb = 0; st_save(s);
        hist("hmi drew (%s): a restart in this start is not counted", dw);
    }
    {   /* the whole file against the record's SHA-256, at low priority */
        static uint8_t b[CHUNK];
        uint8_t d[32];
        char h[65];
        struct sha256 sh;
        int fd = open(P(P_STOCK), O_RDONLY | O_CLOEXEC);
        ssize_t k;
        long long a = now_ms();
        setpriority(PRIO_PROCESS, 0, 19);
        sha256_init(&sh);
        long long lp = a;
        while (fd >= 0 && (k = read(fd, b, sizeof b)) > 0) {
            sha256_update(&sh, b, k);
            if (!s->dr && now_ms() - lp >= 1000) {   /* drawing seen during this pass too (nice 19: it can take long) */
                lp = now_ms();
                if (drew_since(gpu0, dw, sizeof dw)) { s->dr = 1; s->nv = 0; s->fb = 0; st_save(s); hist("hmi drew (%s): a restart in this start is not counted", dw); }
            }
        }
        if (fd >= 0) close(fd);
        sha256_final(&sh, d); tohex(d, h);
        setpriority(PRIO_PROCESS, 0, 0);
        if (fd < 0 || strcmp(h, f->r.sha)) { restore_now(s, "the changed hmi's SHA-256 on flash is not the record's"); return; }
        say("the changed hmi's SHA-256 is the record's (%lld ms)", now_ms() - a);
    }
    int verdict = 0, linkbad = 0, nodraw = 0;
    struct state before = *s;
    double tv = hstart + VERDICT_S * g_scale;
    for (int it = 0;; it++) {
        char w[160];
        st = proc_state(pid, 0, &ticks);
        double up = uptime();
        if (g_term) { say("SIGTERM: the system goes down; no verdict from this watcher"); return; }
        if (!s->dr && !verdict && it % 4 == 0 && drew_since(gpu0, dw, sizeof dw)) {   /* about once a second */
            s->dr = 1; s->nv = 0; s->fb = 0; st_save(s);
            hist("hmi drew (%s): a restart in this start is not counted", dw);
        }
        if (st == '?' || st == 'Z' || st == 'X') {
            for (int k = 0; k < GONE_GRACE_S * 4 && !g_term; k++) sleep_ms((long)(250 * g_scale));
            if (g_term || !alive_named("pwr_agent")) { say("hmi gone (state %c) while the system goes down (%s): no verdict", st, g_term ? "SIGTERM" : "no pwr_agent"); return; }
            restore_now(s, st == '?' ? "crash: hmi gone" : "crash: hmi is a zombie");
            return;
        }
        if (!verdict && up >= tv && (!nodraw || it % 4 == 0)) {   /* after a no-drawing look: about once a second */
            int d = drawn(w, sizeof w);
            if (!nodraw || d) say("verdict check: state %c, %s, hmi CPU %ld ticks since its first look", st, w, ticks - ticks0);
            if (d && st != 'T') {
                s->bad = 0; s->nv = 0; s->fb = 0; strcpy(s->pend, "-");
                st_save(s);
                hist("verdict GOOD: hmi alive (state %c) and drawn (%s) %s", st, w, nodraw ? "after its first 60 s (the screen came on late)" : "60 s after its start");
                verdict = 1;
            } else if (st == 'T' && !nodraw) {   /* stopped at the first look only (later: no verdict) */
                char why[200];
                snprintf(why, sizeof why, "frozen: %s, state %c, 60 s after hmi's start", d ? "drawn but stopped" : "no drawing", st);
                restore_now(s, why);   /* final at once: native off, the next start restores */
                return;
            } else {
                /* no verdict: a screen woken off draws only once switched on; never drawn = counted next start */
                if (!nodraw) hist("no drawing 60 s after hmi's start (state %c, %s): no verdict yet (the screen may be off); GOOD as soon as it draws", st, w);
                nodraw = 1;
            }
        }
        if (verdict == 1 && !linkbad) {
            char lb[160];
            if (!get(P(P_LINKBAD), lb, sizeof lb)) {
                char why[220];
                linkbad = 1;
                lb[strcspn(lb, "\r\n")] = 0;
                snprintf(why, sizeof why, "the link in the changed hmi is not working (run.sh: %s)", lb[0] ? lb : "no reason given");
                *s = before;
                restore_now(s, why);
                return;
            }
        }
        if (getenv("HMIPREP_TEST_ONCE") && (verdict == 1 || nodraw)) return;
        sleep_ms((long)((verdict == 1 ? 2000 : 250) * g_scale));
    }
}

/* ---- go ---- */
static int g_m5;   /* this start restores: FB_LIM rounds of never-drawn native starts */
static int g_once; /* this start: VW's hmi from RAM once (round g_once); flash and native switch unchanged */
static int child_go(int wfd, pid_t parent, long long t0, int limit, int pl, struct flash *f, const char *pwhy)
{
    struct state s;
    char why[700] = "", prev[300] = "", res[700];
    char ans = 'S';
    struct prep pr = { 0 };
    st_load(&s);
    say("go: plan %s (%s); state bad=%d nv=%d pend=%s mode=%s; limit %d ms", pl == PL_NATIVE ? "native" : pl == PL_RESTORE ? "VW's hmi in RAM" : pl == PL_STOCK ? "VW's hmi from flash" : "unknown",
        pwhy, s.bad, s.nv, s.pend, mname[s.mode], limit);
    if (!strcmp(s.pend, g_boot)) {   /* launch.sh again in this start */
        ans = pl == PL_NATIVE ? 'P' : pl == PL_STOCK ? 'S' : 'U';
        if (write(wfd, &ans, 1) != 1) {}
        say("go: already ran in this start: nothing done");
        return 0;
    }
    if (strcmp(s.pend, "-")) {   /* counted only when its hmi never drew */
        if (s.dr) {
            s.nv = 0;
            snprintf(prev, sizeof prev, "start %s ended without a verdict (%s) after the screen had drawn: not counted, the native screen stays on", s.pend, mname[s.mode]);
        } else {
            s.nv++;
            snprintf(prev, sizeof prev, "start %s ended without a verdict (%s) and the screen never drew: counted (%d of %d in a row)", s.pend, mname[s.mode], s.nv, NV_LIM);
        }
        strcpy(s.pend, "-");
    }
    if (g_m5 || pl != PL_NATIVE) s.nv = 0;   /* a start that is not a native one ends the row */
    if (g_once) s.fb = g_once;
    if (g_m5) s.fb = 0;
    s.dr = 0;
    int rr = 0;
    if (pl == PL_NATIVE) { ans = 'P'; s.mode = M_CHANGED; }
    else if (pl == PL_STOCK) { ans = 'S'; s.mode = M_STOCK; snprintf(why, sizeof why, "%s", pwhy); }
    else if (pl == PL_UNKNOWN) { ans = 'U'; s.mode = M_UNKNOWN; snprintf(why, sizeof why, "%s", pwhy); }
    else if (!(rr = ram_stock(&pr, t0, limit, parent, why, sizeof why))) { ans = 'R'; s.mode = M_RESTORE; }
    else { ans = 'F'; s.mode = M_FORCED; }
    long long el = now_ms() - t0;
    if (write(wfd, &ans, 1) != 1) say("could not tell the parent");
    close(wfd);
    int late = now_ms() - t0 > limit || getppid() != parent;   /* the start went on without waiting for this answer */
    /* everything below is after the parent's answer: pwr_agent is already starting */
    if (ans == 'F') {
        unlink(P(P_COPY));
#ifndef HMIPREP_TEST
        struct stat a, b;
        if (!stat(P(P_TMP), &a) && !stat(P(P_DIR), &b) && a.st_dev != b.st_dev && umount2(P(P_DIR), MNT_DETACH)) say("umount %s: %s", P_DIR, strerror(errno));
#endif
    }
    strcpy(s.pend, pl == PL_NATIVE ? g_boot : "-");
    st_save(&s);
    if (prev[0]) hist("%s", prev);
    if (g_m5) hist("%d rounds of %d native starts in a row that ended without the screen ever drawing (no native start drew in between): counted as bad, the native screen is OFF until a WCPFULL with another hmi.patch (a reflash of this build keeps it off); VW's hmi now", FB_LIM, g_m5);
    if (g_once) hist("%d native starts in a row ended without the screen ever drawing (round %d of %d): VW's hmi from RAM for this start only; the changed hmi stays on flash and the next start is native again", NV_LIM, g_once, FB_LIM);
    if (ans == 'P') hist("start: native screen: the changed hmi from flash (patched), no copy, checked in %lld ms", el);
    else if (ans == 'R') hist("start: VW's hmi rebuilt in RAM from the flash + undo copy %d and bound in %lld ms (limit %d ms; %s); %s", pr.which, pr.ms, limit, pwhy,
                              late ? "the start had already gone on (VW's bytes)" : "in time");
    else if (ans == 'F') {
        if (g_once) hist("start: VW's hmi could not be made in RAM for this start (%s): the changed hmi (patched) runs; the next start is native as usual", why);
        else if (rr == -2) hist("start: the changed hmi (patched) from flash although VW's is wanted (%s): %s; it runs; the next start tries again", pwhy, why);
        else hist("start: restore impossible: %s (%s). The changed hmi (patched) runs; the restore stays pending and is tried again at every start. Flash VW's " HMI_FW " update (card wcp-rescue if the screen stays black)", why, pwhy);
    }
    else hist("start: VW's hmi: %s (decided in %lld ms)", why, el);
    /* the watcher: detached; SIGTERM (shutdown) ends it */
    int nfd = open("/dev/null", O_RDWR);
    if (nfd >= 0) { dup2(nfd, 0); dup2(nfd, 1); dup2(nfd, 2); if (nfd > 2) close(nfd); }
    if (chdir("/")) {}
    struct sigaction sa;
    memset(&sa, 0, sizeof sa);
    sa.sa_handler = on_term;
    sigaction(SIGTERM, &sa, 0);
    sigaction(SIGINT, &sa, 0);
    sigaction(SIGHUP, &sa, 0);
    if (ans == 'P') watch_native(&s, f, t0);
    else if (ans == 'R') {
        /* VW's file back onto the flash once hmi runs from the RAM copy (only here, never while hmi
         * runs from /opt/hmi's flash file; 'F' = hmi runs from flash: nothing now, the next start tries again) */
        wait_hmi_then(2000);
        int pid = find_hmi();
        if (pid) hist("hmi started: %s", exe_is(pid, pr.dev, pr.ino) ? "VW's hmi from the RAM copy in use" : "NOT the RAM copy (no verdict)");
        if (g_once) say("one start with VW's hmi from RAM: the flash keeps the changed hmi (no flash job)");
        else if (!g_term) {
            int rc = apply_run("after a start from the RAM copy", 0, res, sizeof res);
            if (rc == 3) { sleep_ms(5000); rc = apply_run("after a start from the RAM copy", 0, res, sizeof res); }
            if (rc) hist("flash still not as wanted (%s): the next start tries again", res);
        }
    } else if (ans == 'S' && (f->have_rec || exists(P(P_PART)) || exists(P(P_RESTORE)) || exists(P(P_OLDREC)))) {
        wait_hmi_then(10000);
        if (!g_term) apply_run("clean-up", 0, res, sizeof res);
    }
    say("watcher ends");
    return 0;
}
static int cmd_go(void)
{
    long long t0 = now_ms();
    char b[32], pwhy[400] = "";
    struct flash f;
    if (is_bound()) {   /* our RAM copy already over /opt/hmi: go ran in this start (VW's hmi); never a flash job now */
        say("go: our RAM copy is already bound over /opt/hmi (go ran in this start): nothing done");
        return 1;
    }
    int pl = plan(&f, pwhy, sizeof pwhy);
    /* native starts that ended before their verdict and in which hmi never drew, in a
     * row (a knob restart after the screen was up is not counted). This start is the NV_LIM-th? Then
     * VW's hmi now (from RAM; the flash put back after), hmi-bad patch=<sha>. */
    if (pl == PL_NATIVE) {
        struct state s;
        st_load(&s);
        if (strcmp(s.pend, "-") && strcmp(s.pend, g_boot) && s.mode == M_CHANGED && !s.dr && s.nv + 1 >= NV_LIM) {
            if (s.fb + 1 >= FB_LIM) {   /* the last round: native off for this hmi.patch, VW's file back onto the flash */
                g_m5 = s.nv + 1;
                unlink(P(P_NATIVEUI));
                mkdir(P("/pss2/wcpui"), 0755);
                snprintf(pwhy, sizeof pwhy, "%d rounds of %d native starts in a row that never drew, no native start drawing in between", FB_LIM, g_m5);
                put_atomic(P(P_RESTORE), pwhy);
                mark_bad(pwhy);
            } else {                    /* VW's hmi from RAM for this start only; the flash and the switch stay */
                g_once = s.fb + 1;
                snprintf(pwhy, sizeof pwhy, "%d native starts in a row never drew: VW's hmi for this start only (round %d of %d)", s.nv + 1, g_once, FB_LIM);
            }
            pl = PL_RESTORE;
        }
    }
    int limit = WAIT_DEF;
    if (pl == PL_RESTORE) {
        limit = get(P(P_RWAIT), b, sizeof b) ? RWAIT_DEF : atoi(b);
        if (limit < RWAIT_MIN || limit > RWAIT_MAX) limit = RWAIT_DEF;
    } else {
        limit = get(P(P_WAIT), b, sizeof b) ? WAIT_DEF : atoi(b);
        if (limit < WAIT_MIN || limit > WAIT_MAX) limit = WAIT_DEF;
    }
    alarm((unsigned)(limit / 1000 + 2));   /* the parent's hard stop */
    int p[2];
    if (pipe2(p, O_CLOEXEC)) return 3;
    pid_t parent = getpid();
    pid_t c = fork();
    if (c < 0) return 3;
    if (c == 0) {
        close(p[0]);
        alarm(0);
        setsid();
        signal(SIGPIPE, SIG_IGN);
        setpriority(PRIO_PROCESS, 0, 0);
        _exit(child_go(p[1], parent, t0, limit, pl, &f, pwhy));
    }
    close(p[1]);
    char r = 0;
    for (;;) {
        long left = limit - (long)(now_ms() - t0);
        if (left <= 0) break;
        struct pollfd pf = { p[0], POLLIN, 0 };
        int k = poll(&pf, 1, (int)left);
        if (k < 0 && errno == EINTR) continue;
        if (k > 0 && read(p[0], &r, 1) != 1) r = 0;
        break;
    }
    if (!r) say("go: no answer within %d ms (%s)", limit, pl == PL_RESTORE ? "the changed hmi runs" : "pwr_agent starts anyway");
    return r == 'P' ? 0 : (r == 'S' || r == 'R') ? 1 : r == 'U' ? 5 : r == 'F' ? 6 : pl == PL_RESTORE ? 6 : 2;
}

/* hmiprep check <patch> <stock hmi> [out]: for the build (host) */
static int cmd_check(const char *patch, const char *stock, const char *out)
{
    static uint8_t buf[CHUNK];
    char why[300] = "", hx[65];
    struct stat st;
    g_patch_path = patch;
    const char *co = getenv("HMIPREP_CHECK_OPT");
    g_opt_off = co && !strcmp(co, "off");
    if (stat(patch, &st)) { fprintf(stderr, "check: no %s\n", patch); return 1; }
    if (patch_load(why, sizeof why)) { fprintf(stderr, "check: %s\n", why); return 1; }
    int src = open(stock, O_RDONLY);
    if (src < 0 || fstat(src, &st) || st.st_size != HMI_SIZE) { fprintf(stderr, "check: %s is not the known hmi (size)\n", stock); return 1; }
    if (patch_verify(src, why, sizeof why)) { fprintf(stderr, "check: %s\n", why); return 1; }
    int dst = out ? open(out, O_WRONLY | O_CREAT | O_TRUNC, 0755) : -1;
    struct sha256 s, h;
    sha256_init(&s); sha256_init(&h);
    long off = 0, total = out_size(), ph = -1;
    while (off < total) {
        long n = total - off < CHUNK ? total - off : CHUNK;
        long k = off < HMI_SIZE ? (HMI_SIZE - off < n ? HMI_SIZE - off : n) : 0;
        if (k && pread(src, buf, k, off) != k) { fprintf(stderr, "check: read\n"); return 1; }
        if (k < n) memset(buf + k, 0, n - k);
        if (k) sha256_update(&h, buf, k);
        if (off == 0 && g_seg_size && seg_header(buf, n, &ph, why, sizeof why)) { fprintf(stderr, "check: %s\n", why); return 1; }
        if (g_npr && patch_chunk(src, buf, off, n, why, sizeof why)) { fprintf(stderr, "check: %s\n", why); return 1; }
        sha256_update(&s, buf, n);
        if (dst >= 0 && pwrite(dst, buf, n, off) != n) { fprintf(stderr, "check: write\n"); return 1; }
        off += n;
    }
    uint8_t d[32];
    sha256_final(&h, d); tohex(d, hx);
    if (strcmp(hx, HMI_SHA256)) { fprintf(stderr, "check: %s is not the known hmi (SHA-256)\n", stock); return 1; }
    sha256_final(&s, d); tohex(d, hx);
    printf("check: %d range(s), %s, output %ld bytes, result %s", g_npr, g_seg_size ? "new segment" : "no new segment", total, hx);
    if (g_opt_n) printf(", %d opt line(s) (%s) %s", g_opt_n, g_opt_name, g_opt_off ? "left out" : "applied");
    printf("\n");
    if (g_has_result && memcmp(d, g_result, 32)) { fprintf(stderr, "check: the patch's %s line differs from %s\n", g_opt_n && g_opt_off ? "optresult" : "result", hx); return 1; }
    return 0;
}

static int cmd_status(void)
{
    struct state s;
    struct flash f;
    char b[64], w[300], last[420] = "";
    st_load(&s);
    flash_look(&f);
    int ui = exists(P(P_NATIVEUI)), stock = exists(P(P_STOCKHMI)), rp = exists(P(P_RESTORE)), bd = is_bound();
    printf("native screen %s%s%s%s; flash: %s%s%s; restore %s; bad starts %d; this or the last start: %s (%s)",
           ui ? "ON" : exists(P("/pss2/wcpui/nativeui-off")) ? "off (wcp-nativeui-off)" : "off", stock ? ", FORCED STOCK (wcp-stockhmi)" : "",
           exists(P(P_BAD)) ? ", a bad native start before (hmi-bad)" : "", exists(P(P_RESCUED)) ? ", rescue card used (rescued)" : "",
           bd ? "hidden (VW's hmi from RAM bound over it)" : f.cls == F_PATCHED ? "the changed hmi" : f.cls == F_STOCK ? "VW's hmi" : fname[f.cls],
           !bd && f.cls == F_PATCHED ? (f.ident ? ", variant " : ", NOT the recorded file") : "", !bd && f.cls == F_PATCHED && f.ident ? f.r.var : "",
           rp ? "PENDING" : "not pending", s.bad, mname[s.mode], strcmp(s.pend, "-") ? "verdict pending" : "verdict written");
    if (!get(P("/proc/sys/kernel/random/boot_id"), b, sizeof b)) {
        static char h[HIST_KEEP * 420 + 1024];
        if (!strncmp(b, s.pend, 8)) printf(", this start");
        if (!get(P(P_HIST), h, sizeof h)) {
            for (char *l = strtok(h, "\n"); l; l = strtok(0, "\n"))
                if (!strncmp(l, b, 8) && strstr(l, " start: ")) snprintf(last, sizeof last, "%s", strstr(l, " start: ") + 8);
        }
    }
    if (last[0]) printf("; %s", last);
    (void)w;
    printf("\n");
    return 0;
}

static int cmd_peek(const char *pid, const char *addr, const char *words)
{
    char f[48];
    uint32_t w[64];
    char *e;
    unsigned long a = strtoul(addr, &e, 16);
    long n = atol(words), k;
    if (*e || n < 1 || n > 64 || (a & 3) || atol(pid) < 1) { fprintf(stderr, "peek: bad arguments\n"); return 2; }
    snprintf(f, sizeof f, "/proc/%ld/mem", atol(pid));
    int fd = open(f, O_RDONLY);
    if (fd < 0) { fprintf(stderr, "peek: %s: %s\n", f, strerror(errno)); return 1; }
    ssize_t r = pread(fd, w, n * 4, (off_t)a);
    close(fd);
    if (r != n * 4) { fprintf(stderr, "peek: read %ld of %ld bytes: %s\n", (long)r, n * 4, r < 0 ? strerror(errno) : "short"); return 1; }
    for (k = 0; k < n; k++) printf(k ? " %u" : "%u", (unsigned)w[k]);
    printf("\n");
    return 0;
}

int main(int argc, char **argv)
{
    const char *c = argc > 1 ? argv[1] : "";
#ifdef HMIPREP_TEST
    if (getenv("HMIPREP_ROOT")) g_root = getenv("HMIPREP_ROOT");
    if (getenv("HMIPREP_TEST_SCALE")) g_scale = atof(getenv("HMIPREP_TEST_SCALE"));
#else
    if ((!strcmp(c, "apply") || !strcmp(c, "flash")) && getenv("HMIPREP_ROOT")) g_root = getenv("HMIPREP_ROOT");   /* the install's tests only */
#endif
    char b[64];
    if (!get(P("/proc/sys/kernel/random/boot_id"), b, sizeof b) && b[0]) { memcpy(g_boot, b, 8); g_boot[8] = 0; }
    if (!strcmp(c, "go")) return cmd_go();
    if (!strcmp(c, "apply")) {
        char res[800];
        int inst = argc > 2 && !strcmp(argv[2], "install");
        if (!inst) setpriority(PRIO_PROCESS, 0, 19);
        int rc = apply_run(inst ? "install" : "background", inst, res, sizeof res);
        printf("apply: %s\n", res);
        return rc;
    }
    if (!strcmp(c, "flash")) {   /* [sha]: also the whole file's SHA-256 (VW's 5614 one for stock, the record's for patched) */
        struct flash f;
        if (is_bound()) { printf("bound (VW's hmi from RAM over /opt/hmi; the flash file is hidden in this start)\n"); return 4; }
        flash_look(&f);
        const char *sh = "";
        if (argc > 2 && !strcmp(argv[2], "sha") && (f.cls == F_STOCK || f.cls == F_PATCHED)) {
            long n = 0;
            char w[200];
            uint8_t *b = read_all(P(P_STOCK), &n, (long)HMI_SIZE + (8L << 20), w, sizeof w);
            sh = b && sha_hex_is(b, n, f.cls == F_STOCK ? HMI_SHA256 : f.r.sha) ? " sha-ok" : " sha-BAD";
            free(b);
        }
        printf("%s%s%s\n", fname[f.cls], f.cls == F_PATCHED && !f.ident ? " (not the recorded file)" : "", sh);
        return f.cls == F_PATCHED ? 0 : f.cls == F_STOCK ? 1 : f.cls == F_UNKNOWN ? 2 : 3;
    }
    if (!strcmp(c, "lockfd") && argc == 4) {   /* run.sh's root write windows: flock on its own fd (busybox has none) */
        int fd = atoi(argv[2]);
        if (fd < 3 || fd > 9) return 2;
        if (!strcmp(argv[3], "u")) return flock(fd, LOCK_UN) ? 1 : 0;
        long ms = atol(argv[3]);
        if (ms < 0 || ms > 30000) ms = 10000;
        long long t = now_ms();
        while (flock(fd, LOCK_EX | LOCK_NB)) {
            if (errno != EWOULDBLOCK && errno != EINTR) return 1;
            if (now_ms() - t >= ms) return 3;
            sleep_ms(100);
        }
        return 0;
    }
    if (!strcmp(c, "status")) return cmd_status();
    if (!strcmp(c, "off")) { do_unbind(); return 0; }
    if (!strcmp(c, "check") && argc >= 4) return cmd_check(argv[2], argv[3], argc > 4 ? argv[4] : 0);
    if (!strcmp(c, "peek") && argc == 5) return cmd_peek(argv[2], argv[3], argv[4]);
    if (!strcmp(c, "version")) { printf("hmiprep (changed hmi on flash); known hmi %d bytes\n", HMI_SIZE); return 0; }
    fprintf(stderr, "usage: hmiprep go|apply [install]|flash [sha]|status|off|version|lockfd <fd> <ms>|u|check <patch> <stock hmi> [out]|peek <pid> <hex addr> <words>\n");
    return 2;
}
