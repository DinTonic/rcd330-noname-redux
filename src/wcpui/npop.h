/* npop.h native pop-ups for the add-on (full.c). Nothing here has run on the car.
 *
 * Three of hmi's own pop-up screens (its pop-up layer) are shown by us at engine level, without a page object: the
 * stock frame, red line, text lines, buttons with the stock text glow on press and the stock click, the stock
 * spinner. hmi draws, layers and hit-tests them; we lay them out, fill the texts and get the presses from the touch
 * signal (QMetaObject::activate, as our bar buttons). Every number about hmi comes from hmi_gen.h (the hand file).
 *
 * Templates (one stock pop-up screen each; the hand file guards every node we use):
 *   NP_CONFIRM  2 buttons, 6 centred lines          Forget?, "not now" with two buttons
 *   NP_THREE    3 buttons, 6 centred lines          the Wireless pop-up
 *   NP_PROGRESS spinner + 1 button, 6 left lines    Add phone, "not now" with one button
 *   NP_LOAD     the stock "media loading" pop-up: no button, no modal part (taps go through to the page),
 *               one text line, the stock spinner. Ours: the spinner alone under App-Connect's centre text while a
 *               phone connects (frame and text parked), and/or the one-line Bluetooth-busy banner at the top
 *               (frame and text, spinner parked). Hit-tested by nobody: no button ring.
 *
 * Rules (from emulator runs):
 *   - shown only when the pop-up layer is empty, on App-Connect (layer 1), under hmi's graphics lock; else it waits;
 *   - one screen per layer: a stock pop-up that takes the layer replaces ours: we let it (YIELD) and show ours again
 *     once the layer is empty, if still wanted;
 *   - ours goes when App-Connect leaves layer 1 (hmi's page manager does not know ours);
 *   - laid out on every show; the shared glow parts parked at x = -2000 on release (as hmi's own release);
 *   - everything we change in a template (texts, positions, scales, branches, the spinner's picture) is read before
 *     the first change and put back when ours goes, so the radio's own use of the same screen is as before.
 * Needs from full.c: U32, U8, LOAD, STORE, HMI_MUTEX, HMI_LAYERS, HMI_TEXT_IDS, HMI_TEXT_BUF, SET_LIT, SET_ID,
 * SET_BRANCH, LW, wake(), native_click().
 * Threads: np_want / np_tick / np_take / np_off: the worker. np_note: hmi's thread, inside activate (never waits).
 */
#ifndef NPOP_H
#define NPOP_H

#if !defined(HMI_NP_CONFIRM) || !defined(HMI_NP_GETXY) || !defined(HMI_NP_SCALE_REC) || !defined(HMI_NP_BR_INIT)
#error "the hand file has no native pop-up part (NP_...): WCPFULL's add-on cannot be built"
#endif
#if !defined(HMI_NP_LOAD) || !defined(HMI_NP_LOAD_TXT)
#error "the hand file has no loading pop-up part (NP_LOAD, NP_LOAD_TXT): WCPFULL's add-on cannot be built"
#endif

struct np_btn { uint32_t outer, vis, touch, rgrp, cimg[2], cw, tw, glowbr, glow[3], lab, font; int32_t lx, ly, lw, lh; };
struct np_tmpl {
    uint32_t scr, layer, nbtn, ntext, spin, frame_grp, frame[9], frame_wh[18], line_grp, nline, line[3], line_wh[6];
    int32_t line_xy[6];
    uint32_t text[6], spin_img[12];
    int32_t spin_xy[2];
    struct np_btn b[3];
};
_Static_assert(sizeof(struct np_btn) == 18 * 4, "np_btn = the hand file's 18 words");
_Static_assert(sizeof(struct np_tmpl) == (70 + 3 * 18) * 4, "np_tmpl = the hand file's tuple");
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wmissing-braces"
static const struct np_tmpl NPT[4] = { HMI_NP_CONFIRM, HMI_NP_THREE, HMI_NP_PROGRESS, HMI_NP_LOAD };    /* flat tuples */
#pragma GCC diagnostic pop
enum { NP_CONFIRM, NP_THREE, NP_PROGRESS, NP_LOAD, NP_NKIND };
/* NP_LOAD's places (from an emulator design run): the spinner where the drawn one was (centre 400,268,
 * under App-Connect's third line), the banner's frame along the top inside the screen's clip, its text in it
 * (694 px wide: about 48 characters) */
enum { NP_LD_SPIN_X = 373, NP_LD_SPIN_Y = 241, NP_LD_BAN_X = 24, NP_LD_BAN_Y = 48, NP_LD_BAN_W = 752, NP_LD_BAN_H = 72,
       NP_LD_TXT_X = 46, NP_LD_TXT_Y = 52, NP_LD_SPIN_MS = 125 /* the drawn spinner's pace: no more frames than the drawn one */,
       NP_STRIKES = 3 /* shows hmi never took in (while it drew): that kind is drawn for the rest of this start */ };

typedef int (*np_show_fn)(int scr, int arg);
typedef int (*np_xy_fn)(uint32_t tag, int x, int y);
typedef int (*np_x_fn)(uint32_t tag, int x);
typedef int (*np_scale_fn)(uint32_t tag, float sx, float sy);
typedef int (*np_state_fn)(uint32_t tag, int idx);
typedef int (*np_getxy_fn)(uint32_t tag, int16_t *x, int16_t *y);
typedef uint32_t *(*np_scale_rec_fn)(uint32_t tag);
/* hmi's glow fitter (UTF-8 form): text, its layout, (unused: hmi passes the text's tag), glow style row (hmi's own
 * buttons: the label's font), left/centre/right glow parts, the label box x/y relative to the button group */
typedef void (*np_glow_fn)(const char *utf8, unsigned layout, uint32_t unused, unsigned style, uint32_t gl, uint32_t gc,
                           uint32_t gr, int x, int y);
#define NP_SHOW(s) ((np_show_fn)(uintptr_t)HMI_NP_SHOW)((int)(s), 0)
#define NP_HIDE(s) ((np_show_fn)(uintptr_t)HMI_NP_HIDE)((int)(s), 0)
#define NP_XY(t, x, y) ((np_xy_fn)(uintptr_t)HMI_NP_SET_XY)((t), (x), (y))
#define NP_X(t, x) ((np_x_fn)(uintptr_t)HMI_NP_SET_X)((t), (x))
#define NP_SCALE(t, sx, sy) ((np_scale_fn)(uintptr_t)HMI_NP_SCALE)((t), (sx), (sy))
#define NP_STATE(t, i) ((np_state_fn)(uintptr_t)HMI_NP_STATE)((t), (i))
#define NP_GLOW8(s, l, f, a, b, c, x, y) ((np_glow_fn)(uintptr_t)HMI_NP_GLOW8)((s), (l), 0, (f) & 0xffffu, (a), (b), (c), (x), (y))
#define NP_TEXT_BUF(l) (HMI_TEXT_BUF + U32(HMI_NP_TL + (uint32_t)(l) * HMI_NP_TL_STRIDE) * 4)
enum { NP_PARK_X = -2000, NP_LINE_H = 40, NP_SPIN_MS = 83, NP_BTN_CH = 40, NP_LINE_CH = 128 };

/* what the panel wants shown (the worker fills one; np_want copies it) */
struct np_req {
    int kind;                       /* NP_*; -1 nothing */
    int nlines;                     /* 1..6 */
    char line[6][NP_LINE_CH];       /* UTF-8 */
    char btn[3][NP_BTN_CH];         /* UTF-8; the template's button count */
    int spin;                       /* NP_PROGRESS: 1 turning; NP_LOAD: 1 the spinner (line[0] "" = no banner) */
    int who;                        /* the caller's name for what this shows (a press counts only for it) */
    int inert[3];                   /* 1: a busy button ("Turning off…"): no glow, no click, no press */
    int top;                        /* > 0: the frame's top at this y (over our Phones list: under
                                     * its title bar), instead of the middle; 0 = the middle */
};

/* what a template looked like before our first change: put back when ours goes */
#ifdef NP_MOVE_DOWN
enum { NP_MAXXY = 40, NP_MAXSC = 20, NP_MAXBR = 6 };    /* + the six text lines' places */
#else
enum { NP_MAXXY = 32, NP_MAXSC = 20, NP_MAXBR = 6 };
#endif
struct np_keep {
    int have;
    unsigned nxy, nsc, nbr;
#ifdef NP_MOVE_DOWN
    unsigned txt0, ntxt;            /* the text lines' places: xy[txt0 .. txt0 + ntxt - 1] */
#endif
    uint32_t xy_tag[NP_MAXXY], sc_tag[NP_MAXSC], br_tag[NP_MAXBR];
    int16_t xy[NP_MAXXY][2];
    uint32_t sc[NP_MAXSC][2];
    uint16_t br[NP_MAXBR];
};

enum { NPS_OFF, NPS_WANT, NPS_OPEN, NPS_YIELD };
static struct {
    int st, kind, shown_kind, dirty;
    struct np_req req, laid;
    unsigned spin_i;
    uint64_t spin_at;
    uint32_t saved_n, saved_layout[9];      /* texts we wrote: what was there, put back when ours goes */
    int32_t saved_id[9];
    wchar_t saved_txt[9][LW], mine[9][LW];  /* mine: what we wrote there last (as hmi keeps it) */
    uint32_t mine_n[9];                     /* how far mine is read and compared (our text's length cap + 1) */
    uint32_t gen, nb, tags[3];              /* for hmi's thread: nb = 0 while changing */
    int inert[3];                           /* for hmi's thread: np_req.inert as laid out */
    char glow_txt[3][NP_BTN_CH];
    struct { uint32_t gen; int btn; } ring[16];
    unsigned head, tail;
    unsigned shows, yields, lost, gone, presses, keeps, backs, why, downs;
    unsigned ishows, iyields, igone, idowns;    /* the same, counted only for who >= NP_WHO_ITEM */
    unsigned strikes[NP_NKIND], broken;         /* shows never taken in; bit per kind given up for this start */
    uint64_t shown_at;
    unsigned shown_fr;                          /* hmi's frame count at the show */
    int taken;                                  /* the layer was seen holding ours since the show */
    struct np_keep keep[NP_NKIND];
} NPS = { .kind = -1, .shown_kind = -1 };
enum { NP_WHO_ITEM = 16 };      /* who >= this: one of the add-on's own pop-ups (not a view the user opened) */
#define NP_ITEM(w) ((w) >= NP_WHO_ITEM)
static int g_np_scr = -1;                   /* render thread reads: the screen of ours now up (-1 none) */
static wchar_t np_pad[256];

static void np_wide(const char *s, wchar_t *w, size_t cap)
{
    size_t n = 0;
    const unsigned char *p = (const unsigned char *)s;
    while (*p && n + 1 < cap) {
        unsigned c = *p++, more = 0;
        if (c >= 0xf0) { c &= 7; more = 3; } else if (c >= 0xe0) { c &= 15; more = 2; } else if (c >= 0xc0) { c &= 31; more = 1; }
        else if (c >= 0x80) c = '?';
        while (more && (*p & 0xc0) == 0x80) { c = c << 6 | (*p++ & 63); more--; }
        w[n++] = (wchar_t)c;
    }
    w[n] = 0;
}

/* does text slot l still hold w, what hmi kept of ours (read back right after our write, so a text hmi cut to
 * the slot's length compares equal)? Literal texts of a stock page have id -1 too, so the id alone cannot tell ours
 * from a page's own. Reads as far as the saved copy does (LW - 1). */
static void np_buf_read(uint32_t l, wchar_t *to, uint32_t n)
{
    const volatile wchar_t *b = (const volatile wchar_t *)(uintptr_t)NP_TEXT_BUF(l);
    uint32_t k = 0;
    for (; k < n && k < LW - 1; k++) { to[k] = b[k]; if (!to[k]) break; }
    if (k < LW) to[k < LW - 1 ? k : LW - 1] = 0;
}
static int np_buf_same(uint32_t l, const wchar_t *w, uint32_t n)
{
    const volatile wchar_t *b = (const volatile wchar_t *)(uintptr_t)NP_TEXT_BUF(l);
    for (uint32_t i = 0; i < n && i < LW - 1; i++) { if (b[i] != w[i]) return 0; if (!w[i]) return 1; }
    return 1;
}
static void np_lit(uint32_t layout, const char *utf8, uint32_t max)     /* under the lock */
{
    uint32_t i;
    for (i = 0; i < NPS.saved_n; i++) if (NPS.saved_layout[i] == layout) break;
    if (i == NPS.saved_n && NPS.saved_n < 9) {
        const volatile wchar_t *b = (const volatile wchar_t *)(uintptr_t)NP_TEXT_BUF(layout);
        NPS.saved_layout[i] = layout;
        NPS.saved_id[i] = ((volatile int32_t *)(uintptr_t)HMI_TEXT_IDS)[layout];
        for (uint32_t k = 0; k < LW - 1; k++) NPS.saved_txt[i][k] = b[k];
        NPS.saved_txt[i][LW - 1] = 0;
        NPS.saved_n++;
    }
    memset(np_pad, 0, sizeof np_pad);
    np_wide(utf8, np_pad, max < 255 ? max + 1 : 255);
    SET_LIT(layout, np_pad);
    if (i < NPS.saved_n) { NPS.mine_n[i] = max + 1; np_buf_read(layout, NPS.mine[i], NPS.mine_n[i]); }    /* as hmi keeps it */
}

static void np_texts_back(void)     /* under the lock; only slots no page wrote since */
{
    for (uint32_t i = 0; i < NPS.saved_n; i++) {
        uint32_t l = NPS.saved_layout[i];
        if (((volatile int32_t *)(uintptr_t)HMI_TEXT_IDS)[l] != -1 || !np_buf_same(l, NPS.mine[i], NPS.mine_n[i])) continue;   /* a page's own */
        if (NPS.saved_id[i] != -1) SET_ID(l, NPS.saved_id[i]);
        else { memset(np_pad, 0, sizeof np_pad); wcsncpy(np_pad, NPS.saved_txt[i], LW - 1); SET_LIT(l, np_pad); }
    }
    NPS.saved_n = 0;
}

/* ---- the template as it was: read once before our first change, put back when ours goes ---- */
static int np_dyn_img(uint32_t tag)     /* a moved/scaled picture or group record (what hmi's scale core accepts) */
{
    uint32_t k = tag & 0xf00000u;
    return (tag & 0x40000000u) && (k == 0x100000u || k == 0x300000u || k == 0x400000u);
}
static void np_keep_xy(struct np_keep *k, uint32_t tag)
{
    if (!tag || k->nxy >= NP_MAXXY) return;
    int16_t x = INT16_MIN, y = INT16_MIN;     /* its return value is not relied on: a place it did not give is not kept */
    ((np_getxy_fn)(uintptr_t)HMI_NP_GETXY)(tag, &x, &y);
    if (x == INT16_MIN || y == INT16_MIN) return;
    k->xy_tag[k->nxy] = tag; k->xy[k->nxy][0] = x; k->xy[k->nxy][1] = y; k->nxy++;
}
static void np_keep_sc(struct np_keep *k, uint32_t tag)
{
    if (!tag || k->nsc >= NP_MAXSC || !np_dyn_img(tag)) return;
    const volatile uint32_t *r = ((np_scale_rec_fn)(uintptr_t)HMI_NP_SCALE_REC)(tag);
    if (!r) return;
    k->sc_tag[k->nsc] = tag; k->sc[k->nsc][0] = r[0]; k->sc[k->nsc][1] = r[4]; k->nsc++;
}
static void np_keep_br(struct np_keep *k, uint32_t tag)
{
    if (!tag || k->nbr >= NP_MAXBR) return;
    uint32_t e = tag & 0xfffffu;
    k->br_tag[k->nbr] = tag; k->br[k->nbr] = *(const volatile uint16_t *)(uintptr_t)(HMI_NP_BR_INIT + e * 2); k->nbr++;
}
static void np_keep_read(const struct np_tmpl *t, struct np_keep *k)     /* under the lock, before our first change */
{
    if (k->have) return;
    memset(k, 0, sizeof *k);
    for (int i = 0; i < 9; i++) { np_keep_xy(k, t->frame[i]); np_keep_sc(k, t->frame[i]); }
    np_keep_xy(k, t->line_grp);
    if (t->nline == 1) { np_keep_xy(k, t->line[0]); np_keep_sc(k, t->line[0]); }
    for (uint32_t b = 0; b < t->nbtn; b++) {
        np_keep_xy(k, t->b[b].outer); np_keep_xy(k, t->b[b].rgrp);
        np_keep_sc(k, t->b[b].cimg[0]); np_keep_sc(k, t->b[b].cimg[1]);
        np_keep_br(k, t->b[b].vis); np_keep_br(k, t->b[b].glowbr);
    }
    for (int i = 0; i < 12 && t->spin_img[i]; i++) np_keep_xy(k, t->spin_img[i]);
    if (t == &NPT[NP_LOAD]) np_keep_xy(k, HMI_NP_LOAD_TXT);     /* its text's place (the radio's own sets none) */
#ifdef NP_MOVE_DOWN
    k->txt0 = k->nxy;               /* the text lines' places (NP_TXT_TAG: the link's os_hmi.c) */
    if (t != &NPT[NP_LOAD]) for (uint32_t i = 0; i < t->ntext && i < 6; i++) np_keep_xy(k, NP_TXT_TAG(t->text[i]));
    k->ntxt = k->nxy - k->txt0;
#endif
    k->have = 1;
    NPS.keeps++;
}
/* under the lock, ours not shown. page = the radio's own page has just taken the same screen: its branches and
 * spinner are its own now (only places and sizes, which no page sets, go back) */
static void np_keep_back(const struct np_tmpl *t, const struct np_keep *k, int page)
{
    if (!k->have) return;
    for (unsigned i = 0; i < k->nxy; i++) NP_XY(k->xy_tag[i], k->xy[i][0], k->xy[i][1]);
    for (unsigned i = 0; i < k->nsc; i++) {
        union { uint32_t u; float f; } sx = { k->sc[i][0] }, sy = { k->sc[i][1] };
        NP_SCALE(k->sc_tag[i], sx.f, sy.f);
    }
    if (!page) {
        for (unsigned i = 0; i < k->nbr; i++) SET_BRANCH(k->br_tag[i], k->br[i]);
        if (t->spin) NP_STATE(t->spin, 0);
    }
    NPS.backs++;
}

#ifdef NP_UNDO_LATER
/* (the native link only: os_hmi.c defines NP_UNDO_LATER; the add-on's build does not) the put back a down leaves
 * for later. hmi takes a hide in at its next frame and draws our screen until then with whatever its pieces hold: the
 * template put back in the same hold drew one or two frames of it while ours went (seen on a real radio, every Close: the
 * frame shrunk to a small box at the top left, the lines gone before the last one). np_down only hides; np_undo puts
 * back once the pop-up layer no longer holds our screen and NP_UNDO_MS passed (another screen on the layer: at once;
 * the radio's own page on the same screen: as a page, its branches and spinner its own), a hide never taken in within
 * NP_UNDO_MAX_MS: hidden again and put back at once. At once before any show (one template's saved
 * texts at a time; the layer is empty then) and in np_off. */
enum { NP_UNDO_MS = 150, NP_UNDO_MAX_MS = 1000 };
static struct { int kind, gone; uint64_t at, now; } NPU = { -1, 0, 0, 0 };
static void np_undo_now(int page)       /* under the lock */
{
    if (NPU.kind < 0) return;
    const struct np_tmpl *t = &NPT[NPU.kind];
    np_texts_back();                    /* slots a page wrote since are left alone */
    if (t->nbtn) for (int g = 0; g < 3; g++) NP_X(t->b[0].glow[g], NP_PARK_X);
    np_keep_back(t, &NPS.keep[NPU.kind], page);
    NPU.kind = -1;
}
#endif

/* the 9-part frame at x,y, w x h (or parked off the screen) */
static void np_frame(const struct np_tmpl *t, int X, int Y, int W, int H, int park)
{
    const uint32_t *wh = t->frame_wh;
    int rows[3][2] = { { Y, (int)wh[1] }, { Y + (int)wh[1], H - (int)wh[1] - (int)wh[13] }, { Y + H - (int)wh[13], (int)wh[13] } };
    for (int row = 0; row < 3; row++) {
        int lw = (int)wh[6 * row], rw = (int)wh[6 * row + 4];
        int cols[3][2] = { { X, lw }, { X + lw, W - lw - rw }, { X + W - rw, rw } };
        for (int c = 0; c < 3; c++) {
            int i = 3 * row + c;
            if (!t->frame[i]) continue;
            NP_XY(t->frame[i], park ? NP_PARK_X : cols[c][0], rows[row][0]);
            if (!park) NP_SCALE(t->frame[i], (float)cols[c][1] / (float)wh[2 * i], (float)rows[row][1] / (float)wh[2 * i + 1]);
        }
    }
}

/* NP_LOAD: the banner (line[0] not empty: frame + one text line at the top) and/or the spinner (spin) */
static void np_layout_load(const struct np_tmpl *t, const struct np_req *r)     /* under the lock */
{
    int ban = r->line[0][0] != 0;
    np_frame(t, NP_LD_BAN_X, NP_LD_BAN_Y, NP_LD_BAN_W, NP_LD_BAN_H, !ban);
    np_lit(t->text[0], ban ? r->line[0] : "", NP_LINE_CH - 1);     /* written in both: "ours" = this slot as we wrote it */
    NP_XY(HMI_NP_LOAD_TXT, ban ? NP_LD_TXT_X : NP_PARK_X, NP_LD_TXT_Y);
    for (int i = 0; i < 12 && t->spin_img[i]; i++)
        NP_XY(t->spin_img[i], r->spin ? NP_LD_SPIN_X : NP_PARK_X, NP_LD_SPIN_Y);
}

#ifdef NP_MOVE_DOWN
/* (the native link only: os_hmi.c defines NP_MOVE_DOWN and NP_TXT_TAG; the add-on's build does not) ours in the
 * middle between the status bar and the bottom bar. The templates' lines start at the top of the screen (the radio's
 * own pop-ups too): the frame's top above the screen edge, line 1 under the clock (seen on a real radio). Everything ours
 * goes down by the same amount: the frame, the six lines, the red line, the buttons (their touch areas follow) and the
 * spinner; every place is kept and put back as before. Only when the kept line places are the template's (one column,
 * NP_LINE_H apart: the tags are right); otherwise nothing moves (the template's own look). The box = the frame without
 * its shadow (NP_SHADOW below the visible edge): 120 + 40 * (lines - 1) px, 320 for six lines, room 356. */
enum { NP_BAR_TOP = 40, NP_BAR_BOT = 396, NP_SHADOW = 68 };
/* VW's 0xcf template (NP_PROGRESS): six left-aligned lines at x 152, 561 wide, beside the spinner
 * column. With the spinner parked the lines go left to the same margin as on the right (800 - 152 - 561 = 87). */
enum { NP_PROG_TXT_W = 561, NP_PROG_LEFT = 800 - 152 - NP_PROG_TXT_W };
static int np_txt_ok(const struct np_tmpl *t, const struct np_keep *k)
{
    if (t == &NPT[NP_LOAD] || !k->have || t->ntext < 1 || k->ntxt != t->ntext || k->ntxt > 6) return 0;
    for (unsigned i = 0; i < k->ntxt; i++) {
        unsigned j = k->txt0 + i;
        if (k->xy_tag[j] != NP_TXT_TAG(t->text[i]) || k->xy[j][0] != k->xy[k->txt0][0]
            || k->xy[j][1] != k->xy[k->txt0][1] + NP_LINE_H * (int)i) return 0;
    }
    return 1;
}
static unsigned np_moved, np_unmoved;       /* shows laid out lower / left where the template has them */
#endif

/* the stock layout (emulator run 1): 9-part frame 800 x (188 + off), red line and buttons down by
 * off = 40 * (lines - 1), each button's middle part stretched to width - 20, its right part at width - 48 */
static void np_layout(const struct np_tmpl *t, const struct np_req *r)     /* under the lock */
{
    if (t == &NPT[NP_LOAD]) { np_layout_load(t, r); return; }
    int n = r->nlines < 1 ? 1 : r->nlines > (int)t->ntext ? (int)t->ntext : r->nlines;
    int off = NP_LINE_H * (n - 1), W = 800, H = 188 + off;
#ifdef NP_MOVE_DOWN
    const struct np_keep *kk = &NPS.keep[t - NPT];
    int D = 0;
    if (np_txt_ok(t, kk)) {
        D = r->top > 0 && r->top + H - NP_SHADOW <= NP_BAR_BOT ? r->top     /* under the list's title bar */
            : NP_BAR_TOP + (NP_BAR_BOT - NP_BAR_TOP - (H - NP_SHADOW)) / 2;
        if (D < 0) D = 0;
        int x0 = kk->xy[kk->txt0][0];
        int dx = t == &NPT[NP_PROGRESS] && !r->spin && x0 > NP_PROG_LEFT ? NP_PROG_LEFT - x0 : 0;   /* no gap */
        for (unsigned i = 0; i < kk->ntxt; i++)
            NP_XY(kk->xy_tag[kk->txt0 + i], kk->xy[kk->txt0 + i][0] + dx, kk->xy[kk->txt0 + i][1] + D);
        np_moved++;
    } else np_unmoved++;
#else
    enum { D = 0 };
#endif
    const uint32_t *wh = t->frame_wh;
    int rows[3][2] = { { 0, (int)wh[1] }, { (int)wh[1], H - (int)wh[1] - (int)wh[13] }, { H - (int)wh[13], (int)wh[13] } };
    for (int row = 0; row < 3; row++) {
        int lw = (int)wh[6 * row], rw = (int)wh[6 * row + 4];
        int cols[3][2] = { { 0, lw }, { lw, W - lw - rw }, { W - rw, rw } };
        for (int c = 0; c < 3; c++) {
            int i = 3 * row + c;
            NP_XY(t->frame[i], cols[c][0], rows[row][0] + D);
            NP_SCALE(t->frame[i], (float)cols[c][1] / (float)wh[2 * i], (float)rows[row][1] / (float)wh[2 * i + 1]);
        }
    }
    NP_XY(t->line_grp, 0, off + D);
    if (t->nline == 1) {
        NP_XY(t->line[0], t->line_xy[0], t->line_xy[1]);
        NP_SCALE(t->line[0], 643.0f / (float)t->line_wh[0], 1.0f);
    }
    for (int i = 0; i < 6 && i < (int)t->ntext; i++) np_lit(t->text[i], i < n ? r->line[i] : "", NP_LINE_CH - 1);
    for (uint32_t k = 0; k < t->nbtn; k++) {
        const struct np_btn *b = &t->b[k];
        SET_BRANCH(b->vis, 1);
        SET_BRANCH(b->glowbr, 1);       /* the glow's own branch (some templates start without it) */
        NP_XY(b->outer, 0, off + D);
        NP_XY(b->rgrp, (int)b->tw - 48, 0);
        for (int s = 0; s < 2; s++) NP_SCALE(b->cimg[s], (float)(b->tw - 20) / (float)b->cw, 1.0f);
        np_lit(b->lab, r->btn[k], NP_BTN_CH - 1);
        for (int g = 0; g < 3; g++) NP_X(b->glow[g], NP_PARK_X);
    }
    for (int i = 0; i < 12 && t->spin_img[i]; i++)      /* the spinner: in place, or parked off the screen */
        NP_XY(t->spin_img[i], r->spin ? t->spin_xy[0] : NP_PARK_X, t->spin_xy[1] + D);
}

static int np_ours_still(const struct np_tmpl *t)  /* the pop-up layer holds our screen and no page wrote our first label */
{
    const volatile uint8_t *l = (const volatile uint8_t *)(uintptr_t)HMI_LAYERS;
    uint32_t lab = t->nbtn ? t->b[0].lab : t->text[0];     /* NP_LOAD: its one text slot */
    if (l[t->layer] != t->scr || ((volatile int32_t *)(uintptr_t)HMI_TEXT_IDS)[lab] != -1) return 0;
    for (uint32_t i = 0; i < NPS.saved_n; i++)      /* and it still says what we wrote (a page may write literals) */
        if (NPS.saved_layout[i] == lab) return np_buf_same(lab, NPS.mine[i], NPS.mine_n[i]);
    return 1;
}

static void np_publish(const struct np_tmpl *t, const struct np_req *r, int newgen)
{
    STORE(NPS.nb, 0);
    if (newgen) __atomic_add_fetch(&NPS.gen, 1, __ATOMIC_SEQ_CST);    /* a press on what was there before is dropped */
    for (uint32_t k = 0; k < 3; k++) {
        NPS.tags[k] = k < t->nbtn ? t->b[k].touch : 0;
        NPS.inert[k] = r->inert[k];
        memcpy(NPS.glow_txt[k], r->btn[k], NP_BTN_CH);
        NPS.glow_txt[k][NP_BTN_CH - 1] = 0;
    }
    STORE(NPS.nb, t->nbtn);
}

static void np_down(int kind)       /* under the lock: ours off the screen, the template as it was */
{
    const struct np_tmpl *t = &NPT[kind];
    STORE(NPS.nb, 0);
    STORE(g_np_scr, -1);
    int ours = np_ours_still(t);
    /* ours, or a show of ours hmi has not taken in yet (the layer still empty) */
    if (ours || ((const volatile uint8_t *)(uintptr_t)HMI_LAYERS)[t->layer] == 0xff) {
        NP_HIDE(t->scr);
#ifdef NP_UNDO_LATER
        NPU.kind = kind; NPU.gone = 0; NPU.at = NPU.now;   /* put back by np_undo once hmi no longer draws ours */
        return;
#endif
    }
    np_texts_back();                    /* slots a page wrote since are left alone */
    if (t->nbtn) for (int g = 0; g < 3; g++) NP_X(t->b[0].glow[g], NP_PARK_X);
    np_keep_back(t, &NPS.keep[kind], !ours && ((const volatile uint8_t *)(uintptr_t)HMI_LAYERS)[t->layer] == t->scr);
}

#ifdef NP_UNDO_LATER
static void np_undo(uint64_t now)       /* under the lock, each np_tick: a down's put back once ours is not drawn */
{
    if (NPU.kind < 0) return;
    const struct np_tmpl *t = &NPT[NPU.kind];
    uint8_t s = ((const volatile uint8_t *)(uintptr_t)HMI_LAYERS)[t->layer];
    if (s != t->scr) NPU.gone = 1;                  /* our hide was taken in: the screen back on the layer is a new show */
    if (s == t->scr && !NPU.gone && np_ours_still(t)) {    /* our hide not taken in yet */
        if (now - NPU.at < NP_UNDO_MAX_MS) return;
        /* the cap hides only what is still ours in EVERY saved text slot: a slot a page wrote
         * means VW re-used the screen for its own pop-up before our hide landed: the page path, no hide */
        for (uint32_t i = 0; i < NPS.saved_n; i++) {
            uint32_t l = NPS.saved_layout[i];
            if (((volatile int32_t *)(uintptr_t)HMI_TEXT_IDS)[l] != -1 || !np_buf_same(l, NPS.mine[i], NPS.mine_n[i])) {
                np_undo_now(1);
                return;
            }
        }
        NP_HIDE(t->scr);
        np_undo_now(0);
        return;
    }
    if (s == 0xff && now - NPU.at < NP_UNDO_MS) return;
    /* gone, another screen, or the radio's own on ours (a page: its own); once our hide landed, our
     * screen back on the layer is always VW's show (every show of ours puts back first): the page path */
    np_undo_now(s == t->scr && (NPU.gone || !np_ours_still(t)));
}
#endif

/* the show; WCPUI_TEST_NOSHOW (test builds only, never packaged): /tmp/wcpui-test-noshow makes it a no-op
 * (a screen hmi never takes in, for the fallback test) and asks hmi for frames meanwhile (the car's hmi draws all
 * the time; the emulator's only on a change) */
static void np_show(uint32_t scr)
{
#ifdef WCPUI_TEST_NOSHOW
    if (!access("/tmp/wcpui-test-noshow", F_OK)) return;
#endif
    NP_SHOW(scr);
}

/* worker: what the panel wants (0 or kind -1: nothing). Cheap when unchanged. */
static void np_want(const struct np_req *r)
{
    int kind = r && r->kind >= 0 && r->kind < NP_NKIND && !(NPS.broken & 1u << r->kind) ? r->kind : -1;
    if (kind < 0) { NPS.kind = -1; return; }
    if (NPS.kind != kind || memcmp(&NPS.req, r, sizeof *r)) { NPS.req = *r; NPS.kind = kind; NPS.dirty = 1; }
    if (NPS.st == NPS_OFF) NPS.st = NPS_WANT;
}

/* worker, each loop (and when its answer in ms is due): l1_ok = App-Connect on layer 1 and ours allowed.
 * Returns ms until it wants to run again, or -1. Takes hmi's graphics lock itself (it nests). */
static int np_tick(int l1_ok, uint64_t now)
{
#ifdef NP_UNDO_LATER
    if (NPS.st == NPS_OFF && NPU.kind < 0) return -1;
#else
    if (NPS.st == NPS_OFF) return -1;
#endif
    pthread_mutex_t *gfx = (pthread_mutex_t *)(uintptr_t)HMI_MUTEX;
    const volatile uint8_t *l = (const volatile uint8_t *)(uintptr_t)HMI_LAYERS;
    if (pthread_mutex_lock(gfx)) return 100;
#ifdef NP_UNDO_LATER
    NPU.now = now;
    np_undo(now);
#endif
    int wait = -1;
    if (NPS.st == NPS_OPEN) {
        const struct np_tmpl *t = &NPT[NPS.shown_kind];
        int item = NP_ITEM(NPS.laid.who);
        if (l[t->layer] == t->scr && !NPS.taken) { NPS.taken = 1; NPS.strikes[NPS.shown_kind] = 0; }
        if (l[t->layer] == 0xff && now - NPS.shown_at < 1000) {
            wait = 50;                              /* hmi has not taken our show in yet */
#ifdef WCPUI_TEST_NOSHOW
            if (!access("/tmp/wcpui-test-noshow", F_OK)) STORE(g_want_frame, 1);
#endif
        }
        else if (!np_ours_still(t)) {               /* a stock pop-up took the layer (or a page our screen) */
            /* the layer still empty a second after our show while hmi drew: hmi never took it in (one stock
             * pop-up screen behaved so in the design run). NP_STRIKES of those in a row: this kind is given up for this
             * start (the caller shows its drawn version: np_gave_up) */
            if (!NPS.taken && l[t->layer] == 0xff && LOAD(g_frames) - NPS.shown_fr >= 3) {
                if (++NPS.strikes[NPS.shown_kind] >= NP_STRIKES) NPS.broken |= 1u << NPS.shown_kind;
            }
            STORE(NPS.nb, 0); STORE(g_np_scr, -1); NPS.yields++; if (item) NPS.iyields++;
            np_texts_back();                /* our texts out of its slots (a page's own are left alone) */
            np_keep_back(t, &NPS.keep[NPS.shown_kind], l[t->layer] == t->scr);    /* the radio's own use of the same screen */
            if (NPS.broken & 1u << NPS.shown_kind) NPS.kind = -1;
            NPS.st = NPS_YIELD;
        } else if (!l1_ok || NPS.kind != NPS.shown_kind || NP_ITEM(NPS.req.who) != item) {
            /* page change, closed, or another kind; or one of the user's views in place of one of the add-on's
             * own pop-ups or back (the same template: down and shown again, as two pop-ups) */
            NPS.why = !l1_ok ? 1 : NPS.kind < 0 ? 2 : 3; NPS.downs++; if (item) NPS.idowns++;
            np_down(NPS.shown_kind);
            if (!l1_ok) { NPS.gone++; if (item) NPS.igone++; NPS.kind = -1; }
            NPS.st = NPS_WANT;
        } else if (NPS.dirty) {                     /* live update in place */
            np_layout(t, &NPS.req);
            np_publish(t, &NPS.req, memcmp(NPS.laid.btn, NPS.req.btn, sizeof NPS.req.btn) != 0 || NPS.laid.who != NPS.req.who);
            NPS.laid = NPS.req; NPS.dirty = 0;
        }
    }
    if (NPS.st != NPS_OPEN && NPS.kind < 0) NPS.st = NPS_OFF;
    if (NPS.st == NPS_WANT || NPS.st == NPS_YIELD) {
        if (!l1_ok) { NPS.st = NPS_OFF; NPS.kind = -1; NPS.lost++; }
        else if (l[NPT[NPS.kind].layer] == 0xff) {      /* the pop-up layer empty: ours goes up */
            const struct np_tmpl *w = &NPT[NPS.kind];
#ifdef NP_UNDO_LATER
            np_undo_now(0);                     /* the last down's put back first (the layer is empty: not drawn) */
#endif
            np_keep_read(w, &NPS.keep[NPS.kind]);
            np_layout(w, &NPS.req);
            if (w->spin) NP_STATE(w->spin, (int)(NPS.spin_i = 0));
            np_show(w->scr);
            STORE(NPS.shown_kind, NPS.kind);    /* before np_publish: hmi's thread reads the kind once nb is set */
            np_publish(w, &NPS.req, 1);
            STORE(g_np_scr, (int)w->scr);
            NPS.laid = NPS.req; NPS.dirty = 0;
            NPS.st = NPS_OPEN; NPS.shows++; if (NP_ITEM(NPS.req.who)) NPS.ishows++;
            NPS.spin_at = now + NP_SPIN_MS; NPS.shown_at = now; NPS.shown_fr = LOAD(g_frames); NPS.taken = 0;
        } else wait = 200;
    }
    if (NPS.st == NPS_OPEN && NPT[NPS.shown_kind].spin && NPS.laid.spin) {
        if (now >= NPS.spin_at) {
            NPS.spin_i = (NPS.spin_i + 1) % 12;
            NP_STATE(NPT[NPS.shown_kind].spin, (int)NPS.spin_i);
            NPS.spin_at = now + (NPS.shown_kind == NP_LOAD ? NP_LD_SPIN_MS : NP_SPIN_MS);
        }
        wait = (int)(NPS.spin_at > now ? NPS.spin_at - now : 1);
    }
#ifdef NP_UNDO_LATER
    if (NPU.kind >= 0 && (wait < 0 || wait > 50)) wait = 50;    /* a put back is due */
#endif
    pthread_mutex_unlock(gfx);
    return wait;
}

/* worker: the next button released on ours (0.. left to right), or -1 */
static int np_take(void)
{
    while (NPS.tail != LOAD(NPS.head)) {
        unsigned i = NPS.tail++ & 15;
        __atomic_thread_fence(__ATOMIC_ACQUIRE);
        if (NPS.ring[i].gen == LOAD(NPS.gen) && NPS.st == NPS_OPEN) { NPS.presses++; return NPS.ring[i].btn; }
    }
    return -1;
}

/* hmi's thread, inside activate, touch signal: 1 if the tag is one of our buttons. Press: stock glow fitted to the
 * label + stock click; release: glow parked; a release inside goes to the worker. */
static int np_note(uint32_t tag, const uint32_t d[3])
{
    uint32_t nb = LOAD(NPS.nb), gen = LOAD(NPS.gen), t = tag & 0x7fffffffu;
    int kind = LOAD(NPS.shown_kind);
    if (!nb || kind < 0 || kind >= NP_NKIND) return 0;
    for (uint32_t k = 0; k < nb && k < 3; k++) {
        if (!NPS.tags[k] || NPS.tags[k] != t) continue;
        const struct np_btn *b = &NPT[kind].b[k];
        if (!b->touch || b->touch != t) continue;      /* a button the shown kind does not have */
        int ev = (int)(d[2] & 0xff);
        /* a busy button ("Turning off…"): taken (nothing falls through), no glow, no click, no press; a release
         * counts only after a press that was not busy (busy -> not busy with the finger down) */
        static int armed[3];
        if (ev == 1) {
            armed[k] = !NPS.inert[k];
            if (!armed[k]) return 1;
            NP_GLOW8(NPS.glow_txt[k], b->lab, b->font, b->glow[0], b->glow[1], b->glow[2], b->lx, b->ly);
            native_click();
        } else if (ev == 3) {
            for (int g = 0; g < 3; g++) NP_X(b->glow[g], NP_PARK_X);
            int was = armed[k];
            armed[k] = 0;
            if (was && !NPS.inert[k] && !((tag | d[2]) & 0x80000000u)) {
                unsigned h = __atomic_fetch_add(&NPS.head, 1, __ATOMIC_RELAXED) & 15;
                NPS.ring[h].gen = gen; NPS.ring[h].btn = (int)k;
                __atomic_thread_fence(__ATOMIC_RELEASE);
                wake();
            }
        }
        return 1;
    }
    return 0;
}

/* 1 if this kind was given up for this start (shows hmi never took in): the caller draws instead */
static int np_gave_up(int kind) { return kind >= 0 && kind < NP_NKIND && (NPS.broken & 1u << kind); }

/* trip / undo: ours down at once, the templates as they were */
static void np_off(void)
{
    pthread_mutex_t *gfx = (pthread_mutex_t *)(uintptr_t)HMI_MUTEX;
    STORE(NPS.nb, 0);
    if (pthread_mutex_lock(gfx)) return;
    if (NPS.st == NPS_OPEN) np_down(NPS.shown_kind);
#ifdef NP_UNDO_LATER
    if (NPU.kind >= 0) {                /* at once: nothing ticks after this */
        const struct np_tmpl *t = &NPT[NPU.kind];
        np_undo_now(((const volatile uint8_t *)(uintptr_t)HMI_LAYERS)[t->layer] == t->scr && !np_ours_still(t));
    }
#endif
    STORE(g_np_scr, -1);
    pthread_mutex_unlock(gfx);
    NPS.st = NPS_OFF; NPS.kind = -1;
}
#endif
