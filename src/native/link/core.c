/* The native link's logic: the native pop-ups and the Phones list (list.c):
 * Phones opens the list, its magnifier our Add phone pop-up, a bin our Forget? confirm.
 *
 * One thread (link_main) and one hook (link_touch). The text rules are wcpui/panel.h's, unchanged (PANEL_DIR).
 * + mark.c: the add-on's phone mark and page-113 skip (mark_tick each round once hmi draws).
 * Everything it does to hmi goes through link.h's hmi_* calls; files and sockets through os_*. */
#include "link.h"
#include "panel.h"
#include "buildinfo.h"
#define UI_MAX_PHONES 8
#include "early.h"                  /* the saved phone list while wcpd is not running */
#include "np_types.h"   /* npop.h's request (os_hmi.c has npop.h itself) */
#include "npanel.h"     /* the add-on's pop-up texts and button actions, unchanged */

#define UI_STATE "/tmp/run/wcp/ui-state"
#define SYS_STATE "/tmp/run/wcp/sys-state"
#define P_BUILD_INFO "/opt/wcp/build-info"
#define P_NOLINK "/pss2/wcpui/nolink"
#define P_WIRELESS_FLAG "/tmp/wcp/wireless-session"
/* the card switches of these parts are gone (each part is proven on the car):
 * wcp-cablestock, wcp-nonativepop, wcp-listpages, wcp-stockdisconnect (the add-on's),
 * listoff (wcp-list-off), ndiscoff, linkaddoff, linkfboff, linkcbloff, linkpickoff. Each part is simply on. */
#define P_PHONES "/pss2/wcp/phones"                         /* wcpd's saved list (early.h) */
#define P_MODE "/pss2/wcp/mode"                             /* first line "normal": every-start mode */
/* the off switches left (each default ON, written by a card through run.sh, cleared by every WCPFULL flash), read
 * every OPTS_MS (act within 2 s, no restart) unless said otherwise */
#define P_SETTINGSPAGEOFF "/pss2/wcpui/settingspage-off"   /* the settings page is ON by default; card wcp-settingspage-off turns it off (counts from the next start) */
#define SETTINGS_STATE "/tmp/run/wcp/settings-state"   /* run.sh's answer for the page */
#define P_VWKBDOFF "/pss2/wcpui/vwkbdoff"   /* card wcp-vwkbd-off: no Car name row, VW's keyboard never ours (kbd.c) */
/* a phone picked before wcpd answers (no ui-state yet): first in the saved list until wcpd's own word,
 * as the add-on's pick (full.c ui_act, early_state's prefer). */
static char g_pick[18];
static int g_pickon = 1;
static int g_kbd_ok;                    /* the keyboard's 5 sites are ours (hmi_kbd_ok) and the page runs */
static void link_pick(int act, const char *addr) { if (act == LA_SELECT && g_pickon) memcpy(g_pick, addr, sizeof g_pick); }

enum {
    TICK_IDLE_MS = 250, TICK_BUSY_MS = 100, GFX_FAST_MS = 60000, GFX_SLOW_MS = 1000,
    FILES_MS = 500, FILES_BUSY_MS = 250, OPTS_MS = 2000, BEAT_MS = 1000, BEAT_MISSES = 3,
    ACT_REPLY_MS = 3000, ACT_PENDING_MS = 120000, ACT_FORGET_MS = 5000, ACT_RETRY_MS = 500, RING = 32,
};

struct link_stats link_stats = { .magic = 0x4b4e494cu };
#define ST link_stats
/* the event ring: what happened in the link, one word each (seconds since the link's start << 16 | event
 * << 8 | value), the newest LINK_EVR_N; link.ld.in puts it right after link_stats (run.sh reads it from the stats
 * address + the stats length, hmiprep peek) and run.sh writes the new ones into native.log (card wcp-native.txt).
 * Written on the link thread only (link_act's callers included); run.sh's card wcp-linklog-off: not read. */
struct link_ring link_ring = { .magic = 0x474e4952u };     /* "RING" */
static uint32_t g_ev_t0;
static void ev(int e, int v);
/* the frame request checked as the add-on's (the alpha value followed and came back): a change into the
 * event ring (the failures so far when it stops following, 0 when it follows again); diagnostic only, nothing undone
 * (the add-on's trip; A9 not in the link) */
static void frame_ok(int ok)
{
    static int was = 1, bad;
    if (!ok && bad < 255) bad++;
    if (ok != was) { ev(EV_FRAME, ok ? 0 : bad); was = ok; }
}
static void ev(int e, int v)
{
    uint32_t h = link_ring.head;
    link_ring.ev[h % LINK_EVR_N] = ((os_now_ms() - g_ev_t0) / 1000u) << 16 | (uint32_t)(e & 0xff) << 8 | (uint32_t)(v & 0xff);
    __atomic_store_n(&link_ring.head, h + 1, __ATOMIC_RELEASE);
}
#define LOAD(v) __atomic_load_n(&(v), __ATOMIC_ACQUIRE)
#define STORE(v, x) __atomic_store_n(&(v), (x), __ATOMIC_RELEASE)

/* ---- the press queue: hmi's thread(s) write, the link thread reads ---- */
enum { NTAGS = 32 };                    /* the bar buttons' tag (slot 0); the Phones list's 12 live tags after it;
                                         * the settings page's 17 after those (bit per index: at most 32) */
_Static_assert(NTAGS <= 32, "the live masks are 32-bit");
static uint32_t g_tags[NTAGS];
static int g_ntags;                     /* 0 = the hook does nothing */
static int g_ntags_set;                 /* (link thread) filled so far; published to the hook as g_ntags */
static uint32_t g_live_q, g_live_c;     /* bit per list tag index: queued / clicked on a tap's release */
static struct { uint32_t tag, x, y; int on; } g_hp;     /* hmi's touch thread only: the last press on a list tag */
int link_tag_add(uint32_t tag)
{
    if (LOAD(g_ntags) || g_ntags_set >= NTAGS || !tag) return -1;     /* only before the hook runs */
    g_tags[g_ntags_set] = tag & 0x7fffffffu;
    return g_ntags_set++;
}
static uint32_t g_lq[2], g_lc[2];         /* the list's (0) and the page's (1) live bits (link thread) */
void link_tags_live2(int who, uint32_t queue, uint32_t click)
{
    g_lq[who & 1] = queue; g_lc[who & 1] = click;
    STORE(g_live_c, (g_lc[0] | g_lc[1]) & ~1u); STORE(g_live_q, (g_lq[0] | g_lq[1]) & ~1u);
}
void link_tags_live(uint32_t queue, uint32_t click) { link_tags_live2(0, queue, click); }
volatile int link_wake_word;           /* (also npop.h's wake() in os_hmi.c) */
#define g_wake link_wake_word
static volatile int g_ours_live;        /* our bar buttons are on the screen (not cable + wcp-cablestock) */
static volatile int g_p2hide;           /* our page-2 group hidden while VW's Disconnect is not
                                         * drawn (wireless connect): page-2 presses on our slots are ignored meanwhile */
struct ev { uint32_t seq, tag, x, y, e; };
static struct ev g_ring[RING];
static unsigned g_head, g_tail;

static int l1_now(void)
{
    int s = hmi_layer(1);
    return s == hmi_scr_a() ? 1 : s == hmi_scr_p() ? 2 : 0;
}

/* hmi's touch signal (every press of the radio), on hmi's thread: never waits, never prints. argv[1] -> the tag,
 * argv[2] -> x, y, event (1 press, 3 release; bit 31 released outside) (P: the activate hook). */
void link_touch(void **argv)
{
    int nt = LOAD(g_ntags), idx = -1;
    if (!nt) return;
    uint32_t tag = *(const uint32_t *)argv[1], t = tag & 0x7fffffffu;
    for (int i = 0; i < nt; i++) if (t == g_tags[i]) { idx = i; break; }
    if (idx < 0) {                          /* a button of our native pop-up (glow, click, the tap), as the add-on */
        hmi_np_note(tag, (const uint32_t *)argv[2]);
        return;
    }
    const uint32_t *d = (const uint32_t *)argv[2];
    if (idx > 0) {                          /* a list tag: presses and releases only, and only while it is live */
        uint32_t type = (uint8_t)d[2], m = 1u << idx;
        if (type != 1 && type != 3) return;
        if (!(LOAD(g_live_q) & m)) {        /* not live: as an untabled tag (the page's catch-all 0x00100003 is
                                             * also our pop-ups' tap-outside) */
            g_hp.on = 0;
            hmi_np_note(tag, d);
            return;
        }
        if (type == 1) { g_hp.tag = t; g_hp.x = d[0]; g_hp.y = d[1]; g_hp.on = 1; }
        else {                              /* the click on a tap's release (never on a drag or a release outside) */
            int dx = (int)(d[0] - g_hp.x), dy = (int)(d[1] - g_hp.y);
            int tap = g_hp.on && g_hp.tag == t && !((tag | d[2]) & 0x80000000u) && dx <= LINK_TAP_PX && dx >= -LINK_TAP_PX
                && dy <= LINK_TAP_PX && dy >= -LINK_TAP_PX;
            if (tap && (LOAD(g_live_c) & m)) {
                hmi_click();
                __atomic_add_fetch(&ST.l_clicks, 1, __ATOMIC_RELAXED);
            }
            /* the settings page's Car name row (the catch-all, by position): the keyboard is asked for HERE,
             * before hmi queues this release to its page thread, so VW's keyboard opens on this very tap (kbd.c) */
            if (tap && kbd_touch(t, d[0], d[1])) hmi_click();
            g_hp.on = 0;
        }
    }
    __atomic_add_fetch(&ST.presses, 1, __ATOMIC_RELAXED);
    unsigned h = LOAD(g_head);
    do {                                    /* claim a slot only if there is room (a full queue drops the press) */
        if (h - LOAD(g_tail) >= RING) { __atomic_add_fetch(&ST.dropped, 1, __ATOMIC_RELAXED); return; }
    } while (!__atomic_compare_exchange_n(&g_head, &h, h + 1, 0, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE));
    struct ev *e = &g_ring[h % RING];
    e->tag = tag; e->x = d[0]; e->y = d[1]; e->e = d[2];
    STORE(e->seq, h + 1);
    /* the radio's own key click on the press, on hmi's thread as a stock button does (P: add-on native_click) */
    if ((uint8_t)d[2] == 1 && idx == 0 && LOAD(g_ours_live)) { int l1 = l1_now(); if (l1 && !(l1 == 2 && LOAD(g_p2hide)) && pn_btn_at(l1, (int)d[0], PN_BAR_Y + 40) != BT_NONE) hmi_click(); }
    __atomic_add_fetch(&g_wake, 1, __ATOMIC_ACQ_REL);
    os_wake(&g_wake);
}

/* ---- actions: Select and Add phone wait for wcpd up to 2 min, newest wins; Forget waits 5 s, then
 * run.sh removes the phone itself (request-forget, never a late ui.sock call); Try again and cancel: now or never ---- */
enum { SL_WAIT, SL_FORGET, SL_NOW, NSLOT };
struct act { int act; char addr[18]; uint32_t t, try_t; };
static struct act g_q[NSLOT] = { { -1, "", 0, 0 }, { -1, "", 0, 0 }, { -1, "", 0, 0 } }, g_fly = { -1, "", 0, 0 };
static int g_fly_fd = -1;
static char g_fly_reply[64];
static int g_fly_n;

static const char *verb(int a)
{
    static const char *const v[] = { "select", "forget", "pair", "pair-cancel", "connect", "wireless-on", "wireless-off",
                                     "wireless-restart", "wireless-pause" };
    return a >= 0 && a <= LA_WL_PAUSE ? v[a] : 0;
}
static int act_line(const struct act *a, char *b, int n)
{
    return snprintf(b, (size_t)n, a->addr[0] ? "%s %s\n" : "%s\n", verb(a->act), a->addr);
}
static char g_req[24];                  /* the word of the last run.sh request written (for req_withdraw) */
void link_act(int act, const char *addr)
{
    if (!verb(act)) return;
    ev(EV_ACT, act);
    if (act >= LA_WL_ON) {                  /* run.sh's, at once (one line, written whole) */
        char b[48];
        snprintf(b, sizeof b, "%s\n", verb(act));
        ST.reqs++;
        snprintf(g_req, sizeof g_req, "%s", os_request("request", b) ? "" : verb(act));
        return;
    }
    int k = act == LA_SELECT || act == LA_PAIR ? SL_WAIT : act == LA_FORGET ? SL_FORGET : SL_NOW;
    struct act *q = &g_q[k];
    if (q->act >= 0) ST.acts_lost++;        /* a newer press replaces one still waiting */
    q->act = act;
    snprintf(q->addr, sizeof q->addr, "%s", addr && pn_is_addr(addr) ? addr : "");
    link_pick(act, q->addr);
    q->t = os_now_ms(); q->try_t = q->t - ACT_RETRY_MS;
    ST.acts++;
}
static void act_tick(uint32_t now)
{
    if (g_fly_fd >= 0) {                    /* the reply line, at most ACT_REPLY_MS */
        int n = os_recv(g_fly_fd, g_fly_reply + g_fly_n, (int)sizeof g_fly_reply - 1 - g_fly_n);
        if (n > 0) g_fly_n += n;
        g_fly_reply[g_fly_n] = 0;
        int done = strchr(g_fly_reply, '\n') || n == 0 || n == -2 || g_fly_n >= (int)sizeof g_fly_reply - 1;
        if (done || now - g_fly.t > ACT_REPLY_MS) {
            if (!strncmp(g_fly_reply, "ok", 2)) ST.acts_ok++;
            os_close(g_fly_fd); g_fly_fd = -1; g_fly.act = -1;
        }
        return;
    }
    for (int k = 0; k < NSLOT; k++) {
        struct act *q = &g_q[k];
        if (q->act < 0 || now - q->try_t < ACT_RETRY_MS) continue;
        q->try_t = now;
        char b[64];
        int n = act_line(q, b, sizeof b), fd = os_sock();
        if (fd >= 0 && os_send(fd, b, n) != n) { os_close(fd); fd = -1; }
        if (fd >= 0) {
            g_fly = *q; g_fly.t = now; q->act = -1;
            g_fly_fd = fd; g_fly_n = 0; g_fly_reply[0] = 0;
            return;
        }
        uint32_t limit = k == SL_WAIT ? ACT_PENDING_MS : k == SL_FORGET ? ACT_FORGET_MS : 0;
        if (now - q->t < limit) continue;   /* wcpd not there yet: waits */
        if (k == SL_FORGET) { ST.reqs++; if (os_request("request-forget", b)) ST.acts_lost++; else ST.acts_ok++; }
        else ST.acts_lost++;
        q->act = -1;
    }
}
static int act_busy(void) { return g_fly_fd >= 0 || g_q[0].act >= 0 || g_q[1].act >= 0 || g_q[2].act >= 0; }
/* request_withdraw: the Wireless wait ended without run.sh's answer: take our request back if
 * run.sh has not taken it yet (the file is still there and still holds our word), so a late handler cannot carry out a
 * tap the screen already gave up on. The link is the only writer of that file in a native start (the add-on is not in
 * hmi) and writes no second Wireless request while one is on its way (pn_native: repeat taps ignored), so this cannot
 * remove a newer one. run.sh reads and deletes it in one step (reqread): read first = it acts now, never later; gone
 * after its existence check = an empty word, ignored. */
static void req_withdraw(void)
{
    char b[48];
    if (g_req[0] && !os_read("/tmp/run/wcp/request", b, sizeof b)) {
        b[strcspn(b, "\r\n")] = 0;               /* (full.c's get(): the first line) */
        if (!strcmp(b, g_req) && !os_unrequest("request")) ST.reqs_back++;
    }
    g_req[0] = 0;
}

/* ---- the heartbeat (wcpd's addon_beat: Add phone reachable, page 115 up for our start) ---- */
static int g_hb = -1, g_backend, g_misses, g_sent_p115 = -1, g_sent_add = -1;
static uint32_t g_beat_t;
/* add= as the add-on's (full.c: "Add phone reachable"): wcpd's rule "new phones only through Add phone"
 * (WCP_ADDONLY, default; card wcp-alwaysvisible off) engages only with add=1. A change is sent at once (as full.c). */
static void beat_tick(uint32_t now, int p115, int add)
{
    char b[48];
    if (g_hb >= 0) {                        /* wcpd answers "ok" per line: read and dropped; closed = reconnect */
        int n;
        while ((n = os_recv(g_hb, b, sizeof b)) > 0) { }
        if (n == 0 || n == -2) { os_close(g_hb); g_hb = -1; }
    }
    if (now - g_beat_t < BEAT_MS && p115 == g_sent_p115 && add == g_sent_add) return;
    g_beat_t = now;
    if (g_hb < 0) g_hb = os_sock();
    int ok = 0;
    if (g_hb >= 0) {
        int n = snprintf(b, sizeof b, "addon add=%d p115=%d\n", add ? 1 : 0, p115 ? 1 : 0);
        ok = os_send(g_hb, b, n) == n;
        if (!ok) { os_close(g_hb); g_hb = -1; }
    }
    if (ok) { ST.beats++; g_sent_p115 = p115; g_sent_add = add; g_misses = 0; g_backend = 1; }
    else { ST.beat_fail++; if (++g_misses >= BEAT_MISSES) g_backend = 0; }   /* up at once, down after 3 misses */
}

/* ---- texts and switches ---- */
static void wide(const char *s, wchar_t *w) { pn_wide(s ? s : "", w, LW); }
struct want { wchar_t t[SL_N][LW]; int has[SL_N]; int br[BR_N]; };
static int g_br_last[BR_N] = { -1, -1, -1, -1, -1, -1 };
static int g_texts_ok;
static wchar_t g_si[LW];
static int g_si_has;

static void want_texts(const struct pn_sys *s, const struct pn_ui *u, int l1, int top, struct want *w)
{
    struct pn_ui e;
    struct pn_text t, t2;
    pn_effective(u, s, &e);
    int st1 = pn_state(1, s, &e), st2 = pn_state(2, s, &e);
    pn_texts(st1, s, &e, &t);
    pn_texts(st2, s, &e, &t2);
    if (st1 == SC_CABLE || st1 == SC_CABLECONN || st1 == SC_ANDROID) t.status = "";   /* the add-on's set_texts rules */
    if ((st1 == SC_CONNECTING || st1 == SC_ADDING) && e.pconn) t.status = "";
    memset(w, 0, sizeof *w);
    /* l1 == 0 (CarPlay on screen): the shared slots get the page that will appear next, page 2
     * with a phone connected (cable, or wcpd says connected), else page 1, so the first frames of page 2 after the App
     * key never show page 1's title or status */
    int pg = l1 ? l1 : ((pn_cable(s) || (u->there && u->state == ST_CONNECTED)) ? 2 : 1);
    wide(pg == 2 ? (st2 == SC_WIRELESS && t2.title ? t2.title : "") : t.title, w->t[SL_TITLE]);
    wide(t.sub, w->t[SL_SUB]);
    wide(t.sub2, w->t[SL_EXTRA]);
    /* a wireless start: VW shows page 2 before wcpd says connected (2-4 s with an empty
     * status line); the effective ui says connecting and no cable: the status slot says so (on page 2's first frame
     * through the hook's prepared page 2) */
    const char *s2 = t2.status;
    if (st2 == SC_NONE && e.there && e.state == ST_CONNECTING && !pn_cable(s)) s2 = "Connecting wirelessly\xe2\x80\xa6";
    wide(pg == 2 ? s2 : t.status, w->t[SL_STATUS]);
    wide(T_PHONES, w->t[SL_PHONES]);
    wide(T_WIRELESS, w->t[SL_WIRELESS]);
    for (int i = 0; i < SL_SI; i++) w->has[i] = 1;
    if (top == hmi_scr_sysinfo() && g_si_has) { memcpy(w->t[SL_SI], g_si, sizeof g_si); w->has[SL_SI] = 1; }
    int ours = !(pn_cable(s) && s->cablestock);      /* App-Connect exactly VW's only for a cable with wcp-cablestock */
    w->br[BR_A] = ours;
    w->br[BR_P] = ours && !(l1 == 2 && LOAD(g_p2hide));   /* Info alone until VW draws its Disconnect */
    w->br[BR_TITLE] = ours && t.title;
    w->br[BR_SUB] = ours && t.sub;
    w->br[BR_GLOW_PH] = w->br[BR_GLOW_WL] = -1;      /* the press code owns them */
}

/* ---- the page hook: link_draw runs on hmi's frame thread
 * right before VW draws (its one render call, VW's graphics lock held). When layer 1 changes it copies the texts and
 * switches this thread prepared for the page now there (g_prep), so the new page's first frame is already ours; on page
 * 2 it follows VW's Disconnect branch (58) in the same frame (no gap before VW's Disconnect shows); System information's row on its
 * entry. RAM only: no file, socket, clock, wait, engine show/hide, pop-up or list call; VW's setters (they re-take the
 * recursive lock) only for values that differ from the live ones (every setter call asks VW for one more render, so an
 * unconditional write would re-trigger the hook on every frame). Off (card wcp-pagehook-off = /pss2/wcpui/pagehookoff,
 * read every OPTS_MS; or a non-nesting lock): g_ph_on 0, the hook returns at once and this thread works without the hook
 * (incl. the pg prediction). ---- */
#define P_PAGEHOOKOFF "/pss2/wcpui/pagehookoff"
#define B58_TAG 0x0100003au             /* VW's Disconnect on App-Connect with a phone */
enum { PH_SL = SL_SI, PH_BR = BR_GLOW_PH };   /* the 6 slots before System information's row; BR_A, BR_P, BR_TITLE, BR_SUB */
struct prep { wchar_t t[3][PH_SL][LW]; int br[3][PH_BR]; int p2cond; int valid; };   /* [1] page 1, [2] page 2 */
static struct prep g_prep;              /* written (link thread) and read (hook) only under hmi's graphics lock */
static struct prep g_prep_new;          /* link thread only: this round's */
static volatile int g_ph_on;            /* link thread -> hook: running, texts ok, g_prep valid, switch not set */
static volatile uint32_t g_ph_seq;      /* hook: +1 on each page change and each hook switch write */
static volatile uint32_t g_ph_evv;      /* hook -> link thread: the last entry's EV_PAGE value */
static int g_ph_want;                   /* link thread: switch absent and the lock nests (g_ph_on once g_prep is valid) */
static int g_p2cond;                    /* link thread: this round's page-2 hide condition without b58 */
static uint32_t g_tick_seq;             /* link thread: g_ph_seq at the round's start (before it read layer 1) */
static int g_ph_l1 = -1, g_ph_si, g_ph_chk;   /* the hook's own (hmi's frame thread only) */
/* word copy (the blob's memcpy is a byte loop under -fno-builtin): g_prep is copied under VW's lock */
static void wcopy(void *d, const void *src, size_t n)
{
    uint32_t *a = d; const uint32_t *b = src;
    for (size_t i = 0; i < n / 4; i++) a[i] = b[i];
}
_Static_assert(sizeof(struct prep) % 4 == 0 && sizeof(((struct prep *)0)->t[0]) % 4 == 0, "prep: word copies");
static int p2_hide_now(int cond) { return cond && hmi_br_get(B58_TAG) == 0; }   /* under hmi's lock: both threads, one rule */

/* writes what differs, all under one hold of hmi's graphics lock (never across I/O); a frame if anything changed.
 * + this round's prepared texts in the same hold; the round dropped if the hook saw a page change
 * or wrote a switch since the round read layer 1 (it would write the old page back); page 2's BR_P from the live b58 */
static int apply(const struct want *w, int l1, int top, int entered)   /* 1 = dropped */
{
    int need = 0, ph = g_ph_want;
    for (int i = 0; i < SL_N && !need; i++) if (w->has[i] && !hmi_text_same(i, w->t[i])) need = 1;
    for (int i = 0; i < BR_N && !need; i++) if (w->br[i] >= 0 && (w->br[i] != g_br_last[i] || entered)) need = 1;
    /* (g_prep: no other writer, read without the lock) which page's texts changed, the rest (switches, cond) */
    int pt1 = ph && memcmp(g_prep_new.t[1], g_prep.t[1], sizeof g_prep.t[1]) != 0;
    int pt2 = ph && memcmp(g_prep_new.t[2], g_prep.t[2], sizeof g_prep.t[2]) != 0;
    int prest = ph && (memcmp(g_prep_new.br, g_prep.br, sizeof g_prep.br) || g_prep_new.p2cond != g_prep.p2cond || g_prep_new.valid != g_prep.valid);
    int pnew = pt1 || pt2 || prest;
    if ((!need && !pnew) || !g_texts_ok) return 0;
    int wrote = 0, brp = w->br[BR_P];
    hmi_lock();
    if (ph && LOAD(g_ph_on) && (l1_now() != l1 || LOAD(g_ph_seq) != g_tick_seq)) {
        hmi_unlock();
        ST.ph_dropped++;
        __atomic_add_fetch(&g_wake, 1, __ATOMIC_ACQ_REL);   /* the next round at once (its os_wait sees the change) */
        return 1;
    }
    if (pt1) wcopy(g_prep.t[1], g_prep_new.t[1], sizeof g_prep.t[1]);
    if (pt2) wcopy(g_prep.t[2], g_prep_new.t[2], sizeof g_prep.t[2]);
    if (prest) { wcopy(g_prep.br, g_prep_new.br, sizeof g_prep.br); g_prep.p2cond = g_prep_new.p2cond; g_prep.valid = g_prep_new.valid; }
    if (ph && l1 == 2) { int h = p2_hide_now(g_p2cond); STORE(g_p2hide, h); brp = w->br[BR_A] && !h; }
    if (!need) { hmi_unlock(); return 0; }
    for (int i = 0; i < SL_N; i++)
        if (w->has[i] && !hmi_text_same(i, w->t[i])) { hmi_text(i, w->t[i]); ST.texts++; wrote = 1; }
    for (int i = 0; i < BR_N; i++) {
        int v = i == BR_P ? brp : w->br[i];
        if (v >= 0 && (v != g_br_last[i] || entered)) { hmi_branch(i, v); g_br_last[i] = v; ST.branches++; wrote = 1; }
    }
    int fr = 1;
    if (wrote && (l1 || top == hmi_scr_sysinfo())) { fr = hmi_frame(l1, top); ST.frames++; }
    hmi_unlock();
    frame_ok(fr);
    return 0;
}
static void glow(int ph, int wl, int l1, int top)     /* one lock hold, then a frame (the glow draws at once) */
{
    if (!g_texts_ok) return;
    hmi_lock();
    hmi_branch(BR_GLOW_PH, pn_glow_idx((unsigned)hmi_glow_init(0), ph));
    hmi_branch(BR_GLOW_WL, pn_glow_idx((unsigned)hmi_glow_init(1), wl));
    int fr = hmi_frame(l1, top);
    hmi_unlock();
    frame_ok(fr);
    ST.branches += 2; ST.frames++;
}

/* the hook: hmi's frame thread, VW's graphics lock held by VW (the setters nest) */
/* the bar labels A-Wireless / P-Phones / P-Wireless use two text records VW also uses on another
 * screen and sometimes greys there; hmi keeps a record's colour across screens. On App-Connect we write white back,
 * only when it differs (under VW's lock: the hook, or the link thread's round). The value read before the write goes
 * to the link thread (the ring has one writer) and into native.log once per change. */
static const uint32_t TC_TAG[2] = { 0x45100497u, 0x45100498u };
enum { TC_WHITE = 0xffffffffu };
static volatile uint32_t g_tc_seen[2];  /* the last non-white value found (0 = none yet) */
/* at most TC_MAX writes per record per App-Connect visit (VW writing grey again and again: no flicker at
 * round pace), none for the rest of this start once a write does not read back white; both reported (ring 16: 3 / 4) */
enum { TC_MAX = 5 };
static int g_tc_n[2], g_tc_capped, g_tc_stuck;     /* under the lock (hook and link thread) */
static volatile int g_tc_ev;                        /* 3 capped / 4 not read back: to the link thread's ring */
static int tc_due(void)                 /* any record not white (a RAM read, no lock) */
{
    uint32_t c;
    for (int k = 0; k < 2; k++) if (hmi_tcol_get(TC_TAG[k], &c) == 0 && c != TC_WHITE) return 1;
    return 0;
}
static int tc_fix(void)                 /* under the lock: writes made */
{
    int wr = 0;
    for (int k = 0; k < 2 && !g_tc_stuck; k++) {
        uint32_t c;
        if (hmi_tcol_get(TC_TAG[k], &c) != 0 || c == TC_WHITE) continue;
        STORE(g_tc_seen[k], c);
        if (g_tc_n[k] >= TC_MAX) { if (!g_tc_capped) { g_tc_capped = 1; STORE(g_tc_ev, 3); } continue; }
        g_tc_n[k]++;
        hmi_tcol_set(TC_TAG[k], TC_WHITE); wr++;
        if (hmi_tcol_get(TC_TAG[k], &c) == 0 && c != TC_WHITE) { g_tc_stuck = 1; STORE(g_tc_ev, 4); }
    }
    return wr;
}
static void tc_visit(void) { g_tc_n[0] = g_tc_n[1] = 0; g_tc_capped = 0; }   /* under the lock: a new App-Connect visit */
static void tc_report(void)             /* link thread: a new value found -> ring: 16 (record 1/2), then 17 x4 (ARGB, high first) */
{
    static uint32_t said[2];
    for (int k = 0; k < 2; k++) {
        uint32_t c = LOAD(g_tc_seen[k]);
        if (!c || c == said[k]) continue;
        said[k] = c;
        ev(EV_TCOL, k + 1);
        for (int b = 3; b >= 0; b--) ev(EV_TCOLB, (int)(c >> (8 * b) & 0xff));
    }
    int e = __atomic_exchange_n(&g_tc_ev, 0, __ATOMIC_ACQ_REL);
    if (e) ev(EV_TCOL, e);
}

void link_draw(void)
{
    if (!LOAD(g_ph_on)) return;
    const struct prep *p = &g_prep;
    if (!p->valid) return;
    ST.ph_runs++;
    int s1 = hmi_layer(1), l1 = s1 == hmi_scr_a() ? 1 : s1 == hmi_scr_p() ? 2 : 0, wr = 0;
    if (l1 != g_ph_l1) {                                /* a page change since the last render: the new page's set */
        int l1_prev = g_ph_l1;
        g_ph_l1 = l1; g_ph_chk = 0;
        if (l1) {
            for (int i = 0; i < PH_SL; i++)
                if (!hmi_text_same(i, p->t[l1][i])) { hmi_text(i, p->t[l1][i]); wr++; }
            for (int i = 0; i < PH_BR; i++) {
                int v = p->br[l1][i];
                if (i == BR_P && l1 == 2) { int h = p2_hide_now(p->p2cond); STORE(g_p2hide, h); v = v && !h; }
                if (v >= 0 && hmi_branch_live(i) != v) { hmi_branch(i, v); g_br_last[i] = v; wr++; }
            }
            if (l1_prev <= 0) tc_visit();      /* (from another screen, or the first render) */
            wr += tc_fix();                             /* bar labels white */
            g_ph_chk = 3;
            ST.ph_entries++;
            STORE(g_ph_evv, (uint32_t)(l1 << 4 | (wr > 15 ? 15 : wr)));
        }
        __atomic_add_fetch(&g_ph_seq, 1, __ATOMIC_ACQ_REL);   /* a link round planned for the old page writes nothing */
        __atomic_add_fetch(&g_wake, 1, __ATOMIC_ACQ_REL);     /* the link thread at once (FUTEX_WAKE never sleeps; as */
        os_wake(&g_wake);                                     /* link_touch on hmi's thread) */
    } else if (l1 == 2) {                               /* VW's Disconnect branch now: our page-2 group follows it */
        int h = p2_hide_now(p->p2cond), v = p->br[2][BR_P] && !h, live = hmi_branch_live(BR_P);
        STORE(g_p2hide, h);
        if (live >= 0 && live != v && v != g_br_last[BR_P]) {   /* g_br_last: both writers set it under the lock
                                                                  * at every write, so a value VW does not take is written
                                                                  * once, never once per frame */
            hmi_branch(BR_P, v); g_br_last[BR_P] = v; wr++;
            __atomic_add_fetch(&g_ph_seq, 1, __ATOMIC_ACQ_REL);
        }
    }
    {   /* System information's row: ours on the render it appears in (once per appearance) */
        int si = 0, n = hmi_nlayers(), sc = hmi_scr_sysinfo();
        for (int i = 2; i < n; i++) if (hmi_layer(i) == sc) { si = 1; break; }
        if (si && !g_ph_si && g_si_has && !hmi_text_same(SL_SI, g_si)) { hmi_text(SL_SI, g_si); wr++; }
        g_ph_si = si;
    }
    if (g_ph_chk > 0 && l1 && !wr) {                    /* read only: the renders after an entry show the prepared texts */
        g_ph_chk--;
        for (int i = 0; i < PH_SL; i++) if (!hmi_text_same(i, p->t[l1][i])) { ST.ph_stale++; g_ph_chk = 0; break; }
    }
    ST.ph_writes += (uint32_t)wr;
}
/* this round's texts and switches for page 1 and page 2 (want_texts with layer 1 forced, the view shown
 * as text included); apply() copies them into g_prep under the lock when they changed */
static void prep_fill(const struct pn_sys *s, const struct pn_ui *u, int top);
/* ---- the pop-ups: the add-on's panel state (panel.h struct pn) with its native views. With the list
 * (g_list): Phones opens the list (list.c); the list's magnifier opens Add phone / "not now" here (link_list_add), a bin
 * the Forget? confirm here (PV_FORGET, answer through link_confirm). Without it (/pss2/wcpui/listoff, the gate word
 * not in this hmi, no list map, or the list never showed): Phones opens Add phone. The add-on's drawn
 * list view (PV_LIST) is never used: closes. ---- */
static struct pn g_p;
static struct pn_ui g_ue;               /* wcpd's state as the panel sees it (pn_effective) */
static struct pn_sys g_s;
static int g_np_for = -1;               /* what the shown pop-up is for: a PV_* view, NP_WHO_ITEM + PI_* bits, -1 */
static char g_version[24];
static int g_list;                       /* the Phones list driver runs this start */
static int g_gate;                       /* hmiprep applied the gate word: our screen can show (the guard runs) */
static int g_pgate;                      /* the settings page's record + gate word in this hmi (its guard runs) */
static int g_npop;                       /* native pop-ups allowed (not wcp-nonativepop) */
static int g_noshow;                     /* list shows hmi did not take in, in a row */
static int g_fg_up;                      /* the list's Forget? confirm: 0 none, 1 shown, 2 answered yes */
static void do_act_wl(enum pn_act a);
static int g_pg_pop;                     /* the settings page's pop-up shown as g_p.view (PG_POP_*), 0 none */
void link_wl_set(int on) { if (!g_p.wlp) do_act_wl(on ? PA_WL_ON : PA_WL_OFF); }
void link_wl_restart(void) { do_act_wl(PA_WL_RESTART); }
static void do_act_wl(enum pn_act a)    /* the page's Wireless row and Restart now: as the pop-up's buttons */
{
    pn_wl_begin(&g_p, a, os_now_ms());
    link_act(a == PA_WL_ON ? LA_WL_ON : a == PA_WL_OFF ? LA_WL_OFF : LA_WL_RESTART, 0);
}
static void do_act(enum pn_act a)
{
    ST.pacts++;
    switch (a) {
    case PA_PAIR: link_act(LA_PAIR, 0); break;
    case PA_PAIR_CANCEL: link_act(LA_PAIR_CANCEL, 0); break;
    case PA_CONNECT: link_act(LA_CONNECT, 0); break;
    case PA_WL_ON: case PA_WL_OFF: case PA_WL_RESTART:     /* shown at once; repeat taps ignored until run.sh confirms */
        pn_wl_begin(&g_p, a, os_now_ms());
        link_act(a == PA_WL_ON ? LA_WL_ON : a == PA_WL_OFF ? LA_WL_OFF : LA_WL_RESTART, 0);
        break;
    case PA_FORGET: if (g_fg_up == 1) { link_confirm(1); g_fg_up = 2; } break;   /* list.c sends forget (the action rules above) */
    case PA_SETTINGS: page_want_open(); break;                      /* the Wireless pop-up's Settings */
    case PA_SETRESET: page_pop_answer(PG_POP_RESET, 1); g_pg_pop = 0; break;
    case PA_SETRESTART: page_pop_answer(PG_POP_RESTART, 1); g_pg_pop = 0; break;
    case PA_SETCANCEL: page_pop_answer(g_pg_pop, 0); g_pg_pop = 0; break;
    default: break;                     /* (PA_SELECT: the list selects itself) */
    }
}
static void add_phone(int l1)
{
    g_p.anchor = BT_PHONES; g_p.scr = l1;
    if (pn_add_block(&g_s) != AB_OK) { g_p.view = PV_NOADD; return; }        /* why not now (Turn on when off) */
    g_p.view = PV_ADD;
    memcpy(g_p.added0, g_ue.added, sizeof g_p.added0);
    if (g_ue.there && g_ue.state == ST_ADDING && g_ue.pair_left > 0) g_p.add_seen = 1;   /* already visible: show it */
    else { g_p.add_seen = 0; link_act(LA_PAIR, 0); }
}
static void norm_view(void) { if (g_p.view == PV_LIST || (g_p.view == PV_FORGET && g_fg_up != 1)) g_p.view = PV_NONE; }   /* the list's confirm stays */
static void close_view(void) { if (g_p.view == PV_ADD) link_act(LA_PAIR_CANCEL, 0); g_p.view = PV_NONE; }
static int tp_tap(int b);                /* below */
/* a release on our bar button b on App-Connect l1 (1 without a phone, 2 with) */
static void bar_tap(int b, int l1)
{
    if (!l1 || !LOAD(g_ours_live) || !g_texts_ok) return;
    if (tp_tap(b)) return;                  /* its view shown as text: the main button */
    if (g_p.view != PV_NONE && g_p.anchor == b) { close_view(); return; }     /* the same button again: closes */
    if (g_p.view == PV_ADD) link_act(LA_PAIR_CANCEL, 0);                       /* the other button: Add phone ends */
    if (b == BT_WIRELESS) { g_p.view = PV_NONE; pn_button(&g_p, l1, BT_WIRELESS, &g_ue); return; }
    add_phone(l1);                                                             /* (D2) Phones = Add phone */
}
/* the list's magnifier (list.c, link thread): our Add phone / "not now" pop-up over the list, as bar_tap's.
 * 0 = not taken (no native pop-ups, one up already, hmi never took that kind in): the list does its own. */
int link_list_add(int can)
{
    int l1 = l1_now();
    (void)can;                                  /* (pn_add_block decides, as bar_tap; can is list.c's copy of it) */
    if (!l1 || !g_npop || !g_texts_ok || g_p.view != PV_NONE) return 0;
    if (hmi_np_gave_up(NP_PROGRESS) || hmi_np_gave_up(NP_CONFIRM)) return 0;
    add_phone(l1);
    return 1;
}
/* ---- the list's view of wcpd and run.sh (panel.h's rules) ---- */
void link_wide(const char *s, wchar_t *w, int cap) { pn_wide(s ? s : "", w, (size_t)cap); }
static uint32_t fnv(uint32_t h, const void *p, size_t n)
{
    const unsigned char *b = p;
    while (n--) { h ^= *b++; h *= 16777619u; }
    return h;
}
static void list_input(const struct pn_ui *u, const struct pn_sys *s, int pages, int saved, uint32_t h, struct list_in *in)
{
    struct pn_ui e;
    struct pn struct_p;
    const char *line, *title, *body;
    char b[160];
    memset(in, 0, sizeof *in);
    pn_effective(u, s, &e);
    int ab = pn_add_block(s);
    in->adapter_out = ab == AB_NOADAPTER || (ab == AB_CABLE && s->there && !s->adapter);
    in->known = u->there || saved;                   /* wcpd's word, or (wcpd not running) its saved list */
    in->n = e.n > 8 ? 8 : e.n;
    for (int i = 0; i < in->n; i++) {
        memcpy(in->ph[i].addr, e.ph[i].addr, sizeof in->ph[i].addr);
        snprintf(in->ph[i].name, sizeof in->ph[i].name, "%s", e.ph[i].name);
        in->ph[i].active = e.ph[i].active;
    }
    in->can_select = ab == AB_OK;
    memset(&struct_p, 0, sizeof struct_p);
    pn_block_texts(ab, &struct_p, s, &line, &title, &body, b, sizeof b);
    snprintf(in->why, sizeof in->why, "%s", ab == AB_OK ? "" : title);
    snprintf(in->why_body, sizeof in->why_body, "%s", ab == AB_OK ? "" : body);
    in->pair_left = ab == AB_OK && e.pair_left > 0 ? e.pair_left : 0;
    in->pages = pages;
    in->paused = pn_paused(s) && !s->dcpend;         /* a row tap while paused: link_select */
    in->gen = fnv(h, in, sizeof *in);
}
/* (full.c's condition and order) a phone tapped in the list: select (waits for wcpd up to
 * ACT_PENDING_MS, newest wins); while wireless is paused the pause ends as with Turn on, and the select reaches the
 * phone once wcpd is up. Off (Turn off): unchanged (list.c does not get here: the rows are grey). */
void link_select(const char *addr)
{
    link_act(LA_SELECT, addr);
    if (pn_paused(&g_s) && !g_s.dcpend && !g_p.wlp) {
        pn_wl_begin(&g_p, PA_WL_ON, os_now_ms());
        link_act(LA_WL_ON, 0);
    }
}
/* the list's Forget? confirm as our native pop-up (PV_FORGET); its answer back to list.c (link_confirm) */
static void forget_bridge(int l1)
{
    char fa[18], fn[65];
    int fs = list_forget(fa, fn);
    if (fs == 2 && !g_fg_up && g_p.view == PV_NONE && l1) {
        g_p.view = PV_FORGET; g_p.anchor = BT_PHONES; g_p.scr = l1; g_p.forget = -1;
        snprintf(g_p.forget_addr, sizeof g_p.forget_addr, "%s", fa);
        snprintf(g_p.forget_name, sizeof g_p.forget_name, "%s", fn);
        g_fg_up = 1;
    }
    if (g_fg_up && (fs != 2 || g_p.view != PV_FORGET)) {    /* answered, dropped (pn_follow, App-Connect left, hmi never
                                                             * took the confirm in) or the list closed under it */
        if (g_fg_up == 1) link_confirm(0);                  /* no Forget press: a no */
        if (g_p.view == PV_FORGET) g_p.view = PV_NONE;
        g_fg_up = 0;
    }
}
static int ac_alone(void)   /* App-Connect alone on top (hmi's pop-up layer allowed): 1 without a phone, 2 with, else 0 */
{
    int n = hmi_nlayers(), pl = hmi_np_layer();
    for (int i = n - 1; i > 1; i--) if (hmi_layer(i) >= 0 && i != pl) return 0;
    return l1_now();
}

/* ---- a pop-up hmi does not take (its kind given up for this start: hmi never took it in, npop.h's 3
 * strikes) or no native pop-ups at all (wcp-nonativepop): the view's lines in our own text slots, as the add-on draws
 * instead (np_gave_up), not a button that does nothing. Title = its first line, sub = the next, status = what the same
 * bar button does now: its main button (Wireless: Turn off / Turn on; Add phone: Cancel; "not now": Turn on, else
 * Close). Wireless and "not now" go by themselves after TP_MS; Add phone stays while its window is open (pn_follow), so
 * the pairing window wcpd's rule needs (add=1) is never cut by a refused pop-up. The list's Forget? confirm is never
 * shown so (our slots are under the list screen): it closes as before (a no). Off: /pss2/wcpui/linkfboff. ---- */
enum { TP_MS = 12000 };
static int g_fb = 1, g_tp, g_tp_view = PV_NONE, g_tp_btn;
static uint32_t g_tp_t;
static char g_tpl[4][2 * NP_LINE_CH + 8];
static int tp_take(const struct np_req *r, uint32_t now)       /* 1: the view is shown as text from now */
{
    if (!g_fb || g_p.view == PV_FORGET || g_p.view == PV_NONE) return 0;
    if (g_tp_view != g_p.view) { g_tp_view = g_p.view; g_tp_t = now; }
    else if (g_p.view != PV_ADD && (int32_t)(now - g_tp_t) >= TP_MS) { g_tp_view = PV_NONE; g_p.view = PV_NONE; return 0; }
                                            /* (signed: tp_tap's stamp can be later than this tick's now) */
    int wl = g_p.view == PV_WIRELESS;
    g_tp_btn = r->btn[1][0] ? 1 : 0;
    snprintf(g_tpl[0], sizeof g_tpl[0], "%s", r->line[0]);
    if (wl) snprintf(g_tpl[1], sizeof g_tpl[1], "%s \xc2\xb7 %s", r->line[1], r->line[2]);   /* adapter · Wi-Fi */
    else snprintf(g_tpl[1], sizeof g_tpl[1], "%s", r->line[1]);
    snprintf(g_tpl[2], sizeof g_tpl[2], "%s", g_p.view == PV_ADD ? r->line[5] : wl ? r->line[3] : r->line[2]);
    if (g_p.wlp && pn_wl_text(&g_p)) snprintf(g_tpl[3], sizeof g_tpl[3], "%s", pn_wl_text(&g_p));   /* on its way */
    else snprintf(g_tpl[3], sizeof g_tpl[3], "Tap %s again: %s", g_p.anchor == BT_WIRELESS ? T_WIRELESS : T_PHONES, r->btn[g_tp_btn]);
    return 1;
}
static void tp_texts(struct want *w, int l1)    /* over want_texts' lines while a view is shown as text */
{
    /* both App-Connect pages: a page swap keeps the view (the close rule), so the hook's prepared
     * other page carries the same text lines (no one-round flash of the page's own texts) */
    if (!g_tp || !l1 || !g_p.scr || g_p.view == PV_NONE) return;
    for (int i = 0; i < 4; i++) {
        int sl = i == 0 ? SL_TITLE : i == 1 ? SL_SUB : i == 2 ? SL_EXTRA : SL_STATUS;
        wide(g_tpl[i], w->t[sl]);
    }
    w->br[BR_TITLE] = w->br[BR_SUB] = w->br[BR_A];
}
static void prep_fill(const struct pn_sys *s, const struct pn_ui *u, int top)
{
    static struct want pw;
    for (int pg = 1; pg <= 2; pg++) {
        want_texts(s, u, pg, top, &pw);
        tp_texts(&pw, pg);
        memcpy(g_prep_new.t[pg], pw.t, sizeof g_prep_new.t[pg]);
        for (int i = 0; i < PH_BR; i++) g_prep_new.br[pg][i] = pw.br[i];
        g_prep_new.br[pg][BR_P] = pw.br[BR_A];          /* the base: the hook and apply() add the b58 rule under the lock */
    }
    g_prep_new.p2cond = g_p2cond;
    g_prep_new.valid = 1;
}
/* the same bar button again while its view is text: the pop-up's main button (1: taken) */
static int tp_tap(int b)
{
    if (!g_tp || g_p.anchor != b) return 0;
    int was = g_p.view;
    do_act(pn_native(&g_p, g_tp_btn, &g_ue, &g_s));
    norm_view();
    if (g_p.view == was) g_tp_t = os_now_ms();      /* (an action on its way: its "Turning off..." for TP_MS more) */
    return 1;
}
/* Add phone reachable on our screen (the add-on's add=: its native buttons in, drawing not failed): the
 * link runs with its texts, our buttons are in (not a cable with wcp-cablestock), and Add phone can open: the list's
 * magnifier (its own pairing toggle without pop-ups), the pop-up, or (C8) its text fallback. Else add=0: wcpd's start
 * rule, so a new phone can always pair. Off: /pss2/wcpui/linkaddoff (always add=0). */
static int g_addoff;
static int add_ok(int cablestock)
{
    if (g_addoff || !g_texts_ok || (pn_cable(&g_s) && cablestock)) return 0;
    return g_list || g_fb || (g_npop && !hmi_np_gave_up(NP_PROGRESS));
}
/* a cable phone as the add-on saw it (full.c cable_hw and its pop-up rule): its own USB look
 * (usb0 with a link, an Apple device 05ac, an Android accessory 18d1:2d00-2d05 = kind 2; held 3 s) besides run.sh's cable= (up to
 * ~2 s later); the radio's cable pop-ups 113/115 only without our wireless start, without the adapter on USB (one port)
 * and while wcpd is not connecting or connected; the pop-up hold ends once CarPlay's own screen is up (layer 0), not
 * after its full 30 s. look: the USB look now (files pace, on App-Connect or with a pop-up up). Off: linkcbloff. */
static int g_cbl = 1;
static int cable_look(struct pn_cbl *c, const struct pn_ui *u, int pop, int look, uint32_t now)
{
    static int hk, kind = 1;
    if (!g_cbl) { hk = 0; return pn_cable_hold2(c, 0, pop, 0, now) ? 1 : 0; }
    if (look >= 0) hk = look;                /* this tick's USB look (main loop), -1 = none this tick */
    pop = pop && !(g_s.there && g_s.adapter) && !(u->there && (u->state == ST_CONNECTING || u->state == ST_CONNECTED));
    int seen = look >= 0 ? hk : 0;          /* only a real USB look refreshes the hold; the 3 s hold for the USB look only: run.sh's cable= counts as it is
                                             * (pn_cable), so nothing waits 3 s after run.sh says the cable is gone */
    if (seen || pop || g_s.cable == 1 || g_s.cable == 2) kind = hk == 2 || g_s.cable == 2 ? 2 : 1;
    return pn_cable_hold2(c, seen, pop, hmi_layer(0) == hmi_scr_carplay(), now) ? kind : 0;
}
/* once a tick: every change of these into the ring (events EV_SCREEN.. in this order) */
static void ev_tick(int l1, int item)
{
    static int last[10] = { -1, -1, -1, -1, -1, -1, -1, -1, -1, -1 };
    int v[10] = { l1, g_p.view, g_tp ? g_p.view : 0, (int)hmi_np_stat(5), (int)hmi_np_stat(4), g_sent_add, g_s.hwcable,
                  g_backend, (int)ST.l_state, item };
    for (int i = 0; i < 10; i++) if (v[i] != last[i]) { ev(EV_SCREEN + i, v[i]); last[i] = v[i]; }
}

/* ---- the presses: our bar buttons (Phones, Wireless by the press position) ---- */
static int presses(int top, uint32_t now)
{
    int any = 0;
    for (;;) {
        unsigned t = g_tail;
        struct ev *e = &g_ring[t % RING];
        if (LOAD(e->seq) != t + 1) {
            if (LOAD(g_head) - t > RING) { STORE(g_tail, t + 1); continue; }   /* overrun: skip the lost slot */
            break;
        }
        struct ev v = *e;
        STORE(g_tail, t + 1);
        if ((v.tag & 0x7fffffffu) != g_tags[0]) {           /* the Phones list's tags */
            struct link_ev le = { v.tag, v.x, v.y, v.e };
            if (!page_press(&le, now) && g_list) list_press(&le, now);   /* the settings page's tags first */
            any = 1;
            continue;
        }
        int l1 = l1_now(), b = l1 ? pn_btn_at(l1, (int)v.x, PN_BAR_Y + 40) : BT_NONE, type = (uint8_t)v.e;
        int outside = ((v.tag | v.e) & 0x80000000u) != 0;
        ST.ours++; any = 1;
        if (!LOAD(g_ours_live)) continue;   /* cable + wcp-cablestock: VW's buttons there, not ours */
        if (l1 == 2 && LOAD(g_p2hide)) continue;   /* our page-2 buttons hidden: the empty slots do nothing */
        if (type == 1) glow(b == BT_PHONES, b == BT_WIRELESS, l1, top);
        else if (type == 3) {
            glow(0, 0, l1, top);
            if (!outside && b != BT_NONE) {
                ST.view = b == BT_PHONES ? LV_PHONES : LV_WIRELESS; ST.view_n++;
                ev(EV_PRESS, b);
                if (b == BT_PHONES && g_list) { close_view(); list_want_open(); }  /* Phones = the list */
                else bar_tap(b, l1);
            }
        }
    }
    return any;
}

/* ---- the native Disconnect. VW's Disconnect runs as stock (carplay_App is
 * told, the CarPlay mark drops, the radio's own page and audio follow). In a wireless session, decided at the press:
 * the link asks run.sh for wireless-pause (the add-on's request) and shows "Disconnecting…" / paused (panel.h's
 * own texts); hmi's USB power reset after carplay_App's "session closed" is skipped, as is VW's media USB-reset note
 * (the adapter keeps power). A press without the gate word (cable, Android, no session, wcp-ndisc-off, before the link
 * runs, inert) stays VW's in every step. The two hook functions run on hmi's thread(s): RAM words only. ---- */
#ifndef LINK_DISC_LATCH_MS
#define LINK_DISC_LATCH_MS 30000                /* a latch the reset site did not take by then is dropped (S: 195:2 came
                                                 * 0.3-1 s after the press in the emulator) */
#endif
#ifndef LINK_DISC_GATE_MS
#define LINK_DISC_GATE_MS 2000                  /* a gate word older than this counts as 0 at the press (the
                                                 * link thread stalled): VW's Disconnect, its reset too */
#endif
#ifdef __ELF__
#define DISC_FN __attribute__((section(".text.disc")))   /* (one place: link.ld can move them out of part 0, notes 6) */
#else
#define DISC_FN
#endif
static volatile uint32_t g_dgate;       /* link thread -> press hook: 1 = a wireless session, no cable sign, switch on */
static volatile uint32_t g_dgate_t;     /* os_now_ms() when the link thread last wrote g_dgate */
static volatile uint32_t g_dlatch;      /* press hook -> reset hook: the wireless press's number (never 0); 0 = none */
DISC_FN void link_disc_press(void)
{
    uint32_t n = __atomic_add_fetch(&ST.d_presses, 1, __ATOMIC_ACQ_REL) | 0x80000000u;
    uint32_t g = LOAD(g_dgate), t = LOAD(g_dgate_t);
    /* not wireless, or a gate word the link thread has not renewed for 2 s (stalled: it can no longer see a
     * cable): VW's; a latch left over can never skip this one's reset. (one raw clock_gettime: no lock, no wait) */
    if (!g || os_now_ms() - t > LINK_DISC_GATE_MS) { STORE(g_dlatch, 0); return; }
    STORE(g_dlatch, n);
    __atomic_add_fetch(&ST.d_wl, 1, __ATOMIC_ACQ_REL);   /* the link thread asks for the pause (it may miss the latch) */
}
DISC_FN int link_disc_reset(int v)
{
    uint32_t l = LOAD(g_dlatch);
    if (!v) return 0;                                    /* the flag not armed: VW's no-reset branch anyway */
    if (l && __atomic_compare_exchange_n(&g_dlatch, &l, 0, 0, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE)) {
        __atomic_add_fetch(&ST.d_skips, 1, __ATOMIC_RELAXED);
        return 1;                                        /* taken once: the next session's close is VW's again */
    }
    __atomic_add_fetch(&ST.d_passes, 1, __ATOMIC_RELAXED);
    return 0;
}
static uint32_t g_dl_seen, g_dl_t, g_dwl_seen, g_dfl_t;
static int g_dc_wait, g_doff;           /* a pause on its way while the session ends (full.c's dc_wait); the off switch */
/* the plug-in's flag names wcpd's pid first (pid=N, docs/dual-mode-plugin.md):
 * 1 only when it does and that process is gone (a flag left behind with run.sh not running); absent, unreadable or
 * another form: 0, as before */
static int flag_pid_gone(void)
{
    char fl[64], d[24] = "/proc/";
    if (os_read(P_WIRELESS_FLAG, fl, sizeof fl) || strncmp(fl, "pid=", 4)) return 0;
    const char *p = fl + 4;
    int i = 6;
    if (*p < '1' || *p > '9') return 0;
    while (*p >= '0' && *p <= '9' && i < 16) d[i++] = *p++;
    if (*p >= '0' && *p <= '9') return 0;       /* too long for a pid */
    d[i] = 0;
    return !os_exists(d);
}
/* each tick, after the files and the Wireless switch's follow-up: the gate word (wcpd answering and saying connected
 * AND the plug-in's flag AND no cable sign: any doubt = VW's Disconnect; held while our pause is on its way, so a second
 * tap cannot clear the latch), a wireless press -> the pause (once), the latch's life */
static void disc_tick(uint32_t now, int wflag, const struct pn_ui *u)
{
    int cable = pn_cable(&g_s), off = g_doff || (ST.d_off & 2);
    if (g_dc_wait && (!wflag || (g_s.there && g_s.wireless && g_p.wlp != WLP_PAUSE))) g_dc_wait = 0;
    if (g_dc_wait && now - g_dfl_t >= 1000) { g_dfl_t = now; if (flag_pid_gone()) g_dc_wait = 0; }   /* at most once a second */
    uint32_t gate = !off && !cable && ((wflag && g_backend && u->there && u->state == ST_CONNECTED) || g_dc_wait || g_p.wlp == WLP_PAUSE);   /* the Disconnect gate (no redirect) */
    STORE(g_dgate_t, os_now_ms());          /* the gate's age: renewed every round, before the word */
    STORE(g_dgate, gate);
    ST.d_gate = gate;
    uint32_t wl = LOAD(ST.d_wl);
    if (wl != g_dwl_seen) {
        g_dwl_seen = wl;
        if (!g_p.wlp && !pn_paused(&g_s)) {             /* (a second tap, or a Wireless switch on its way: nothing more) */
            pn_wl_begin(&g_p, PA_WL_PAUSE, now);
            link_act(LA_WL_PAUSE, 0);
            ST.d_pauses++;
        }
        g_dc_wait = 1;
    }
    g_s.dcpend = g_p.wlp == WLP_PAUSE || (g_dc_wait && wflag);   /* (full.c's rule; pn_parse_sys keeps it) */
    uint32_t l = LOAD(g_dlatch);
    if (l != g_dl_seen) { g_dl_seen = l; g_dl_t = now; }
    if (l && (cable || off || now - g_dl_t > LINK_DISC_LATCH_MS)) __atomic_compare_exchange_n(&g_dlatch, &l, 0, 0, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE);
}

/* ---- the thread ---- */
static void *inert(int why)
{
    STORE(g_dgate_t, os_now_ms()); STORE(g_dgate, 0); STORE(g_dlatch, 0);  /* every Disconnect VW's from here */
    STORE(g_ph_on, 0); g_ph_want = 0;
    ST.inert_why = (uint32_t)why; ST.state = LS_INERT;
    ev(EV_STATE, LS_INERT << 4 | why);
    return 0;
}
static void screens(int *l1, int *top, int *p115, int *pop)
{
    int n = hmi_nlayers(), a = hmi_scr_115(), c = hmi_scr_113();
    *top = -1; *p115 = *pop = 0;
    for (int i = 0; i < n; i++) {
        int s = hmi_layer(i);
        if (s < 0) continue;
        *top = s;
        if (s == a) *p115 = 1;
        if (s == a || s == c) *pop = 1;
    }
    *l1 = l1_now();
}

void *link_main(void *arg)
{
    (void)arg;
    static struct pn_ui u;
    struct pn_sys *const sp = &g_s;
#define s (*sp)
    static struct want w;
    static char text[4096];
    static struct pn_cbl cbl;
    ST.state = LS_BOOT;
    g_ev_t0 = os_now_ms();
    if (os_exists(P_NOLINK)) return inert(LI_NOLINK);
    ST.state = LS_WAIT_GFX;
    uint32_t t0 = os_now_ms();
    while (!hmi_gfx_up()) {                                  /* nothing in hmi before it draws */
        uint32_t el = os_now_ms() - t0;
        if (el > GFX_FAST_MS) ST.inert_why = LI_NOGFX;       /* (a dark wake: keeps looking, slower) */
        os_wait(&g_wake, g_wake, el > GFX_FAST_MS ? GFX_SLOW_MS : TICK_IDLE_MS);
    }
    ST.inert_why = LI_NONE;
    g_texts_ok = hmi_lock_nests();
    if (!os_read(P_BUILD_INFO, text, sizeof text)) {
        struct build_info bi;
        if (bi_parse(text, strlen(text), &bi)) {
            char b[160];
            snprintf(b, sizeof b, "Wireless CarPlay:%.*s, commit %s", (int)strcspn(bi.version, ", "), bi.version, bi.commit);
            snprintf(g_version, sizeof g_version, "%.*s", (int)strcspn(bi.version, ","), bi.version);
            pn_wide(b, g_si, LW);
            g_si_has = 1;
        }
    }
    g_ntags_set = 0;
    link_tag_add(hmi_touch_tag());                           /* index 0: the bar */
    /* no map = phones.patch not in this hmi (os_hmi.c); the list writes inside its own hold of the graphics lock,
     * through setters that take it again: only where the lock nests (as the texts and pop-ups) */
    /* on by default where hmiprep applied the gate word (read in hmi's own image: hmiprep decided by listoff before
     * hmi started; a card can write listoff later in this start, so both are asked); off: no list code runs at all */
    g_gate = hmi_list_map() && hmi_list_gate();
    ST.l_gate = (uint32_t)g_gate;
    g_list = g_texts_ok && g_gate;
    if (g_list) list_setup();                                /* the list's tags: 1.. */
    /* the settings page (on by default, off with /pss2/wcpui/settingspage-off; its record and gate word are always in this hmi): its
     * tags after the list's; the engineering-page guard runs with or without it */
    g_pgate = g_texts_ok && hmi_page_map() && hmi_page_gate();
    ST.pg_on = (uint32_t)page_setup(g_pgate && !os_exists(P_SETTINGSPAGEOFF));
    g_p.settings = page_on();
    g_kbd_ok = page_on() && hmi_kbd_ok();                    /* VW's keyboard for our car name: the 5 sites are ours */
    kbd_enable(g_kbd_ok && !os_exists(P_VWKBDOFF));
    STORE(g_ntags, g_ntags_set);                             /* presses from now */
    ST.state = LS_RUN;
    ev(EV_STATE, LS_RUN << 4 | g_texts_ok << 1 | g_list);   /* running: texts ok, list on */
    uint32_t t_files = 0, t_opts = 0;
    int last_l1 = 0, cablestock = 0, wflag = 0, np_wait = -1, pages = 0;
#define npop g_npop
    g_npop = 1;
    static struct list_in lin;
    static char ebuf[1536];
    uint32_t h_files = 0;
    int saved = 0;
    g_p.view = PV_NONE;
    for (;;) {
        int seen = LOAD(g_wake);
        uint32_t now = os_now_ms();
        int l1, top, p115, pop;
        ST.ticks++;
        g_tick_seq = LOAD(g_ph_seq);                         /* before layer 1 is read */
        screens(&l1, &top, &p115, &pop);
        mark_tick(now);                                      /* phone mark + page-113 skip, after hmi draws */
        int busy = presses(top, now) | (l1 != 0);
        if (now - t_opts >= OPTS_MS) {
            t_opts = now; wflag = os_exists(P_WIRELESS_FLAG);
            g_ph_want = g_texts_ok && !os_exists(P_PAGEHOOKOFF);   /* the card switch, within 2 s */
            { int ko = g_kbd_ok && !os_exists(P_VWKBDOFF); if (ko != kbd_on()) kbd_enable(ko); }   /* wcp-vwkbd-off within 2 s */
            if (!g_ph_want) STORE(g_ph_on, 0);
        }
        else if (pop || l1 == 2 || (g_ph_want && hmi_layer(0) == hmi_scr_carplay())) wflag = os_exists(P_WIRELESS_FLAG);   /* 113/115 up, or App-Connect with a phone (its
                                                                         * Disconnect): the plug-in's flag now, not 2 s late */
        int look = 0, hkl = -1;                              /* the USB look at the files' pace */
        if (l1 && l1 != last_l1) t_files = now - 0x40000000u;   /* App-Connect just came: look now */
        /* while CarPlay is on screen the session/cable state too at the App-Connect pace, so the
         * prepared page is right at the App key (the USB look stays App-Connect's / the pop-ups') */
        if (now - t_files >= ((l1 || (g_ph_want && hmi_layer(0) == hmi_scr_carplay())) ? FILES_BUSY_MS : FILES_MS)) {
            t_files = now; look = l1 || pop;
            ST.files++;
            h_files = 2166136261u;
            if (!os_read(UI_STATE, text, sizeof text)) { pn_parse_ui(&u, text); h_files = fnv(h_files, text, strlen(text)); g_pick[0] = 0; }
            else memset(&u, 0, sizeof u);                    /* no file: wcpd says nothing (pn_effective) */
            if (!os_read(SYS_STATE, text, sizeof text)) { pn_parse_sys(&s, text); h_files = fnv(h_files, text, strlen(text)); }
            else { int b = s.backend; memset(&s, 0, sizeof s); s.backend = b; }
            /* the dongle pulled while run.sh's sys-state still says adapter=yes (it is
             * written only after the ~4 s of stops): the USB look wins in that one direction (never an adapter run.sh
             * does not see), so App-Connect says "not plugged in" at once instead of wcpd's stale "Connecting" */
            if (look) {
                int ad = 1;
                hkl = os_cable_hw(&ad);
                if (!ad && s.there && s.adapter) s.adapter = 0;
            }
            /* wcpd not running (no ui-state): the saved list, as the add-on (normal mode, adapter in; the add-on
             * looks at USB itself, the link takes run.sh's adapter=), so the list can Forget while wireless is off */
            saved = 0;
            if (g_list && !u.there && s.there && s.adapter && !os_read(P_MODE, text, sizeof text) && !strncmp(text, "normal", 6)
                && (text[6] == 0 || text[6] == '\n' || text[6] == '\r') && !os_read(P_PHONES, text, sizeof text)
                && early_state(text, g_pick[0] ? g_pick : 0, ebuf, sizeof ebuf) > 0) {   /* the pick first */
                pn_parse_ui(&u, ebuf);
                u.there = 0;                                 /* not wcpd's word: no state from it */
                saved = 1;
                h_files = fnv(h_files, ebuf, strlen(ebuf));
            }
        }
        beat_tick(now, p115 && wflag, add_ok(cablestock));   /* add= live */
        act_tick(now);
        s.backend = g_backend;
        s.cablestock = cablestock;
        /* the radio's cable pop-ups (115 new device, 113 connecting) without our wireless start: a cable phone (held
         * as the add-on does); with its own USB look and CarPlay's screen ending the hold (cable_look) */
        s.hwcable = cable_look(&cbl, &u, pop && !wflag, hkl, now);
        busy |= list_undo(now);                              /* a close's put back (list on or not) */
        if (g_gate && g_texts_ok) list_guard(now);           /* the engineering-page guard (list on or not) */
        busy |= page_undo(now);                              /* the settings page: a close's put back */
        if (g_pgate) page_guard(now);                        /* VW's engineering page 49 on 0x31: hidden (page on or not) */
        if (page_on()) {                                     /* the settings page */
            static struct page_in pin;
            static char sst[512];
            static uint32_t t_sst;
            struct page_in n = pin;
            if (now - t_sst >= 700u || t_sst == 0) {         /* run.sh's answer: about a second while it matters */
                t_sst = now | 1u;
                page_parse(os_read(SETTINGS_STATE, sst, sizeof sst) ? 0 : sst, &n);
            }
            n.wl_on = pn_wl_shown(&g_p, &s);
            n.wl_busy = g_p.wlp == WLP_ON || g_p.wlp == WLP_OFF;
            n.running = s.there && s.wireless && s.adapter && !pn_paused(&s);
            snprintf(n.carname, sizeof n.carname, "%s", pn_carname(&s));
            n.gen = 0;
            n.gen = fnv(2166136261u, &n, sizeof n);
            pin = n;
            page_np(g_p.view != PV_NONE && !g_pg_pop);         /* its tap-outside is not the page's Reset */
            busy |= page_tick(now, &pin, l1);
            {                                                /* VW's keyboard for our car name (kbd.c) */
                static char kname[48];
                static uint32_t kseen[KC_N];
                int back = 0;
                if (kbd_tick(now, kname, sizeof kname, &back)) page_kbd_name(kname);
                if (back) page_want_reopen();                /* the keyboard closed (our OK, Back, by VW): the page again */
                for (int i = 0; i < KC_N; i++) { uint32_t c = kbd_count(i); if (c != kseen[i]) { kseen[i] = c; ev(EV_KBD, i << 4 | (c > 15 ? 15 : c)); } }
                if (kbd_state()) busy = 1;
            }
            /* its pop-ups: Reset? over the page, Restart now? after a Back (core.c's native pop-ups, g_p.view) */
            int pw = page_pop();
            if (pw && !g_pg_pop && g_p.view == PV_NONE && l1) {
                g_p.view = pw == PG_POP_RESET ? PV_SETRESET : PV_SETRESTART; g_p.anchor = BT_WIRELESS; g_p.scr = l1;
                g_pg_pop = pw; page_pop_shown(pw);
            }
            if (g_pg_pop && g_p.view != (g_pg_pop == PG_POP_RESET ? PV_SETRESET : PV_SETRESTART)) { g_pg_pop = 0; page_pop_drop(); }
        }
        if (g_list) {                                        /* the Phones list */
            uint32_t closes0 = ST.l_closes;
            list_input(&u, &s, pages, saved, h_files, &lin);
            busy |= list_tick(now, &lin, l1);
            /* hmi did not take our screen in 3 times in a row: no list for the rest of this start, Phones = Add
             * phone. (os_hmi.c already gives no map unless phones.patch's record is in this hmi.) */
            if (ST.l_closes != closes0 && ST.l_close_why == LC_NOSHOW && ++g_noshow >= 3) { g_list = 0; link_tags_live(0, 0); }
            if (ST.l_state == LL_OPEN) g_noshow = 0;
            forget_bridge(l1);
        }
        /* the pop-ups, as the add-on's worker loop (full.c), native only */
        int nat = !npop || !g_texts_ok ? 0 : (hmi_np_gave_up(NP_THREE) ? 0 : PI_NF) | (hmi_np_gave_up(NP_LOAD) ? 0 : PI_BAN | PI_SPIN);
        s.npitems = (nat & PI_NF) != 0;
        pn_effective(&u, &s, &g_ue);
        {
            int was = g_p.view, wl = g_p.wlp;
            if (pn_wl_follow(&g_p, &s, now)) {          /* as the add-on (full.c): ended by the time limit,
                                                         * not by run.sh's answer: take the request back */
                int ok = ((wl == WLP_OFF || wl == WLP_PAUSE) && !s.wireless) || (wl == WLP_ON && s.wireless) || wl == WLP_RESTART;
                if (wl == WLP_RESTART ? !g_p.wlp_seen : !(s.there && ok)) req_withdraw();
                /* a pause run.sh did not confirm in 15 s: VW's own Disconnect (the reset too) for the rest of this start */
                if (wl == WLP_PAUSE && !(s.there && ok)) { ST.d_off |= 2; g_dc_wait = 0; }
                /* Turn on in "Add phone not possible now": closed once confirmed (the
                 * list's title shows the start), never swapped to the other template */
                if (wl == WLP_ON && g_p.view == PV_NOADD && s.there && s.wireless) g_p.view = PV_NONE;
            }
            if (pn_follow(&g_p, &g_ue, &s) && was == PV_ADD && g_p.view != PV_ADD && s.backend) link_act(LA_PAIR_CANCEL, 0);
            norm_view();
            /* (new close rule) App-Connect's page 1 <-> 2 swap is the same place for our pop-ups: they stay
             * and follow the page (the bar button's slot too); only App-Connect leaving layer 1 closes them */
            if (g_p.view != PV_NONE && l1 && g_p.scr && l1 != g_p.scr) g_p.scr = l1;
            if (g_p.view != PV_NONE && (l1 != g_p.scr || (!npop && !g_fb) || !g_texts_ok)) close_view();   /* App-Connect left;
                                                         * no native pop-ups: as text (tp_take) */
        }
        for (int nb; (nb = hmi_np_take()) >= 0; ) {     /* a button of our pop-up (glow + click came on hmi's thread) */
            int was = g_p.view;
            if (g_np_for >= NP_WHO_ITEM) {              /* "not found": Close | Choose phone (the list; without it: closes) | Try again */
                if (!((g_np_for - NP_WHO_ITEM) & PI_NF) || was != PV_NONE) continue;
                do_act(pn_nf_button(&g_p, nb));
                if (g_p.view == PV_LIST && g_list) list_want_open();   /* Choose phone = the list (closes) */
            } else if (was == g_np_for) do_act(pn_native(&g_p, nb, &g_ue, &s));
            norm_view();
            busy = 1;
        }
        {
            static struct np_req nreq;
            int np_ok = l1 && l1 == g_p.scr;
            int v = np_ok && g_p.view != PV_NONE && pn_native_req(&g_p, &g_ue, &s, g_version, &nreq);
            /* over our Phones list: the frame hangs from the list's title bar (its rows start at
             * y 63: emulator dump of VW's paired-devices screen), not in the middle where its bare top row met a row */
            if (v && ((g_list && ST.l_state != LL_CLOSED) || ST.pg_state != PG_CLOSED)) nreq.top = 63;   /* the page too */
            g_tp = 0;
            if (v && (!npop || hmi_np_gave_up(nreq.kind))) {   /* hmi never took this kind in (or no native pop-ups) */
                v = 0;
                g_tp = tp_take(&nreq, now);                    /* as text; off / Forget?: closes */
                if (!g_tp && g_p.view != PV_NONE) close_view();
            }
            if (!g_tp) g_tp_view = PV_NONE;
            if (v) nreq.who = g_p.view;
            int acn = ac_alone(), ast = pn_state(acn, &s, &g_ue), item = 0;
            int want = pn_item(&g_p, acn, ast, pn_state(1, &s, &g_ue), &s, pn_cable(&s), nat, now);
            if (!v && want && pn_item_req(want, ast, &g_ue, &nreq)) item = want;
            g_np_for = v ? g_p.view : item ? NP_WHO_ITEM + item : -1;
            hmi_np_want(v || item ? &nreq : 0);
            np_wait = hmi_np_tick(item ? acn != 0 : np_ok, now);
            ST.pview = (uint32_t)g_p.view; ST.item = (uint32_t)item;
            ST.np_shows = hmi_np_stat(0); ST.np_yields = hmi_np_stat(1); ST.np_downs = hmi_np_stat(2);
            ST.np_presses = hmi_np_stat(3); ST.np_broken = hmi_np_stat(4); ST.np_kind = hmi_np_stat(5);
        }
        disc_tick(now, wflag, &u);                           /* the native Disconnect (dcpend before the texts) */
        {   /* VW draws Disconnect on App-Connect with a phone (screen 2) through its 2-way
             * branch 58 (0x0100003a) only once connected; our Phones/Wireless sit right of that slot. While it reads 0,
             * for the wireless phone only (no cable), our page-2 group stays hidden (Info alone, as VW's own connecting
             * page), at most 10 s per entry into page 2; a bad read (< 0) = the look of before */
            static uint32_t p2_t0;
            int hide = 0;
            /* the condition without b58 (prepared for the hook; outside page 2 the 10 s run from the entry) */
            g_p2cond = !pn_cable(&s) && (wflag || (u.there && (u.state == ST_CONNECTING || u.state == ST_CONNECTED)));
            if (l1 == 2) {
                if (last_l1 != 2) p2_t0 = now;
                if (now - p2_t0 >= 10000u) g_p2cond = 0;
                int b58 = hmi_br_get(B58_TAG);
                hide = b58 == 0 && g_p2cond;
            }
            STORE(g_p2hide, hide);
        }
        want_texts(&s, &u, l1, top, &w);
        tp_texts(&w, l1);                                    /* a view shown as text */
        STORE(g_ours_live, w.br[BR_A]);
        if (g_ph_want) prep_fill(&s, &u, top);
        int dropped = apply(&w, l1, top, l1 && l1 != last_l1);
        STORE(g_ph_on, g_ph_want && g_prep.valid);           /* on once g_prep holds a round */
        ST.ph_on = (uint32_t)LOAD(g_ph_on);
        if (!dropped) last_l1 = l1;                          /* a dropped entry round counts as an entry again */
        {   /* bar labels white (hook on or off); the lock only when a record is not white */
            static int tc_l1;
            if (l1 && !tc_l1) { hmi_lock(); tc_visit(); hmi_unlock(); }
            tc_l1 = l1;
            if (l1 && g_texts_ok && tc_due()) { hmi_lock(); tc_fix(); hmi_unlock(); }
        }
        tc_report();
        ev_tick(l1, (int)ST.item);
        {   /* a page entry the hook saw: into the ring (the hook never writes the ring: one writer) */
            static uint32_t e_seen;
            uint32_t e = LOAD(ST.ph_entries);
            if (e != e_seen) { e_seen = e; ev(EV_PAGE, (int)LOAD(g_ph_evv)); }
        }
        int tick = busy || act_busy() || g_p.view != PV_NONE ? TICK_BUSY_MS : TICK_IDLE_MS;
        if (np_wait >= 0 && np_wait < tick) tick = np_wait > 10 ? np_wait : 10;
        if (l1) {                                            /* on App-Connect: a page change
                                                              * runs the next tick within ~20 ms (two RAM reads a slice) */
            for (int k = tick; k > 0; k -= 20) { os_wait(&g_wake, seen, k < 20 ? k : 20); if (LOAD(g_wake) != seen || l1_now() != l1) break; }
        } else os_wait(&g_wake, seen, tick);
    }
    return 0;
#undef s
#undef npop
}
