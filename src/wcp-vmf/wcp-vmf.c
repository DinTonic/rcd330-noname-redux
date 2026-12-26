/* wcp-vmf: the translator's (wcpd's) line on the radio's internal message bus, VMF. NOT RUN ON THE REAL RADIO YET.
 *
 * wcpd is a static musl program and cannot load the radio's glibc client library /opt/lib/libvmf_client.so, so
 * this small helper links it (the same way as the emulator tool tests/emulator/phase3/vmftool.c, which worked
 * in every phase-3 run) and talks to wcpd in lines:
 *
 *   wcp-vmf G [G ...] [qG:S ...]  spy on the decimal groups G (wcpd passes 200 201 129 195 130)
 * qG:S = a busy message id of a spied group (the Bluetooth spy: 11:2, ~8 a second
 *                              on the car, often several at once): its first QFIRST messages are printed as below,
 *                              after that only counted, and printed as one line at most every QEVERY s (when the
 *                              next spied message comes, and at the end), so wcpd is not woken for each one:
 *                              cnt G S N BYTES NEW HH HH ...   N messages since the last line, BYTES their payload
 *                                                              bytes, NEW how many differed from the one before,
 *                                                              then the last one's payload (at most 64 bytes)
 *
 *   from wcpd, on stdin:       send G S [B ...]    one basic message: group G, message id S, payload bytes B
 *                                                  (all decimal 0..255; anything else is refused with "err")
 *                              quit                (or end of input) -> disconnect and exit 0
 *   to wcpd, on stdout:        ready rx=<h> tx=<h> groups=<n> register=<r>
 *                              msg G S LEN HH HH ...   every message of the spied groups (VMF copies a group to
 *                                                      every client that registered it, so the real receivers
 *                                                      still get theirs); at most 1200 payload bytes printed
 *                              sent G S LEN RC         after each send (RC < 0 = failed)
 *                              err TEXT
 *
 * Two processes, one VMF connection each, as the emulator tool vmftool worked in every phase-3 run: the child spies
 * (connection "wcpvmf"), the parent reads stdin and sends (connection "wcpsend"). Why not one process that polls
 * stdin between receives: nw_vmf_receive does NOT honour the 100 ms given at connect time and
 * blocks until a spied message comes, and the HMI's heartbeat (129:19) stops while CarPlay is on screen (native
 * emulator), so a send in a session could wait minutes, until the session's end. Here a send never waits for a receive.
 * Every output line is one write() of less than PIPE_BUF bytes, so the two processes' lines never mix.
 * Ending: "quit" or end of stdin -> the parent disconnects, stops the child (TERM, then KILL after 1 s) and exits 0.
 * The child gets TERM when the parent dies in any way (PR_SET_PDEATHSIG; also wcpd's KILL of the helper on a
 * restart), and exits on its own when stdout breaks (wcpd gone).
 *
 * Packet: 26-byte header, [0] = 2 (basic), [0x14] = group, [0x15] = message id, u16 LE length at 0x18, payload from
 * 0x1a (docs/device-plugin.md). Library calls as carplay_App and the HMI make them.
 */
#include <errno.h>
#include <signal.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/prctl.h>
#include <sys/times.h>
#include <sys/wait.h>
#include <unistd.h>

int nw_vmf_connect(const char *name, int a1, int a2, short timeout_ms, unsigned short buf_size);
int nw_vmf_register_msg_group(char h, unsigned short n, const unsigned char *groups);
int nw_vmf_send_basic(char h, const void *pkt);
int nw_vmf_receive(char h, void *pkt, unsigned short buf_size);
int nw_vmf_disconnect(char h);

#define HDR 0x1a
#define BUF 0x1008
#define MAXPAY 0x4b4
#define SHOW 1200
#define QMAX 8
#define QFIRST 10
#define QEVERY 5
#define QSHOW 64

/* the busy message ids, counted in the spying child */
static struct quiet {
    unsigned char g, s;
    unsigned long seen, n, bytes, nnew;
    unsigned char last[QSHOW];
    unsigned lastlen, lastfull;
} q[QMAX];
static int nq;

/* One line, one write(): at most 1200 * 3 + 32 bytes, below PIPE_BUF (4096), so it is never split or mixed. */
static void out(const char *fmt, ...)
{
    char b[3800];
    va_list ap;
    va_start(ap, fmt);
    int n = vsnprintf(b, sizeof b, fmt, ap);
    va_end(ap);
    if (n < 0)
        return;
    if ((size_t)n >= sizeof b)
        n = sizeof b - 1;
    for (int off = 0; off < n;) {
        ssize_t k = write(1, b + off, (size_t)(n - off));
        if (k < 0 && errno == EINTR)
            continue;
        if (k <= 0)
            _exit(0); /* wcpd is gone */
        off += (int)k;
    }
}

static volatile sig_atomic_t stop_rx;
static void on_term(int sig)
{
    (void)sig;
    stop_rx = 1;
}
static pid_t child = -1;

static int connect_as(const char *name)
{
    int h = -1;
    for (int i = 0; i < 50; i++) { /* VMF may still be starting: up to 10 s */
        h = nw_vmf_connect(name, 0, 0, 100, 1024);
        if (h >= 0)
            return h;
        usleep(200000);
    }
    out("err connect %s failed: %d\n", name, h);
    exit(1);
}

/* One decimal 0..255, the whole token. */
static int byte_of(const char *t, unsigned char *out)
{
    char *end;
    if (!*t)
        return 0;
    for (const char *p = t; *p; p++)
        if (*p < '0' || *p > '9')
            return 0;
    errno = 0;
    unsigned long v = strtoul(t, &end, 10);
    if (errno || *end || v > 255)
        return 0;
    *out = (unsigned char)v;
    return 1;
}

/* The parent's end: disconnect, stop the spying child (TERM, KILL after 1 s), exit 0. */
static void finish(int tx)
{
    nw_vmf_disconnect((char)tx);
    if (child > 0) {
        kill(child, SIGTERM);
        for (int i = 0; i < 20; i++) {
            if (waitpid(child, 0, WNOHANG) == child)
                exit(0);
            usleep(50000);
        }
        kill(child, SIGKILL);
        waitpid(child, 0, 0);
    }
    exit(0);
}

static void handle_line(char *l, int tx)
{
    static unsigned char pkt[BUF];
    char *save = 0, *w = strtok_r(l, " \t\r", &save);
    if (!w)
        return;
    if (!strcmp(w, "quit"))
        finish(tx);
    if (strcmp(w, "send")) {
        out("err unknown command\n");
        return;
    }
    unsigned char g, s, b;
    char *tg = strtok_r(0, " \t\r", &save), *ts = strtok_r(0, " \t\r", &save);
    if (!tg || !ts || !byte_of(tg, &g) || !byte_of(ts, &s)) {
        out("err bad group or message id\n");
        return;
    }
    memset(pkt, 0, sizeof pkt);
    pkt[0] = 2;
    pkt[0x14] = g;
    pkt[0x15] = s;
    unsigned len = 0;
    for (char *t; (t = strtok_r(0, " \t\r", &save));) {
        if (len >= MAXPAY || !byte_of(t, &b)) {
            out("err bad payload byte or too long; not sent\n");
            return;
        }
        pkt[HDR + len++] = b;
    }
    pkt[0x18] = len & 0xff;
    pkt[0x19] = len >> 8;
    int r = nw_vmf_send_basic((char)tx, pkt);
    out("sent %u %u %u %d\n", g, s, len, r);
}

/* the counted messages since the last cnt line, one line per busy id that had some */
static void qflush(void)
{
    static char line[600];
    for (int i = 0; i < nq; i++) {
        if (!q[i].n)
            continue;
        int p = snprintf(line, sizeof line, "cnt %u %u %lu %lu %lu", q[i].g, q[i].s, q[i].n, q[i].bytes, q[i].nnew);
        for (unsigned k = 0; k < q[i].lastlen && p < (int)sizeof line - 4; k++)
            p += snprintf(line + p, sizeof line - (size_t)p, " %02x", q[i].last[k]);
        out("%s\n", line);
        q[i].n = q[i].bytes = q[i].nnew = 0;
    }
}

/* a message of a busy id: 1 = counted (not printed), 0 = print it as usual */
static int qnote(const unsigned char *pkt, unsigned len)
{
    for (int i = 0; i < nq; i++) {
        if (q[i].g != pkt[0x14] || q[i].s != pkt[0x15])
            continue;
        unsigned m = len > QSHOW ? QSHOW : len;
        int differs = m != q[i].lastlen || len != q[i].lastfull || memcmp(q[i].last, pkt + HDR, m);
        memcpy(q[i].last, pkt + HDR, m);
        q[i].lastlen = m;
        q[i].lastfull = len;
        if (q[i].seen++ < QFIRST)
            return 0;
        q[i].n++;
        q[i].bytes += len;
        q[i].nnew += differs;
        return 1;
    }
    return 0;
}

/* The child: spy on the groups and print every message, until TERM (from the parent, or the parent's death). */
static void spy(const unsigned char *groups, int n, int ready_fd)
{
    static unsigned char pkt[BUF];
    static char line[3800];
    struct sigaction sa;
    memset(&sa, 0, sizeof sa);
    sa.sa_handler = on_term; /* no SA_RESTART: a blocked receive returns */
    sigaction(SIGTERM, &sa, 0);
    prctl(PR_SET_PDEATHSIG, SIGTERM);
    if (getppid() == 1) /* the parent is already gone */
        _exit(0);
    int rx = connect_as("wcpvmf");
    int reg = nw_vmf_register_msg_group((char)rx, (unsigned short)n, groups);
    char rb[64];
    int k = snprintf(rb, sizeof rb, "%d %d\n", rx, reg);
    if (write(ready_fd, rb, (size_t)k) != k) { /* the parent is gone */
        nw_vmf_disconnect((char)rx);
        _exit(0);
    }
    close(ready_fd);
    long hz = sysconf(_SC_CLK_TCK);
    if (hz <= 0)
        hz = 100;
    clock_t qlast = times(0);
    while (!stop_rx) {
        memset(pkt, 0, HDR);
        int r = nw_vmf_receive((char)rx, pkt, sizeof pkt);
        if (stop_rx)
            break;
        if (r < 0) {
            out("err receive %d\n", r);
            usleep(100000);
            continue;
        }
        if (r == 0)
            continue;
        unsigned len = pkt[0x18] | pkt[0x19] << 8;
        if (nq && (long)(times(0) - qlast) >= QEVERY * hz) {
            qflush();
            qlast = times(0);
        }
        if (nq && qnote(pkt, len))
            continue;
        unsigned m = len > SHOW ? SHOW : len;
        if (m > BUF - HDR)
            m = BUF - HDR;
        int p = snprintf(line, sizeof line, "msg %u %u %u", pkt[0x14], pkt[0x15], len);
        for (unsigned i = 0; i < m && p < (int)sizeof line - 4; i++)
            p += snprintf(line + p, sizeof line - (size_t)p, " %02x", pkt[HDR + i]);
        out("%s\n", line);
    }
    qflush();
    nw_vmf_disconnect((char)rx);
    _exit(0);
}

int main(int argc, char **argv)
{
    static char in[8192];
    size_t have = 0;
    unsigned char groups[64];
    int n = 0;
    for (int i = 1; i < argc && n < 64; i++) {
        if (argv[i][0] == 'q' && nq < QMAX) { /* qG:S, a busy id (counted) */
            char *c = strchr(argv[i], ':');
            if (c) {
                *c = 0;
                if (byte_of(argv[i] + 1, &q[nq].g) && byte_of(c + 1, &q[nq].s)) {
                    nq++;
                    continue;
                }
            }
            fprintf(stderr, "usage: wcp-vmf GROUP [GROUP ...] [qGROUP:ID ...] (decimal 0..255)\n");
            return 2;
        }
        if (!byte_of(argv[i], &groups[n++])) {
            fprintf(stderr, "usage: wcp-vmf GROUP [GROUP ...] [qGROUP:ID ...] (decimal 0..255)\n");
            return 2;
        }
    }
    if (!n) {
        fprintf(stderr, "usage: wcp-vmf GROUP [GROUP ...]\n");
        return 2;
    }
    int rp[2];
    if (pipe(rp) < 0) {
        out("err pipe: %s\n", strerror(errno));
        return 1;
    }
    child = fork();
    if (child < 0) {
        out("err fork: %s\n", strerror(errno));
        return 1;
    }
    if (child == 0) {
        close(rp[0]);
        close(0); /* stdin is the parent's */
        spy(groups, n, rp[1]);
    }
    close(rp[1]);
    int tx = connect_as("wcpsend");
    /* the child's rx handle and register result, once it is connected and registered */
    char rb[64] = {0};
    ssize_t k = 0, got = 0;
    while (got < (ssize_t)sizeof rb - 1 && (k = read(rp[0], rb + got, sizeof rb - 1 - (size_t)got)) > 0) {
        got += k;
        if (memchr(rb, '\n', (size_t)got))
            break;
    }
    close(rp[0]);
    int rx = -1, reg = -1;
    if (sscanf(rb, "%d %d", &rx, &reg) != 2) {
        out("err the spying half did not start\n");
        finish(tx);
    }
    out("ready rx=%d tx=%d groups=%d register=%d\n", rx, tx, n, reg);
    for (;;) {
        ssize_t r = read(0, in + have, sizeof in - 1 - have);
        if (r < 0 && errno == EINTR)
            continue;
        if (r <= 0) /* wcpd is gone */
            finish(tx);
        have += (size_t)r;
        char *nl;
        while ((nl = memchr(in, '\n', have))) {
            *nl = 0;
            handle_line(in, tx);
            have -= (size_t)(nl + 1 - in);
            memmove(in, nl + 1, have);
        }
        if (have == sizeof in - 1) { /* a line longer than any valid one */
            out("err line too long; dropped\n");
            have = 0;
        }
    }
}
