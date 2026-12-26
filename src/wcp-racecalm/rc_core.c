/* wcp-racecalm: the parts without system calls (see rc_core.h). */
#include "rc_core.h"
#include <stdlib.h>
#include <string.h>

static void cut(char *out, size_t n, const char *s) {
    size_t l;
    if (!out || !n) return;
    l = s ? strlen(s) : 0;
    if (l > n - 1) l = n - 1;
    if (l) memcpy(out, s, l);
    out[l] = 0;
}

static int digits(const char **p) {
    int k = 0;
    while (**p >= '0' && **p <= '9') { (*p)++; k++; }
    return k;
}

static int is_card(const char *d) {        /* mmcblkN or mmcblkNpM */
    if (strncmp(d, "mmcblk", 6)) return 0;
    d += 6;
    if (!digits(&d)) return 0;
    if (*d == 'p') { d++; if (!digits(&d)) return 0; }
    return *d == 0;
}

static int is_stick(const char *d) {       /* sdX, sdXY.., with an optional partition number */
    int k = 0;
    if (strncmp(d, "sd", 2)) return 0;
    d += 2;
    while (*d >= 'a' && *d <= 'z') { d++; k++; }
    if (!k) return 0;
    digits(&d);
    return *d == 0;
}

enum rc_kind rc_classify(const char *cmdline, size_t len, const char *exe_base, char *dev, size_t devn,
                         char *act, size_t actn) {
    const char *argv[3] = { 0, 0, 0 };
    const char *p = cmdline, *end = cmdline + len, *b;
    int n = 0;
    cut(dev, devn, ""); cut(act, actn, "");
    if (!cmdline || !len || cmdline[len - 1] != 0) return RC_NOT_RACE;   /* a whole, NUL-ended command line only */
    while (p < end && n < 3) { argv[n++] = p; p += strlen(p) + 1; }
    b = strrchr(argv[0], '/');
    b = b ? b + 1 : argv[0];
    if (strcmp(b, exe_base)) return RC_NOT_RACE;
    if (!argv[1]) return RC_OTHER_DEV;
    cut(dev, devn, argv[1]);
    cut(act, actn, argv[2]);
    if (is_stick(argv[1])) return RC_STICK;
    if (!is_card(argv[1])) return RC_OTHER_DEV;
    return argv[2] && (!strcmp(argv[2], "add") || !strcmp(argv[2], "true")) ? RC_CARD_ADD : RC_CARD_OTHER;
}

enum rc_state rc_judge(const struct rc_spec *s, const uint32_t *chk, const uint32_t *pat, int *bad) {
    int i, stock = 1, calm = 1;
    *bad = -1;
    if (s->ncheck < 1 || s->npatch < 1) { *bad = 0; return RC_MISMATCH; }
    for (i = 0; i < s->ncheck; i++)
        if (chk[i] != s->check[i].want) { *bad = i; return RC_MISMATCH; }
    for (i = 0; i < s->npatch; i++) {
        if (pat[i] != s->patch[i].stock) stock = 0;
        if (pat[i] != s->patch[i].calm) calm = 0;
        if (!stock && !calm) { *bad = s->ncheck + i; return RC_MISMATCH; }
    }
    return stock ? RC_STOCK : RC_CALM;
}

int rc_maps_line_ok(const char *line, const char *path, uint32_t start, uint32_t lo, uint32_t hi) {
    char *e;
    unsigned long a, b, off;
    const char *p = line, *q;
    size_t pl;
    a = strtoul(p, &e, 16);
    if (e == p || *e != '-') return 0;
    p = e + 1;
    b = strtoul(p, &e, 16);
    if (e == p || *e != ' ') return 0;
    p = e + 1;
    if (strncmp(p, "r-xp ", 5)) return 0;
    p += 5;
    off = strtoul(p, &e, 16);
    if (e == p || *e != ' ' || off != 0) return 0;
    /* the path is the last field; it must be exactly ours (no " (deleted)") */
    pl = strlen(path);
    q = line + strlen(line);
    while (q > line && (q[-1] == '\n' || q[-1] == '\r')) q--;
    if ((size_t)(q - line) < pl + 1 || strncmp(q - pl, path, pl) || q[-(long)pl - 1] != ' ') return 0;
    return a == start && lo >= a && hi + 4 <= b && lo <= hi;
}

int rc_parse_stat(const char *buf, char *state, unsigned long long *starttime) {
    const char *p = strrchr(buf, ')');   /* the name may hold spaces and ')': the last ')' ends it */
    int field = 2;
    char *e;
    if (!p) return -1;
    p++;
    while (*p) {
        while (*p == ' ') p++;
        if (!*p) break;
        field++;
        if (field == 3) *state = *p;
        if (field == 22) {
            *starttime = strtoull(p, &e, 10);
            return e == p ? -1 : 0;
        }
        while (*p && *p != ' ') p++;
    }
    return -1;
}

/* ---- SHA-256 (FIPS 180-4) */
static const uint32_t K[64] = {
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2 };
#define ROR(x, n) (((x) >> (n)) | ((x) << (32 - (n))))

static void block(struct rc_sha256 *c, const unsigned char *p) {
    uint32_t w[64], a, b, d, e, f, g, h, cc, t1, t2;
    int i;
    for (i = 0; i < 16; i++)
        w[i] = (uint32_t)p[4 * i] << 24 | (uint32_t)p[4 * i + 1] << 16 | (uint32_t)p[4 * i + 2] << 8 | p[4 * i + 3];
    for (i = 16; i < 64; i++)
        w[i] = (ROR(w[i - 2], 17) ^ ROR(w[i - 2], 19) ^ (w[i - 2] >> 10)) + w[i - 7] +
               (ROR(w[i - 15], 7) ^ ROR(w[i - 15], 18) ^ (w[i - 15] >> 3)) + w[i - 16];
    a = c->h[0]; b = c->h[1]; cc = c->h[2]; d = c->h[3]; e = c->h[4]; f = c->h[5]; g = c->h[6]; h = c->h[7];
    for (i = 0; i < 64; i++) {
        t1 = h + (ROR(e, 6) ^ ROR(e, 11) ^ ROR(e, 25)) + ((e & f) ^ (~e & g)) + K[i] + w[i];
        t2 = (ROR(a, 2) ^ ROR(a, 13) ^ ROR(a, 22)) + ((a & b) ^ (a & cc) ^ (b & cc));
        h = g; g = f; f = e; e = d + t1; d = cc; cc = b; b = a; a = t1 + t2;
    }
    c->h[0] += a; c->h[1] += b; c->h[2] += cc; c->h[3] += d; c->h[4] += e; c->h[5] += f; c->h[6] += g; c->h[7] += h;
}

void rc_sha256_init(struct rc_sha256 *c) {
    static const uint32_t H0[8] = { 0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
                                    0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19 };
    memcpy(c->h, H0, sizeof H0);
    c->len = 0; c->n = 0;
}

void rc_sha256_update(struct rc_sha256 *c, const void *data, size_t len) {
    const unsigned char *p = data;
    c->len += len;
    while (len) {
        size_t k = 64 - c->n;
        if (k > len) k = len;
        memcpy(c->buf + c->n, p, k);
        c->n += k; p += k; len -= k;
        if (c->n == 64) { block(c, c->buf); c->n = 0; }
    }
}

void rc_sha256_hex(struct rc_sha256 *c, char out[65]) {
    static const char hx[] = "0123456789abcdef";
    uint64_t bits = c->len * 8;
    unsigned char pad = 0x80, z = 0, lb[8];
    int i;
    rc_sha256_update(c, &pad, 1);
    while (c->n != 56) rc_sha256_update(c, &z, 1);
    for (i = 0; i < 8; i++) lb[i] = (unsigned char)(bits >> (56 - 8 * i));
    rc_sha256_update(c, lb, 8);
    for (i = 0; i < 32; i++) {
        unsigned char v = (unsigned char)(c->h[i / 4] >> (24 - 8 * (i % 4)));
        out[2 * i] = hx[v >> 4]; out[2 * i + 1] = hx[v & 15];
    }
    out[64] = 0;
}
