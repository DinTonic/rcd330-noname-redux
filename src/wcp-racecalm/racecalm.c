/*
 * wcp-racecalm: makes the radio's SD-card watcher poll once a second instead of ten times a second.
 *
 * The radio starts one watcher process per storage device (mdev -> msc -> "race_daemon <dev> add ..."). While an SD
 * card is in, its watcher loops "wait 0.1 s, look through every process, open the card" and costs about 5 % of the
 * CPU (car logs). This tool changes that one wait to 1 s in the RUNNING watcher's memory only:
 *   - only the instances serving an SD card (argv[1] mmcblkN or mmcblkNpM, argv[2] "add" or "true": the watcher
 *     starts a copy of itself with "true" that keeps polling; the emulator shows two such for one card); a USB stick's instance
 *     (sdX) and every other instance are never touched (the updater's stick goes through its own fresh watcher);
 *   - only when the program file of the process is byte for byte the one the tool was built for (size + SHA-256 of
 *     /proc/<pid>/exe) and its code is mapped where expected;
 *   - it stops the process for a few milliseconds with ptrace, reads the words to change AND the code around them,
 *     and only if every word is exactly as built in, writes the new wait, reads it back and lets the process go
 *     (PTRACE_DETACH, no signal). Anything else: the process is let go unchanged ("not stock, left alone").
 * The kernel copies the changed page for this one process: the file on flash is never changed, and a watcher started
 * later (a card put in again, a USB stick) runs the stock program. The program, the words and their values are made
 * at build time from the update file (sites.py); nothing of the radio's is in this source.
 *
 * Safety around the stop: the ptrace work runs in a child process (the worker); this process (the guard) waits for
 * it with a time limit. If the worker ends without a clean detach (killed, timed out, an error), the guard sends
 * SIGCONT to the watcher and checks for 3 s that it is not left stopped (a tracer that dies on Linux 3.0 leaves the
 * attach's SIGSTOP to be delivered). Only killing BOTH processes with SIGKILL inside the few milliseconds of the stop
 * could leave the watcher stopped (until a SIGCONT or the next start).
 *
 *   wcp-racecalm [--wait S] [--off FILE]... [--state FILE] [--undo] [--dry] [--list]
 *     --wait S      look for the card's watchers for up to S seconds (every 2 s; default 0 = once); stops earlier
 *                   when a long-lived copy ("true") was handled and a later look finds nothing new
 *     --off FILE    do nothing when FILE exists (repeatable); a file wcp-noracecalm on any mounted SD card too
 *     --state FILE  instances already handled (pid + start time), so a second run in the same start does not stop
 *                   them again; written after a change or an "already calm"
 *     --undo        put the stock wait back (the same checks, the other way)
 *     --dry         stop, read and judge, change nothing
 *     --list        list the watcher processes and what they are; no ptrace
 *   test only (emulator): --hold MS  stay attached MS ms (max 10000) before letting go; --bad-check N  expect
 *                   something else at check word N (the "not stock" path)
 * Prints one line per SD card watcher handled (or one line saying why nothing was done); other watchers only in --list. Exit status 0: nothing wrong
 * (changed, already calm, none found, off); 1: something was left alone or failed; 2: usage.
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
#include <sys/ptrace.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#include "rc_core.h"
#include "racecalm_sites.h"   /* generated at build time (sites.py): RC_SPEC */

#define EXE_BASE "race_daemon"
#define OFF_NAME "wcp-noracecalm"
#define MAXI 8

/* worker exit codes */
enum { W_CHANGED = 0, W_ALREADY = 10, W_MISMATCH = 11, W_DRY = 12, W_NOATTACH = 20, W_GONE = 21,
       W_NOSTOP = 30, W_READERR = 31, W_WRITEERR = 32, W_DETACHERR = 33, W_REUSED = 34 };

static const struct rc_spec *S = &RC_SPEC;
static int undo, dry, hold_ms, bad_check = -1;

static void out(const char *fmt, ...) {
    char b[512];
    va_list ap;
    int n;
    va_start(ap, fmt);
    n = vsnprintf(b, sizeof b - 1, fmt, ap);
    va_end(ap);
    if (n < 0) return;
    if (n > (int)sizeof b - 2) n = sizeof b - 2;
    b[n++] = '\n';
    (void)!write(1, b, n);
}

static long long now_ms(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (long long)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

static void sleep_ms(int ms) {
    struct timespec t = { ms / 1000, (long)(ms % 1000) * 1000000 };
    while (nanosleep(&t, &t) && errno == EINTR) {}
}

static ssize_t read_file(const char *path, char *buf, size_t n) {
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    ssize_t k = 0, r;
    if (fd < 0) return -1;
    while ((size_t)k < n - 1 && (r = read(fd, buf + k, n - 1 - k)) > 0) k += r;
    close(fd);
    buf[k] = 0;
    return k;
}

static int pid_stat(int pid, char *state, unsigned long long *st) {
    char p[64], b[512];
    snprintf(p, sizeof p, "/proc/%d/stat", pid);
    if (read_file(p, b, sizeof b) <= 0) return -1;
    return rc_parse_stat(b, state, st);
}

static char pid_state(int pid) {
    char s = '?';
    unsigned long long st;
    return pid_stat(pid, &s, &st) ? 0 : s;
}

/* ---- the switch: --off files, or wcp-noracecalm on a mounted SD card */
static const char *offs[8];
static int noffs;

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

static int cards_mounted;   /* SD card lines in /proc/mounts at the last switched_off() */

static const char *switched_off(void) {
    static char hit[300], b[8192];
    struct stat sb;
    char *l, *save = NULL;
    int i;
    cards_mounted = 0;
    for (i = 0; i < noffs; i++)
        if (!stat(offs[i], &sb)) return offs[i];
    if (read_file("/proc/mounts", b, sizeof b) <= 0) return NULL;
    for (l = strtok_r(b, "\n", &save); l; l = strtok_r(NULL, "\n", &save)) {
        char *mp = strchr(l, ' '), *e;
        if (strncmp(l, "/dev/mmcblk", 11) || !mp) continue;
        cards_mounted++;
        mp++;
        if (!(e = strchr(mp, ' '))) continue;
        *e = 0;
        unescape(mp);
        snprintf(hit, sizeof hit, "%s/%s", mp, OFF_NAME);
        if (!stat(hit, &sb)) return hit;
    }
    return NULL;
}

/* ---- the state file: "pid starttime" per handled instance */
static const char *statef;

static int state_has(int pid, unsigned long long st) {
    char b[1024], *l;
    if (!statef || read_file(statef, b, sizeof b) <= 0) return 0;
    for (l = strtok(b, "\n"); l; l = strtok(NULL, "\n")) {
        char *e;
        long p = strtol(l, &e, 10);
        if (e != l && *e == ' ' && p == pid && strtoull(e + 1, NULL, 10) == st) return 1;
    }
    return 0;
}

static void state_add(int pid, unsigned long long st) {
    char b[64];
    int fd, n;
    if (!statef || undo || dry) return;
    if ((fd = open(statef, O_WRONLY | O_CREAT | O_APPEND | O_CLOEXEC, 0644)) < 0) return;
    n = snprintf(b, sizeof b, "%d %llu\n", pid, st);
    (void)!write(fd, b, n);
    close(fd);
}

/* ---- checks without stopping the process: its program file and its code mapping */
static int exe_ok(int pid, char *why, size_t wn) {
    char p[64], link[256], buf[4096], hex[65];
    struct rc_sha256 c;
    ssize_t k;
    unsigned long total = 0;
    int fd;
    snprintf(p, sizeof p, "/proc/%d/exe", pid);
    k = readlink(p, link, sizeof link - 1);
    if (k < 0) { snprintf(why, wn, "program unreadable (%s)", strerror(errno)); return 0; }
    link[k] = 0;
    if (strcmp(link, S->exe_path)) { snprintf(why, wn, "program is %.100s", link); return 0; }
    if ((fd = open(p, O_RDONLY | O_CLOEXEC)) < 0) { snprintf(why, wn, "program unreadable (%s)", strerror(errno)); return 0; }
    rc_sha256_init(&c);
    while ((k = read(fd, buf, sizeof buf)) > 0) { rc_sha256_update(&c, buf, k); total += k; }
    close(fd);
    rc_sha256_hex(&c, hex);
    if (k < 0 || total != S->exe_size || strcmp(hex, S->exe_sha256)) {
        snprintf(why, wn, "program file differs (%lu bytes, sha256 %.12s...)", total, hex);
        return 0;
    }
    return 1;
}

static void span(uint32_t *lo, uint32_t *hi) {
    int i;
    *lo = 0xffffffffu; *hi = 0;
    for (i = 0; i < S->ncheck; i++) {
        if (S->check[i].va < *lo) *lo = S->check[i].va;
        if (S->check[i].va > *hi) *hi = S->check[i].va;
    }
    for (i = 0; i < S->npatch; i++) {
        if (S->patch[i].va < *lo) *lo = S->patch[i].va;
        if (S->patch[i].va > *hi) *hi = S->patch[i].va;
    }
}

static int maps_ok(int pid) {
    char p[64], b[8192], *l, *save = NULL;
    uint32_t lo, hi;
    span(&lo, &hi);
    snprintf(p, sizeof p, "/proc/%d/maps", pid);
    if (read_file(p, b, sizeof b) <= 0) return 0;
    for (l = strtok_r(b, "\n", &save); l; l = strtok_r(NULL, "\n", &save))
        if (rc_maps_line_ok(l, S->exe_path, S->map_start, lo, hi)) return 1;
    return 0;
}

/* ---- the worker: attach, read, judge, (change), detach. Runs as a child of the guard. */
static volatile sig_atomic_t alarmed;
static void on_alarm(int s) { (void)s; alarmed = 1; }

static long peek(int pid, uint32_t va, uint32_t *v) {
    unsigned long w = 0;
    long r;
    errno = 0;
    r = syscall(SYS_ptrace, PTRACE_PEEKTEXT, pid, (void *)(uintptr_t)va, &w);   /* the kernel stores the word at &w */
    if (r) return -1;
    *v = (uint32_t)w;
    return 0;
}

static long poke(int pid, uint32_t va, uint32_t v) {
    return syscall(SYS_ptrace, PTRACE_POKETEXT, pid, (void *)(uintptr_t)va, (void *)(uintptr_t)v);
}

static int detach(int pid) {
    return (int)syscall(SYS_ptrace, PTRACE_DETACH, pid, 0, 0);
}

/* let go after a decision not to change anything: W_DETACHERR when even that fails */
static int letgo(int pid, int rc, const char *tag) {
    if (!detach(pid)) return rc;
    out("%s: detach failed (%s)", tag, strerror(errno));
    return W_DETACHERR;
}

static int worker(int pid, unsigned long long st0, const char *tag) {
    uint32_t chk[64], pat[16], now[16];
    struct rc_word cw[64];
    struct rc_spec sp = *S;
    struct sigaction sa;
    long long t0;
    int i, ws, stops = 0, bad, rc = W_CHANGED;
    char s;
    unsigned long long st;
    enum rc_state js;
    memset(&sa, 0, sizeof sa);
    sa.sa_handler = on_alarm;           /* no SA_RESTART: waitpid returns EINTR */
    sigaction(SIGALRM, &sa, NULL);
    alarm(3);
    t0 = now_ms();
    if (syscall(SYS_ptrace, PTRACE_ATTACH, pid, 0, 0)) {
        out("%s: not stopped: attach refused (%s), left alone", tag, strerror(errno));
        return W_NOATTACH;
    }
    /* wait for the stop of our own SIGSTOP; another signal stopping it first is passed on (PTRACE_CONT with it) */
    for (;;) {
        pid_t r = waitpid(pid, &ws, __WALL);
        if (r < 0) {
            if (errno == EINTR && alarmed) { out("%s: did not stop within 3 s; let go", tag); detach(pid); return W_NOSTOP; }
            if (errno == EINTR) continue;
            out("%s: wait failed (%s); let go", tag, strerror(errno)); detach(pid); return W_NOSTOP;
        }
        if (WIFEXITED(ws) || WIFSIGNALED(ws)) { out("%s: ended while we attached", tag); return W_GONE; }
        if (!WIFSTOPPED(ws)) continue;
        if (WSTOPSIG(ws) == SIGSTOP) break;
        if (++stops > 8) { out("%s: too many other signals while attaching; let go", tag); detach(pid); return W_NOSTOP; }
        syscall(SYS_ptrace, PTRACE_CONT, pid, 0, (void *)(uintptr_t)WSTOPSIG(ws));
    }
    alarm(0);
    /* the same process as the one looked at (pid not reused meanwhile) */
    if (pid_stat(pid, &s, &st) || st != st0) {
        out("%s: pid reused meanwhile; let go unchanged", tag); return letgo(pid, W_REUSED, tag);
    }
    for (i = 0; i < S->ncheck; i++)
        if (peek(pid, S->check[i].va, &chk[i])) { rc = W_READERR; break; }
    for (i = 0; rc == W_CHANGED && i < S->npatch; i++)
        if (peek(pid, S->patch[i].va, &pat[i])) rc = W_READERR;
    if (rc == W_READERR) {
        out("%s: memory not readable (%s); let go unchanged", tag, strerror(errno)); return letgo(pid, W_READERR, tag);
    }
    /* test only (--bad-check N): expect something else at check word N, so the "not stock" path runs */
    if (bad_check >= 0 && bad_check < S->ncheck && S->ncheck <= 64) {
        memcpy(cw, S->check, sizeof cw[0] * S->ncheck);
        cw[bad_check].want ^= 1;
        sp.check = cw;
    }
    js = rc_judge(&sp, chk, pat, &bad);
    if (js == RC_MISMATCH) {
        uint32_t got = bad < 0 ? 0 : bad < sp.ncheck ? chk[bad] : pat[bad - sp.ncheck];
        uint32_t want = bad < 0 ? 0 : bad < sp.ncheck ? sp.check[bad].want : sp.patch[bad - sp.ncheck].stock;
        rc = letgo(pid, W_MISMATCH, tag);
        out("%s: not stock (word %d reads 0x%08x, expected 0x%08x), left alone, stopped %lld ms", tag, bad,
            (unsigned)got, (unsigned)want, now_ms() - t0);
        return rc;
    }
    if (dry) rc = W_DRY;
    else if ((js == RC_CALM && !undo) || (js == RC_STOCK && undo)) rc = W_ALREADY;
    else {
        for (i = 0; i < S->npatch; i++)
            if (poke(pid, S->patch[i].va, undo ? S->patch[i].stock : S->patch[i].calm)) { rc = W_WRITEERR; break; }
        for (i = 0; rc == W_CHANGED && i < S->npatch; i++)
            if (peek(pid, S->patch[i].va, &now[i]) || now[i] != (undo ? S->patch[i].stock : S->patch[i].calm))
                rc = W_WRITEERR;
        if (rc == W_WRITEERR) {    /* put back what it was, as far as possible */
            int e = errno;
            for (i = 0; i < S->npatch; i++) poke(pid, S->patch[i].va, pat[i]);
            for (i = 0; i < S->npatch; i++) if (peek(pid, S->patch[i].va, &now[i]) || now[i] != pat[i]) break;
            out("%s: change failed (%s); %s", tag, strerror(e), i == S->npatch ? "put back as it was" :
                "COULD NOT be put back fully");
        }
    }
    if (hold_ms > 0) sleep_ms(hold_ms > 10000 ? 10000 : hold_ms);
    if (detach(pid)) { out("%s: detach failed (%s)", tag, strerror(errno)); return W_DETACHERR; }
    if (rc == W_CHANGED)
        out("%s: %s %u -> %u ms (%d places, read back ok), stopped %lld ms", tag,
            undo ? "back to stock" : "calmed", (unsigned)((undo ? S->patch[0].calm : S->patch[0].stock) / 1000),
            (unsigned)((undo ? S->patch[0].stock : S->patch[0].calm) / 1000), S->npatch, now_ms() - t0);
    else if (rc == W_ALREADY)
        out("%s: %s, stopped %lld ms", tag, undo ? "already stock" : "already calm", now_ms() - t0);
    else if (rc == W_DRY)
        out("%s: dry run: %s, nothing written, stopped %lld ms", tag, js == RC_STOCK ? "stock" : "calm", now_ms() - t0);
    return rc;
}

/* ---- the guard: one worker per instance; never leaves the watcher stopped if the worker did not end cleanly */
static int handle(int pid, unsigned long long st, const char *tag) {
    pid_t w;
    int ws = 0, code = -1, k, lost = 0;
    long long end;
    char s;

    w = fork();
    if (w < 0) { out("%s: fork failed (%s), left alone", tag, strerror(errno)); return 1; }
    if (w == 0) _exit(worker(pid, st, tag));
    end = now_ms() + 6000 + (hold_ms > 10000 ? 10000 : hold_ms);
    for (;;) {
        pid_t r = waitpid(w, &ws, WNOHANG);
        if (r == w) break;
        if (r < 0 && errno != EINTR) { lost = 1; break; }
        if (now_ms() > end) { kill(w, SIGKILL); waitpid(w, &ws, 0); out("%s: worker took too long: killed", tag); lost = 1; break; }
        sleep_ms(10);
    }
    if (!lost && WIFEXITED(ws)) code = WEXITSTATUS(ws);
    switch (code) {
    case W_CHANGED: case W_ALREADY: state_add(pid, st); /* fall through */
    case W_DRY: case W_MISMATCH: case W_NOATTACH: case W_GONE: case W_REUSED: case W_READERR: case W_WRITEERR:
        /* detached cleanly (or never attached): a short look that it runs */
        for (k = 0; k < 3; k++) {
            sleep_ms(30);
            if ((s = pid_state(pid)) == 'T' || s == 't') {
                kill(pid, SIGCONT);
                out("%s: was stopped after a clean detach: SIGCONT sent", tag);
                break;
            }
        }
        return code == W_CHANGED || code == W_ALREADY || code == W_DRY ? 0 : 1;
    default:
        break;
    }
    /* the worker ended without a clean detach (killed, timed out, detach error): continue the watcher, then watch 3 s */
    kill(pid, SIGCONT);
    for (k = 0; k < 30; k++) {
        sleep_ms(100);
        if ((s = pid_state(pid)) == 'T' || s == 't') kill(pid, SIGCONT);
    }
    s = pid_state(pid);
    if (!lost && WIFSIGNALED(ws)) out("%s: worker killed by signal %d: SIGCONT sent; watcher state now %c", tag, WTERMSIG(ws), s ? s : '-');
    else out("%s: worker ended uncleanly (%d): SIGCONT sent; watcher state now %c", tag, code, s ? s : '-');
    return 1;
}

/* ---- finding the watchers */
struct inst { int pid; unsigned long long st; enum rc_kind kind; char state; char dev[24]; char act[12]; };
#define MAXD 16
static struct { int pid; unsigned long long st; } done[MAXD];   /* card watchers looked at in this run */
static int ndone;

static int scan(struct inst *v, int max) {
    DIR *d = opendir("/proc");
    struct dirent *e;
    int n = 0;
    if (!d) return 0;
    while ((e = readdir(d)) && n < max) {
        char p[64], b[512], *q;
        int pid = (int)strtol(e->d_name, &q, 10);
        ssize_t k;
        if (*q || pid <= 0 || pid == getpid()) continue;
        snprintf(p, sizeof p, "/proc/%d/comm", pid);
        if (read_file(p, b, sizeof b) <= 0 || strncmp(b, EXE_BASE "\n", sizeof EXE_BASE)) continue;
        snprintf(p, sizeof p, "/proc/%d/cmdline", pid);
        k = read_file(p, b, sizeof b);
        v[n].pid = pid;
        v[n].state = 0;
        if (pid_stat(pid, &v[n].state, &v[n].st)) continue;
        if (v[n].state == 'Z' || v[n].state == 'X') continue;   /* a dead leftover */
        v[n].kind = k > 0 ? rc_classify(b, (size_t)k, EXE_BASE, v[n].dev, sizeof v[n].dev, v[n].act, sizeof v[n].act)
                          : RC_NOT_RACE;
        if (v[n].kind == RC_NOT_RACE) continue;
        n++;
    }
    closedir(d);
    return n;
}

static const char *kind_txt(enum rc_kind k) {
    switch (k) {
    case RC_CARD_ADD: return "SD card watcher";
    case RC_CARD_OTHER: return "SD card, not its add instance: left alone";
    case RC_STICK: return "USB stick watcher: never touched";
    default: return "other device: left alone";
    }
}

int main(int argc, char **argv) {
    struct inst v[MAXI];
    int i, n, wait_s = 0, list = 0, bad = 0, cards;
    const char *off;
    long long end;
    for (i = 1; i < argc; i++) {
        if (!strcmp(argv[i], "--wait") && i + 1 < argc) wait_s = atoi(argv[++i]);
        else if (!strcmp(argv[i], "--off") && i + 1 < argc) { if (noffs < 8) offs[noffs++] = argv[++i]; else ++i; }
        else if (!strcmp(argv[i], "--state") && i + 1 < argc) statef = argv[++i];
        else if (!strcmp(argv[i], "--undo")) undo = 1;
        else if (!strcmp(argv[i], "--dry")) dry = 1;
        else if (!strcmp(argv[i], "--list")) list = 1;
        else if (!strcmp(argv[i], "--hold") && i + 1 < argc) hold_ms = atoi(argv[++i]);
        else if (!strcmp(argv[i], "--bad-check") && i + 1 < argc) bad_check = atoi(argv[++i]);
        else { out("usage: wcp-racecalm [--wait S] [--off FILE]... [--state FILE] [--undo] [--dry] [--list]"); return 2; }
    }
    if (wait_s < 0 || wait_s > 600) wait_s = 0;
    /* a hang-up or a plain kill never interrupts us half-way (only SIGKILL can; see the top) */
    signal(SIGHUP, SIG_IGN); signal(SIGINT, SIG_IGN); signal(SIGTERM, SIG_IGN); signal(SIGPIPE, SIG_IGN);
    if (!list && !undo && (off = switched_off())) { out("off (%s): nothing done", off); return 0; }
    end = now_ms() + (long long)wait_s * 1000;
    if (list) {
        n = scan(v, MAXI);
        for (i = 0; i < n; i++)
            out("race_daemon %d (%s %s) state %c: %s", v[i].pid, v[i].dev, v[i].act, v[i].state, kind_txt(v[i].kind));
        if (!n) out("no race_daemon running");
        return 0;
    }
    /* Look every 2 s until the wait is over. Each SD card watcher is handled once (pid + start time). At a start the
     * card's watchers appear one after the other (the emulator shows two, ~0.4 s apart; the first, "add", may hand
     * over to a copy of itself): after the first one, keep looking until a scan finds nothing new and one of them is
     * the long-lived copy ("true"), or the wait is over. */
    for (cards = 0;;) {
        int fresh = 0, settled = 0;
        n = scan(v, MAXI);
        for (i = 0; i < n; i++) {
            char tag[80], why[160];
            int j, seen = 0;
            if (v[i].kind != RC_CARD_ADD) continue;    /* a USB stick's or anything else's watcher: never touched */
            for (j = 0; j < ndone; j++) seen |= done[j].pid == v[i].pid && done[j].st == v[i].st;
            if (seen) { settled |= !strcmp(v[i].act, "true"); continue; }
            if (ndone < MAXD) { done[ndone].pid = v[i].pid; done[ndone].st = v[i].st; ndone++; }
            fresh = 1;
            cards++;
            snprintf(tag, sizeof tag, "race_daemon %d (%s %s)", v[i].pid, v[i].dev, v[i].act);
            if (state_has(v[i].pid, v[i].st)) { out("%s: handled before in this start", tag); continue; }
            /* the card's own off switch: give the card up to 5 s to be mounted (the watcher mounts it), then look */
            if (!undo) {
                long long mw = now_ms() + 5000;
                while (!(off = switched_off()) && !cards_mounted && now_ms() < mw) sleep_ms(250);
                if (off) { out("off (%s): nothing done", off); return bad; }
            }
            if (v[i].state == 'T' || v[i].state == 't') { out("%s: stopped by someone else (state %c), left alone", tag, v[i].state); bad = 1; continue; }
            if (!exe_ok(v[i].pid, why, sizeof why)) { out("%s: not stock (%s), left alone", tag, why); bad = 1; continue; }
            if (!maps_ok(v[i].pid)) { out("%s: not stock (code not mapped as expected), left alone", tag); bad = 1; continue; }
            bad |= handle(v[i].pid, v[i].st, tag);
        }
        if (now_ms() >= end || (cards && !fresh && settled)) break;
        sleep_ms(2000);
    }
    if (!cards) out("no SD card watcher (race_daemon mmcblk.. add|true) found%s", wait_s ? " within the wait" : "");
    return bad;
}
