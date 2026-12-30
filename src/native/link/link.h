/* The native link: native pop-ups + the Phones list driver (list.c). (the list on by default
 * where hmiprep applied the gate word; VW's layout written at open and put back at close; the engineering-page guard.)
 * hmi <-> wcpd without the add-on
 *
 * core.c is the logic (state files, wcpd's ui.sock, press queue, which text goes where). It talks to the world only
 * through the os_* and hmi_* calls below: os_hmi.c implements them inside the changed hmi (kernel calls, hmi's own
 * functions at positions from the generated header), test/os_host.c on a host (POSIX, a fake hmi) for the harness.
 * No positions in this file. */
#ifndef LINK_H
#define LINK_H
#include <stdint.h>
#include <stddef.h>
#include <wchar.h>

/* text slots (helper A's own slots + System information's row) and switches, by role */
enum { SL_TITLE, SL_SUB, SL_EXTRA, SL_PHONES, SL_WIRELESS, SL_STATUS, SL_SI, SL_N };
enum { BR_A, BR_P, BR_TITLE, BR_SUB, BR_GLOW_PH, BR_GLOW_WL, BR_N };
enum { LW = 130 };     /* the longest text we hand hmi, in characters (slots are shorter: os pads to their length) */

/* ---- the os side ---- */
uint32_t os_now_ms(void);                               /* monotonic */
void os_wait(volatile int *word, int seen, int ms);     /* sleeps up to ms, or until *word != seen / os_wake */
void os_wake(volatile int *word);
int os_read(const char *path, char *buf, int cap);      /* whole small file, 0-terminated; -1 if absent */
int os_exists(const char *path);
int os_request(const char *name, const char *line);     /* run.sh's /tmp/run/wcp/<name>: new name, then renamed; 0 ok */
int os_unrequest(const char *name);                     /* removes /tmp/run/wcp/<name>: 0 removed, 1 not there, -1 not
                                                         * removed (core.c's take-back decides whether it may) */
int os_sock(void);                                      /* non-blocking connect to wcpd's ui.sock; fd or -1 */
int os_send(int fd, const char *b, int n);              /* never blocks, never SIGPIPE; n sent or -1 */
int os_recv(int fd, char *b, int n);                    /* never blocks: n, 0 = closed, -1 = nothing yet, -2 = error */
void os_close(int fd);
/* (os_addon_active is gone with the screen add-on; LI_ADDON/LI_ADDON_LATE stay reserved in the stats words) */
int os_cable_hw(int *adapter);                          /* a cable phone on USB by its own look (the add-on's
                                                         * cable_hw): 0 none, 1 usb0 up or an Apple device, 2 Android accessory;
                                                         * *adapter = 1 when the dongle's USB IDs are there (run.sh's
                                                         * usbscan list: 0bda:1a2b, 0bda:c8??, 0bda:b8??), else 0 */

/* ---- hmi's side (each a stock function or a read of hmi's memory) ---- */
int hmi_gfx_up(void);                                   /* hmi's off-screen pictures exist and a screen is up */
int hmi_lock_nests(void);                               /* the graphics lock is the nesting kind */
void hmi_lock(void);
void hmi_unlock(void);
int hmi_layer(int i);                                   /* screen id on layer i, -1 none; i < hmi_nlayers() */
int hmi_nlayers(void);
int hmi_scr_a(void), hmi_scr_p(void), hmi_scr_sysinfo(void), hmi_scr_115(void), hmi_scr_113(void);
int hmi_scr_carplay(void);                              /* CarPlay's own screen (layer 0 while it shows) */
uint32_t hmi_touch_tag(void);
int hmi_text_same(int slot, const wchar_t *w);          /* the slot holds w now */
void hmi_text(int slot, const wchar_t *w);              /* hmi's literal-text function, padded to the slot's length */
void hmi_branch(int br, int idx);                       /* hmi's switch function */
int hmi_branch_live(int br);                            /* that switch's live value (the setter's own
                                                         * compare word), -1 = not readable */
int hmi_glow_init(int which);                           /* the glow switch's stock value (0 Phones, 1 Wireless) */
int hmi_frame(int l1, int top);                         /* one frame on the screen now up (alpha nudge); 0: the value did
                                                         * not follow (the event ring says so) */
void hmi_click(void);                                   /* the radio's own key click */
/* hmi's own pop-up screens through the add-on's car-proven npop.h (os_hmi.c compiles it in; core.c sees only
 * this): np_want/np_tick/np_take/np_off on the link thread, np_note on hmi's thread inside the touch hook */
struct np_req;
void hmi_np_want(const struct np_req *r);               /* 0 = nothing wanted */
int hmi_np_tick(int l1_ok, uint32_t now);               /* ms until it wants to run again, -1 none; takes the lock */
int hmi_np_take(void);                                  /* the next button released on ours (0..), or -1 */
int hmi_np_note(uint32_t tag, const uint32_t d[3]);     /* hmi's thread: 1 = one of our pop-up's buttons (glow, click) */
int hmi_np_gave_up(int kind);                           /* that kind never showed in this start: not offered again */
void hmi_np_off(void);                                  /* ours down at once, the templates as they were */
int hmi_np_layer(void);                                 /* hmi's pop-up layer */
uint32_t hmi_np_stat(int which);                        /* 0 shows 1 yields 2 downs 3 presses 4 broken 5 shown kind+1 */

/* ---- the Phones list: screen 0x30 (the stock "Paired devices" screen's pieces), by tag and layout ---- */
enum { LR_N = 5, LB_N = 6, LINK_ROW_H = 68, LINK_TAP_PX = 20 };   /* a drag of a whole row moves the window; a tap
                                                                   moves at most LINK_TAP_PX (S) */
struct hmi_list_row { uint32_t grp, content_br, icon_br, bin_br, bin_icon_br, st_audio, st_phone, name, row_touch, bin_touch; };
struct hmi_list_map {
    int scr, layer, tmpl, pop_layer;                    /* our screen, its layer, the stock template screen, pop-up layer */
    uint32_t title, box[LB_N];                          /* text layouts: title, empty box (big line, 5 body lines) */
    uint32_t back_touch, add_touch, delall_touch, catch_tag;
    uint32_t back_glow_br, add_icon_br, delall_br, body_br, cursor_grp;
    struct hmi_list_row row[LR_N];
};
const struct hmi_list_map *hmi_list_map(void);          /* 0: no list in this build */
void hmi_show(int scr);                                 /* engine show / hide (reaches the layer list at the next frame) */
void hmi_hide(int scr);
int hmi_br_get(uint32_t tag);                           /* live value (the setter's own compare word); -1 bad tag */
void hmi_br_set(uint32_t tag, int v);
int hmi_st_get(uint32_t tag);                           /* live value; -1 bad tag */
void hmi_st_set(uint32_t tag, int v);
int hmi_xy_get(uint32_t tag, int *x, int *y);           /* 0 ok (hmi's own getter) */
void hmi_xy_set(uint32_t tag, int x, int y);
int hmi_lit_max(uint32_t layout);                       /* the layout's length in characters */
int hmi_lit_id(uint32_t layout);                        /* the text id it shows, -1 = a literal */
void hmi_lit_read(uint32_t layout, wchar_t *w, int cap);/* what it holds now (0-terminated, cut at cap - 1) */
int hmi_lit_same(uint32_t layout, const wchar_t *w);
void hmi_lit_set(uint32_t layout, const wchar_t *w);    /* literal, padded to the layout's length */
void hmi_lit_set_id(uint32_t layout, int id);
/* ---- the list's layout: VW's own values on the shared pieces (what its Paired-devices page writes on show), and
 * the gate word ---- */
enum { LO_X = 1, LO_XY, LO_SX, LO_SY, LO_TINT, LO_TCOL };  /* move x (y kept), move x+y, stretch x / y (the other kept),
                                                           * picture tint, text colour */
int hmi_list_lay(const uint8_t **op, const uint32_t **tag, const uint32_t **val);   /* the table (n values); 0 none */
int hmi_list_gate(void);                                /* 1: hmiprep applied the list's lines (our screen can show) */
int hmi_sc_get(uint32_t tag, uint32_t *sx, uint32_t *sy);   /* a stretch (IEEE float bits); 0 ok (hmi's scale record) */
void hmi_sc_set(uint32_t tag, uint32_t sx, uint32_t sy);
int hmi_tint_get(uint32_t tag, uint32_t *c);            /* a picture's tint (the setter's own compare word); 0 ok */
void hmi_tint_set(uint32_t tag, uint32_t c);
int hmi_tcol_get(uint32_t tag, uint32_t *c);            /* a text's colour (the setter's own compare word); 0 ok */
void hmi_tcol_set(uint32_t tag, uint32_t c);
/* ---- the add-on's phone mark (wcpui/mark.h) and page-113 skip (wcpui/skip113.h) without the add-on (mark.c).
 * The list owner's places as offsets, its two stock functions as pointers: os_hmi.c from
 * hmi_gen.h, the host test from a fake owner ---- */
struct hmi_mk {
    uint32_t serial, shown, rec_serial, rec_choice, rec_n, rec_stride;   /* the current serial, "113 shown" byte, records */
    void (*recv)(void *inst, unsigned grp, unsigned sub, const uint8_t *data, unsigned len);   /* its VMF receiver */
    void (*set)(void *inst, unsigned choice);           /* the list setter (acts on the current serial) */
};
const struct hmi_mk *hmi_mk(void);                      /* 0: not in this build (the header has no MK_/SK_ part) */
int hmi_mk_hooks(void);                                 /* the setter's entry and the timer's 2 pop-up calls: 1 branch to
                                                         * our stubs (hmi.patch's mark lines), 0 stock, -1 neither */
int hmi_mk_wrap(int in);                                /* the owner's vtable pointer to our copy (1) / back (0): 1 done,
                                                         * 0 the owner is not there yet, -1 not as known */

/* ---- core.c ---- */
void link_touch(void **argv);                           /* the touch hook: hmi's thread, never waits */
void link_draw(void);                                   /* the draw hook: hmi's frame thread, VW's lock held, RAM only */
void *link_main(void *arg);                             /* the link thread */
struct link_stats {                                     /* RAM only (later stages dump it; tests read it) */
    uint32_t magic, state, ticks, presses, ours, dropped, beats, beat_fail, acts, acts_ok, acts_lost, reqs, texts,
             branches, frames, files, view, view_n, inert_why,
 pview, pacts, np_shows, np_yields, np_downs, np_presses, np_broken, np_kind, item,
             /* the list */
             l_state, l_opens, l_closes, l_close_why, l_open_fail, l_writes, l_rewrites, l_restores, l_skipped, l_window,
             l_selects, l_forgets, l_pairs, l_drags, l_taps, l_clicks, l_pop_wait,
 l_lay, l_lay_back, l_lay_fix, l_eng, l_gate,
             /* run.sh requests taken back (no answer in time, still unread) */
             reqs_back,
             /* the native Disconnect: the gate word now, VW Disconnect presses, of
              * them in a wireless session, resets skipped, resets left to VW, pause requests, off (1 wcp-ndisc-off, 2 pause
              * not confirmed: VW's own for the rest of the start) */
             d_gate, d_presses, d_wl, d_skips, d_passes, d_pauses, d_off,
             /* (mark.c) the phone mark and the page-113 skip */
             mk_state, mk_healed, mk_refused, mk_pops, sk_sets, sk_used, sk_unused, sk_kept, sk_olds, sk_idles,
             /* the draw hook: gate now (1 on), renders seen, page entries, hook writes
              * (texts + switches), entries whose slots differed from the prepared texts in the next renders (should
              * stay 0), link-thread rounds dropped because the page changed under them */
             ph_on, ph_runs, ph_entries, ph_writes, ph_stale, ph_dropped,
             /* on (1 runs, 0 not: pg_why 2 touch table full, 3 box too small), state, opens, closes,
              * close why, open fails, requests, request writes failed, taps, put backs, layout writes at the last open
              * (1000 + i: entry i not read), engineering-page hides, Restart now answers */
             pg_on, pg_why, pg_state, pg_opens, pg_closes, pg_close_why, pg_open_fail, pg_reqs, pg_req_fail, pg_taps,
             pg_restores, pg_lay, pg_eng, pg_restarts;
};
enum { MKS_WRAP = 1, MKS_HEAL = 2, MKS_GUARD = 4, MKS_SKIP = 8, MKS_MARKOFF = 16, MKS_SKIPOFF = 32, MKS_HOOKS = 64,
       MKS_NOHOOKS = 128, MKS_REFUSED = 256, MKS_NONE = 512, MKS_OWNER = 1024, MKS_BYTE = 2048, MKS_NOMARKGUARD = 4096 };   /* mk_state bits */
/* mark.c: the link thread's part (after hmi draws, every round), everything out (the link goes quiet); hmi's
 * threads' parts (the receiver in our vtable copy, the setter stub's and the pop-up stub's C halves) */
void mark_tick(uint32_t now);
void mark_off(void);
void link_mk_recv(void *inst, unsigned grp, unsigned sub, const uint8_t *data, unsigned len);
int link_mk_refuse(void *proxy, uint32_t lr);
int link_mk_pop_ok(uint32_t mgr, uint32_t id);
extern struct link_stats link_stats;
/* the event ring, right after link_stats in memory (link.ld.in): 2 + LINK_EVR_N words for hmiprep peek */
enum { LINK_EVR_N = 30 };
struct link_ring { uint32_t magic, head, ev[LINK_EVR_N]; };
extern struct link_ring link_ring;
enum { EV_STATE = 1, EV_SCREEN, EV_VIEW, EV_TEXT, EV_NPSHOW, EV_NPBROKEN, EV_ADD, EV_CABLE, EV_BACKEND, EV_LIST, EV_ITEM,
       EV_ACT, EV_PRESS, EV_FRAME, EV_PAGE, EV_TCOL, EV_TCOLB, EV_KBD };   /* value: STATE state*16 + why (RUN: texts ok*2 + list on); SCREEN l1; VIEW / TEXT a PV_*;
                              * NPSHOW shown kind + 1; NPBROKEN the given-up kinds' bits; ADD add=; CABLE the cable kind;
                              * BACKEND wcpd answers; LIST l_state; ITEM pn_item (0 none); ACT an LA_*; PRESS BT_* released;
                              * FRAME the frame request's value stopped following (failures so far, max 255) / 0 again;
                              * PAGE a page entry seen by the draw hook: 16*l1 + its writes (max 15);
                              * TCOL a bar label's colour was not white before our write (1 A-Wireless/P-Phones,
                              * 2 P-Wireless), TCOLB four times: that colour's bytes, A R G B;
                              * KBD the keyboard for our car name: 16 * KC_* counter + its new count (max 15) */
enum { LS_BOOT, LS_INERT, LS_WAIT_GFX, LS_RUN };
enum { LI_NONE, LI_ADDON, LI_NOLINK, LI_NOGFX, LI_ADDON_LATE };
enum { LV_NONE, LV_PHONES, LV_WIRELESS, LV_FORGET };   /* the pop-up our bar buttons ask for; LV_FORGET: the list's
                                                          Forget? confirm is wanted (core.c shows it with npop) */
enum { LL_CLOSED, LL_OPENING, LL_OPEN };                 /* l_state */
enum { LC_NONE, LC_BACK, LC_L1, LC_TAKEN, LC_SELECT, LC_NOSHOW, LC_OFF };   /* l_close_why */
/* actions for the pop-ups of later stages (and the tests): wcpd verbs and run.sh requests */
enum { LA_SELECT, LA_FORGET, LA_PAIR, LA_PAIR_CANCEL, LA_CONNECT, LA_WL_ON, LA_WL_OFF, LA_WL_RESTART, LA_WL_PAUSE };
void link_act(int act, const char *addr);              /* link thread only */

/* ---- core.c <-> list.c ---- */
struct list_in {                                        /* what the list shows: core.c fills it from panel.h's rules */
    int adapter_out;                                    /* the adapter box ("not connected"; also the cable case) */
    int known;                                          /* wcpd's list is known (ui-state there) */
    int n;
    struct { char addr[18]; char name[65]; int active; } ph[8];
    int can_select;                                     /* panel.h's pn_add_block() == AB_OK */
    char why[96];                                       /* not AB_OK: the short reason (title, box when unknown) */
    char why_body[160];
    int pair_left;                                      /* > 0: visible for Add phone (seconds) */
    int pages;                                          /* card switch: "More phones" row instead of drags */
    int paused;                                         /* wireless paused (pn_paused, no Disconnect on its way): a
                                                         * row tap selects and turns wireless on (link_select) */
    uint32_t gen;                                       /* changes with every new ui-state / sys-state */
};
void link_wide(const char *s, wchar_t *w, int cap);     /* UTF-8 -> hmi's wide text (panel.h's pn_wide) */
int link_tag_add(uint32_t tag);                         /* the touch hook's table: index, -1 full (before presses run) */
void link_tags_live(uint32_t queue, uint32_t click);    /* bit per index: queued / clicked on a tap's release */
struct link_ev { uint32_t tag, x, y, e; };
void list_setup(void);                                  /* after hmi draws: tags into the table */
void list_want_open(void);                              /* the Phones button was released */
int list_tick(uint32_t now, const struct list_in *in, int l1);   /* each tick; 1 = keep ticking fast */
int list_press(const struct link_ev *e, uint32_t now);   /* a queued press on a list tag; 1 = taken */
void link_confirm(int yes);                             /* the Forget? pop-up's answer (core.c's npop confirm / tests) */
void list_off(void);                                    /* down at once, put back (before the link goes inert) */
int list_forget(char *addr, char *name);                /* 2 = the confirm is asked: addr[18], name[65] copied */
int link_list_add(int can);                             /* the magnifier: 1 = core.c's pop-up took it */
void list_guard(uint32_t now);                          /* our screen up while the list is closed: hidden */
int list_undo(uint32_t now);                            /* a close's put back once our screen left layer 3; 1 = due */

/* ---- the native Disconnect. VW's own Disconnect runs as it is; during a
 * wireless session the link asks run.sh for wireless-pause (the add-on's request) and hmi's USB power reset that would
 * follow (when carplay_App reports the session closed) is skipped. Two hooks (stubs.S), on hmi's thread(s): RAM words
 * only, never a file, socket or kernel call, never a wait. ---- */
void link_disc_press(void);     /* VW's Disconnect arming hmi's reset flag (every Disconnect): latch = the gate word now */
int link_disc_reset(int v);     /* the reset site's read of that flag (v): 1 = skip the reset (the stub disarms the flag
                                 * through VW's setter and hmi takes its no-reset branch), 0 = VW's value as it is */
void link_select(const char *addr);                     /* a row tap: select; paused: + wireless on (full.c) */
/* ---- the settings page: our screen 0x31 (VW Setup-page pieces), page.c ---- */
struct hmi_page_row { uint32_t show_br, touch, bg[3], sw, tick[2], txt[2]; };   /* touch 0: row 5 (taken by position) */
struct hmi_page_slot { uint32_t show_br, touch, bg, check_br, tick[2], txt; };
struct hmi_page_box { uint32_t open_br, out, grp; int n; struct hmi_page_slot slot[6]; };
struct hmi_page_map {
    int scr, layer, tmpl[3];                            /* our screen, its layer, the templates 0xe6 0xef 0xf0 */
    uint32_t catch_tag, back_touch, back_glow, title;
    struct hmi_page_row row[6];                         /* row 6: "Car name" (0xe6's first plain row, moved to y 335) */
    struct hmi_page_box box[2];                         /* 0: Keep connected's (0xef's), 1: Wi-Fi channel's (0xe6's) */
    uint32_t lit_show, lit_sw, lit_bg[3], lit_txt[2];   /* 0xef's box: its copy of the row it opens at */
};
const struct hmi_page_map *hmi_page_map(void);          /* 0: not in this hmi (settings.patch's record not there) */
int hmi_page_gate(void);                                /* 1: 0x31's gate word is in */
int hmi_page_lay(const uint8_t **op, const uint32_t **tag, const uint32_t **val, const uint8_t **own);
enum { PG_CLOSED, PG_OPENING, PG_OPEN };
enum { PC_NONE, PC_BACK, PC_L1, PC_TAKEN, PC_NOSHOW, PC_OFF };
enum { PG_POP_NONE, PG_POP_RESET, PG_POP_RESTART };
struct page_in {                                        /* core.c fills it (sys-state + settings-state + the panel) */
    int wl_on, wl_busy, running;                        /* the Wireless switch as shown, a turn on/off on its way, wireless
                                                         * runs now (the Restart-now question only then) */
    char carname[44];                                   /* up to 40 bytes of UTF-8 (20 characters) */
    int known, cardtest, ack_seq, ack_ok;               /* settings-state: there, card test mode (values not used), answer */
    int standby, channel, logpage;                      /* seconds; 0 auto / channel; 1 on 0 off; -1 unknown */
    int src[3];                                         /* per key: 0 default, 1 screen, 2 card */
    uint32_t gen;
};
void link_tags_live2(int who, uint32_t queue, uint32_t click);   /* who 0 the list, 1 the page: their bits ORed */
int page_setup(int on);                                 /* after the list's tags: 1 = the page runs this start */
int page_on(void);
void page_want_open(void);
void page_want_reopen(void);                            /* after the keyboard: a due Restart question stays due */
int page_tick(uint32_t now, const struct page_in *in, int l1);
int page_press(const struct link_ev *e, uint32_t now);  /* 1 = one of the page's tags */
int page_undo(uint32_t now);
void page_guard(uint32_t now);
void page_off(void);
void page_parse(const char *text, struct page_in *in);
int page_pop(void);                                     /* the pop-up the page wants now (PG_POP_*) */
void page_pop_shown(int kind);
void page_pop_answer(int kind, int yes);
void page_pop_drop(void);
void page_np(int up);                                   /* core.c: one of its pop-ups is up (the catch-all is its tap-outside) */
void link_wl_set(int on);                               /* the Wireless row: as the pop-up's Turn on / off */
void link_wl_restart(void);                             /* Restart now: the existing wireless-restart request */
void page_kbd_name(const char *utf8);                   /* the keyboard's taken name -> request-set carname=<hex> */
/* ---- VW's own keyboard (screen 0xf5) for OUR car name: kbd.c ---- */
enum { KC_REQ, KC_OPEN, KC_REFUSED, KC_EXPIRED, KC_FILL_OURS, KC_FILL_VW, KC_TAKE, KC_TAKE_VW, KC_BACK, KC_GONE, KC_TEXT_BAD, KC_N };
void kbd_enable(int on);
int kbd_on(void);
void kbd_zone(int live, uint32_t tag, int x0, int y0, int x1, int y1, int scr, int layer, const char *name);
int kbd_tick(uint32_t now, char *name, int cap, int *back);
int kbd_touch(uint32_t tag, uint32_t x, uint32_t y);   /* hmi's touch thread: a tap's release; 1 = the keyboard asked for */
uint32_t kbd_count(int i);
int kbd_state(void);
void link_kbd_tail(void);                               /* hmi's page thread (stubs.S) */
int link_kbd_fill(char *buf);
int link_kbd_take(void *page);
void link_kbd_back(void);
int hmi_kbd_ok(void);                                   /* 1: the keyboard's 5 sites are ours in this hmi (hmiprep applied) */
int hmi_kbd_scr(void);                                  /* VW's keyboard screen id */
int hmi_kbd_open(void);                                 /* page thread: VW's Name-row open sequence; 0 done */
int hmi_kbd_page_ok(void *page);                        /* page thread: the keyboard page in the Name-row mode */
int hmi_kbd_text(void *page, uint16_t *w, int cap);     /* page thread: its text (UTF-16 units), -1 not readable */
#endif
