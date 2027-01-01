/* The settings page driver.
 * Our screen (0x31 in the generated map, layer 4) is built from VW's own Setup-page pieces (Screen 0xef's check-box and
 * drop-down rows and its box, Sound 0xe6's drop-down row, header and box, System information 0xf0's button row). Nothing
 * is drawn by us: hmi's own pieces, filled through hmi's setters (link.h hmi_*). Rules (as the Phones list, list.c):
 *   - open and close each in ONE hold of hmi's graphics lock; every value we change is read live at the open and put
 *     back after the close (once our hide has landed), VW's layout values (hmi_page_lay) the same way;
 *   - closed on Back, when App-Connect leaves layer 1 (hard keys, CarPlay taking the screen: the page never sits over
 *     CarPlay), when another screen takes layer 4 (closed quietly; the pieces of the VW page that took it are its own);
 *     it stays open, rows updated live, through App-Connect's page 1 <-> 2 swap, a phone connecting, a session end,
 *     the dongle pulled, any wireless state change;
 *   - row 5 (Reset) has no touch path of its own (its VW tag opens the Software update page): its taps come as the
 *     catch-all tag and are taken by position, never while a pop-up layer is up;
 *   - every change is a run.sh request (request-set, or the existing wireless-on/off); run.sh answers in settings-state.
 * Positions: none here (hmi_page_map(), hmi_page_lay()). */
#include "link.h"
#include <string.h>
#include <stdio.h>

#define ST link_stats
enum {
    PG_SHOW_MS = 1500, PG_REWRITE_MS = 2000, PG_GUARD_MS = 1500, PG_GUARD_SEEN_MS = 250, PG_UNDO_MS = 150,
    PG_POPWAIT_MS = 1500,       /* the Wireless pop-up's hide must land before our show */
    PG_PEND_MS = 5000,          /* a request run.sh did not answer by then: the stored values again */
    PG_NOTE_MS = 5000,
    PG_ASK_MS = 5000,           /* the Restart question after a Back: shown within 5 s or dropped */
    LAY_MAX = 224, TXT_W = 256, POOL = 1024, WT = 80,
    TAP_PX = LINK_TAP_PX,
    R5_X0 = 22, R5_X1 = 780, R5_Y0 = 403, R5_Y1 = 474,   /* row 5's area (0xf0's button row, VW's layout; P-emu G1b) */
    R6_X0 = 22, R6_X1 = 780, R6_Y0 = 335, R6_Y1 = 401,   /* row 6 "Car name" (0xe6's plain row moved to y 335) */
};
enum { OWN_E6 = 1, OWN_EF = 2, OWN_F0 = 4 };
static const int k_standby[4] = { 0, 60, 120, 300 };
static const int k_channel[5] = { 0, 36, 40, 44, 48 };   /* Automatic (= 44 first) and the 80 MHz block's four; 40/48 never on the car */
enum { NCH = 5 };

/* ---- what we touch: read at every open, put back after every close ---- */
enum { K_BR = 40, K_ST = 72, K_TX = 24 };
struct keep {
    uint32_t br_tag[K_BR], st_tag[K_ST], tx[K_TX];
    uint8_t br_own[K_BR], st_own[K_ST];
    int br[K_BR], st[K_ST], tx_id[K_TX], tx_ok[K_TX], tx_at[K_TX], tx_len[K_TX];
    uint32_t mine[K_TX];
    int mine_ok[K_TX];
    int nbr, nst, ntx;
};
static struct keep g_k;
static uint16_t g_pool[POOL];
static wchar_t g_tw[TXT_W];
struct want { int br[K_BR], st[K_ST]; char tx[K_TX][WT]; int tx_keep[K_TX]; };
static struct want g_w;

static const struct hmi_page_map *M;
static int g_on;                                /* the page runs this start (switch file + map + gate + tags) */
static int g_ix_back = -1, g_ix_row[4] = { -1, -1, -1, -1 }, g_ix_slot[2][6], g_ix_out[2] = { -1, -1 }, g_ix_catch = -1;
static int g_state = PG_CLOSED, g_want_open, g_l1_open, g_box;      /* g_box: 0 none, 1 Keep connected's, 2 channel's */
static uint32_t g_t_show, g_t_write, g_t_want, g_gen = 0xffffffffu, g_t_closed, g_eng_t, g_note_until;
static int g_eng_seen;
static struct { int on; uint32_t t; } g_undo;
static struct { uint32_t old; uint8_t wrote; } g_lay[LAY_MAX];
static int g_lay_n;
static const uint8_t *g_lay_op, *g_lay_own;
static const uint32_t *g_lay_tag, *g_lay_val;
static struct page_in g_in;
static int g_held = -1;                         /* held control: 0 Back, 1-5 rows, 10+k ef slot k, 20+k e6 slot k */
static struct { int on, what; uint32_t x, y; } g_press;
static int g_seq, g_restart_due, g_pop, g_pop_after;   /* request numbers; a change that needs a restart this visit; pop-ups */
static uint32_t g_pop_after_t;                         /* the Restart question only within PG_ASK_MS of the Back */
static int g_keep_due;                                 /* reopening after the keyboard: the same visit */
static int g_due_seq = -1;                             /* the request whose "ok" makes the Restart question due */
static int g_np_up;                                    /* one of core.c's pop-ups is up: the catch-all is its tap-outside */
static struct { int on, val, seq; uint32_t t; } g_pk[4];   /* per key (1 standby 2 channel 3 logpage): the shown value until run.sh answered */
static int g_vis[4] = { -1, -1, -1, -1 };              /* this visit's changed values: every request carries all of them */
static char g_note[48];

/* ---- setup: the touch table ---- */
static uint32_t bit(int i) { return i >= 0 ? 1u << i : 0; }
int page_setup(int on)
{
    for (int b = 0; b < 2; b++) for (int k = 0; k < 6; k++) g_ix_slot[b][k] = -1;
    M = hmi_page_map();
    if (!M || !on) return 0;
    g_lay_n = hmi_page_lay(&g_lay_op, &g_lay_tag, &g_lay_val, &g_lay_own);
    if (g_lay_n > LAY_MAX || g_lay_n < 0) return 0;
    int bad = 0;
    bad |= (g_ix_back = link_tag_add(M->back_touch)) < 0;
    for (int r = 0; r < 4; r++) bad |= (g_ix_row[r] = link_tag_add(M->row[r].touch)) < 0;
    for (int k = 0; k < 4; k++) bad |= (g_ix_slot[0][k] = link_tag_add(M->box[0].slot[k].touch)) < 0;
    if (M->box[1].n < NCH || M->box[0].n < 4) { ST.pg_why = 3; return 0; }
    for (int k = 0; k < NCH; k++) bad |= (g_ix_slot[1][k] = link_tag_add(M->box[1].slot[k].touch)) < 0;
    for (int b = 0; b < 2; b++) bad |= (g_ix_out[b] = link_tag_add(M->box[b].out)) < 0;
    bad |= (g_ix_catch = link_tag_add(M->catch_tag)) < 0;
    if (bad) { ST.pg_why = 2; return 0; }       /* the table is full: no page this start (counted) */
    g_on = 1;
    return 1;
}
int page_on(void) { return g_on; }
static void publish_live(void)
{
    uint32_t q = 0, c = 0;
    if (g_state != PG_CLOSED && !g_pop) {
        if (g_box) {
            int b = g_box - 1, n = b ? NCH : 4;
            for (int k = 0; k < n; k++) { q |= bit(g_ix_slot[b][k]); c |= bit(g_ix_slot[b][k]); }
            q |= bit(g_ix_out[b]);
        } else {
            q |= bit(g_ix_back) | (g_np_up ? 0 : bit(g_ix_catch)); c |= bit(g_ix_back);   /* a pop-up's tap-outside is its own */
            for (int r = 0; r < 4; r++) { q |= bit(g_ix_row[r]); c |= bit(g_ix_row[r]); }
        }
    }
    link_tags_live2(1, q, c);
    /* the car name row's tap area (the catch-all, by position): live with the page up, no box, no pop-up */
    kbd_zone(g_state != PG_CLOSED && !g_pop && !g_box && !g_np_up, M->catch_tag, R6_X0, R6_Y0, R6_X1, R6_Y1, M->scr, M->layer,
             g_in.carname[0] ? g_in.carname : "RCD330 AIR");
}

/* ---- the values shown ---- */
static int ro(int key)                          /* read-only: set by a card, or card test mode (values not used) */
{
    if (g_in.cardtest) return 1;
    return key == 1 ? g_in.src[0] == 2 : key == 2 ? g_in.src[1] == 2 : key == 3 ? g_in.src[2] == 2 : 0;
}
static int cur(int key)                         /* the value shown now: a request on its way, else run.sh's */
{
    if (key >= 1 && key <= 3 && g_pk[key].on) return g_pk[key].val;
    return key == 1 ? g_in.standby : key == 2 ? g_in.channel : g_in.logpage;
}
static void standby_txt(int v, char *b, int n)
{
    if (v == 0) snprintf(b, n, "Off (slower start)");
    else if (v > 0 && v % 60 == 0) snprintf(b, n, "%d min", v / 60);
    else if (v > 0) snprintf(b, n, "%d s", v);
    else snprintf(b, n, "\xe2\x80\x94");        /* unknown (no answer from run.sh yet) */
}
static void channel_txt(int v, char *b, int n)
{
    if (v == 0) snprintf(b, n, "Automatic");
    else if (v > 0) snprintf(b, n, "%d", v);
    else snprintf(b, n, "\xe2\x80\x94");
}
static void value_txt(int key, char *b, int n, uint32_t layout)
{
    char v[32];
    if (g_in.cardtest) { snprintf(b, n, "card test mode"); return; }
    if (key == 1) standby_txt(cur(1), v, sizeof v); else channel_txt(cur(2), v, sizeof v);
    if (!ro(key)) { snprintf(b, n, "%s", v); return; }
    int max = hmi_lit_max(layout);
    if ((int)strlen(v) + 17 <= max) snprintf(b, n, "%s (settings card)", v);
    else snprintf(b, n, "%s (card)", v);
}
static void put(char *d, const char *s) { snprintf(d, WT, "%s", s ? s : ""); }
/* a text longer than its layout (max characters): cut on a whole UTF-8 character, an ellipsis at the end */
static void fit(char *b, int max)
{
    int ch = 0, i = 0, cut = -1;
    if (max <= 0) return;
    for (; b[i]; i++) {
        if (((unsigned char)b[i] & 0xc0) == 0x80) continue;
        if (ch == max - 1) cut = i;
        ch++;
    }
    if (ch <= max || cut < 0 || cut + 4 > WT) return;
    memcpy(b + cut, "\xe2\x80\xa6", 4);              /* "…" + NUL */
}

/* the keep slots, in one fixed order (tags()); want() fills the same order */
static void kbr(uint32_t t, int own) { if (t && g_k.nbr < K_BR) { g_k.br_own[g_k.nbr] = (uint8_t)own; g_k.br_tag[g_k.nbr++] = t; } }
static void kst(uint32_t t, int own) { if (t && g_k.nst < K_ST) { g_k.st_own[g_k.nst] = (uint8_t)own; g_k.st_tag[g_k.nst++] = t; } }
static void ktx(uint32_t l) { if (l && l != 0xffffffffu && g_k.ntx < K_TX) g_k.tx[g_k.ntx++] = l; }
static const int k_rown[6] = { OWN_EF, OWN_EF, OWN_E6, OWN_EF, OWN_F0, OWN_E6 };
static void tags(void)
{
    g_k.nbr = g_k.nst = g_k.ntx = 0;
    for (int r = 0; r < 6; r++) { kbr(M->row[r].show_br, k_rown[r]); kbr(M->row[r].sw, k_rown[r]); }       /* br 0..11 */
    kbr(M->back_glow, OWN_E6);                                                                              /* 10 */
    kbr(M->box[0].open_br, OWN_EF); kbr(M->box[1].open_br, OWN_E6);                                         /* 11, 12 */
    kbr(M->lit_show, OWN_EF); kbr(M->lit_sw, OWN_EF);                                                       /* 13, 14 */
    for (int b = 0; b < 2; b++) for (int k = 0; k < M->box[b].n && k < 6; k++) {                           /* 15.. */
        kbr(M->box[b].slot[k].show_br, b ? OWN_E6 : OWN_EF); kbr(M->box[b].slot[k].check_br, b ? OWN_E6 : OWN_EF);
    }
    for (int r = 0; r < 6; r++) { for (int i = 0; i < 3; i++) kst(M->row[r].bg[i], k_rown[r]); }          /* st 0..17 */
    for (int r = 0; r < 6; r++) { kst(M->row[r].tick[0], k_rown[r]); kst(M->row[r].tick[1], k_rown[r]); }
    for (int i = 0; i < 3; i++) kst(M->lit_bg[i], OWN_EF);
    for (int b = 0; b < 2; b++) for (int k = 0; k < M->box[b].n && k < 6; k++) {
        kst(M->box[b].slot[k].bg, b ? OWN_E6 : OWN_EF);
        kst(M->box[b].slot[k].tick[0], b ? OWN_E6 : OWN_EF); kst(M->box[b].slot[k].tick[1], b ? OWN_E6 : OWN_EF);
    }
    ktx(M->title);                                                                                          /* tx 0 */
    for (int r = 0; r < 6; r++) { ktx(M->row[r].txt[0]); ktx(M->row[r].txt[1]); }
    ktx(M->lit_txt[0]); ktx(M->lit_txt[1]);
    for (int k = 0; k < 4; k++) ktx(M->box[0].slot[k].txt);
    for (int k = 0; k < NCH; k++) ktx(M->box[1].slot[k].txt);
}
static int ibr(uint32_t t) { for (int i = 0; i < g_k.nbr; i++) if (g_k.br_tag[i] == t) return i; return -1; }
static int ist(uint32_t t) { for (int i = 0; i < g_k.nst; i++) if (g_k.st_tag[i] == t) return i; return -1; }
static int itx(uint32_t l) { for (int i = 0; i < g_k.ntx; i++) if (g_k.tx[i] == l) return i; return -1; }
static void wbr(uint32_t t, int v) { int i = ibr(t); if (i >= 0) g_w.br[i] = v; }
static void wst(uint32_t t, int v) { int i = ist(t); if (i >= 0) g_w.st[i] = v; }
static void wtx(uint32_t l, const char *s) { int i = itx(l); if (i >= 0) { put(g_w.tx[i], s); g_w.tx_keep[i] = 0; } }

static void want(uint32_t now)
{
    char b[WT];
    for (int i = 0; i < K_BR; i++) g_w.br[i] = -1;
    for (int i = 0; i < K_ST; i++) g_w.st[i] = -1;
    for (int i = 0; i < K_TX; i++) { g_w.tx_keep[i] = 1; g_w.tx[i][0] = 0; }
    for (int r = 0; r < 6; r++) {
        const struct hmi_page_row *R = &M->row[r];
        int held = g_held == r + 1;
        wbr(R->show_br, r < 5 || kbd_on());               /* row 6 only with the keyboard (no wcp-vwkbd-off) */
        for (int i = 0; i < 3; i++) wst(R->bg[i], 0);
        if (r == 1 || r == 2) wbr(R->sw, ro(r) ? 2 : held ? 1 : 0);       /* drop-down arrow: 2 = VW's grey (read-only) */
        else wbr(R->sw, held ? 1 : 0);
    }
    int t1 = g_in.wl_on ? 1 : 0, t4 = cur(3) > 0 ? 1 : 0;
    wst(M->row[0].tick[0], t1); wst(M->row[0].tick[1], t1);
    wst(M->row[3].tick[0], t4); wst(M->row[3].tick[1], t4);
    wbr(M->back_glow, g_held == 0 ? 1 : 0);
    wbr(M->box[0].open_br, g_box == 1); wbr(M->box[1].open_br, g_box == 2);
    wbr(M->lit_show, 1); wbr(M->lit_sw, 0);
    for (int i = 0; i < 3; i++) wst(M->lit_bg[i], 0);
    for (int bx = 0; bx < 2; bx++) {
        int n = bx ? NCH : 4, sel = -1, c = cur(bx ? 2 : 1);
        for (int k = 0; k < n; k++) if ((bx ? k_channel[k] : k_standby[k]) == c) sel = k;
        for (int k = 0; k < M->box[bx].n && k < 6; k++) {
            const struct hmi_page_slot *S = &M->box[bx].slot[k];
            wbr(S->show_br, k < n);
            if (k >= n) continue;               /* a hidden slot: its own values (it does not show) */
            wbr(S->check_br, g_held == 10 * (bx + 1) + k ? 1 : 0);
            wst(S->bg, 0);
            wst(S->tick[0], k == sel); wst(S->tick[1], k == sel);
        }
    }
    /* texts */
    if (g_note_until && (int32_t)(g_note_until - now) > 0 && g_note[0]) snprintf(b, sizeof b, "Wireless CarPlay \xc2\xb7 %s", g_note);
    else snprintf(b, sizeof b, "Wireless CarPlay");
    wtx(M->title, b);
    if (g_in.wl_busy) snprintf(b, sizeof b, "Wireless CarPlay \xc2\xb7 %s", g_in.wl_on ? "turning on\xe2\x80\xa6" : "turning off\xe2\x80\xa6");
    else snprintf(b, sizeof b, "Wireless CarPlay \xc2\xb7 %s", g_in.carname[0] ? g_in.carname : "RCD330 AIR");
    fit(b, hmi_lit_max(M->row[0].txt[0]));
    wtx(M->row[0].txt[0], b);
    wtx(M->row[1].txt[0], "Keep connected:"); value_txt(1, b, sizeof b, M->row[1].txt[1]); wtx(M->row[1].txt[1], b);
    wtx(M->lit_txt[0], "Keep connected:"); wtx(M->lit_txt[1], b);
    wtx(M->row[2].txt[0], "Wi-Fi channel:"); value_txt(2, b, sizeof b, M->row[2].txt[1]); wtx(M->row[2].txt[1], b);
    if (g_in.src[2] == 2 && cur(3) <= 0) wtx(M->row[3].txt[0], "Log page off (settings card)");
    else if (g_in.cardtest) wtx(M->row[3].txt[0], "Log page on the iPhone (card test mode)");
    else wtx(M->row[3].txt[0], "Log page on the iPhone (car.local)");
    wtx(M->row[4].txt[0], "Reset settings");
    if (kbd_on()) {                                     /* the car name row: VW's keyboard */
        snprintf(b, sizeof b, "Car name: %s", g_in.carname[0] ? g_in.carname : "RCD330 AIR");
        fit(b, hmi_lit_max(M->row[5].txt[0]));
        wtx(M->row[5].txt[0], b);
    }
    static const char *const ks[4] = { "Off (slower start)", "1 min", "2 min", "5 min" };
    for (int k = 0; k < 4; k++) wtx(M->box[0].slot[k].txt, ks[k]);
    wtx(M->box[1].slot[0].txt, "Automatic");
    for (int k = 1; k < NCH; k++) { char c[8]; snprintf(c, sizeof c, "%d", k_channel[k]); wtx(M->box[1].slot[k].txt, c); }
}

/* ---- under the lock ---- */
static uint32_t slot_hash(uint32_t layout)
{
    uint32_t h = 2166136261u;
    hmi_lit_read(layout, g_tw, TXT_W);
    for (int i = 0; i < TXT_W && g_tw[i]; i++) { h ^= (uint32_t)g_tw[i]; h *= 16777619u; }
    return h;
}
static int keep_read(void)
{
    for (int i = 0; i < g_k.nbr; i++) g_k.br[i] = hmi_br_get(g_k.br_tag[i]);
    for (int i = 0; i < g_k.nst; i++) g_k.st[i] = hmi_st_get(g_k.st_tag[i]);
    int at = 0;
    for (int i = 0; i < g_k.ntx; i++) {
        g_k.tx_id[i] = hmi_lit_id(g_k.tx[i]);
        hmi_lit_read(g_k.tx[i], g_tw, TXT_W);
        int n = 0, ok = 1;
        while (n < TXT_W && g_tw[n]) { if ((uint32_t)g_tw[n] > 0xffffu) ok = 0; n++; }
        if (g_k.tx_id[i] != -1) n = 0;
        ok = ok && at + n <= POOL;
        for (int k = 0; ok && k < n; k++) g_pool[at + k] = (uint16_t)g_tw[k];
        g_k.tx_ok[i] = ok; g_k.tx_at[i] = at; g_k.tx_len[i] = n;
        if (ok) at += n;
        g_k.mine_ok[i] = 0;
    }
    for (int i = 0; i < g_k.nbr; i++) if (g_k.br[i] < 0) return 0;
    for (int i = 0; i < g_k.nst; i++) if (g_k.st[i] < 0) return 0;
    for (int i = 0; i < g_k.ntx; i++) if (!g_k.tx_ok[i]) return 0;
    return 1;
}
static int write_want(void)
{
    int n = 0;
    for (int i = 0; i < g_k.nbr; i++) if (g_w.br[i] >= 0 && hmi_br_get(g_k.br_tag[i]) != g_w.br[i]) { hmi_br_set(g_k.br_tag[i], g_w.br[i]); n++; }
    for (int i = 0; i < g_k.nst; i++) if (g_w.st[i] >= 0 && hmi_st_get(g_k.st_tag[i]) != g_w.st[i]) { hmi_st_set(g_k.st_tag[i], g_w.st[i]); n++; }
    for (int i = 0; i < g_k.ntx; i++) {
        if (g_w.tx_keep[i] || !g_k.tx_ok[i]) continue;
        link_wide(g_w.tx[i], g_tw, TXT_W);
        if (hmi_lit_id(g_k.tx[i]) == -1 && hmi_lit_same(g_k.tx[i], g_tw)) continue;
        hmi_lit_set(g_k.tx[i], g_tw);
        g_k.mine[i] = slot_hash(g_k.tx[i]);
        g_k.mine_ok[i] = 1;
        n++;
    }
    return n;
}
static void keep_back(int taken)   /* taken: the OWN_* bits of the VW page that took layer 4 (its pieces are its own) */
{
    ST.pg_restores++;
    for (int i = 0; i < g_k.nbr; i++) if (g_k.br[i] >= 0 && !(g_k.br_own[i] & taken)) hmi_br_set(g_k.br_tag[i], g_k.br[i]);
    for (int i = 0; i < g_k.nst; i++) if (g_k.st[i] >= 0 && !(g_k.st_own[i] & taken)) hmi_st_set(g_k.st_tag[i], g_k.st[i]);
    for (int i = 0; i < g_k.ntx; i++) {
        if (!g_k.mine_ok[i]) continue;
        if (hmi_lit_id(g_k.tx[i]) != -1 || slot_hash(g_k.tx[i]) != g_k.mine[i]) { g_k.mine_ok[i] = 0; continue; }   /* a page's own since */
        if (g_k.tx_id[i] != -1) hmi_lit_set_id(g_k.tx[i], g_k.tx_id[i]);
        else {
            for (int k = 0; k < g_k.tx_len[i]; k++) g_tw[k] = (wchar_t)g_pool[g_k.tx_at[i] + k];
            g_tw[g_k.tx_len[i]] = 0;
            hmi_lit_set(g_k.tx[i], g_tw);
        }
        g_k.mine_ok[i] = 0;
    }
}
/* the layout (VW's values on the borrowed pieces), as list.c */
static int lay_get(int i, uint32_t *v)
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
static int lay_set(int i, uint32_t v)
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
static int lay_open(void)               /* all of them or none */
{
    for (int i = 0; i < g_lay_n; i++) {
        g_lay[i].wrote = 0;
        if (lay_get(i, &g_lay[i].old)) { ST.pg_lay = 1000u + (uint32_t)i; return 0; }
    }
    uint32_t n = 0;
    for (int i = 0; i < g_lay_n; i++)
        if (g_lay[i].old != g_lay_val[i] && !lay_set(i, g_lay_val[i])) { g_lay[i].wrote = 1; n++; }
    ST.pg_lay = n;
    return 1;
}
static int lay_fix(void)
{
    int n = 0;
    for (int i = 0; i < g_lay_n; i++) {
        uint32_t v;
        if (g_lay[i].wrote && !lay_get(i, &v) && v != g_lay_val[i] && !lay_set(i, g_lay_val[i])) n++;
    }
    return n;
}
static void lay_back(int taken)
{
    for (int i = g_lay_n - 1; i >= 0; i--) {
        uint32_t v;
        if (!g_lay[i].wrote) continue;
        g_lay[i].wrote = 0;
        if (g_lay_own[i] & taken) continue;                        /* the VW page that took the layer lays it out */
        if (lay_get(i, &v) || v != g_lay_val[i]) continue;         /* changed since: not ours to undo */
        lay_set(i, g_lay[i].old);
    }
}

/* ---- open / close ---- */
static int l4(void) { return hmi_layer(M->layer); }
static int owner_of(int scr)            /* the OWN_* bit of a template screen, 0 another screen */
{
    return scr == M->tmpl[0] ? OWN_E6 : scr == M->tmpl[1] ? OWN_EF : scr == M->tmpl[2] ? OWN_F0 : 0;
}
static void undo_now(int taken)
{
    if (!g_undo.on) return;
    g_undo.on = 0;
    keep_back(taken);
    lay_back(taken);
}
static void do_open(uint32_t now, int l1)
{
    g_box = 0; g_held = -1; g_press.on = 0; g_note_until = 0;
    hmi_lock();
    int s4 = l4();
    if (hmi_layer(1) < 0 || (s4 >= 0 && s4 != M->scr)) { hmi_unlock(); ST.pg_open_fail++; return; }
    undo_now(0);
    tags();
    if (!keep_read()) { hmi_unlock(); ST.pg_open_fail++; return; }
    if (!lay_open()) { hmi_unlock(); ST.pg_open_fail++; return; }   /* (nothing of the layout written) */
    want(now);
    write_want();
    hmi_show(M->scr);
    hmi_unlock();
    g_state = PG_OPENING; g_t_show = g_t_write = now; g_l1_open = l1;
    g_pop = 0;
    if (!g_keep_due) { g_restart_due = 0; g_due_seq = -1; }
    g_keep_due = 0;
    for (int k = 0; k < 4; k++) { g_vis[k] = -1; g_pk[k].on = 0; }
    ST.pg_opens++; ST.pg_state = PG_OPENING;
    publish_live();
}
static void do_close(int why, int taken)
{
    if (g_state == PG_CLOSED) return;
    link_tags_live2(1, 0, 0);
    hmi_lock();
    int s4 = l4(), up = s4 == M->scr || g_state == PG_OPENING;
    if (up && !taken && why != PC_OFF) {
        /* hide only; values back once our screen has left layer 4 (page_undo) */
        g_held = -1; g_press.on = 0; g_box = 0;
        want(os_now_ms());
        write_want();
        hmi_hide(M->scr);
        hmi_frame(g_l1_open, -1);
        g_undo.on = 1; g_undo.t = os_now_ms();
    } else {
        if (up) hmi_hide(M->scr);
        g_undo.on = 1;
        undo_now(taken);
    }
    hmi_unlock();
    g_state = PG_CLOSED; g_held = -1; g_press.on = 0; g_box = 0;
    for (int k = 0; k < 4; k++) g_pk[k].on = 0;
    g_t_closed = os_now_ms(); g_eng_seen = 0;
    if (g_pop == PG_POP_RESET) g_pop = 0;       /* the Reset question goes with the page */
    ST.pg_closes++; ST.pg_close_why = (uint32_t)why; ST.pg_state = PG_CLOSED;
    publish_live();
}
static void rewrite(uint32_t now)
{
    want(now);
    hmi_lock();
    if (l4() == M->scr || g_state == PG_OPENING) { int n = write_want() + lay_fix(); if (n) hmi_frame(g_l1_open, M->scr); }
    hmi_unlock();
    g_t_write = now;
    publish_live();
}

void page_want_open(void) { if (g_on) { g_want_open = 1; g_t_want = os_now_ms(); g_keep_due = 0; } }
void page_want_reopen(void) { page_want_open(); g_keep_due = g_on; }
void page_off(void)
{
    g_want_open = 0;
    if (!M || !g_on) return;
    do_close(PC_OFF, 0);
    if (g_undo.on) { hmi_lock(); undo_now(owner_of(l4())); hmi_unlock(); }
}
int page_undo(uint32_t now)
{
    if (!M || !g_undo.on) return 0;
    int s4 = l4();
    { int32_t ua = (int32_t)(now - g_undo.t); if (s4 == M->scr ? ua < (int32_t)PG_SHOW_MS : s4 < 0 && ua < (int32_t)PG_UNDO_MS) return 1; }
    hmi_lock();
    s4 = l4();
    if (s4 == M->scr && g_state == PG_CLOSED) hmi_hide(M->scr);
    undo_now(owner_of(s4));
    hmi_unlock();
    return 0;
}
/* the engineering-page guard: VW's engineering page 49 shares screen 0x31 (record + gate word always on flash): our
 * screen up while the page is closed is hidden (every mode, page switch on or off) */
void page_guard(uint32_t now)
{
    const struct hmi_page_map *m = hmi_page_map();
    if (!m || g_state != PG_CLOSED || now - g_t_closed < PG_GUARD_MS || hmi_layer(m->layer) != m->scr) { g_eng_seen = 0; return; }
    if (!g_eng_seen) { g_eng_seen = 1; g_eng_t = now; return; }
    if (now - g_eng_t < PG_GUARD_SEEN_MS) return;
    hmi_lock();
    if (hmi_layer(m->layer) == m->scr) hmi_hide(m->scr);
    hmi_unlock();
    ST.pg_eng++;
    g_eng_seen = 0; g_t_closed = now;
}

/* ---- requests ---- */
/* the car name from VW's keyboard: lowercase hex of its UTF-8 (run.sh stores it in /pss2/wcp/carname), carried in
 * every request until run.sh answered the one that brought it (a request not read yet is replaced by the next one) */
static char g_vname[84];
static int g_vname_on;
static struct { int on, seq; uint32_t t; } g_pkn;
static void send_set(int key, int val)
{
    char b[200];
    int n;
    if (++g_seq > 99999) g_seq = 1;
    if (key >= 1 && key <= 3) g_vis[key] = val;   /* cumulative per visit: a request run.sh had not read yet is replaced by this one */
    n = snprintf(b, sizeof b, "set %d", g_seq);
    if (g_vis[1] >= 0) n += snprintf(b + n, sizeof b - (size_t)n, " standby=%d", g_vis[1]);
    if (g_vis[2] > 0) n += snprintf(b + n, sizeof b - (size_t)n, " channel=%d", g_vis[2]);
    else if (g_vis[2] == 0) n += snprintf(b + n, sizeof b - (size_t)n, " channel=auto");
    if (g_vis[3] >= 0) n += snprintf(b + n, sizeof b - (size_t)n, " logpage=%s", g_vis[3] > 0 ? "on" : "off");
    if (g_vname_on) snprintf(b + n, sizeof b - (size_t)n, " carname=%s", g_vname);
    if (os_request("request-set", b)) {
        snprintf(g_note, sizeof g_note, "not saved"); g_note_until = os_now_ms() + PG_NOTE_MS; ST.pg_req_fail++;
        if (key >= 1 && key <= 3) g_vis[key] = -1; else g_vname_on = 0;
        return;
    }
    if (g_vname_on) { g_pkn.on = 1; g_pkn.seq = g_seq; g_pkn.t = os_now_ms(); }
    for (int k = 1; k <= 3; k++) if (g_vis[k] >= 0) { g_pk[k].on = 1; g_pk[k].val = g_vis[k]; g_pk[k].seq = g_seq; g_pk[k].t = os_now_ms(); }
    if (g_vis[1] >= 0 || g_vis[2] >= 0 || g_vname_on) g_due_seq = g_seq;   /* (the name: for the Wi-Fi name) */
    ST.pg_reqs++;
}
static void send_reset(void)
{
    char b[32];
    if (++g_seq > 99999) g_seq = 1;
    snprintf(b, sizeof b, "reset %d", g_seq);
    if (os_request("request-set", b)) { snprintf(g_note, sizeof g_note, "not reset"); g_note_until = os_now_ms() + PG_NOTE_MS; ST.pg_req_fail++; return; }
    for (int k = 0; k < 4; k++) { g_vis[k] = -1; g_pk[k].on = 0; }
    g_due_seq = g_seq;
    ST.pg_reqs++;
}

/* ---- pop-ups (core.c shows them: PV_SETRESET over the page, PV_SETRESTART after a Back) ---- */
int page_pop(void)
{
    if (g_pop_after && os_now_ms() - g_pop_after_t > PG_ASK_MS) g_pop_after = 0;   /* not minutes later */
    return g_pop ? g_pop : g_pop_after;
}
void page_np(int up) { up = up != 0; if (up != g_np_up) { g_np_up = up; if (g_state != PG_CLOSED) publish_live(); } }
void page_pop_shown(int kind) { if (kind == PG_POP_RESTART) { g_pop_after = 0; g_pop = 0; } }
void page_pop_answer(int kind, int yes)
{
    if (kind == PG_POP_RESET) { g_pop = 0; if (yes) send_reset(); publish_live(); }
    else if (kind == PG_POP_RESTART) { g_pop = 0; g_pop_after = 0; if (yes) { link_wl_restart(); ST.pg_restarts++; } }
}
void page_kbd_name(const char *utf8)
{
    static const char hx[] = "0123456789abcdef";
    int n = 0;
    for (const unsigned char *u = (const unsigned char *)utf8; *u && n + 2 < (int)sizeof g_vname; u++) { g_vname[n++] = hx[*u >> 4]; g_vname[n++] = hx[*u & 15]; }
    g_vname[n] = 0;
    if (!strcmp(utf8, g_in.carname) && !g_vname_on) return;   /* unchanged: nothing to store */
    g_vname_on = 1;
    send_set(4, 0);
}
void page_pop_drop(void) { g_pop = 0; g_pop_after = 0; if (g_state != PG_CLOSED) publish_live(); }

int page_tick(uint32_t now, const struct page_in *in, int l1)
{
    if (!M || !g_on) return 0;
    int changed = in->gen != g_gen;
    if (changed) { g_in = *in; g_gen = in->gen; }
    if (g_seq == 0 && g_in.ack_seq > 0) g_seq = g_in.ack_seq;   /* after an hmi restart: run.sh's last answer is not ours */
    if (changed && g_due_seq >= 0 && g_in.ack_seq == g_due_seq) { if (g_in.ack_ok) g_restart_due = 1; g_due_seq = -1; }
    for (int k = 1; k <= 3; k++) {
        if (!g_pk[k].on || (g_in.ack_seq != g_pk[k].seq && now - g_pk[k].t < PG_PEND_MS)) continue;
        if (g_in.ack_seq == g_pk[k].seq && !g_in.ack_ok) { snprintf(g_note, sizeof g_note, "not saved"); g_note_until = now + PG_NOTE_MS; g_vis[k] = -1; }
        g_pk[k].on = 0; changed = 1;
    }
    if (g_pkn.on && (g_in.ack_seq == g_pkn.seq || now - g_pkn.t >= 3 * PG_PEND_MS)) {   /* the name's answer */
        if (g_in.ack_seq != g_pkn.seq || !g_in.ack_ok) { snprintf(g_note, sizeof g_note, "car name not saved"); g_note_until = now + PG_NOTE_MS; }
        g_pkn.on = 0; g_vname_on = 0; changed = 1;
    }
    if (g_want_open) {
        /* the Wireless pop-up's hide lands first (a show and a hide in one frame: order unknown) */
        if (g_state == PG_CLOSED && hmi_layer(hmi_np_layer()) >= 0 && now - g_t_want < PG_POPWAIT_MS) return 1;
        if (g_state == PG_CLOSED && g_undo.on && l4() == M->scr && (int32_t)(now - g_undo.t) < (int32_t)PG_SHOW_MS) return 1;
        g_want_open = 0;
        if (g_state == PG_CLOSED && l1) do_open(now, l1);
        return g_state != PG_CLOSED;
    }
    if (g_state == PG_CLOSED) return g_pop_after != 0;
    int s4 = l4();
    if (g_state == PG_OPENING) {
        if (s4 == M->scr) { g_state = PG_OPEN; ST.pg_state = PG_OPEN; }
        else if (now - g_t_show > PG_SHOW_MS) { do_close(PC_NOSHOW, 0); ST.pg_open_fail++; return 0; }
    } else if (s4 != M->scr) { do_close(PC_TAKEN, s4 >= 0 ? (owner_of(s4) ? owner_of(s4) : 0) : 0); return 0; }
    if (l1 != g_l1_open) {
        if (!l1) { do_close(PC_L1, 0); return 0; }
        g_l1_open = l1;                         /* App-Connect's page swap: the page stays */
        changed = 1;
    }
    if (changed || now - g_t_write >= PG_REWRITE_MS || (g_note_until && (int32_t)(now - g_note_until) >= 0)) {
        if (g_note_until && (int32_t)(now - g_note_until) >= 0) g_note_until = 0;
        rewrite(now);
    }
    return 1;
}

/* ---- presses (link thread; the hook queued only live tags, events 1 and 3) ---- */
static int what_of(const struct link_ev *e)   /* -1 not ours; 0 Back, 1-4 rows, 5 Reset (catch-all on row 5), 6 nothing,
                                                 7 Car name (catch-all on row 6: the keyboard opens from the touch hook),
                                                 10+k / 20+k slots, 30 / 31 a box's tap-outside */
{
    uint32_t t = e->tag & 0x7fffffffu;
    if (t == M->back_touch) return 0;
    for (int r = 0; r < 4; r++) if (t == M->row[r].touch) return r + 1;
    for (int b = 0; b < 2; b++) {
        for (int k = 0; k < (b ? NCH : 4); k++) if (t == M->box[b].slot[k].touch) return 10 * (b + 1) + k;
        if (t == M->box[b].out) return 30 + b;
    }
    if (t == M->catch_tag) {
        if (hmi_layer(hmi_np_layer()) >= 0) return 6;      /* a pop-up is up: its own tap-outside, never Reset */
        if (kbd_on() && (int)e->x >= R6_X0 && (int)e->x < R6_X1 && (int)e->y >= R6_Y0 && (int)e->y < R6_Y1) return 7;
        return (int)e->x >= R5_X0 && (int)e->x < R5_X1 && (int)e->y >= R5_Y0 && (int)e->y < R5_Y1 ? 5 : 6;
    }
    return -1;
}
int page_press(const struct link_ev *e, uint32_t now)
{
    if (!M || !g_on) return 0;
    int w = what_of(e);
    if (w < 0) return 0;
    if (g_state == PG_CLOSED || g_pop) return 1;
    int type = (uint8_t)e->e, outside = ((e->tag | e->e) & 0x80000000u) != 0;
    if (type == 1) {
        g_press.on = 1; g_press.what = w; g_press.x = e->x; g_press.y = e->y;
        if (w <= 5 || (w >= 10 && w < 30)) { g_held = w; rewrite(now); }
        else if (w == 7) { g_held = 6; rewrite(now); }
        return 1;
    }
    if (type != 3) return 1;
    int had = g_press.on && g_press.what == w;
    int dx = had ? (int)e->x - (int)g_press.x : 0, dy = had ? (int)e->y - (int)g_press.y : 0;
    g_press.on = 0; g_held = -1;
    int tap = had && !outside && dx <= TAP_PX && dx >= -TAP_PX && dy <= TAP_PX && dy >= -TAP_PX;
    if (w == 30 || w == 31) { if (had) { g_box = 0; } rewrite(now); return 1; }   /* a box's tap-outside closes it */
    if (!tap) { rewrite(now); return 1; }
    ST.pg_taps++;
    switch (w) {
    case 0:                                     /* Back: the restart question if a change waits for one */
        if (g_restart_due && g_in.running) { g_pop_after = PG_POP_RESTART; g_pop_after_t = now; }
        do_close(PC_BACK, 0);
        return 1;
    case 1: if (!g_in.wl_busy) link_wl_set(!g_in.wl_on); break;
    case 2: if (!ro(1)) g_box = 1; break;
    case 3: if (!ro(2)) g_box = 2; break;
    case 4: if (!ro(3)) send_set(3, cur(3) > 0 ? 0 : 1); break;
    case 5: if (!g_in.cardtest) { g_pop = PG_POP_RESET; } break;
    case 7: break;                              /* the keyboard: kbd_touch on hmi's touch thread asked for it */
    default:
        if (w >= 10 && w < 14) { int v = k_standby[w - 10]; if (v != cur(1)) send_set(1, v); g_box = 0; }
        else if (w >= 20 && w < 20 + NCH) { int v = k_channel[w - 20]; if (v != cur(2)) send_set(2, v); g_box = 0; }
        break;
    }
    rewrite(now);
    return 1;
}

/* ---- settings-state (run.sh): "key=value [src=default|screen|card]" lines; v=1, mode=, ack=<seq> ok|... ---- */
static int pg_atoi(const char *s) { int v = 0, n = 0; while (*s >= '0' && *s <= '9' && n++ < 9) v = v * 10 + (*s++ - '0'); return v; }
static const char *pg_has(const char *h, const char *w)   /* (mini.c has no strstr) */
{
    size_t n = strlen(w);
    for (; *h; h++) if (!strncmp(h, w, n)) return h;
    return 0;
}
static int src_of(const char *l)
{
    const char *s = pg_has(l, " src=");
    if (!s) return 0;
    s += 5;
    return !strncmp(s, "card", 4) ? 2 : !strncmp(s, "screen", 6) ? 1 : 0;
}
void page_parse(const char *text, struct page_in *in)
{
    in->known = 0; in->standby = in->channel = in->logpage = -1; in->src[0] = in->src[1] = in->src[2] = 0;
    in->cardtest = 0; in->ack_seq = -1; in->ack_ok = 0;
    if (!text) return;
    for (const char *l = text; *l; ) {
        const char *e = strchr(l, '\n');
        int n = e ? (int)(e - l) : (int)strlen(l);
        char b[96];
        { int k = n < 95 ? n : 95; memcpy(b, l, (size_t)k); b[k] = 0; }
        if (!strncmp(b, "v=1", 3)) in->known = 1;
        else if (!strncmp(b, "mode=", 5)) in->cardtest = !strncmp(b + 5, "cardtest", 8);
        else if (!strncmp(b, "ack=", 4)) { in->ack_seq = pg_atoi(b + 4); in->ack_ok = pg_has(b, " ok") != 0; }
        else if (!strncmp(b, "standby=", 8)) { in->standby = pg_atoi(b + 8); in->src[0] = src_of(b); }
        else if (!strncmp(b, "channel=", 8)) { in->channel = !strncmp(b + 8, "auto", 4) ? 0 : pg_atoi(b + 8); in->src[1] = src_of(b); }
        else if (!strncmp(b, "logpage=", 8)) { in->logpage = !strncmp(b + 8, "on", 2) ? 1 : 0; in->src[2] = src_of(b); }
        l += n; if (*l) l++;
    }
}
