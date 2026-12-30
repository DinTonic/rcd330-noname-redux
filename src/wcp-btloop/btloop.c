/*
 * wcp-btloop: stops the radio's own bt from re-initialising its Bluetooth chip every ~15 s for a whole drive after a
 * failed set-up. Changes ONE instruction of the running bt in memory (never on flash): a failed set-up then retries
 * once with bt's own "set up once" value and ends in bt's own quiet off state.
 * Writes only after a failed round with no success in this bt process; puts the stock word back at the first good
 * set-up, when switched off, on an update start, or at stop. Healthy starts are never written.
 * Identity checks before any write: one bt process, file size and SHA-256 as found at build time, code mapping covers
 * the window, window hashes to stock or patched. Read-only watch via /proc/<pid>/mem; bt is never stopped or traced.
 * Back-off: after a start where bt ended after our write, the next 1, 2, 4, then 8 starts are watch only.
 *
 *   wcp-btloop [--default on|off] [--switch FILE] [--off FILE]... [--need FILE] [--log FILE] [--summary FILE]
 *              [--hist FILE] [--state FILE] [--lock FILE] [--wait S] [--nice N]
 *   wcp-btloop --peek    bt's pid, identity and word; changes nothing
 *   wcp-btloop --undo    stock word back if ours is there
 * Exit status: 0 nothing wrong; 1 something was left alone or failed; 2 usage.
 */
#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <time.h>
#include <unistd.h>
#include "bl_core.h"
#include "rc_core.h"

#ifdef BTLOOP_SPEC
#include "btloop_spec.h"      /* made at build time (spec.py): BL_SPEC */
static const struct bl_spec *S = &BL_SPEC;
#else
static const struct bl_spec *S;   /* a build where spec.py found nothing: the tool does nothing */
#endif

#define OFF_NAME "wcp-nobtloop"
enum { POLL_FAST = 250, POLL_SLOW = 2000, FAST_FOR = 900000, VERDICT_AT = 900000, HOUSE_MS = 2000, OFFLOOK_MS = 10000,
       WINLOOK_MS = 10000, STOPPED_BAD_MS = 5000, WRITE_MAX = 4, HIST_KEEP = 30, LOG_MAX_LINES = 3000 };


static char g_boot[16] = "?";
static const char *g_log, *g_summary, *g_hist, *g_state, *g_lock, *g_switch, *g_need;
static const char *g_offs[8];
static int g_noffs, g_dflt = 0, g_wait = 600, g_nice = 10, g_loglines, g_evline;
static char g_exe[256];
static volatile sig_atomic_t g_term;
static void on_term(int s) { (void)s; g_term = 1; }

static long long now_ms(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (long long)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}
static long long clk(void) { return now_ms(); }
static void nap(long ms) {
    long m = ms;
    struct timespec t;
    if (m < 1) m = 1;
    t.tv_sec = m / 1000; t.tv_nsec = (m % 1000) * 1000000L;
    while (nanosleep(&t, &t) && errno == EINTR && !g_term) {}
}
static ssize_t get(const char *path, char *buf, size_t n) {   /* a small file, 0-terminated; -1 = none */
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    ssize_t k = 0, r;
    if (fd < 0) return -1;
    while ((size_t)k < n - 1 && (r = read(fd, buf + k, n - 1 - k)) > 0) k += r;
    close(fd);
    buf[k > 0 ? k : 0] = 0;
    return k;
}
static double uptime(void) { char b[64]; return get("/proc/uptime", b, sizeof b) > 0 ? strtod(b, 0) : -1; }

/* ---- output: this start's log (or stdout), the radio's summary, the history (last HIST_KEEP lines) */
static void append(const char *path, const char *line) {
    int fd;
    if (!path) return;
    if ((fd = open(path, O_WRONLY | O_CREAT | O_APPEND | O_CLOEXEC, 0644)) < 0) return;
    (void)!write(fd, line, strlen(line));
    close(fd);
}
static void lg(const char *fmt, ...) {
    char b[700];
    va_list a;
    int n = snprintf(b, sizeof b, "%s up=%.2f ", g_boot, uptime());
    va_start(a, fmt);
    n += vsnprintf(b + n, sizeof b - n - 1, fmt, a);
    va_end(a);
    if (n > (int)sizeof b - 2) n = sizeof b - 2;
    b[n++] = '\n'; b[n] = 0;
    if (!g_log) { (void)!write(1, b, n); return; }
    if (g_loglines++ == LOG_MAX_LINES) append(g_log, "(log full: only event lines from now)\n");
    if (g_loglines <= LOG_MAX_LINES || g_evline) append(g_log, b);
}
static void hist_trim(void) {
    static char b[16384];
    char *p, *keep;
    int n = 0, fd;
    char tmp[600];
    if (!g_hist || get(g_hist, b, sizeof b) <= 0) return;
    for (p = b; *p; p++) n += *p == '\n';
    if (n <= HIST_KEEP) return;
    for (keep = b; n > HIST_KEEP && (p = strchr(keep, '\n')); n--) keep = p + 1;
    snprintf(tmp, sizeof tmp, "%s.new", g_hist);
    if ((fd = open(tmp, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0644)) < 0) return;
    (void)!write(fd, keep, strlen(keep));
    close(fd);
    rename(tmp, g_hist);
}
/* an event: the log, the radio's summary ("bt loop fix: ...") and the history */
static void event(const char *fmt, ...) {
    char t[500], b[600];
    va_list a;
    va_start(a, fmt);
    vsnprintf(t, sizeof t, fmt, a);
    va_end(a);
    g_evline = 1; lg("%s", t); g_evline = 0;
    snprintf(b, sizeof b, "%s up=%.2f bt loop fix: %s\n", g_boot, uptime(), t);
    append(g_summary, b);
    snprintf(b, sizeof b, "%s up=%.2f %s\n", g_boot, uptime(), t);
    if (g_hist) { append(g_hist, b); hist_trim(); }
}

/* ---- switches */
static int fix_switch(void) {
    char b[128];
    if (!g_switch || get(g_switch, b, sizeof b) < 0) return g_dflt;
    return bl_switch_value(b, g_dflt);
}
static int unescape(char *s) {   /* /proc/mounts writes space, tab, newline, backslash as \ooo */
    char *r = s, *w = s;
    while (*r) {
        if (r[0] == '\\' && r[1] >= '0' && r[1] <= '3' && r[2] >= '0' && r[2] <= '7' && r[3] >= '0' && r[3] <= '7') {
            *w++ = (char)((r[1] - '0') * 64 + (r[2] - '0') * 8 + (r[3] - '0')); r += 4;
        } else *w++ = *r++;
    }
    *w = 0;
    return 0;
}
static const char *switched_off(void) {   /* an --off file, or wcp-nobtloop on a mounted SD card */
    static char hit[400], b[8192];
    struct stat sb;
    char *l, *save = NULL;
    int i;
    for (i = 0; i < g_noffs; i++)
        if (!stat(g_offs[i], &sb)) return g_offs[i];
    if (g_need && stat(g_need, &sb)) { snprintf(hit, sizeof hit, "%s gone", g_need); return hit; }
    if (get("/proc/mounts", b, sizeof b) <= 0) return NULL;
    for (l = strtok_r(b, "\n", &save); l; l = strtok_r(NULL, "\n", &save)) {
        char *mp = strchr(l, ' '), *e;
        if (strncmp(l, "/dev/mmcblk", 11) || !mp) continue;
        mp++;
        if (!(e = strchr(mp, ' '))) continue;
        *e = 0;
        unescape(mp);
        snprintf(hit, sizeof hit, "%s/%s", mp, OFF_NAME);
        if (!stat(hit, &sb)) return hit;
    }
    return NULL;
}
static int standdown(void) {
    char b[1024];
    return get("/sysupdate/flag.ini", b, sizeof b) >= 0 && bl_flag_standdown(b);
}

/* ---- the back-off */
static void bo_read(struct bl_backoff *bo) { char b[128]; bl_backoff_parse(g_state && get(g_state, b, sizeof b) >= 0 ? b : NULL, bo); }
static void bo_write(const struct bl_backoff *bo) {
    char b[64], tmp[600];
    int fd;
    if (!g_state) return;
    snprintf(tmp, sizeof tmp, "%s.new", g_state);
    snprintf(b, sizeof b, "bad=%d left=%d\n", bo->bad, bo->left);
    if ((fd = open(tmp, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0644)) < 0) return;
    (void)!write(fd, b, strlen(b));
    close(fd);
    rename(tmp, g_state);
}

/* ---- the process */
static int pid_stat(int pid, char *state, unsigned long long *st) {
    char p[64], b[512];
    snprintf(p, sizeof p, "/proc/%d/stat", pid);
    if (get(p, b, sizeof b) <= 0) return -1;
    return rc_parse_stat(b, state, st);
}
static int find_bt(int *pid, unsigned long long *st) {   /* the number of processes running g_exe; the last one found */
    DIR *d = opendir("/proc");
    struct dirent *e;
    const char *base = strrchr(g_exe, '/');
    char comm[32];
    int n = 0;
    base = base ? base + 1 : g_exe;
    snprintf(comm, sizeof comm, "%.15s\n", base);
    if (!d) return 0;
    while ((e = readdir(d))) {
        char p[64], b[300], *q;
        int k = (int)strtol(e->d_name, &q, 10);
        ssize_t l;
        char s;
        unsigned long long t;
        if (*q || k <= 0 || k == getpid()) continue;
        /* (one system call per process first: kernel threads and other programs end here) */
        snprintf(p, sizeof p, "/proc/%d/exe", k);
        if ((l = readlink(p, b, sizeof b - 1)) <= 0) continue;
        b[l] = 0;
        if (strcmp(b, g_exe)) continue;
        snprintf(p, sizeof p, "/proc/%d/comm", k);
        if (get(p, b, sizeof b) <= 0 || strcmp(b, comm)) continue;
        if (pid_stat(k, &s, &t) || s == 'Z' || s == 'X') continue;
        *pid = k; *st = t; n++;
    }
    closedir(d);
    return n;
}

/* the program file: size + SHA-256 = the spec's; the stock words of the window from it (file offset = va - map_start) */
static int exe_check(int pid, uint32_t *filewin, char *why, size_t wn) {
    char p[64], hex[65];
    static unsigned char buf[65536];
    struct rc_sha256 c;
    unsigned long total = 0;
    ssize_t k;
    int fd, i;
    snprintf(p, sizeof p, "/proc/%d/exe", pid);
    if ((fd = open(p, O_RDONLY | O_CLOEXEC)) < 0) { snprintf(why, wn, "program unreadable (%s)", strerror(errno)); return -1; }
    rc_sha256_init(&c);
    while ((k = read(fd, buf, sizeof buf)) > 0) { rc_sha256_update(&c, buf, (size_t)k); total += (unsigned long)k; }
    rc_sha256_hex(&c, hex);
    if (k < 0 || total != S->exe_size || strcmp(hex, S->exe_sha256)) {
        close(fd);
        snprintf(why, wn, "program file differs (%lu bytes, sha256 %.12s...)", total, hex);
        return -1;
    }
    for (i = 0; filewin && i < S->nwin; i++) {
        unsigned char w[4];
        if (pread(fd, w, 4, (off_t)(S->win[i] - S->map_start)) != 4) { close(fd); snprintf(why, wn, "program file short"); return -1; }
        filewin[i] = (uint32_t)w[0] | (uint32_t)w[1] << 8 | (uint32_t)w[2] << 16 | (uint32_t)w[3] << 24;
    }
    close(fd);
    if (filewin && bl_win_judge(S, filewin) != BL_W_STOCK) { snprintf(why, wn, "the build's window does not match the file"); return -1; }
    return 0;
}
static int maps_ok(int pid) {
    char p[64], *l, *save = NULL;
    static char b[32768];
    uint32_t lo = 0xffffffffu, hi = 0;
    int i;
    for (i = 0; i < S->nwin; i++) { if (S->win[i] < lo) lo = S->win[i]; if (S->win[i] > hi) hi = S->win[i]; }
    snprintf(p, sizeof p, "/proc/%d/maps", pid);
    if (get(p, b, sizeof b) <= 0) return 0;
    for (l = strtok_r(b, "\n", &save); l; l = strtok_r(NULL, "\n", &save))
        if (rc_maps_line_ok(l, g_exe, S->map_start, lo, hi)) return 1;
    return 0;
}
static int rd(int fd, uint32_t va, uint32_t width, uint32_t *v) {
    unsigned char w[4] = { 0, 0, 0, 0 };
    if (pread(fd, w, width, (off_t)va) != (ssize_t)width) return -1;
    *v = width == 1 ? w[0] : (uint32_t)w[0] | (uint32_t)w[1] << 8 | (uint32_t)w[2] << 16 | (uint32_t)w[3] << 24;
    return 0;
}
static int read_win(int fd, uint32_t *w) {
    int i;
    for (i = 0; i < S->nwin; i++) if (rd(fd, S->win[i], 4, &w[i])) return -1;
    return 0;
}
static int read_obs(int fd, struct bl_obs *o) {
    int i;
    for (i = 0; i < BL_NF; i++) if (rd(fd, S->f[i].va, S->f[i].width, &o->v[i])) return -1;
    return 0;
}
static int put_word(int fd, uint32_t v) {
    unsigned char w[4] = { (unsigned char)v, (unsigned char)(v >> 8), (unsigned char)(v >> 16), (unsigned char)(v >> 24) };
    return pwrite(fd, w, 4, (off_t)S->site_va) == 4 ? 0 : -1;
}
static const char *wname(enum bl_win w) { return w == BL_W_STOCK ? "stock" : w == BL_W_PATCHED ? "our word in place" : "not stock"; }
static void obs_txt(const struct bl_obs *o, char *b, size_t n) {
    snprintf(b, n, "cur=%u want=%u toggle=%u init=%u config=%u/%u", (unsigned)o->v[BL_CUR], (unsigned)o->v[BL_WANT],
             (unsigned)o->v[BL_TOG], (unsigned)o->v[BL_INIT], (unsigned)o->v[BL_CST], (unsigned)o->v[BL_STEP]);
}

/* one process found and checked: the memory open, the stock word from the file */
struct proc { int pid; unsigned long long st; int fd; int writable; uint32_t stock; enum bl_win win; };

static int open_proc(int pid, unsigned long long st, struct proc *pr, char *why, size_t wn) {
    char p[64];
    uint32_t filewin[BL_MAXWIN], memwin[BL_MAXWIN];
    char s;
    unsigned long long st2;
    memset(pr, 0, sizeof *pr);
    pr->pid = pid; pr->st = st; pr->fd = -1;
    if (exe_check(pid, filewin, why, wn)) return -1;
    if (!maps_ok(pid)) { snprintf(why, wn, "code not mapped as expected"); return -1; }
    pr->stock = filewin[bl_site_index(S)];
    snprintf(p, sizeof p, "/proc/%d/mem", pid);
    if ((pr->fd = open(p, O_RDWR | O_CLOEXEC)) >= 0) pr->writable = 1;
    else if ((pr->fd = open(p, O_RDONLY | O_CLOEXEC)) < 0) { snprintf(why, wn, "its memory cannot be opened (%s)", strerror(errno)); return -1; }
    if (read_win(pr->fd, memwin)) { snprintf(why, wn, "its memory cannot be read (%s)", strerror(errno)); close(pr->fd); pr->fd = -1; return -1; }
    if (pid_stat(pid, &s, &st2) || st2 != st) { snprintf(why, wn, "pid reused meanwhile"); close(pr->fd); pr->fd = -1; return -1; }
    pr->win = bl_win_judge(S, memwin);
    if (pr->win == BL_W_OTHER) { snprintf(why, wn, "the code window in memory is neither stock nor ours"); close(pr->fd); pr->fd = -1; return -1; }
    return 0;
}

/* our word in (to = new word) or the stock word back (to = stock), then the window read back; on a failed write the
 * word it had is put back. 0 = done and read back. */
static int set_word(struct proc *pr, int ours, char *why, size_t wn) {
    uint32_t w[BL_MAXWIN];
    enum bl_win want = ours ? BL_W_PATCHED : BL_W_STOCK, was;
    char s;
    unsigned long long st2;
    if (!pr->writable) { snprintf(why, wn, "memory not writable"); return -1; }
    if (pid_stat(pr->pid, &s, &st2) || st2 != pr->st) { snprintf(why, wn, "bt ended (pid gone or reused)"); return -1; }
    if (read_win(pr->fd, w)) { snprintf(why, wn, "window unreadable (%s)", strerror(errno)); return -1; }
    was = bl_win_judge(S, w);
    if (was == want) { pr->win = was; return 0; }
    if (was == BL_W_OTHER) { snprintf(why, wn, "the window changed meanwhile: left alone"); pr->win = was; return -1; }
    if (put_word(pr->fd, ours ? S->new_word : pr->stock)) { snprintf(why, wn, "write refused (%s)", strerror(errno)); return -1; }
    if (read_win(pr->fd, w) || (pr->win = bl_win_judge(S, w)) != want) {
        /* put back what it was */
        put_word(pr->fd, ours ? pr->stock : S->new_word);
        pr->win = read_win(pr->fd, w) ? BL_W_OTHER : bl_win_judge(S, w);
        snprintf(why, wn, "did not read back as expected; now: %s", wname(pr->win));
        return -1;
    }
    return 0;
}

/* ---- the watch of one process until it ends (or the tool is told to stop) */
static int watch(struct proc *pr, int fix0, int pend, struct bl_backoff *bo) {
    /* pend: a back-off start is due; it is used (watch only) when the fix is on, at the start or when switched on */
    int backoff = pend && fix0;
    struct bl_st s;
    struct bl_obs o;
    long long t0 = clk(), house = -1000000, offlook = clk(), winlook = clk(), tstop = -1;
    int writes = 0, wfail = 0, wrote = 0, fix = fix0, sd = 0, verdict = 0, good_done = 0, bad = 0, unread = 0, rc = 0;
    const char *off = NULL;
    char why[200], t[200];
    bl_init(&s);
    s.patched = pr->win == BL_W_PATCHED;
    for (;;) {
        long long now = clk();
        int fast = now - t0 < FAST_FOR, ev;
        unsigned ch = 0;
        char st = 0;
        unsigned long long st2 = 0;
        struct bl_gate g;
        enum bl_act act;
        const char *wy;
        if (now - house >= HOUSE_MS) {   /* the switch and the update flags, every 2 s */
            int f = fix_switch(), d = standdown();
            house = now;
            if (f != fix) lg("fix switched %s (stored switch)", f ? "ON" : "OFF");
            if (f && !fix && pend && !backoff) {
                backoff = 1;
                if (bo->left > 0) { bo->left--; bo_write(bo); }
                event("fix switched on, but a back-off start is due: watch only in this start (%d more after it)", bo->left);
            }
            if (d != sd) event("%s", d ? "update flag in /sysupdate/flag.ini: standing down" : "update flag gone");
            fix = f; sd = d;
        }
        if (now - offlook >= OFFLOOK_MS) { offlook = now; off = switched_off(); }
        if (pid_stat(pr->pid, &st, &st2) || st2 != pr->st || st == 'Z' || st == 'X') {
            event("bt (pid %d) ended%s; %d failed round(s) seen, %s", pr->pid, st == 'Z' ? " (zombie)" : "", s.fails,
                  wrote ? "our word was written in this start" : "no write in this start");
            nap(1000);   /* the system going down stops us too: then it was the switch-off, not a bt problem */
            if (wrote && !g_term) bad = 1;
            break;
        }
        if (st == 'T' || st == 't') {
            if (tstop < 0) { tstop = now; lg("bt is stopped (state %c)", st); }
            if (wrote && !bad && now - tstop >= STOPPED_BAD_MS) { bad = 1; event("bt stopped (state %c) for 5 s after our write: counted bad (back-off)", st); }
        } else if (tstop >= 0) { tstop = -1; lg("bt runs again"); }
        if (read_obs(pr->fd, &o)) {
            if (!unread++) lg("bt's state words unreadable (%s)", strerror(errno));
        } else {
            struct bl_obs prev = s.last;
            unread = 0;
            ev = bl_observe(&s, &o, now, &ch);
            if (ev & BL_EV_FIRST) { obs_txt(&o, t, sizeof t); lg("first look: %s", t); }
            if (ev & BL_EV_CHANGE) {
                /* slow polls (after 15 minutes): no round-progress lines (config status / step), the rest still;
                 * in a long loop (over 100 failed rounds) not the current state either (it changes every round) */
                unsigned lch = fast ? ch : ch & ~((1u << BL_CST) | (1u << BL_STEP));
                if (!fast && s.fails > 100) lch &= ~(1u << BL_CUR);
                char b[300];
                int i, n = 0;
                for (i = 0; i < BL_NF; i++)
                    if (lch & (1u << i))
                        n += snprintf(b + n, sizeof b - n, "%s%s %u->%u", n ? ", " : "", bl_field_name[i],
                                      (unsigned)prev.v[i], (unsigned)o.v[i]);
                if (n) lg("%s", b);
            }
            if ((ev & BL_EV_FAIL) && (fast || s.fails <= 100 || s.fails % 50 == 0)) lg("set-up round FAILED at step %u (seen held %.1f s); %d failed in all%s", (unsigned)s.fail_step,
                                    s.fail_held_ms / 1000.0, s.fails, s.patched ? " (our word in place)" : "");
            if (ev & BL_EV_SUCCESS) event("set-up OK (init done %u, config %u) after %d failed round(s)", (unsigned)o.v[BL_INIT],
                                          (unsigned)o.v[BL_CST], s.fails);
            if (ev & BL_EV_RAN) event("our word ran: a failed round asked for one more set-up (wanted 4 -> 1, VW's set-up-once value)");
            if (ev & BL_EV_TO_OFF) event("the next failed round took VW's own quiet branch (wanted 1 -> 3)");
            if (ev & BL_EV_STOPPED) event("stopped in VW's own off state (wanted 3, no round for 30 s; chip held in reset): %d failed round(s) in all", s.fails);
            if (wrote && !good_done && !bad && ((ev & BL_EV_SUCCESS) || (ev & BL_EV_STOPPED))) {
                good_done = 1;
                if (bo->bad || bo->left) { bl_backoff_good(bo); bo_write(bo); lg("back-off cleared (a good start with our word)"); }
            }
        }
        if (off && !s.patched) { event("%s: the tool ends", off); break; }
        g.fix = fix && !backoff && !off && !bad;
        g.standdown = sd;
        g.writable = pr->writable && pr->win != BL_W_OTHER;
        g.writes_left = wfail ? 0 : WRITE_MAX - writes;
        act = bl_decide(&s, &g, now, &wy);
        if (act == BL_WRITE) {
            if (standdown()) { sd = 1; event("update flag in /sysupdate/flag.ini right before the write: standing down"); }
            else if (!set_word(pr, 1, why, sizeof why)) {
                char hex[200];
                s.patched = 1; writes++; wrote = 1;
                event("our word written (pid %d): %s; %d failed round(s), the last at step %u", pr->pid, wy, s.fails, (unsigned)s.fail_step);
                if (exe_check(pr->pid, NULL, hex, sizeof hex)) {   /* the file on flash must be untouched */
                    event("PROGRAM FILE CHANGED after the write (%s): stock word back, no more writes", hex);
                    set_word(pr, 0, why, sizeof why); s.patched = pr->win == BL_W_PATCHED; wfail = 1; bad = 1;
                }
            } else { wfail = 1; event("write FAILED: %s; no more writes in this start", why); }
        } else if (act == BL_UNDO) {
            if (!set_word(pr, 0, why, sizeof why)) { s.patched = 0; event("stock word back (%s)", wy); }
            else if (!wfail) { wfail = 1; event("putting the stock word back FAILED (%s): %s", wy, why); }
        }
        if (now - winlook >= WINLOOK_MS) {   /* the window still stock or ours (nobody else changes it) */
            uint32_t w[BL_MAXWIN];
            winlook = now;
            if (!read_win(pr->fd, w)) {
                enum bl_win wj = bl_win_judge(S, w);
                if (wj == BL_W_OTHER && pr->win != BL_W_OTHER) event("the code window changed (neither stock nor ours): no more writes or undos");
                if (wj != BL_W_OTHER && (wj == BL_W_PATCHED) != !!s.patched) lg("the word is %s (expected %s)", wname(wj), s.patched ? "ours" : "stock");
                pr->win = wj; if (wj != BL_W_OTHER) s.patched = wj == BL_W_PATCHED;
            }
        }
        if (!verdict && now - t0 >= VERDICT_AT) {
            verdict = 1;
            if (s.success && !wrote) event("after 15 min: set-up OK, %d failed round(s) before it (no write needed)", s.fails);
            else if (s.success) event("after 15 min: set-up OK after %d failed round(s); our word was used and the stock word is back", s.fails);
            else if (s.stopped) event("after 15 min: stopped in VW's off state after %d failed round(s) (our word ran)", s.fails);
            else if (wrote) event("after 15 min: our word in place, %d failed round(s)%s", s.fails, s.ran ? ", it ran" : ", not run yet");
            else if (s.fails) event("after 15 min: watch only (%s): %d failed round(s), the last at step %u", !fix ? "fix off" : backoff ? "back-off start" : off ? "off file" : "not written", s.fails, (unsigned)s.fail_step);
            else event("after 15 min: no set-up round seen failing, no success seen either (%s)", s.rounds ? "rounds seen" : "no round seen");
        }
        if (g_term) {
            if (s.patched && !set_word(pr, 0, why, sizeof why)) { s.patched = 0; lg("told to stop: stock word back"); }
            else lg("told to stop");
            break;
        }
        nap(fast ? POLL_FAST : POLL_SLOW);
    }
    if (bad) { bl_backoff_bad(bo); bo_write(bo); event("BAD start for the fix: the next %d start(s) watch only (back-off)", bo->left); rc = 1; }
    return rc;
}

static void usage(void) {
    static const char u[] = "usage: wcp-btloop [--default on|off] [--switch FILE] [--off FILE]... [--need FILE] [--log FILE] [--summary FILE] "
                            "[--hist FILE] [--state FILE] [--lock FILE] [--wait S] [--nice N] | --peek | --undo\n";
    (void)!write(1, u, sizeof u - 1);
}

int main(int argc, char **argv) {
    int i, peek = 0, undo = 0, pid = 0, n, rc;
    unsigned long long st = 0;
    const char *off;
    char why[300], b[128];
    struct proc pr;
    struct bl_backoff bo;
    struct sigaction sa;
    for (i = 1; i < argc; i++) {
        const char *a = argv[i], *v = i + 1 < argc ? argv[i + 1] : NULL;
        if (!strcmp(a, "--peek")) peek = 1;
        else if (!strcmp(a, "--undo")) undo = 1;
        else if (v && !strcmp(a, "--default") && (!strcmp(v, "on") || !strcmp(v, "off"))) { g_dflt = !strcmp(v, "on"); i++; }
        else if (v && !strcmp(a, "--switch")) { g_switch = v; i++; }
        else if (v && !strcmp(a, "--off")) { if (g_noffs < 8) g_offs[g_noffs++] = v; i++; }
        else if (v && !strcmp(a, "--need")) { g_need = v; i++; }
        else if (v && !strcmp(a, "--log")) { g_log = v; i++; }
        else if (v && !strcmp(a, "--summary")) { g_summary = v; i++; }
        else if (v && !strcmp(a, "--hist")) { g_hist = v; i++; }
        else if (v && !strcmp(a, "--state")) { g_state = v; i++; }
        else if (v && !strcmp(a, "--lock")) { g_lock = v; i++; }
        else if (v && !strcmp(a, "--wait")) { g_wait = atoi(v); i++; }
        else if (v && !strcmp(a, "--nice")) { g_nice = atoi(v); i++; }
        else { usage(); return 2; }
    }
    if (peek + undo > 1 || g_wait < 0 || g_wait > 3600) { usage(); return 2; }
    if (get("/proc/sys/kernel/random/boot_id", b, sizeof b) > 0) snprintf(g_boot, sizeof g_boot, "%.8s", b);
    if (!S) { lg("this build has no spec for the radio's Bluetooth program (not found in the update file at build time): nothing done"); return 0; }
    if (bl_spec_check(S)) { lg("the built-in spec is unusable: nothing done"); return 1; }
    snprintf(g_exe, sizeof g_exe, "%s", S->exe_path);
    memset(&sa, 0, sizeof sa);
    sa.sa_handler = on_term;   /* no SA_RESTART */
    sigaction(SIGTERM, &sa, NULL); sigaction(SIGINT, &sa, NULL); sigaction(SIGHUP, &sa, NULL);
    signal(SIGPIPE, SIG_IGN);

    if (peek || undo) {   /* one look, now (no lock, no back-off, no switch) */
        struct bl_obs o;
        char t[200];
        if ((n = find_bt(&pid, &st)) != 1) { lg("%s: %d processes running it: nothing done", g_exe, n); return 1; }
        if (open_proc(pid, st, &pr, why, sizeof why)) { lg("bt pid %d: not stock (%s), left alone", pid, why); return 1; }
        if (read_obs(pr.fd, &o)) snprintf(t, sizeof t, "state words unreadable"); else obs_txt(&o, t, sizeof t);
        lg("bt pid %d (start %llu): %s; memory %s; %s", pid, st, wname(pr.win), pr.writable ? "writable" : "read only", t);
        if (peek) return 0;
        if (standdown()) { lg("update flag in /sysupdate/flag.ini: nothing done"); return 1; }
        if (set_word(&pr, 0, why, sizeof why)) { lg("undo FAILED: %s", why); return 1; }
        lg("stock word in place (read back ok)");
        return 0;
    }

    /* the watch: one per start */
    if (g_lock) {
        int fd = open(g_lock, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC, 0644);
        char lb[64], *sp;
        if (fd < 0 && errno == EEXIST && get(g_lock, lb, sizeof lb) >= 0 && (sp = strchr(lb, ' ')) && strncmp(sp + 1, g_boot, 8)) {
            lg("lock %s is from another boot: taken over", g_lock);   /* (the radio's /tmp is RAM: not expected) */
            fd = open(g_lock, O_WRONLY | O_TRUNC | O_CLOEXEC);
        }
        if (fd < 0) { lg("ran before in this start (%s): nothing done", g_lock); return 0; }
        snprintf(b, sizeof b, "%d %s\n", (int)getpid(), g_boot);
        (void)!write(fd, b, strlen(b));
        close(fd);
    }
    if ((off = switched_off())) { lg("off (%s): nothing done", off); return 0; }
    if (standdown()) { event("update start (/sysupdate/flag.ini): nothing done"); return 0; }
    if (g_nice) (void)!setpriority(PRIO_PROCESS, 0, g_nice);
    lg("start: fix %s (stored switch %s, default %s); looking for %s up to %d s of uptime", fix_switch() ? "ON" : "off",
       g_switch ? g_switch : "-", g_dflt ? "on" : "off", g_exe, g_wait);
    for (;;) {
        double up = uptime();
        if (g_term) { lg("told to stop before bt was found"); return 0; }
        n = find_bt(&pid, &st);
        if (n == 1) break;
        if (n > 1) { event("%d processes run %s: left alone", n, g_exe); return 1; }
        if (up < 0 || up > g_wait) { event("no bt within %d s of uptime: nothing done", g_wait); return 0; }
        nap(up < 120 ? 1000 : 2000);
    }
    if (open_proc(pid, st, &pr, why, sizeof why)) { event("bt pid %d: not stock (%s), left alone", pid, why); return 1; }
    bo_read(&bo);
    {
        int fix = fix_switch(), pend = bo.left > 0;
        if (fix && pend) { bo.left--; bo_write(&bo); }
        event("bt pid %d found (start %llu): %s, memory %s; fix %s%s", pid, st, wname(pr.win), pr.writable ? "writable" : "READ ONLY (watch only)",
              fix ? "ON" : "off", fix && pend ? " but a back-off start (watch only)" : "");
        if (fix && pend) lg("back-off: %d more watch-only start(s) after this one (bad=%d)", bo.left, bo.bad);
        rc = watch(&pr, fix, pend, &bo);
    }
    close(pr.fd);
    return rc;
}
