/* The build's details for the radio's "Software update" page (WCPFULL only: built with WCPUI_SYSINFO).
 * The build writes /opt/wcp/build-info, four lines, each once, in any order:
 *     version 1.1.0-beta.3      (X.Y.Z or X.Y.Z-beta.N, at most 20 characters)
 *     date 2026-12-18
 *     commit 3841d49+          (7-12 lower-case hex digits, "+" = built with uncommitted changes; or "unknown")
 *     github DinTonic/rcd330-noname-redux   (the GitHub home: a user name, optionally /repository; letters, digits,
 *                                          "-", "_", ".", one "/"; at most 39 characters)
 * Anything else (another key, a key twice, a bad value, a line over 63 characters, a file over 511 bytes): the
 * whole file is refused and nothing is drawn. Plain C, no radio in it: wcpui/test/host_test.c tests it. */
#ifndef WCPUI_BUILDINFO_H
#define WCPUI_BUILDINFO_H
#include <stddef.h>
#include <string.h>

#define BI_MAX_FILE 511
#define BI_MAX_LINE 63

struct build_info {
    char version[40];       /* "1.1.0-beta.3, 18 Dec 2026" */
    char commit[16];        /* "3841d49+" or "unknown" */
    char github[40];
};

static int bi_digits(const char *s, size_t n)
{
    for (size_t i = 0; i < n; i++) if (s[i] < '0' || s[i] > '9') return 0;
    return 1;
}

/* X.Y.Z or X.Y.Z-beta.N (numbers without leading zeros, N >= 1), at most 20 characters */
static int bi_version(const char *v, size_t n)
{
    size_t i = 0;
    if (n > 20) return 0;
    for (int part = 0; part < 3; part++) {
        size_t s = i;
        while (i < n && v[i] >= '0' && v[i] <= '9') i++;
        if (i == s || (v[s] == '0' && i - s > 1)) return 0;
        if (part < 2) { if (i >= n || v[i] != '.') return 0; i++; }
    }
    if (i == n) return 1;
    if (n - i < 7 || memcmp(v + i, "-beta.", 6)) return 0;
    i += 6;
    if (v[i] == '0') return 0;
    return bi_digits(v + i, n - i);
}

/* 1 = good (bi filled), 0 = refused (bi cleared) */
static int bi_parse(const char *text, size_t len, struct build_info *bi)
{
    static const char *const mon[12] = { "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec" };
    char build[24] = "", date[16] = "";
    unsigned seen = 0;
    struct build_info r;                                    /* filled here, handed out only when all is good */
    memset(&r, 0, sizeof r);
    memset(bi, 0, sizeof *bi);
    if (!text || len == 0 || len > BI_MAX_FILE) return 0;
    for (size_t at = 0; at < len;) {
        size_t e = at;
        while (e < len && text[e] != '\n') e++;
        const char *l = text + at;
        size_t n = e - at;
        at = e + 1;
        if (n == 0) continue;                               /* an empty line (a last line end) */
        if (n > BI_MAX_LINE) return 0;
        for (size_t i = 0; i < n; i++) if ((unsigned char)l[i] < 0x20 || (unsigned char)l[i] > 0x7e) return 0;
        const char *sp = memchr(l, ' ', n);
        if (!sp) return 0;
        size_t kn = (size_t)(sp - l), vn = n - kn - 1;
        const char *v = sp + 1;
        if (vn == 0 || memchr(v, ' ', vn)) return 0;
        if (kn == 7 && !memcmp(l, "version", 7)) {
            if (seen & 1 || !bi_version(v, vn)) return 0;
            memcpy(build, v, vn); seen |= 1;
        } else if (kn == 4 && !memcmp(l, "date", 4)) {
            if (seen & 2 || vn != 10 || v[4] != '-' || v[7] != '-' || !bi_digits(v, 4) || !bi_digits(v + 5, 2) || !bi_digits(v + 8, 2)) return 0;
            int m = (v[5] - '0') * 10 + v[6] - '0', d = (v[8] - '0') * 10 + v[9] - '0';
            if (m < 1 || m > 12 || d < 1 || d > 31) return 0;
            /* "18 Dec 2026" (a leading 0 of the day left out) */
            size_t o = 0;
            if (d >= 10) date[o++] = v[8];
            date[o++] = v[9]; date[o++] = ' ';
            memcpy(date + o, mon[m - 1], 3); o += 3; date[o++] = ' ';
            memcpy(date + o, v, 4); o += 4; date[o] = 0;
            seen |= 2;
        } else if (kn == 6 && !memcmp(l, "commit", 6)) {
            if (seen & 4) return 0;
            if (!(vn == 7 && !memcmp(v, "unknown", 7))) {
                size_t h = vn;
                if (v[h - 1] == '+') h--;
                if (h < 7 || h > 12) return 0;
                for (size_t i = 0; i < h; i++) if (!((v[i] >= '0' && v[i] <= '9') || (v[i] >= 'a' && v[i] <= 'f'))) return 0;
            }
            memcpy(r.commit, v, vn); seen |= 4;
        } else if (kn == 6 && !memcmp(l, "github", 6)) {
            if (seen & 8 || vn > 39 || v[0] == '-' || v[0] == '/') return 0;
            int sl = 0;
            for (size_t i = 0; i < vn; i++) {
                char c = v[i];
                if (c == '/') { if (++sl > 1 || i + 1 == vn) return 0; continue; }
                if (!((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == '-' ||
                      (sl && (c == '_' || c == '.')))) return 0;
            }
            memcpy(r.github, v, vn); seen |= 8;
        } else return 0;
    }
    if (seen != 15) return 0;
    size_t bn = strlen(build);
    memcpy(r.version, build, bn);
    memcpy(r.version + bn, ", ", 2);
    memcpy(r.version + bn + 2, date, strlen(date) + 1);
    *bi = r;
    return 1;
}
#endif
