/* The few C library functions the link needs, for the freestanding build (no library of hmi's is called for them).
 * Only what core.c and panel.h use: mem*, str*, snprintf with %s %d %u %x %c %% (flags 0 and -, width, precision as a number or a star). */
#include <stdarg.h>
#include <stddef.h>
#include <stdint.h>

void *memcpy(void *d, const void *s, size_t n) { char *a = d; const char *b = s; while (n--) *a++ = *b++; return d; }
void *memmove(void *d, const void *s, size_t n)
{
    char *a = d; const char *b = s;
    if (a < b) while (n--) *a++ = *b++;
    else { a += n; b += n; while (n--) *--a = *--b; }
    return d;
}
void *memset(void *d, int c, size_t n) { unsigned char *a = d; while (n--) *a++ = (unsigned char)c; return d; }
int memcmp(const void *x, const void *y, size_t n)
{
    const unsigned char *a = x, *b = y;
    for (; n; n--, a++, b++) if (*a != *b) return *a - *b;
    return 0;
}
void *memchr(const void *s, int c, size_t n)
{
    const unsigned char *p = s;
    for (; n; n--, p++) if (*p == (unsigned char)c) return (void *)p;
    return 0;
}
size_t strlen(const char *s) { const char *p = s; while (*p) p++; return (size_t)(p - s); }
size_t strnlen(const char *s, size_t n) { size_t k = 0; while (k < n && s[k]) k++; return k; }   /* skip113.h, mark.c */
char *strchr(const char *s, int c) { for (;; s++) { if (*s == (char)c) return (char *)s; if (!*s) return 0; } }
int strcmp(const char *a, const char *b) { while (*a && *a == *b) a++, b++; return (unsigned char)*a - (unsigned char)*b; }
int strncmp(const char *a, const char *b, size_t n)
{
    for (; n; n--, a++, b++) { if (*a != *b) return (unsigned char)*a - (unsigned char)*b; if (!*a) return 0; }
    return 0;
}
char *strcpy(char *d, const char *s) { char *r = d; while ((*d++ = *s++)) { } return r; }
/* npop.h's text put-back */
#include <wchar.h>
wchar_t *wcsncpy(wchar_t *d, const wchar_t *s, size_t n)
{
    size_t i = 0;
    for (; i < n && s[i]; i++) d[i] = s[i];
    for (; i < n; i++) d[i] = 0;
    return d;
}
size_t strcspn(const char *s, const char *rej)
{
    size_t n = 0;
    for (; s[n]; n++) for (const char *r = rej; *r; r++) if (s[n] == *r) return n;
    return n;
}

struct out { char *b; size_t cap, n; };
static void put(struct out *o, char c) { if (o->n + 1 < o->cap) o->b[o->n] = c; o->n++; }
static void putn(struct out *o, const char *s, int len, int width, int left)
{
    for (int i = len; !left && i < width; i++) put(o, ' ');
    for (int i = 0; i < len; i++) put(o, s[i]);
    for (int i = len; left && i < width; i++) put(o, ' ');
}
int vsnprintf(char *b, size_t cap, const char *f, va_list ap)
{
    struct out o = { b, cap, 0 };
    for (; *f; f++) {
        if (*f != '%') { put(&o, *f); continue; }
        int zero = 0, left = 0, width = 0, prec = -1;
        for (f++; *f == '0' || *f == '-'; f++) { if (*f == '0') zero = 1; else left = 1; }
        if (*f == '*') { width = va_arg(ap, int); f++; } else while (*f >= '0' && *f <= '9') width = width * 10 + *f++ - '0';
        if (*f == '.') { f++; prec = 0; if (*f == '*') { prec = va_arg(ap, int); f++; } else while (*f >= '0' && *f <= '9') prec = prec * 10 + *f++ - '0'; }
        while (*f == 'l' || *f == 'z') f++;
        char t[16];
        int k = 0;
        switch (*f) {
        case 's': { const char *s = va_arg(ap, const char *); if (!s) s = "(null)"; int len = 0; while (s[len] && (prec < 0 || len < prec)) len++; putn(&o, s, len, width, left); break; }
        case 'c': t[0] = (char)va_arg(ap, int); putn(&o, t, 1, width, left); break;
        case 'd': case 'u': case 'x': {
            unsigned v; int neg = 0;
            if (*f == 'd') { int x = va_arg(ap, int); neg = x < 0; v = neg ? 0u - (unsigned)x : (unsigned)x; } else v = va_arg(ap, unsigned);
            unsigned base = *f == 'x' ? 16 : 10;
            do { t[k++] = "0123456789abcdef"[v % base]; v /= base; } while (v);
            if (neg) put(&o, '-'), width--;
            for (int i = k; !left && i < width; i++) put(&o, zero ? '0' : ' ');
            while (k) put(&o, t[--k]);
            break;
        }
        case '%': put(&o, '%'); break;
        default: if (!*f) f--; break;
        }
    }
    if (cap) b[o.n < cap ? o.n : cap - 1] = 0;
    return (int)o.n;
}
int snprintf(char *b, size_t cap, const char *f, ...)
{
    va_list ap;
    va_start(ap, f);
    int n = vsnprintf(b, cap, f, ap);
    va_end(ap);
    return n;
}

/* libgcc's divide-by-zero handler (__aeabi_idiv0) calls raise(SIGFPE); our code never divides by zero: nothing */
int raise(int sig) { (void)sig; return 0; }
