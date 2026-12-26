/* The Phones button before wcpd answers: the saved phone list as wcpd keeps it (/pss2/wcp/phones,
 * src/wcpd/src/phones.rs: one phone per line, "AA:BB:CC:DD:EE:FF<TAB>order<TAB>wifi or -<TAB>name", order a counter,
 * the highest = used last) turned into the ui-state text that pn_parse_ui (panel.h) reads, as wcpd's phones::ui_state
 * writes it with no phone connecting: "state=idle", "last=<name>", then "phone=<addr>|0|<name>" lines, most
 * recently used first. A name is the phone's own, else its address (wcpd's label). Plain code with no radio in it,
 * so the host test can run it (test/host_test.c; it sets UI_MAX_PHONES, as full.c does). Only WCPFULL's add-on uses it. */
#include <stddef.h>
#include <stdio.h>
#include <string.h>

static int early_hex(char c) { return (c >= '0' && c <= '9') || (c >= 'A' && c <= 'F') || (c >= 'a' && c <= 'f'); }

/* "AA:BB:CC:DD:EE:FF" (either case) -> upper case into out[18]; 0 if it is not one */
static int early_addr(const char *s, size_t len, char *out)
{
    if (len != 17) return 0;
    for (int i = 0; i < 17; i++) {
        if (i % 3 == 2 ? s[i] != ':' : !early_hex(s[i])) return 0;
        out[i] = s[i] >= 'a' && s[i] <= 'f' ? (char)(s[i] - 32) : s[i];
    }
    out[17] = 0;
    return 1;
}

/* `prefer`: a phone chosen on the button before wcpd answered (or 0): shown first, as wcpd's select makes it the
 * one used last. Returns the number of phones written (0 = nothing to show); malformed or repeated lines are
 * skipped, at most UI_MAX_PHONES kept (the most recently used). */
static int early_state(const char *in, const char *prefer, char *out, size_t cap)
{
    struct { char addr[18]; unsigned long long order; char name[65]; } p[16];
    int n = 0;
    for (const char *l = in; l && *l && n < 16; ) {
        const char *e = strchr(l, '\n');
        size_t len = e ? (size_t)(e - l) : strlen(l);
        const char *t1 = memchr(l, '\t', len), *t2 = t1 ? memchr(t1 + 1, '\t', len - (size_t)(t1 + 1 - l)) : 0;
        const char *t3 = t2 ? memchr(t2 + 1, '\t', len - (size_t)(t2 + 1 - l)) : 0;
        char a[18];
        unsigned long long o = 0;
        int ok = t3 && early_addr(l, (size_t)(t1 - l), a) && t2 > t1 + 1 && t2 - t1 - 1 <= 20;
        for (const char *c = t1 ? t1 + 1 : 0; ok && c < t2; c++) {
            if (*c < '0' || *c > '9') ok = 0;
            else o = o * 10 + (unsigned long long)(*c - '0');
        }
        for (int i = 0; ok && i < n; i++) if (!strcmp(p[i].addr, a)) ok = 0;      /* the first line of a phone wins */
        if (ok) {
            size_t k = 0;
            for (const char *c = t3 + 1; c < l + len && k < 64; c++)
                if ((unsigned char)*c >= 0x20 && *c != 0x7f) p[n].name[k++] = *c;    /* no control characters */
            while (k && p[n].name[k - 1] == ' ') k--;
            p[n].name[k] = 0;
            if (!k) memcpy(p[n].name, a, 18);
            memcpy(p[n].addr, a, 18);
            p[n].order = o;
            n++;
        }
        l = e ? e + 1 : 0;
    }
    char pa[18] = "";
    if (prefer && !early_addr(prefer, strlen(prefer), pa)) pa[0] = 0;
    /* most recent first (the preferred phone before all), equal orders keep the file's order */
    for (int i = 1; i < n; i++)
        for (int j = i; j > 0; j--) {
            int pj = pa[0] && !strcmp(p[j].addr, pa), pk = pa[0] && !strcmp(p[j - 1].addr, pa);
            if (pk || (!pj && p[j].order <= p[j - 1].order)) break;
            char tmp[sizeof p[0]];
            memcpy(tmp, &p[j], sizeof tmp); memcpy(&p[j], &p[j - 1], sizeof tmp); memcpy(&p[j - 1], tmp, sizeof tmp);
        }
    if (n > UI_MAX_PHONES) n = UI_MAX_PHONES;
    size_t o = 0;
    int k = snprintf(out, cap, "state=idle\n");
    if (k < 0 || (size_t)k >= cap) return 0;
    o = (size_t)k;
    if (n) {
        k = snprintf(out + o, cap - o, "last=%s\n", p[0].name);
        if (k < 0 || (size_t)k >= cap - o) return 0;
        o += (size_t)k;
    }
    for (int i = 0; i < n; i++) {
        k = snprintf(out + o, cap - o, "phone=%s|0|%s\n", p[i].addr, p[i].name);
        if (k < 0 || (size_t)k >= cap - o) return 0;
        o += (size_t)k;
    }
    return n;
}
