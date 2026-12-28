/* VW's own keyboard (screen 0xf5, the one VW's Bluetooth > Name row opens) for OUR car name.
 * This file keeps VW's keyboard safe:
 *   - one flag (g_ks). Only a tap on the settings page's "Car name" row sets it (kbd_touch, hmi's touch thread, on the
 *     release, before hmi queues that touch to its page thread). Everything else only clears it.
 *   - page thread (VDisplayTask), after VW handled that same touch: link_kbd_tail() opens VW's keyboard exactly as VW's
 *     Name row does (keypad mode 0, +0x8a 1, show 0xf5) and arms the flag; the keyboard's activation then asks for its
 *     start text (link_kbd_fill): armed -> OURS + our name in the field; not armed -> VW's own copy (stock).
 *   - OK / text field with the flag OURS (and the keyboard in the Name-row mode): the text is taken for us and VW's close
 *     (its Back slot) runs instead of VW's save: VW's Bluetooth name is never written by our path. Flag not OURS: VW's
 *     own slot, unchanged (VW's Bluetooth Name and phone search exactly stock).
 *   - cleared on our OK, Back, the keyboard gone from every layer (closed by VW, a hard key, any page change: the link
 *     thread looks every round), an open that did not happen in time; card wcp-vwkbd-off: never set (kbd_enable(0)).
 *     An armed flag never expires while the keyboard is up.
 *   - a second guard (g_ko): a keyboard our row opened stays ours until it is gone, whatever the flag says. Its fill is
 *     ours and its OK never runs VW's save.
 *   - ages are signed: another thread may set a time just after the link round took its own.
 *   - the link thread turns the taken text into the run.sh request (page.c) and puts the settings page back.
 * hmi's threads touch RAM words only here (plus clock reads); the link thread does the files and the event ring. */
#include "link.h"
#include <string.h>

#define LOAD(v) __atomic_load_n(&(v), __ATOMIC_ACQUIRE)
#define STORE(v, x) __atomic_store_n(&(v), (x), __ATOMIC_RELEASE)
enum { KS_OFF, KS_REQ, KS_ARMED, KS_OURS };
enum { REQ_MS = 2000, ARMED_MS = 4000, GONE_TICKS = 2, PRE_MAX = 20, CAP_U16 = 64 };

static int g_ks;                        /* the flag: KS_* */
static uint32_t g_ks_t;                 /* when it was last set */
static int g_kon;                       /* the feature runs (settings page on, keyboard sites in, no wcp-vwkbd-off) */
static int g_kz_live, g_kz_x0, g_kz_y0, g_kz_x1, g_kz_y1, g_kz_scr, g_kz_layer;
static uint32_t g_kz_tag;
static char g_pre[2][PRE_MAX * 4 + 4];  /* the start text (UTF-8, at most 20 characters): written by the link thread
                                         * into the buffer not in use, then g_pre_i flipped (only while the flag is off
                                         * and no keyboard of ours is up) */
static int g_pre_i;
static uint16_t g_cap[CAP_U16];         /* the text taken at our OK (page thread), read by the link thread */
static int g_cap_n, g_cap_have, g_back;
static uint32_t g_kc[KC_N];             /* counters (hmi's threads add, the link thread reports) */
static int g_gone;
static int g_ko;                        /* our row opened the keyboard: open number * 4 + KO_OPENED / KO_SEEN (up on a
                                         * layer); 0 not ours */
static uint32_t g_ko_t;                 /* when it was opened */
static uint32_t g_ko_n;                 /* opens (page thread) */
static int g_ko_gone;
enum { KO_OPENED = 1, KO_SEEN = 2 };

static int32_t age(uint32_t now, uint32_t t) { return (int32_t)(now - t); }   /* < 0: set after now was taken */

static void cnt(int i) { __atomic_add_fetch(&g_kc[i], 1, __ATOMIC_RELAXED); }
uint32_t kbd_count(int i) { return i >= 0 && i < KC_N ? LOAD(g_kc[i]) : 0; }
int kbd_state(void) { return LOAD(g_ks) || LOAD(g_ko); }

/* ---- the link thread's side ---- */
void kbd_enable(int on)
{
    STORE(g_kon, on ? 1 : 0);
    if (!on) { STORE(g_kz_live, 0); STORE(g_ks, KS_OFF); }
}
int kbd_on(void) { return LOAD(g_kon); }
/* (page.c, each publish) the row's tap area on the page's catch-all tag, live or not, and the name for the field */
void kbd_zone(int live, uint32_t tag, int x0, int y0, int x1, int y1, int scr, int layer, const char *name)
{
    if (name && LOAD(g_ks) == KS_OFF && !LOAD(g_ko)) {
        int i = LOAD(g_pre_i), o = !i, n = 0, ch = 0;
        char *d = g_pre[o];
        for (const unsigned char *s = (const unsigned char *)name; *s && n < (int)sizeof g_pre[0] - 5; s++) {
            if ((*s & 0xc0) != 0x80) { if (ch == PRE_MAX) break; ch++; }
            d[n++] = (char)*s;
        }
        while (n > 0 && ((unsigned char)d[n - 1] & 0xc0) == 0x80) {   /* never end inside a character */
            int k = n - 1;
            while (k > 0 && ((unsigned char)d[k] & 0xc0) == 0x80) k--;
            int need = ((unsigned char)d[k] >= 0xf0) ? 4 : ((unsigned char)d[k] >= 0xe0) ? 3 : 2;
            if (n - k == need) break;
            n = k;
        }
        d[n] = 0;
        if (strcmp(d, g_pre[i])) STORE(g_pre_i, o);
    }
    g_kz_tag = tag & 0x7fffffffu; g_kz_x0 = x0; g_kz_y0 = y0; g_kz_x1 = x1; g_kz_y1 = y1; g_kz_scr = scr; g_kz_layer = layer;
    STORE(g_kz_live, live && LOAD(g_kon) ? 1 : 0);
}
static int kb_up(void)
{
    int s = hmi_kbd_scr();
    for (int i = 0; i < hmi_nlayers(); i++) if (hmi_layer(i) == s) return 1;
    return 0;
}
static int utf8_put(char *o, int at, int cap, uint32_t c)
{
    int n = c < 0x80 ? 1 : c < 0x800 ? 2 : 3;
    if (at + n >= cap) return -1;
    if (n == 1) o[at] = (char)c;
    else if (n == 2) { o[at] = (char)(0xc0 | c >> 6); o[at + 1] = (char)(0x80 | (c & 0x3f)); }
    else { o[at] = (char)(0xe0 | c >> 12); o[at + 1] = (char)(0x80 | ((c >> 6) & 0x3f)); o[at + 2] = (char)(0x80 | (c & 0x3f)); }
    return n;
}
/* the taken text as UTF-8 (wcpd cleans it again: carname.rs sanitise): no control or surrogate code units, spaces
 * folded and trimmed, at most 40 bytes on whole characters */
static int cap_utf8(const uint16_t *w, int n, char *o, int cap)
{
    int at = 0, sp = 0;
    if (cap > 41) cap = 41;
    for (int i = 0; i < n; i++) {
        uint32_t c = w[i];
        if (c < 0x20 || c == 0x7f || (c >= 0x80 && c < 0xa0) || (c >= 0xd800 && c < 0xe000) || c == 0xfeff || (c >= 0x200b && c <= 0x200f)) continue;
        if (c == ' ' || c == 0xa0) { sp = at > 0; continue; }
        if (sp) { if (at + 1 >= cap) break; o[at++] = ' '; sp = 0; }
        int k = utf8_put(o, at, cap, c);
        if (k < 0) break;
        at += k;
    }
    o[at] = 0;
    return at;
}
/* each link round: clears a flag the page thread did not take up in time or a keyboard that is gone; returns 1 when
 * a text was taken (UTF-8 in name, may be ""), *back = 1 when the settings page should come back */
int kbd_tick(uint32_t now, char *name, int cap, int *back)
{
    int st = LOAD(g_ks), r = 0;
    *back = 0;
    if ((st == KS_REQ && age(now, LOAD(g_ks_t)) > REQ_MS) || (st == KS_ARMED && age(now, LOAD(g_ks_t)) > ARMED_MS && !kb_up())) {
        if (__atomic_compare_exchange_n(&g_ks, &st, KS_OFF, 0, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE)) { cnt(KC_EXPIRED); *back = st == KS_ARMED; }
    } else if (st == KS_OURS) {
        if (kb_up()) g_gone = 0;
        else if (++g_gone >= GONE_TICKS && __atomic_compare_exchange_n(&g_ks, &st, KS_OFF, 0, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE)) { cnt(KC_GONE); g_gone = 0; }
    } else g_gone = 0;
    int ko = LOAD(g_ko);                /* our keyboard's guard: off once it was up and is gone, or never came up */
    if (ko) {
        if (kb_up()) {
            g_ko_gone = 0;
            if ((ko & 3) == KO_OPENED) __atomic_compare_exchange_n(&g_ko, &ko, (ko & ~3) | KO_SEEN, 0, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE);
        } else if (((ko & 3) == KO_SEEN || age(now, LOAD(g_ko_t)) > REQ_MS) && ++g_ko_gone >= GONE_TICKS) {
            __atomic_compare_exchange_n(&g_ko, &ko, 0, 0, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE);
            g_ko_gone = 0;
        }
    } else g_ko_gone = 0;
    if (LOAD(g_cap_have)) {
        cap_utf8(g_cap, g_cap_n > CAP_U16 ? CAP_U16 : g_cap_n, name, cap);
        STORE(g_cap_have, 0);
        r = 1;
    }
    if (LOAD(g_back) && !kb_up()) { STORE(g_back, 0); *back = 1; }
    return r;
}

/* ---- hmi's touch thread: a tap's release on the page's catch-all tag (core.c link_touch, the tap rule checked) ---- */
int kbd_touch(uint32_t tag, uint32_t x, uint32_t y)
{
    if (!LOAD(g_kon) || !LOAD(g_kz_live) || (tag & 0x7fffffffu) != g_kz_tag) return 0;
    if ((int)x < g_kz_x0 || (int)x >= g_kz_x1 || (int)y < g_kz_y0 || (int)y >= g_kz_y1) return 0;
    int st = KS_OFF;
    STORE(g_ks_t, os_now_ms());
    if (!__atomic_compare_exchange_n(&g_ks, &st, KS_REQ, 0, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE)) return 0;
    cnt(KC_REQ);
    return 1;
}

/* ---- hmi's page thread (stubs.S) ---- */
void link_kbd_tail(void)
{
    int st = KS_REQ;
    if (LOAD(g_ks) != KS_REQ) return;
    uint32_t now = os_now_ms();
    if (age(now, LOAD(g_ks_t)) > REQ_MS || !LOAD(g_kon) || hmi_layer(g_kz_layer) != g_kz_scr) {   /* late, off, or our page gone */
        if (__atomic_compare_exchange_n(&g_ks, &st, KS_OFF, 0, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE)) cnt(KC_REFUSED);
        return;
    }
    if (!__atomic_compare_exchange_n(&g_ks, &st, KS_ARMED, 0, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE)) return;
    STORE(g_ks_t, now);
    STORE(g_ko_t, now);
    g_ko_n = (g_ko_n + 1) & 0xfffffffu;
    STORE(g_ko, (int)(g_ko_n << 2 | KO_OPENED));
    if (hmi_kbd_open()) { STORE(g_ko, 0); STORE(g_ks, KS_OFF); cnt(KC_REFUSED); return; }
    cnt(KC_OPEN);
}
int link_kbd_fill(char *buf)
{
    int st = LOAD(g_ks), ko = LOAD(g_ko) != 0;
    if (st != KS_OURS && (ko || (st == KS_ARMED && age(os_now_ms(), LOAD(g_ks_t)) <= ARMED_MS))) {
        /* our open (armed, or the flag lost but the keyboard ours): the flag OURS, so OK takes the text */
        if (st != KS_OFF || LOAD(g_kon)) {
            if (__atomic_compare_exchange_n(&g_ks, &st, KS_OURS, 0, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE)) STORE(g_ks_t, os_now_ms());
            else if (!ko) { cnt(KC_FILL_VW); return -1; }
        }
    } else if (st != KS_OURS) { cnt(KC_FILL_VW); return -1; }   /* VW's own open: VW's text */
    /* OURS: our activation (or its own re-activation while it stays on screen): our name */
    const char *s = g_pre[LOAD(g_pre_i)];
    int n = 0;
    while (s[n] && n < 128) { buf[n] = s[n]; n++; }
    buf[n] = 0;
    cnt(KC_FILL_OURS);
    return n;
}
int link_kbd_take(void *page)
{
    int st = KS_OURS, ko = LOAD(g_ko) != 0;
    STORE(g_ko, 0);
    int ours = LOAD(g_ks) == KS_OURS && hmi_kbd_page_ok(page)
               && __atomic_compare_exchange_n(&g_ks, &st, KS_OFF, 0, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE);
    if (!ours) {
        if (!ko) { cnt(KC_TAKE_VW); return 0; }   /* VW's own keyboard: VW's slot */
        /* our keyboard with the flag lost: never VW's save but VW's close; the text only from the Name-row page */
        STORE(g_ks, KS_OFF);
        if (!LOAD(g_kon) || !hmi_kbd_page_ok(page)) { STORE(g_back, 1); cnt(KC_REFUSED); return 1; }
    }
    if (!LOAD(g_cap_have)) {
        int n = hmi_kbd_text(page, g_cap, CAP_U16);
        if (n >= 0) { g_cap_n = n; STORE(g_cap_have, 1); } else cnt(KC_TEXT_BAD);
    }
    STORE(g_back, 1);
    cnt(KC_TAKE);
    return 1;                           /* VW's close (Back slot) runs instead of VW's save */
}
void link_kbd_back(void)
{
    int st = KS_OURS, ko = LOAD(g_ko);
    STORE(g_ko, 0);
    if (__atomic_compare_exchange_n(&g_ks, &st, KS_OFF, 0, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE)) { STORE(g_back, 1); cnt(KC_BACK); }
    else if (ko) { STORE(g_ks, KS_OFF); STORE(g_back, 1); }   /* our keyboard before its fill */
}
