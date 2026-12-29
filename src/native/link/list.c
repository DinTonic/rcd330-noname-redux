/* The native link's Phones list driver.
 * Our screen (0x30 in the generated map) is the stock "Paired devices" screen's pieces on layer 3. Nothing is drawn by
 * us: rows, bins, title, magnifier and the empty box are hmi's own, filled through hmi's setters (link.h hmi_*).
 * Rules kept here:
 *   - open and close each in ONE hold of hmi's graphics lock; everything is worked out before the lock;
 *   - every value we change is read live at each open (not the table defaults) and put back at the close;
 *   - an engine show reaches the layer list only at the next frame: OPENING until our screen is seen (then OPEN), a
 *     show never seen within LS_SHOW_MS is closed and put back;
 *   - closed on Back, when layer 1 no longer holds the App-Connect screen it opened over, when our screen leaves
 *     layer 3 after it was seen (a page or key took the layer), at Select;
 *   - rows written again on every new ui-state / sys-state and every 2 s while open (values compared first);
 *   - click on a tap's release only (touch hook, hmi's thread), never on a drag; the glow on press;
 *   - a 5-row window moved by vertical drags (whole rows of 68 px) over up to 8 phones; "More phones" row with the
 *     card switch (fallback if drags report nothing usable);
 *   - Forget: a bin tap only asks (LV_FORGET); the confirm is shown only while the pop-up layer is empty; forget is
 *     sent only after link_confirm(1) (the action rules in link_act). core.c shows the confirm with npop (PV_FORGET),
 *     reading the phone through list_forget(); the magnifier asks core.c first (link_list_add: the Add phone pop-up).
 * The list shows only where hmiprep applied the gate word (0x30's 3rd handler = VW's generic one: core.c checks
 * hmi_list_gate()). Its look: VW's own layout values (hmi_list_lay(): 85 positions, stretches, tints, name colours that
 * VW's Paired-devices page writes on every show, and only then) are read live and written in the open's lock hold just
 * before the show, kept fresh by the 2 s rewrite, and put back at the close when they still hold our value (a value
 * someone changed since is theirs; the stock page taking our layer owns them all, as with the other pieces).
 * The engineering-page guard (list_guard): 0x30 is also the screen of VW's hidden engineering page 48; with the word in,
 * our screen up while the list is closed is hidden (stats l_eng), never within LS_GUARD_MS of our own close.
 * Positions: none here (hmi_list_map(), hmi_list_lay()). Marks: S = not proven in the emulator. */
#include "link.h"
#include <string.h>
#include <stdio.h>

#define ST link_stats
#define LOAD(v) __atomic_load_n(&(v), __ATOMIC_ACQUIRE)
#define STORE(v, x) __atomic_store_n(&(v), (x), __ATOMIC_RELEASE)

enum {
    LS_SHOW_MS = 1500,          /* an engine show not seen in the layer list by then: given up (S: 1 frame = 32 ms) */
    LS_REWRITE_MS = 2000, LS_WHY_MS = 5000,
    LS_GUARD_MS = 1500,         /* after our own close: the hide reaches the layer list a frame later (S: 32 ms) */
    LS_GUARD_SEEN_MS = 250,     /* seen twice this far apart before the guard acts */
    LS_UNDO_MS = 150,           /* our hide landed (screen off layer 3) and this long since it: nothing draws it */
    LAY_MAX = 96,               /* the layout table's room (85 measured) */
    ROW_H = LINK_ROW_H, TAP_PX = LINK_TAP_PX,
    TXT_W = 256,                /* hmi's layouts here are 100 and 200 long (gen_addrs checks < 255) */
    POOL = 1024,                /* the kept stock literals, UTF-16 (texts shown by id need none; one that does not fit is never written) */
    WT = 168,                   /* a wanted text, UTF-8 */
};
/* values on the stock pieces (P emulator design run unless S) */
enum {
    XY_PARK = -10000,                           /* rows parked far left (stock does so with spare rows) */
    BR_CONTENT_ON = 1, BR_BIN_ON = 1, BR_BIN_OFF = 0, BR_DELALL_OFF = 0, BODY_LIST = 0, BODY_BOX = 1,
    ICON_BR_ICONS = 0, ICON_BR_GLOW = 1,        /* the row's icon switch: 0 icons, 1 pressed/glow, 2 static grey */
    IC_BLACK = 0, IC_GREEN = 1, IC_GREY = 2,    /* audio + phone icon states */
    BIN_ICON_NORMAL = 0, BIN_ICON_HELD = 1,     /* S: 1 pressed */
    ADD_ICON_NORMAL = 0, ADD_ICON_HELD = 1, ADD_ICON_GREY = 2,   /* 0 and 2 P; 1 S */
    BACK_GLOW_OFF = 0, BACK_GLOW_ON = 1,        /* S: kids [0]/[2] plain, [1] with the glow picture (file) */
};

/* ---- what we touch, read at every open, put back at every close ---- */
enum { K_BR = 4 + 4 * LR_N, K_ST = 2 * LR_N, K_XY = LR_N + 1, K_TX = 1 + LR_N + LB_N };
struct keep {
    uint32_t br_tag[K_BR], st_tag[K_ST], xy_tag[K_XY], tx[K_TX];
    int br[K_BR], st[K_ST], xy[K_XY][2], xy_ok[K_XY], tx_id[K_TX];
    int tx_ok[K_TX], tx_at[K_TX], tx_len[K_TX];  /* the stock text: kept in the pool (tx_ok), where, how long */
    uint32_t mine[K_TX];                        /* what we wrote last, as hmi keeps it: a hash of the slot */
    int mine_ok[K_TX];
};
static struct keep g_k;
static uint16_t g_pool[POOL];
static wchar_t g_tw[TXT_W];                     /* one wide text at a time (link thread) */

/* ---- what we want on the pieces (worked out before the lock, except at the open) ---- */
struct want {
    int br[K_BR], st[K_ST], xy[K_XY][2];
    char tx[K_TX][WT];
    int tx_keep[K_TX];                          /* 1: leave the text as it is (a parked row, the box while hidden) */
};
static struct want g_w;

static const struct hmi_list_map *M;
static int g_idx_back = -1, g_idx_add = -1, g_idx_row[LR_N], g_idx_bin[LR_N];
static int g_state = LL_CLOSED, g_want_open, g_l1_open, g_window, g_page;
static uint32_t g_t_show, g_t_write, g_gen = 0xffffffffu, g_why_until;
static uint32_t g_t_closed;                      /* our last close (the guard's grace) */
static int g_eng_seen;                           /* the guard saw our screen up while closed once (at g_eng_t) */
static uint32_t g_eng_t;
static struct { int on; uint32_t t; } g_undo;   /* the put back a close left for later (list_undo), hide at t */
static struct { uint32_t old; uint8_t wrote; } g_lay[LAY_MAX];
static int g_lay_n;
static const uint8_t *g_lay_op;
static const uint32_t *g_lay_tag, *g_lay_val;
static int g_last_n = -1;
static struct list_in g_in;                     /* the last snapshot (rows refer to it) */
static int g_row_ph[LR_N];                      /* phone index on each row, -1 none, -2 the "More phones" row */
static struct { int on, idx; uint32_t x, y; } g_press;
static int g_held = -1;                         /* the touch index held now (glow), -1 none */
static struct { int st; char addr[18]; char name[65]; } g_fg;   /* Forget: 0 none, 1 wanted, 2 asked (pop-up up) */
static volatile int g_confirm;                  /* link_confirm: 0 none, 1 yes, 2 no */

/* ---- the touch table ---- */
void list_setup(void)
{
    M = hmi_list_map();
    if (!M) return;
    g_lay_n = hmi_list_lay(&g_lay_op, &g_lay_tag, &g_lay_val);
    if (g_lay_n > LAY_MAX || g_lay_n < 0) g_lay_n = 0;
    g_idx_back = link_tag_add(M->back_touch);
    g_idx_add = link_tag_add(M->add_touch);
    for (int r = 0; r < LR_N; r++) { g_idx_row[r] = link_tag_add(M->row[r].row_touch); g_idx_bin[r] = link_tag_add(M->row[r].bin_touch); }
    /* never: delete-all (hidden), the catch-all (taps on empty list space are nobody's) */
}
static uint32_t bit(int i) { return i >= 0 ? 1u << i : 0; }
static void publish_live(void)      /* which of our tags the touch hook queues / clicks on a tap's release */
{
    uint32_t q = 0, c = 0;
    if (g_state != LL_CLOSED) {
        q |= bit(g_idx_back) | bit(g_idx_add);
        c |= bit(g_idx_back) | bit(g_idx_add);
        for (int r = 0; r < LR_N; r++) {
            int p = g_row_ph[r];
            if (p == -2) { q |= bit(g_idx_row[r]); c |= bit(g_idx_row[r]); continue; }
            if (p < 0) continue;
            q |= bit(g_idx_row[r]) | bit(g_idx_bin[r]);       /* rows with a phone: drags and taps */
            c |= bit(g_idx_bin[r]);
            if (g_in.can_select || g_in.paused || g_in.ph[p].active) c |= bit(g_idx_row[r]);   /* + paused */
        }
    }
    link_tags_live(q, c);
}

/* ---- the rows ---- */
static int max_window(void) { return g_in.n > LR_N ? g_in.n - LR_N : 0; }
static int active_ix(void) { for (int i = 0; i < g_in.n; i++) if (g_in.ph[i].active) return i; return -1; }
static void clamp_window(int keep_active)
{
    if (g_in.pages) { int np = g_in.n > LR_N ? (g_in.n + 3) / 4 : 1; if (g_page >= np) g_page = np - 1; if (g_page < 0) g_page = 0; return; }
    int a = active_ix();
    if (keep_active && a >= 0) { if (a < g_window) g_window = a; if (a >= g_window + LR_N) g_window = a - LR_N + 1; }
    if (g_window > max_window()) g_window = max_window();
    if (g_window < 0) g_window = 0;
}
static void place_rows(void)
{
    for (int r = 0; r < LR_N; r++) g_row_ph[r] = -1;
    if (g_in.adapter_out || !g_in.known || !g_in.n) return;
    if (g_in.pages && g_in.n > LR_N) {          /* rows 1-4 phones, row 5 "More phones" / "First phones" */
        for (int r = 0; r < 4; r++) { int p = g_page * 4 + r; g_row_ph[r] = p < g_in.n ? p : -1; }
        g_row_ph[4] = -2;
        return;
    }
    for (int r = 0; r < LR_N; r++) { int p = g_window + r; g_row_ph[r] = p < g_in.n ? p : -1; }
}
/* the keep/want slots, in one fixed order */
static void tags(void)
{
    int b = 0, s = 0, x = 0, t = 0;
    g_k.br_tag[b++] = M->back_glow_br; g_k.br_tag[b++] = M->add_icon_br; g_k.br_tag[b++] = M->delall_br; g_k.br_tag[b++] = M->body_br;
    for (int r = 0; r < LR_N; r++) {
        const struct hmi_list_row *R = &M->row[r];
        g_k.br_tag[b++] = R->content_br; g_k.br_tag[b++] = R->icon_br; g_k.br_tag[b++] = R->bin_br; g_k.br_tag[b++] = R->bin_icon_br;
        g_k.st_tag[s++] = R->st_audio; g_k.st_tag[s++] = R->st_phone;
        g_k.xy_tag[x++] = R->grp;
        g_k.tx[1 + r] = R->name;
    }
    g_k.xy_tag[x++] = M->cursor_grp;
    g_k.tx[t] = M->title;
    for (int i = 0; i < LB_N; i++) g_k.tx[1 + LR_N + i] = M->box[i];
}
enum { WB_BACK, WB_ADD, WB_DELALL, WB_BODY, WB_ROW0 };          /* br slots; row r: WB_ROW0 + 4r + 0..3 */
enum { WT_TITLE, WT_NAME0, WT_BOX0 = 1 + LR_N };
static void put(char *d, const char *s) { snprintf(d, WT, "%s", s ? s : ""); }
static uint32_t slot_hash(uint32_t layout)
{
    uint32_t h = 2166136261u;
    hmi_lit_read(layout, g_tw, TXT_W);
    for (int i = 0; i < TXT_W && g_tw[i]; i++) { h ^= (uint32_t)g_tw[i]; h *= 16777619u; }
    return h;
}

static void want(uint32_t now)
{
    struct want *w = &g_w;
    char b[160];
    memset(w, 0, sizeof *w);
    place_rows();
    int box = g_in.adapter_out || !g_in.known || !g_in.n;
    w->br[WB_BACK] = g_held == g_idx_back ? BACK_GLOW_ON : BACK_GLOW_OFF;
    w->br[WB_ADD] = !g_in.can_select ? ADD_ICON_GREY : g_held == g_idx_add ? ADD_ICON_HELD : ADD_ICON_NORMAL;
    w->br[WB_DELALL] = BR_DELALL_OFF;
    w->br[WB_BODY] = box ? BODY_BOX : BODY_LIST;
    for (int r = 0; r < LR_N; r++) {
        int p = g_row_ph[r], *br = &w->br[WB_ROW0 + 4 * r], *st = &w->st[2 * r];
        int held = g_held >= 0 && g_held == g_idx_row[r], bheld = g_held >= 0 && g_held == g_idx_bin[r];
        if (p == -1) {                           /* parked: the rest as it was (it does not show) */
            w->xy[r][0] = XY_PARK; w->xy[r][1] = 0;
            br[0] = g_k.br[WB_ROW0 + 4 * r]; br[1] = g_k.br[WB_ROW0 + 4 * r + 1]; br[2] = g_k.br[WB_ROW0 + 4 * r + 2]; br[3] = g_k.br[WB_ROW0 + 4 * r + 3];
            st[0] = g_k.st[2 * r]; st[1] = g_k.st[2 * r + 1];
            w->tx_keep[WT_NAME0 + r] = 1;
            continue;
        }
        w->xy[r][0] = 0; w->xy[r][1] = 0;
        br[0] = BR_CONTENT_ON;
        if (p == -2) {                           /* "More phones (3)" / "First phones": no bin, grey icons (S) */
            int np = (g_in.n + 3) / 4;
            if (g_page + 1 < np) snprintf(b, sizeof b, "More phones (%d)", g_in.n - (g_page + 1) * 4 > 4 ? 4 : g_in.n - (g_page + 1) * 4);
            else snprintf(b, sizeof b, "First phones");
            put(w->tx[WT_NAME0 + r], b);
            br[1] = held ? ICON_BR_GLOW : ICON_BR_ICONS; br[2] = BR_BIN_OFF; br[3] = BIN_ICON_NORMAL;
            st[0] = st[1] = IC_GREY;
            continue;
        }
        int sel = g_in.can_select || g_in.paused || g_in.ph[p].active;     /* paused: tappable (link_select) */
        int ic = g_in.ph[p].active ? IC_GREEN : sel ? IC_BLACK : IC_GREY;
        br[1] = held && sel ? ICON_BR_GLOW : ICON_BR_ICONS;
        br[2] = BR_BIN_ON;
        br[3] = bheld ? BIN_ICON_HELD : BIN_ICON_NORMAL;
        st[0] = st[1] = ic;
        put(w->tx[WT_NAME0 + r], g_in.ph[p].name);
    }
    w->xy[LR_N][0] = XY_PARK; w->xy[LR_N][1] = 0;            /* the knob cursor: nothing moves it (S) */
    /* title */
    if (g_why_until && (int32_t)(g_why_until - now) > 0 && g_in.why[0]) snprintf(b, sizeof b, "%s", g_in.why);
    else if (g_in.pair_left > 0) snprintf(b, sizeof b, "Phones \xc2\xb7 adding, %d:%02d left", g_in.pair_left / 60, g_in.pair_left % 60);
    else if (!box && !g_in.can_select && g_in.why[0]) snprintf(b, sizeof b, "Phones \xc2\xb7 %s", g_in.why);
    else if (!box && g_in.n > LR_N) snprintf(b, sizeof b, "Phones (%d)", g_in.n);
    else snprintf(b, sizeof b, "Phones");
    put(w->tx[WT_TITLE], b);
    /* the empty box */
    static const char *const nophone[LB_N] = { "No iPhone added yet.", "Tap the magnifier to add an iPhone.",
                                               "On the iPhone: Settings > General > CarPlay.", "", "", "" };
    static const char *const noadapter[LB_N] = { "Wireless adapter not plugged in",   /* App-Connect's words */
                                                 "With a cable, CarPlay works as usual.", "", "", "", "" };
    for (int i = 0; i < LB_N; i++) {
        /* no phones and nothing can be added now (off, starting, cable, next start): the real
         * reason, not "Tap the magnifier" over a grey magnifier */
        const char *l = !box ? 0 : g_in.adapter_out ? noadapter[i]
                      : (g_in.known && (g_in.can_select || !g_in.why[0])) ? nophone[i]
                      : i == 0 ? g_in.why : i == 1 ? g_in.why_body : "";
        if (l) put(w->tx[WT_BOX0 + i], l);
        else w->tx_keep[WT_BOX0 + i] = 1;
    }
}

/* ---- under the lock ---- */
static int keep_read(void)         /* 1: every value we may change was read (else we change nothing) */
{
    for (int i = 0; i < K_BR; i++) g_k.br[i] = hmi_br_get(g_k.br_tag[i]);
    for (int i = 0; i < K_ST; i++) g_k.st[i] = hmi_st_get(g_k.st_tag[i]);
    for (int i = 0; i < K_XY; i++) g_k.xy_ok[i] = !hmi_xy_get(g_k.xy_tag[i], &g_k.xy[i][0], &g_k.xy[i][1]);
    int at = 0;
    for (int i = 0; i < K_TX; i++) {
        g_k.tx_id[i] = hmi_lit_id(g_k.tx[i]);
        hmi_lit_read(g_k.tx[i], g_tw, TXT_W);
        int n = 0, ok = 1;
        while (n < TXT_W && g_tw[n]) { if ((uint32_t)g_tw[n] > 0xffffu) ok = 0; n++; }
        if (g_k.tx_id[i] != -1) n = 0;                       /* a text id: put back by id, no copy needed */
        ok = ok && at + n <= POOL;
        for (int k = 0; ok && k < n; k++) g_pool[at + k] = (uint16_t)g_tw[k];
        g_k.tx_ok[i] = ok; g_k.tx_at[i] = at; g_k.tx_len[i] = n;
        if (ok) at += n;
        g_k.mine_ok[i] = 0;
    }
    for (int i = 0; i < K_BR; i++) if (g_k.br[i] < 0) return 0;
    for (int i = 0; i < K_ST; i++) if (g_k.st[i] < 0) return 0;
    for (int i = 0; i < K_XY; i++) if (!g_k.xy_ok[i]) return 0;
    for (int i = 0; i < K_TX; i++) if (!g_k.tx_ok[i]) return 0;
    return 1;
}
static int write_want(void)         /* what differs from the live values; returns the number of writes */
{
    int n = 0;
    for (int i = 0; i < K_BR; i++) if (g_w.br[i] >= 0 && hmi_br_get(g_k.br_tag[i]) != g_w.br[i]) { hmi_br_set(g_k.br_tag[i], g_w.br[i]); n++; }
    for (int i = 0; i < K_ST; i++) if (g_w.st[i] >= 0 && hmi_st_get(g_k.st_tag[i]) != g_w.st[i]) { hmi_st_set(g_k.st_tag[i], g_w.st[i]); n++; }
    for (int i = 0; i < K_XY; i++) {
        int x, y;
        if (!g_k.xy_ok[i]) continue;    /* a place hmi did not give us is never set (it could not go back) */
        if (hmi_xy_get(g_k.xy_tag[i], &x, &y) || x != g_w.xy[i][0] || y != g_w.xy[i][1]) { hmi_xy_set(g_k.xy_tag[i], g_w.xy[i][0], g_w.xy[i][1]); n++; }
    }
    for (int i = 0; i < K_TX; i++) {
        if (g_w.tx_keep[i] || !g_k.tx_ok[i]) continue;      /* (a stock text we could not keep is never replaced) */
        link_wide(g_w.tx[i], g_tw, TXT_W);
        if (hmi_lit_id(g_k.tx[i]) == -1 && hmi_lit_same(g_k.tx[i], g_tw)) continue;
        hmi_lit_set(g_k.tx[i], g_tw);
        g_k.mine[i] = slot_hash(g_k.tx[i]);                  /* as hmi keeps it (cut to the layout) */
        g_k.mine_ok[i] = 1;
        n++;
    }
    return n;
}
static void keep_back(int page)     /* page 1: the stock page took our layer: its pieces are its own now;
                                     * page 2: it took it while a close's put back was still due: only our
                                     * texts back (each skips what a page wrote since), its branches/states/places alone */
{
    ST.l_restores++;
    if (page == 1) { ST.l_skipped++; return; }
    if (page != 2) {
        for (int i = 0; i < K_BR; i++) if (g_k.br[i] >= 0) hmi_br_set(g_k.br_tag[i], g_k.br[i]);
        for (int i = 0; i < K_ST; i++) if (g_k.st[i] >= 0) hmi_st_set(g_k.st_tag[i], g_k.st[i]);
        for (int i = 0; i < K_XY; i++) if (g_k.xy_ok[i]) hmi_xy_set(g_k.xy_tag[i], g_k.xy[i][0], g_k.xy[i][1]);
    }
    for (int i = 0; i < K_TX; i++) {
        if (!g_k.mine_ok[i]) continue;                       /* never written by us */
        if (hmi_lit_id(g_k.tx[i]) != -1 || slot_hash(g_k.tx[i]) != g_k.mine[i]) { ST.l_skipped++; continue; }   /* a page's own since */
        if (g_k.tx_id[i] != -1) hmi_lit_set_id(g_k.tx[i], g_k.tx_id[i]);
        else {
            for (int k = 0; k < g_k.tx_len[i]; k++) g_tw[k] = (wchar_t)g_pool[g_k.tx_at[i] + k];
            g_tw[g_k.tx_len[i]] = 0;
            hmi_lit_set(g_k.tx[i], g_tw);
        }
        g_k.mine_ok[i] = 0;
    }
}

/* ---- the layout: VW's values on the shared pieces, the live ones kept at the open ---- */
static int lay_get(int i, uint32_t *v)   /* the one value entry i is about, as it is now; 0 ok */
{
    uint32_t t = g_lay_tag[i], a, b;
    int x, y;
    switch (g_lay_op[i]) {
    case LO_X: if (hmi_xy_get(t, &x, &y)) return -1; *v = (uint32_t)x; return 0;
    case LO_XY: if (hmi_xy_get(t, &x, &y)) return -1; *v = ((uint32_t)x & 0xffffu) | (uint32_t)y << 16; return 0;
    case LO_SX: if (hmi_sc_get(t, &a, &b)) return -1; *v = a; return 0;
    case LO_SY: if (hmi_sc_get(t, &a, &b)) return -1; *v = b; return 0;
    case LO_TINT: return hmi_tint_get(t, v);
    case LO_TCOL: return hmi_tcol_get(t, v);
    }
    return -1;
}
static int lay_set(int i, uint32_t v)    /* writes it; the other half of a pair (y, the other stretch) as it is now */
{
    uint32_t t = g_lay_tag[i], a, b;
    int x, y;
    switch (g_lay_op[i]) {
    case LO_X: if (hmi_xy_get(t, &x, &y)) return -1; hmi_xy_set(t, (int)(int32_t)v, y); return 0;
    case LO_XY: hmi_xy_set(t, (int16_t)(v & 0xffffu), (int16_t)(v >> 16)); return 0;
    case LO_SX: if (hmi_sc_get(t, &a, &b)) return -1; hmi_sc_set(t, v, b); return 0;
    case LO_SY: if (hmi_sc_get(t, &a, &b)) return -1; hmi_sc_set(t, a, v); return 0;
    case LO_TINT: hmi_tint_set(t, v); return 0;
    case LO_TCOL: hmi_tcol_set(t, v); return 0;
    }
    return -1;
}
static void lay_open(void)              /* under the lock, before the show: all of them or none (half a layout is worse) */
{
    for (int i = 0; i < g_lay_n; i++) {
        g_lay[i].wrote = 0;
        if (lay_get(i, &g_lay[i].old)) { ST.l_lay = 1000u + (uint32_t)i; return; }   /* 1000 + the one not read: none written */
    }
    uint32_t n = 0;
    for (int i = 0; i < g_lay_n; i++)
        if (g_lay[i].old != g_lay_val[i] && !lay_set(i, g_lay_val[i])) { g_lay[i].wrote = 1; n++; }
    ST.l_lay = n;                       /* 0 = all were VW's already (its page was shown earlier in this start) */
}
static int lay_fix(void)                /* under the lock, while open: ours again where something changed it */
{
    int n = 0;
    for (int i = 0; i < g_lay_n; i++) {
        uint32_t v;
        if (g_lay[i].wrote && !lay_get(i, &v) && v != g_lay_val[i] && !lay_set(i, g_lay_val[i])) n++;
    }
    ST.l_lay_fix += (uint32_t)n;
    return n;
}
static void lay_back(int page)          /* under the lock, ours hidden: back where it still holds our value */
{
    uint32_t n = 0;
    for (int i = g_lay_n - 1; i >= 0; i--) {
        uint32_t v;
        if (!g_lay[i].wrote) continue;
        g_lay[i].wrote = 0;
        if (page) continue;             /* the stock page took our layer: its pieces are its own (it lays out on show) */
        if (lay_get(i, &v) || v != g_lay_val[i]) { ST.l_skipped++; continue; }    /* changed since: not ours to undo */
        if (!lay_set(i, g_lay[i].old)) n++;
    }
    ST.l_lay_back = n;
}

/* ---- open / close ---- */
static int l3(void) { return hmi_layer(M->layer); }
/* under the lock: what a close left for later goes back now (page: the stock page took our layer since: its own) */
static void undo_now(int page)
{
    if (!g_undo.on) return;
    g_undo.on = 0;
    keep_back(page);
    lay_back(page == 2 ? 0 : page);     /* lay_back skips any place changed since */
}
static void do_open(uint32_t now, int l1)
{
    g_window = 0; g_page = 0; g_held = -1; g_press.on = 0; g_fg.st = 0;
    g_why_until = 0;
    clamp_window(1);
    /* the values we want need the kept ones (parked rows keep theirs): read, work out, write, show: one hold */
    hmi_lock();
    int s3 = l3();
    if (hmi_layer(1) < 0 || (s3 >= 0 && s3 != M->scr)) { hmi_unlock(); ST.l_open_fail++; return; }   /* layer 3 busy */
    undo_now(0);                        /* the last close's put back first: the keep is read from VW's values, never ours */
    tags();
    if (!keep_read()) { hmi_unlock(); ST.l_open_fail++; return; }   /* fail closed: nothing written, nothing shown */
    want(now);
    ST.l_writes += (uint32_t)write_want();
    lay_open();                         /* VW's layout, in the same hold, just before the show */
    hmi_show(M->scr);                   /* no frame request after it: the add-on's pop-ups need none (P emulator) */
    hmi_unlock();
    g_state = LL_OPENING; g_t_show = g_t_write = now; g_l1_open = l1;
    ST.l_opens++; ST.l_state = LL_OPENING;
    publish_live();
}
static void do_close(int why)
{
    if (g_state == LL_CLOSED) return;
    link_tags_live(0, 0);               /* presses on our tags stop at once */
    hmi_lock();
    int s3 = l3(), page = s3 == M->tmpl, up = s3 == M->scr || g_state == LL_OPENING;
    if (up && !page && why != LC_OFF) {
        /* hide only. hmi takes a hide in at its next frame and draws our screen until then with whatever its pieces
         * hold: putting VW's values back in this hold drew the list's template while it went (car video, every
         * close: 5 rows of icons, unstretched row boxes, the delete-all bin). Ours stay (the released look: no glow);
         * list_undo puts everything back once our screen has left layer 3. */
        g_held = -1; g_press.on = 0;
        want(os_now_ms());
        ST.l_writes += (uint32_t)write_want();
        hmi_hide(M->scr);
        hmi_frame(g_l1_open, -1);       /* the hide lands at the next frame: ask for one (the emulator's hmi draws only on a change) */
        g_undo.on = 1; g_undo.t = os_now_ms();
    } else {
        if (up) hmi_hide(M->scr);
        g_undo.on = 1;
        undo_now(page);                 /* not on the screen (taken, the stock page) or going inert (LC_OFF): at once */
    }
    hmi_unlock();
    g_state = LL_CLOSED; g_held = -1; g_press.on = 0; g_fg.st = 0;
    g_t_closed = os_now_ms(); g_eng_seen = 0;
    if (ST.view == LV_FORGET) ST.view = LV_NONE;
    ST.l_closes++; ST.l_close_why = (uint32_t)why; ST.l_state = LL_CLOSED;
    publish_live();
}
static void rewrite(uint32_t now)
{
    want(now);
    hmi_lock();
    if (l3() == M->scr || g_state == LL_OPENING) { int n = write_want() + lay_fix(); ST.l_writes += (uint32_t)n; if (n) hmi_frame(g_l1_open, M->scr); }
    hmi_unlock();
    g_t_write = now;
    ST.l_rewrites++;
    publish_live();
}

void list_want_open(void) { if (M) g_want_open = 1; }
/* the list down at once, everything put back (the add-on took the screen late: core.c goes inert after it) */
void list_off(void)
{
    g_want_open = 0;
    if (!M) return;
    do_close(LC_OFF);
    if (g_undo.on) { hmi_lock(); undo_now(l3() == M->tmpl); hmi_unlock(); }   /* a close's put back still due */
}
/* the put back a close left for later (core.c, every round, list on or not; 1 = still due: keep ticking fast):
 * once our screen has left layer 3 and LS_UNDO_MS passed since the hide; at once when another screen holds layer 3 (ours
 * is not drawn; the stock template page: its pieces are its own, nothing put back); a hide hmi never took in within
 * LS_SHOW_MS: hidden again and put back (as an immediate put back would) */
int list_undo(uint32_t now)
{
    if (!M || !g_undo.on) return 0;
    int s3 = l3();
    { int32_t ua = (int32_t)(now - g_undo.t); if (s3 == M->scr ? ua < (int32_t)LS_SHOW_MS : s3 < 0 && ua < (int32_t)LS_UNDO_MS) return 1; }
    hmi_lock();
    s3 = l3();
    if (s3 == M->scr && g_state == LL_CLOSED) hmi_hide(M->scr);
    undo_now(s3 == M->tmpl ? 2 : 0);   /* the stock page in the window: texts and places still back */
    hmi_unlock();
    return 0;
}
/* the Forget? confirm core.c shows: 2 = asked (addr/name copied), 1 = wanted (pop-up layer busy), 0 = none */
int list_forget(char *addr, char *name)
{
    if (g_state == LL_CLOSED || g_fg.st != 2) return g_state == LL_CLOSED ? 0 : g_fg.st;
    memcpy(addr, g_fg.addr, sizeof g_fg.addr);
    memcpy(name, g_fg.name, sizeof g_fg.name);
    return 2;
}
void link_confirm(int yes) { __atomic_store_n(&g_confirm, yes ? 1 : 2, __ATOMIC_RELEASE); }
/* the engineering-page guard (core.c calls it each tick while the gate word is in, list on or not): our screen on
 * its layer while the list is closed (VW's engineering page 48 shares screen 0x30) is hidden, after it was seen twice
 * LS_GUARD_SEEN_MS apart and never within LS_GUARD_MS of our own close */
void list_guard(uint32_t now)
{
    const struct hmi_list_map *m = hmi_list_map();
    if (!m || g_state != LL_CLOSED || now - g_t_closed < LS_GUARD_MS || hmi_layer(m->layer) != m->scr) { g_eng_seen = 0; return; }
    if (!g_eng_seen) { g_eng_seen = 1; g_eng_t = now; return; }
    if (now - g_eng_t < LS_GUARD_SEEN_MS) return;
    hmi_lock();
    if (hmi_layer(m->layer) == m->scr) hmi_hide(m->scr);
    hmi_unlock();
    ST.l_eng++;
    g_eng_seen = 0; g_t_closed = now;   /* (the hide lands a frame later: the same grace) */
}

int list_tick(uint32_t now, const struct list_in *in, int l1)
{
    if (!M) return 0;
    int changed = in->gen != g_gen;
    if (changed) {
        g_in = *in; g_gen = in->gen;
        if (g_in.n != g_last_n) clamp_window(1); else clamp_window(0);
        g_last_n = g_in.n;
    }
    if (g_want_open) {
        /* our last hide not taken in yet: open after it lands (a show and a hide in the same frame: order unknown) */
        if (g_state == LL_CLOSED && g_undo.on && l3() == M->scr && (int32_t)(now - g_undo.t) < (int32_t)LS_SHOW_MS) return 1;
        g_want_open = 0;
        if (g_state == LL_CLOSED && l1) do_open(now, l1);
        return g_state != LL_CLOSED;
    }
    if (g_state == LL_CLOSED) { __atomic_store_n(&g_confirm, 0, __ATOMIC_RELEASE); return 0; }
    int s3 = l3();
    if (g_state == LL_OPENING) {
        if (s3 == M->scr) { g_state = LL_OPEN; ST.l_state = LL_OPEN; }
        else if (now - g_t_show > LS_SHOW_MS) { do_close(LC_NOSHOW); ST.l_open_fail++; return 0; }
    } else if (s3 != M->scr) { do_close(LC_TAKEN); return 0; }
    /* (new close rule) App-Connect's page 1 <-> 2 swap (a phone connecting by itself, a session end, after
     * a Forget) keeps the list: it moves along to the new page. Only App-Connect leaving layer 1 closes it (CarPlay
     * taking the screen, hard keys); a row tap, Add phone and Back close it as before. */
    if (l1 != g_l1_open) {
        if (!l1) { do_close(LC_L1); return 0; }
        g_l1_open = l1;
        rewrite(now);                   /* (its frame request goes to the new page) */
    }
    /* Forget: the confirm only while the pop-up layer is empty; forget only after its yes */
    int c = __atomic_exchange_n(&g_confirm, 0, __ATOMIC_ACQ_REL);
    if (g_fg.st == 2 && c) {
        if (c == 1) { link_act(LA_FORGET, g_fg.addr); ST.l_forgets++; }
        g_fg.st = 0; ST.view = LV_NONE;
    }
    if (g_fg.st == 1) {
        if (hmi_layer(M->pop_layer) < 0) { g_fg.st = 2; ST.view = LV_FORGET; ST.view_n++; }   /* the main loop shows it */
        else ST.l_pop_wait++;
    }
    if (changed || now - g_t_write >= LS_REWRITE_MS || (g_why_until && (int32_t)(now - g_why_until) >= 0)) {
        if (g_why_until && (int32_t)(now - g_why_until) >= 0) g_why_until = 0;
        rewrite(now);
    }
    return 1;
}

/* ---- presses (link thread; the hook queued only live tags, events 1 and 3) ---- */
static int which(uint32_t tag, int *row)
{
    tag &= 0x7fffffffu;
    for (int r = 0; r < LR_N; r++) {
        if (tag == M->row[r].row_touch) { *row = r; return 1; }
        if (tag == M->row[r].bin_touch) { *row = r; return 2; }
    }
    *row = -1;
    return tag == M->back_touch ? 3 : tag == M->add_touch ? 4 : 0;
}
static int index_of(int kind, int row) { return kind == 1 ? g_idx_row[row] : kind == 2 ? g_idx_bin[row] : kind == 3 ? g_idx_back : g_idx_add; }
int list_press(const struct link_ev *e, uint32_t now)
{
    int row, kind = M ? which(e->tag, &row) : 0;
    if (!kind) return 0;
    if (g_state == LL_CLOSED) return 1;
    int type = (uint8_t)e->e, outside = ((e->tag | e->e) & 0x80000000u) != 0, ix = index_of(kind, row);
    if (type == 1) {
        g_press.on = 1; g_press.idx = ix; g_press.x = e->x; g_press.y = e->y;
        g_held = ix;
        rewrite(now);                    /* the glow draws at once */
        return 1;
    }
    if (type != 3) return 1;
    int had = g_press.on && g_press.idx == ix;
    int dx = had ? (int)e->x - (int)g_press.x : 0, dy = had ? (int)e->y - (int)g_press.y : 0;
    g_press.on = 0;
    g_held = -1;
    int tap = had && !outside && dx <= TAP_PX && dx >= -TAP_PX && dy <= TAP_PX && dy >= -TAP_PX;
    if (tap) ST.l_taps++;
    if (kind == 1 && had && !g_in.pages && (dy >= ROW_H || dy <= -ROW_H)) {     /* finger up = later phones */
        g_window -= dy / ROW_H;
        clamp_window(0);
        ST.l_drags++; ST.l_window = (uint32_t)g_window;
        rewrite(now);
        return 1;
    }
    if (!tap) { rewrite(now); return 1; }
    int p = kind <= 2 ? g_row_ph[row] : -1;
    if (p >= g_in.n) p = -1;                /* (a row from before the list shrank) */
    switch (kind) {
    case 1:
        if (p == -2) { int np = (g_in.n + 3) / 4; g_page = g_page + 1 < np ? g_page + 1 : 0; rewrite(now); break; }
        if (p < 0) break;
        if (g_in.ph[p].active) { do_close(LC_SELECT); break; }      /* the phone in use: nothing to switch */
        if (!g_in.can_select && !g_in.paused) break;
        link_select(g_in.ph[p].addr);       /* select; paused: + wireless on (the add-on's rule) */
        ST.l_selects++;
        do_close(LC_SELECT);
        break;
    case 2:
        if (p < 0) break;
        g_fg.st = 1;
        memcpy(g_fg.addr, g_in.ph[p].addr, sizeof g_fg.addr);
        memcpy(g_fg.name, g_in.ph[p].name, sizeof g_fg.name);
        rewrite(now);
        break;
    case 3:
        do_close(LC_BACK);
        break;
    case 4:
        if (link_list_add(g_in.can_select)) { rewrite(now); break; }  /* core.c's Add phone / "not now" pop-up */
        if (!g_in.can_select) { g_why_until = now + LS_WHY_MS; if (!g_why_until) g_why_until = 1; rewrite(now); break; }   /* the "not now" pop-up */
        if (g_in.pair_left > 0) link_act(LA_PAIR_CANCEL, 0);         /* now or never */
        else { link_act(LA_PAIR, 0); ST.l_pairs++; }                 /* waits for wcpd up to 2 min */
        rewrite(now);
        break;
    }
    return 1;
}
