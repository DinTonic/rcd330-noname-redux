/*
 * wcpbind: puts the dual-mode device plug-in (wcpdev.so) in front of the stock
 * /opt/lib/libCarPlayPlatformDevice.so with two bind mounts, without writing to flash.
 * See docs/dual-mode-plugin.md, "Installation". NOT RUN ON THE REAL RADIO YET.
 *
 *   wcpbind on [wrapper]   (default wrapper: /opt/wcp/plugin/wcpdev.so)
 *       1. refuses in update mode, if already bound, or if any process already maps the plug-in
 *          (too late for this boot: stock stays, which is safe);
 *       2. checks that the wrapper is exactly the file built with this program (size and SHA-256, baked
 *          in at build time: a truncated or damaged copy is refused), carries its marker and expects the
 *          stock file at ALIAS, and that the stock file is the 5614 one (size and revision string, also
 *          baked in at build time, read from VW's update file by src/plugin/build.sh);
 *       3. bind-mounts the stock file to ALIAS (in /tmp, RAM only) and checks it reads back identical;
 *       4. bind-mounts the wrapper over the stock path and checks it reads back as the built wrapper,
 *          byte for byte; on any failure it undoes step 3 and the radio stays stock.
 *   wcpbind off            lazy-unmounts both (processes that already loaded a file keep it), and cm's bind
 *   wcpbind status         prints the mounts and which processes map which file
 *   wcpbind cm             the dongle filter for connect_mgr (src/plugin/wcpcm.c; test boot only, after "on"):
 *       1. refuses in update mode, if connect_mgr already runs (too late: stock stays), or if
 *          /opt/connect_mgr is not the 5614 stock program (size and SHA-256, baked in at build time from the
 *          VW's update file) or wcpcm.so is not the built one (size and SHA-256);
 *       2. copies the stock program to CM_COPY (RAM) and checks the copy byte for byte;
 *       3. writes a 5-line start script (CM_WRAP, RAM) that starts that copy with wcpcm.so preloaded;
 *       4. bind-mounts the start script over /opt/connect_mgr and checks it reads back; on any failure the
 *          radio stays stock. pwr_agent then starts "./connect_mgr" as always and gets the start script.
 *          A connect_mgr that started meanwhile (stock program) undoes the bind: nothing changes this boot.
 *   wcpbind cp             the radio's CarPlay start in order: the stock start_carplay.sh
 *       starts iap2d, carplayd and carplay_App at the same moment, and carplay_App connects to carplayd's TCP 3722
 *       once only; when carplayd is not listening yet, CarPlay (cable and wireless) is gone until the next start.
 *       1. refuses in update mode, if iap2d, carplayd or carplay_App already runs (too late: stock stays), or if
 *          /opt/start_carplay.sh does not have the expected shape (a carplayd line, then exactly one line
 *          "./carplay_App &"; at most 4 KiB);
 *       2. writes a copy of the radio's own script (RAM) with ONE line added right before the carplay_App line:
 *          "wcpbind cpwait" (below); nothing else changes (same lines, same shell, same folder and environment);
 *       3. bind-mounts the copy over /opt/start_carplay.sh and checks it reads back; on any failure the radio
 *          stays stock. pwr_agent then starts "./start_carplay.sh" as always and gets the copy.
 *   wcpbind cpwait         (the added line) waits until carplayd listens on TCP 3722 (/proc/net/tcp, every
 *       20 ms), at most 3 s, logs how long, and always exits 0: carplay_App then starts as the stock line says.
 *   wcpbind check [wrapper]  only checks the wrapper's size and SHA-256 (exit 0 = the built one); no mounts
 *
 * Calls mount(2) directly: the radio's own busybox mount may lack bind support (not checked; the
 * emulator's /bin/mount is a shim) and our package's busybox is built without mount.
 * Exit 0 = done (or nothing to do), 1 = refused or failed (radio left stock).
 * Log: $WCP_BIND_LOG (absolute path; run.sh may point it at the SD card), default /tmp/wcp/wcpbind.log;
 * at most 1 MiB, every line fsync'ed (a handful of lines per boot). Also on stdout.
 */
#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mount.h>
#include <sys/stat.h>
#include <sys/times.h>
#include <time.h>
#include <unistd.h>

#define STOCK "/opt/lib/libCarPlayPlatformDevice.so"
#define ALIAS_DIR "/tmp/wcp/stock"
#define ALIAS ALIAS_DIR "/libCarPlayPlatformDevice.so"
#define WRAPPER_DEFAULT "/opt/wcp/plugin/wcpdev.so"
#define LOG_DEFAULT "/tmp/wcp/wcpbind.log"
#define LOG_MAX (1024 * 1024)
#define MARKER "WCPDEV-WRAPPER-1 " ALIAS
/* Given by src/plugin/build.sh, never written here (nothing from the radio's files in the repository):
 *   WCP_STOCK_SIZE, WCP_STOCK_REV       the 5614 stock plug-in's file size and the revision string it carries,
 *                                       read from VW's update file at build time;
 *   WCP_WRAPPER_SIZE, WCP_WRAPPER_SHA256  the wcpdev.so built in the same run (after strip), lower-case hex. */
#if !defined(WCP_STOCK_SIZE) || !defined(WCP_STOCK_REV) || !defined(WCP_WRAPPER_SIZE) || !defined(WCP_WRAPPER_SHA256)
#error "build wcpbind with src/plugin/build.sh: WCP_STOCK_SIZE, WCP_STOCK_REV, WCP_WRAPPER_SIZE, WCP_WRAPPER_SHA256"
#endif
#define MAXF (256 * 1024)
#if !defined(WCP_CM_SIZE) || !defined(WCP_CM_SHA256) || !defined(WCP_CMLIB_SIZE) || !defined(WCP_CMLIB_SHA256)
#error "build wcpbind with src/plugin/build.sh: WCP_CM_SIZE, WCP_CM_SHA256, WCP_CMLIB_SIZE, WCP_CMLIB_SHA256"
#endif
#define CM "/opt/connect_mgr"
#define CM_COPY ALIAS_DIR "/connect_mgr"
#define CM_WRAP ALIAS_DIR "/connect_mgr.wcp"
#define CM_LIB "/opt/wcp/plugin/wcpcm.so"
#define CM_LIBMARK "WCPCM-FILTER-1 " CM_COPY
/* The start script: the stock program (the RAM copy) with the filter preloaded in front of whatever LD_PRELOAD
 * already holds. Same working folder (/opt), arguments and environment as pwr_agent's "./connect_mgr". */
static const char cm_wrap[] =
    "#!/bin/sh\n"
    "# WCPFULL test boot: connect_mgr with the dongle filter (/opt/wcp/plugin/wcpcm.so; wcpbind cm)\n"
    "LD_PRELOAD=\"" CM_LIB "${LD_PRELOAD:+ $LD_PRELOAD}\"\n"
    "export LD_PRELOAD\n"
    "exec " CM_COPY " \"$@\"\n";

#define CPS "/opt/start_carplay.sh"
#define CPS_COPY ALIAS_DIR "/start_carplay.sh"
#define CPS_MAX 4096
#define CPS_WAIT_MS 3000
#define CPS_LINE "/opt/wcp/plugin/wcpbind cpwait # WCPCPS-WAIT-1 (carplay_App only once carplayd listens)\n"

static void say(const char *fmt, ...)
{
    char line[400];
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(line, sizeof line, fmt, ap);
    va_end(ap);
    char up[32] = "?";
    int fd = open("/proc/uptime", O_RDONLY);
    if (fd >= 0) {
        int n = read(fd, up, sizeof up - 1);
        up[n > 0 ? n : 0] = 0;
        char *sp = strchr(up, ' ');
        if (sp)
            *sp = 0;
        close(fd);
    }
    printf("wcpbind: %s\n", line);
    fflush(stdout);
    const char *lp = getenv("WCP_BIND_LOG");
    if (!lp || lp[0] != '/')
        lp = LOG_DEFAULT;
    fd = open(lp, O_WRONLY | O_APPEND | O_CREAT, 0644);
    if (fd < 0 && strcmp(lp, LOG_DEFAULT))
        fd = open(LOG_DEFAULT, O_WRONLY | O_APPEND | O_CREAT, 0644);
    if (fd >= 0) {
        char out[460];
        int n = snprintf(out, sizeof out, "%s [%d] %s\n", up, (int)getpid(), line);
        if (n > (int)sizeof out - 1)
            n = sizeof out - 1;
        off_t size = lseek(fd, 0, SEEK_END);
        if (size >= 0 && size + n < LOG_MAX && write(fd, out, n) == n)
            fsync(fd);
        close(fd);
    }
}

/* Whole file into buf (at most MAXF bytes). Returns the length, -1 on error or if larger. */
static long slurp(const char *path, char *buf)
{
    int fd = open(path, O_RDONLY);
    if (fd < 0)
        return -1;
    long n = 0;
    for (;;) {
        long r = read(fd, buf + n, MAXF - n);
        if (r < 0) {
            close(fd);
            return -1;
        }
        if (r == 0)
            break;
        n += r;
        if (n == MAXF) {
            close(fd);
            return -1;
        }
    }
    close(fd);
    return n;
}

static int contains(const char *buf, long n, const char *s)
{
    return memmem(buf, n, s, strlen(s)) != 0;
}

/* SHA-256 (FIPS 180-4) of buf, as 64 lower-case hex characters in out[65]. Small and slow; files here are < 256 KiB. */
static void sha256_hex(const unsigned char *buf, unsigned long n, char *out)
{
    static const unsigned int k[64] = {
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2};
    unsigned int h[8] = {0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19};
    unsigned long total = n + 9, blocks = (total + 63) / 64;
#define ROR(x, r) (((x) >> (r)) | ((x) << (32 - (r))))
    for (unsigned long bl = 0; bl < blocks; bl++) {
        unsigned char c[64];
        for (int i = 0; i < 64; i++) {
            unsigned long at = bl * 64 + i;
            unsigned long long bits = (unsigned long long)n * 8;
            if (at < n)
                c[i] = buf[at];
            else if (at == n)
                c[i] = 0x80;
            else if (at >= blocks * 64 - 8)
                c[i] = (unsigned char)(bits >> (8 * (blocks * 64 - 1 - at)));
            else
                c[i] = 0;
        }
        unsigned int w[64], a[8];
        for (int i = 0; i < 16; i++)
            w[i] = (unsigned int)c[4 * i] << 24 | (unsigned int)c[4 * i + 1] << 16 | (unsigned int)c[4 * i + 2] << 8 | c[4 * i + 3];
        for (int i = 16; i < 64; i++) {
            unsigned int s0 = ROR(w[i - 15], 7) ^ ROR(w[i - 15], 18) ^ (w[i - 15] >> 3);
            unsigned int s1 = ROR(w[i - 2], 17) ^ ROR(w[i - 2], 19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16] + s0 + w[i - 7] + s1;
        }
        memcpy(a, h, sizeof a);
        for (int i = 0; i < 64; i++) {
            unsigned int t1 = a[7] + (ROR(a[4], 6) ^ ROR(a[4], 11) ^ ROR(a[4], 25)) + ((a[4] & a[5]) ^ (~a[4] & a[6])) + k[i] + w[i];
            unsigned int t2 = (ROR(a[0], 2) ^ ROR(a[0], 13) ^ ROR(a[0], 22)) + ((a[0] & a[1]) ^ (a[0] & a[2]) ^ (a[1] & a[2]));
            memmove(a + 1, a, 7 * sizeof a[0]);
            a[4] += t1;
            a[0] = t1 + t2;
        }
        for (int i = 0; i < 8; i++)
            h[i] += a[i];
    }
#undef ROR
    for (int i = 0; i < 8; i++)
        sprintf(out + 8 * i, "%08x", h[i]);
    out[64] = 0;
}

/* The wrapper is exactly the wcpdev.so this wcpbind was built with (a full /opt can leave a truncated copy). */
static int is_built_wrapper(const char *buf, long n)
{
    char hex[65];
    if (n != (long)(WCP_WRAPPER_SIZE))
        return 0;
    sha256_hex((const unsigned char *)buf, (unsigned long)n, hex);
    return !strcmp(hex, WCP_WRAPPER_SHA256);
}

static int mounted_at(const char *target) /* listed in /proc/mounts as a mount point */
{
    FILE *f = fopen("/proc/mounts", "r");
    if (!f)
        return -1;
    char line[1024];
    int found = 0;
    while (fgets(line, sizeof line, f)) { /* "dev mountpoint type opts 0 0"; no fscanf (C23 redirect) */
        char *sp = strchr(line, ' ');
        if (!sp)
            continue;
        char *mp = sp + 1, *end = strchr(mp, ' ');
        if (end)
            *end = 0;
        if (!strcmp(mp, target))
            found = 1;
    }
    fclose(f);
    return found;
}

/* Which processes map a file whose name ends in libCarPlayPlatformDevice.so or wcpdev.so.
 * Returns the number of processes found; prints them if verbose. */
static int scan_maps(int verbose)
{
    DIR *d = opendir("/proc");
    if (!d)
        return -1;
    struct dirent *de;
    int count = 0;
    while ((de = readdir(d))) {
        if (de->d_name[0] < '1' || de->d_name[0] > '9')
            continue;
        char p[300], line[512], comm[64] = "?";
        snprintf(p, sizeof p, "/proc/%s/comm", de->d_name);
        FILE *c = fopen(p, "r");
        if (c) {
            if (fgets(comm, sizeof comm, c))
                comm[strcspn(comm, "\n")] = 0;
            fclose(c);
        }
        snprintf(p, sizeof p, "/proc/%s/maps", de->d_name);
        FILE *m = fopen(p, "r");
        if (!m)
            continue;
        int hit = 0;
        while (fgets(line, sizeof line, m))
            if (strstr(line, "libCarPlayPlatformDevice.so") || strstr(line, "wcpdev.so")) {
                if (verbose && hit == 0)
                    say("  pid %s (%s) maps: %s", de->d_name, comm, strchr(line, '/') ? strchr(line, '/') : line);
                hit = 1;
            }
        fclose(m);
        count += hit;
    }
    closedir(d);
    return count;
}

/* Update mode exactly as rcS decides it: a flag.ini line equal to one of these three. Normal-state values
 * (FLAG_UPDATE_SUCCESS, FLAG_UPDATE_UNKNOW, ... in sysupdate's strings) also contain "FLAG_UPDATE". */
static int in_update_mode(void)
{
    char b[512], *save = 0;
    int fd = open("/sysupdate/flag.ini", O_RDONLY);
    if (fd < 0)
        return 0; /* the normal-mode emulator has no flag.ini; rcS treats that as normal mode too */
    int n = read(fd, b, sizeof b - 1);
    close(fd);
    b[n > 0 ? n : 0] = 0;
    for (char *l = strtok_r(b, "\r\n", &save); l; l = strtok_r(0, "\r\n", &save)) {
        while (*l == ' ' || *l == '\t')
            l++;
        char *e = l + strlen(l);
        while (e > l && (e[-1] == ' ' || e[-1] == '\t'))
            *--e = 0;
        if (!strcmp(l, "FLAG_UPDATE_HOST") || !strcmp(l, "FLAG_UPDATE_VIP") || !strcmp(l, "FLAG_UPDATE_HOST_ERROR"))
            return 1;
    }
    return 0;
}

static int cmd_off(void)
{
    int rc = 0;
    if (mounted_at("/opt/start_carplay.sh") == 1) { /* (cp; programs already started keep running) */
        if (umount2("/opt/start_carplay.sh", MNT_DETACH) == 0)
            say("unmounted /opt/start_carplay.sh");
        else {
            say("umount /opt/start_carplay.sh: %s", strerror(errno));
            rc = 1;
        }
    }
    if (mounted_at(CM) == 1) { /* (a connect_mgr already started keeps running as it is) */
        if (umount2(CM, MNT_DETACH) == 0)
            say("unmounted %s", CM);
        else {
            say("umount %s: %s", CM, strerror(errno));
            rc = 1;
        }
    }
    if (mounted_at(STOCK) == 1) {
        if (umount2(STOCK, MNT_DETACH) == 0)
            say("unmounted %s", STOCK);
        else {
            say("umount %s: %s", STOCK, strerror(errno));
            rc = 1;
        }
    }
    if (mounted_at(ALIAS) == 1) {
        if (umount2(ALIAS, MNT_DETACH) == 0)
            say("unmounted %s", ALIAS);
        else {
            say("umount %s: %s", ALIAS, strerror(errno));
            rc = 1;
        }
    }
    return rc;
}

static int cmd_on(const char *wrapper)
{
    static char a[MAXF], b[MAXF], w[MAXF];
    long na, nb, nw;

    if (in_update_mode()) {
        say("update mode: nothing done");
        return 1;
    }
    if (mounted_at(STOCK) == 1) {
        nb = slurp(STOCK, b);
        if (nb > 0 && contains(b, nb, MARKER)) {
            say("already on");
            return 0;
        }
        say("%s is already a mount point, but not ours: nothing done", STOCK);
        return 1;
    }
    int users = scan_maps(1);
    if (users != 0) {
        say("too late for this boot: %d process(es) already map the plug-in (or /proc unreadable); stock stays",
            users);
        return 1;
    }
    /* the wrapper must be exactly the one built with this program, whole */
    nw = slurp(wrapper, w);
    if (nw <= 0 || !is_built_wrapper(w, nw)) {
        say("%s is missing, damaged or not the built wrapper (size %ld, want %ld and its SHA-256): nothing done", wrapper,
            nw, (long)(WCP_WRAPPER_SIZE));
        return 1;
    }
    if (!contains(w, nw, MARKER)) {
        say("%s is not a wrapper for %s: nothing done", wrapper, ALIAS);
        return 1;
    }
    /* the stock file must be the one this wrapper was written for */
    na = slurp(STOCK, a);
    if (na != (long)(WCP_STOCK_SIZE) || !contains(a, na, WCP_STOCK_REV) || contains(a, na, "WCPDEV-WRAPPER")) {
        say("%s is not the 5614 stock plug-in (size %ld): nothing done", STOCK, na);
        return 1;
    }
    /* 1: the stock file, reachable under ALIAS (RAM only) */
    mkdir(ALIAS_DIR, 0755); /* /tmp/wcp itself is made in main */
    if (mounted_at(ALIAS) != 1) {
        int fd = open(ALIAS, O_WRONLY | O_CREAT, 0444);
        if (fd < 0) {
            say("cannot create %s: %s", ALIAS, strerror(errno));
            return 1;
        }
        close(fd);
        if (mount(STOCK, ALIAS, 0, MS_BIND, 0) != 0) {
            say("bind %s -> %s: %s; nothing done", STOCK, ALIAS, strerror(errno));
            return 1;
        }
    }
    nb = slurp(ALIAS, b);
    if (nb != na || memcmp(a, b, na) != 0) {
        say("%s does not read back as the stock file; undone", ALIAS);
        umount2(ALIAS, MNT_DETACH);
        return 1;
    }
    /* 2: the wrapper over the stock path */
    if (mount(wrapper, STOCK, 0, MS_BIND, 0) != 0) {
        say("bind %s -> %s: %s; undone", wrapper, STOCK, strerror(errno));
        umount2(ALIAS, MNT_DETACH);
        return 1;
    }
    nb = slurp(STOCK, b);
    if (nb != nw || memcmp(b, w, nw) != 0) {
        say("%s does not read back as the wrapper; undone", STOCK);
        umount2(STOCK, MNT_DETACH);
        umount2(ALIAS, MNT_DETACH);
        return 1;
    }
    say("on: %s now serves %s; stock plug-in at %s", STOCK, wrapper, ALIAS);
    return 0;
}

/* processes running the program "name" (by name, as the kernel keeps it); prints them if verbose */
static int prog_running(const char *name, int verbose)
{
    DIR *d = opendir("/proc");
    if (!d)
        return -1;
    struct dirent *de;
    int count = 0;
    while ((de = readdir(d))) {
        if (de->d_name[0] < '1' || de->d_name[0] > '9')
            continue;
        char p[300], comm[64] = "", exe[256] = "";
        snprintf(p, sizeof p, "/proc/%s/comm", de->d_name);
        int fd = open(p, O_RDONLY);
        if (fd < 0)
            continue;
        int n = read(fd, comm, sizeof comm - 1);
        close(fd);
        comm[n > 0 ? n : 0] = 0;
        comm[strcspn(comm, "\n")] = 0;
        if (strcmp(comm, name))
            continue;
        char st[300] = "", *rp;
        snprintf(p, sizeof p, "/proc/%s/stat", de->d_name);
        fd = open(p, O_RDONLY);
        if (fd >= 0) {
            n = read(fd, st, sizeof st - 1);
            close(fd);
            st[n > 0 ? n : 0] = 0;
        }
        rp = strrchr(st, ')');
        if (rp && rp[1] == ' ' && (rp[2] == 'Z' || rp[2] == 'X'))
            continue; /* a dead one (zombie) does not count */
        snprintf(p, sizeof p, "/proc/%s/exe", de->d_name);
        n = readlink(p, exe, sizeof exe - 1);
        exe[n > 0 ? n : 0] = 0;
        if (verbose)
            say("  pid %s (%s) runs %s", de->d_name, name, exe[0] ? exe : "?");
        count++;
    }
    closedir(d);
    return count;
}
static int cm_running(int verbose) { return prog_running("connect_mgr", verbose); }

static int write_file(const char *path, const char *buf, long n, int mode)
{
    unlink(path);
    int fd = open(path, O_WRONLY | O_CREAT | O_EXCL, mode);
    if (fd < 0)
        return -1;
    long o = 0;
    while (o < n) {
        long w = write(fd, buf + o, n - o);
        if (w <= 0) {
            close(fd);
            return -1;
        }
        o += w;
    }
    if (fsync(fd) != 0 || close(fd) != 0)
        return -1;
    return chmod(path, mode);
}

static int cmd_cm(void)
{
    static char a[MAXF], b[MAXF], l[MAXF];
    char hex[65];
    long na, nb, nl, nw = (long)strlen(cm_wrap);

    if (in_update_mode()) {
        say("cm: update mode: nothing done");
        return 1;
    }
    if (mounted_at(CM) == 1) {
        nb = slurp(CM, b);
        if (nb == nw && !memcmp(b, cm_wrap, nw)) {
            say("cm: already on");
            return 0;
        }
        say("cm: %s is already a mount point, but not ours: nothing done", CM);
        return 1;
    }
    int r = cm_running(1);
    if (r != 0) {
        say("cm: too late for this boot: connect_mgr already runs (%d) or /proc unreadable; stock stays", r);
        return 1;
    }
    na = slurp(CM, a);
    if (na == (long)(WCP_CM_SIZE))
        sha256_hex((const unsigned char *)a, (unsigned long)na, hex);
    if (na != (long)(WCP_CM_SIZE) || strcmp(hex, WCP_CM_SHA256)) {
        say("cm: %s is not the 5614 stock program (size %ld): nothing done", CM, na);
        return 1;
    }
    nl = slurp(CM_LIB, l);
    if (nl == (long)(WCP_CMLIB_SIZE))
        sha256_hex((const unsigned char *)l, (unsigned long)nl, hex);
    if (nl != (long)(WCP_CMLIB_SIZE) || strcmp(hex, WCP_CMLIB_SHA256) || !contains(l, nl, CM_LIBMARK)) {
        say("cm: %s is missing, damaged or not the built filter (size %ld, want %ld): nothing done", CM_LIB, nl,
            (long)(WCP_CMLIB_SIZE));
        return 1;
    }
    mkdir(ALIAS_DIR, 0755);
    if (write_file(CM_COPY, a, na, 0755) != 0 || slurp(CM_COPY, b) != na || memcmp(a, b, na)) {
        say("cm: cannot make the copy %s: %s; nothing done", CM_COPY, strerror(errno));
        unlink(CM_COPY);
        return 1;
    }
    if (write_file(CM_WRAP, cm_wrap, nw, 0755) != 0 || slurp(CM_WRAP, b) != nw || memcmp(b, cm_wrap, nw)) {
        say("cm: cannot write %s: %s; nothing done", CM_WRAP, strerror(errno));
        unlink(CM_WRAP);
        unlink(CM_COPY);
        return 1;
    }
    if (mount(CM_WRAP, CM, 0, MS_BIND, 0) != 0) {
        say("cm: bind %s -> %s: %s; nothing done", CM_WRAP, CM, strerror(errno));
        return 1;
    }
    nb = slurp(CM, b);
    if (nb != nw || memcmp(b, cm_wrap, nw)) {
        say("cm: %s does not read back as the start script; undone", CM);
        umount2(CM, MNT_DETACH);
        return 1;
    }
    r = cm_running(1);
    if (r != 0) {
        say("cm: connect_mgr started meanwhile (%d): undone, stock this boot", r);
        umount2(CM, MNT_DETACH);
        return 1;
    }
    say("cm: on: %s now starts %s with %s preloaded", CM, CM_COPY, CM_LIB);
    return 0;
}

/* any of the three CarPlay programs running already (start_carplay.sh started): >0; -1 = /proc unreadable */
static int cp_running(void)
{
    int a = prog_running("iap2d", 1), b = prog_running("carplayd", 1), c = prog_running("carplay_App", 1);
    if (a < 0 || b < 0 || c < 0)
        return -1;
    return a + b + c;
}

/* The radio's script with the wait line added before its carplay_App line; 0 if the shape is not the expected one. */
static long cps_build(const char *in, long n, char *out, char *why, int whylen)
{
    long at = -1, i = 0, o = 0, nl = (long)strlen(CPS_LINE);
    int found = 0, cpd = 0;
    if (memchr(in, '\r', n) || memchr(in, 0, n)) {
        snprintf(why, whylen, "CR or NUL bytes in it");
        return 0;
    }
    if (contains(in, n, "WCPCPS-WAIT-1")) {
        snprintf(why, whylen, "it has our line already");
        return 0;
    }
    while (i < n) { /* line by line: [i, e) */
        long e = i;
        while (e < n && in[e] != '\n')
            e++;
        long a = i, b = e;
        while (a < b && (in[a] == ' ' || in[a] == '\t'))
            a++;
        while (b > a && (in[b - 1] == ' ' || in[b - 1] == '\t'))
            b--;
        if (b > a && in[a] != '#') {
            if (b - a == 15 && !memcmp(in + a, "./carplay_App &", 15)) {
                found++;
                at = i;
            } else if (!found && memmem(in + a, b - a, "./carplayd", 10))
                cpd = 1;
        }
        i = e + 1;
    }
    if (found != 1 || !cpd) {
        snprintf(why, whylen, "%d line(s) \"./carplay_App &\", carplayd line before it: %s", found, cpd ? "yes" : "no");
        return 0;
    }
    memcpy(out, in, at);
    o = at;
    memcpy(out + o, CPS_LINE, nl);
    o += nl;
    memcpy(out + o, in + at, n - at);
    return o + (n - at);
}

static int cmd_cp(void)
{
    static char a[MAXF], b[MAXF], w[MAXF];
    char why[160] = "";
    long na, nb, nw;

    if (in_update_mode()) {
        say("cp: update mode: nothing done");
        return 1;
    }
    if (mounted_at(CPS) == 1) {
        nb = slurp(CPS, b);
        if (nb > 0 && contains(b, nb, "WCPCPS-WAIT-1")) {
            say("cp: already on");
            return 0;
        }
        say("cp: %s is already a mount point, but not ours: nothing done", CPS);
        return 1;
    }
    int r = cp_running();
    if (r != 0) {
        say("cp: too late for this boot: the CarPlay programs already run (%d) or /proc unreadable; stock stays", r);
        return 1;
    }
    if (access("/opt/wcp/plugin/wcpbind", X_OK) != 0) {
        say("cp: /opt/wcp/plugin/wcpbind is not executable: nothing done");
        return 1;
    }
    na = slurp(CPS, a);
    if (na <= 0 || na > CPS_MAX) {
        say("cp: %s unreadable, empty or larger than %d bytes (%ld): nothing done", CPS, CPS_MAX, na);
        return 1;
    }
    nw = cps_build(a, na, w, why, sizeof why);
    if (nw <= 0) {
        say("cp: %s does not have the expected shape (%s): nothing done", CPS, why);
        return 1;
    }
    mkdir(ALIAS_DIR, 0755);
    if (write_file(CPS_COPY, w, nw, 0755) != 0 || slurp(CPS_COPY, b) != nw || memcmp(b, w, nw)) {
        say("cp: cannot write %s: %s; nothing done", CPS_COPY, strerror(errno));
        unlink(CPS_COPY);
        return 1;
    }
    if (mount(CPS_COPY, CPS, 0, MS_BIND, 0) != 0) {
        say("cp: bind %s -> %s: %s; nothing done", CPS_COPY, CPS, strerror(errno));
        return 1;
    }
    nb = slurp(CPS, b);
    if (nb != nw || memcmp(b, w, nw)) {
        say("cp: %s does not read back as the copy; undone", CPS);
        umount2(CPS, MNT_DETACH);
        return 1;
    }
    r = cp_running();
    if (r != 0) {
        say("cp: the CarPlay programs started meanwhile (%d): undone, stock this boot", r);
        umount2(CPS, MNT_DETACH);
        return 1;
    }
    say("cp: on: %s = the radio's own script (%ld bytes) + the wait line before carplay_App (at most %d ms)", CPS, na,
        CPS_WAIT_MS);
    return 0;
}

static const char *tcp_path = "/proc/net/tcp"; /* (src/plugin/test/cps_test.c points it at test files) */
/* carplayd listening on TCP 3722 (/proc/net/tcp: local port 0E8A, state 0A) */
static int listens_3722(void)
{
    char buf[16384];
    int fd = open(tcp_path, O_RDONLY);
    if (fd < 0)
        return 0;
    long n = 0, r;
    while (n < (long)sizeof buf - 1 && (r = read(fd, buf + n, sizeof buf - 1 - n)) > 0)
        n += r;
    close(fd);
    buf[n] = 0;
    for (char *l = strchr(buf, '\n'); l && l[1]; l = strchr(l + 1, '\n')) { /* (the header line skipped) */
        char *f[4], *q = l + 1; /* fields: sl, local, remote, state (no sscanf: newer headers redirect it) */
        int k;
        for (k = 0; k < 4; k++) {
            while (*q == ' ')
                q++;
            if (!*q || *q == '\n')
                break;
            f[k] = q;
            while (*q && *q != ' ' && *q != '\n')
                q++;
        }
        if (k < 4)
            continue;
        char *c = f[1];
        while (*c && *c != ':' && *c != ' ')
            c++;
        if (*c == ':' && !strncmp(c, ":0E8A ", 6) && !strncmp(f[3], "0A", 2) && (f[3][2] == ' ' || f[3][2] == '\n'))
            return 1;
    }
    return 0;
}

/* (times(): clock ticks since a fixed point, in libc itself; clock_gettime is in librt on the radio's glibc) */
static long ms_since(clock_t t0)
{
    long hz = sysconf(_SC_CLK_TCK);
    return (long)(times(0) - t0) * 1000 / (hz > 0 ? hz : 100);
}

static int cmd_cpwait(void)
{
    struct timespec d = {0, 20 * 1000000};
    clock_t t0 = times(0);
    alarm(CPS_WAIT_MS / 1000 + 2); /* never longer, whatever happens */
    int k = 0;
    for (;;) {
        if (listens_3722()) {
            say("cpwait: carplayd listens on TCP 3722 after %ld ms (%d look(s)): carplay_App starts now", ms_since(t0),
                k + 1);
            return 0;
        }
        if (ms_since(t0) >= CPS_WAIT_MS) {
            say("cpwait: carplayd NOT listening on TCP 3722 after %ld ms: carplay_App starts anyway (run.sh's safety "
                "net watches)", ms_since(t0));
            return 0;
        }
        nanosleep(&d, 0);
        k++;
    }
}

int main(int argc, char **argv)
{
    const char *cmd = argc > 1 ? argv[1] : "";
    mkdir("/tmp/wcp", 0755); /* RAM; for the default log and the alias */
    if (!strcmp(cmd, "on"))
        return cmd_on(argc > 2 ? argv[2] : WRAPPER_DEFAULT);
    if (!strcmp(cmd, "off"))
        return cmd_off();
    if (!strcmp(cmd, "cm"))
        return cmd_cm();
    if (!strcmp(cmd, "cp"))
        return cmd_cp();
    if (!strcmp(cmd, "cpwait"))
        return cmd_cpwait();
    if (!strcmp(cmd, "check")) { /* only the wrapper test (build machine, emulator): no mounts */
        static char w[MAXF];
        const char *p = argc > 2 ? argv[2] : WRAPPER_DEFAULT;
        long n = slurp(p, w);
        int ok = n > 0 && is_built_wrapper(w, n);
        say("check %s: %s (size %ld)", p, ok ? "the built wrapper" : "NOT the built wrapper", n);
        return ok ? 0 : 1;
    }
    if (!strcmp(cmd, "status")) {
        say("%s: %s; %s: %s; update mode: %s", STOCK, mounted_at(STOCK) == 1 ? "bound" : "stock", ALIAS,
            mounted_at(ALIAS) == 1 ? "bound" : "absent", in_update_mode() ? "yes" : "no");
        scan_maps(1);
        say("%s: %s (dongle filter)", CM, mounted_at(CM) == 1 ? "bound" : "stock");
        say("%s: %s (CarPlay start in order)", CPS, mounted_at(CPS) == 1 ? "bound" : "stock");
        cm_running(1);
        return 0;
    }
    fprintf(stderr, "usage: wcpbind on [wrapper] | cm | cp | cpwait | off | status | check [wrapper]\n");
    return 2;
}
