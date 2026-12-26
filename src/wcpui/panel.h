/* WCPFULL's App-Connect add-on: what the screens say, where the pop-ups are and what a tap means.
 * Plain code with no radio in it, so the host test can run it (test/panel_test.c). Screen pixels, 800x480.
 * Spec: the UI spec (14 screens) and its interface contract:
 *   /tmp/run/wcp/ui-state  (wcpd)    state=idle|connecting|connected|notfound|adding|failed, name=, last=, pair_left=,
 *                                    added=, retry= (with failed), phone=<addr>|<0/1>|<name> lines (most recent first),
 *                                    gaveup=1 (with notfound: the reconnect safety net gave up, no more tries by itself),
 *                                    pressconnect=1 (the radio's page 115 waits for the user's Connect for our start)
 *   /tmp/run/wcp/sys-state (run.sh)  wireless=on|off, adapter=yes|no, cable=carplay|android|other|none, btbusy=0|1,
 *                                    wifi=<band · channel>, version=<X.Y.Z[-beta.N] · date>, logs=car.local|off
 *                                    bt=on|off, pending=restart (the spec's "Contract changes (back end)"; wifi=off = none;
 *                                    no cable phone name: run.sh does not know it), start=adapter|starting|ready|failed
 *                                    and startwhy= (our start's stage, only while wireless=on and adapter=yes)
 * wcpd's ui-state counts only while wcpd answers and run.sh says wireless on, adapter yes, start ready (or no
 * start= at all): else it is treated as absent at once (no stale "visible", countdown or "connecting").
 *   ui.sock (wcpd)    list, select <addr>, pair, forget <addr>, connect, pair-cancel
 *   /tmp/run/wcp/request (run.sh)    one line: wireless-on | wireless-off | wireless-restart | wireless-pause
 * wireless-pause: Disconnect tapped during a wireless session; run.sh stops the wireless side as Wireless off
 * does but only for this start (the mode file stays; the wake or the next start, or Wireless on, ends it) and says
 * paused=disconnect in sys-state while it lasts.
 * Names only, never Bluetooth addresses: a phone without a name is "iPhone". */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <wchar.h>

/* ---- texts (UTF-8), in one place ---- */
#define T_PHONES "Phones"
#define T_WIRELESS "Wireless"
#define T_IPHONE "iPhone"

enum {
    PN_MAX_PHONES = 8,          /* as wcpd keeps */
    PN_NAME = 65,
    /* the bar */
    PN_BAR_Y = 396, PN_SLOT0_W = 131, PN_SLOT_W = 121,
    /* pop-ups: bottom edge 10 px above the bar, a pointer down to the button */
    PN_POP_BOTTOM = 386, PN_PTR_H = 10,
    PN_HDR_H = 48, PN_ROW_H = 60, PN_ADD_H = 54, PN_SHOWN = 4, PN_X_ZONE = 56,
    PN_LIST_W = 440, PN_ADD_W = 560, PN_ADD_H2 = 320, PN_FORGET_W = 440, PN_FORGET_H = 200,
    PN_WL_W = 440, PN_WL_H = 336,
    PN_BTN_H = 46,
    /* the banner (radio Bluetooth busy) */
    PN_BAN_X = 24, PN_BAN_Y = 50, PN_BAN_W = 752, PN_BAN_H = 70,
    /* App-Connect's centre (screen without a phone): spinner and the "not found" buttons under the radio's text */
    PN_SPIN_Y = 248, PN_NF_Y = 244, PN_STAT_Y = 240, PN_STAT_H = 30, PN_STAT_Y2 = 352, PN_NF_W1 = 210, PN_NF_W2 = 290, PN_NF_GAP = 16,
};

/* ---- what wcpd says (ui-state) ---- */
enum { ST_IDLE, ST_CONNECTING, ST_CONNECTED, ST_NOTFOUND, ST_ADDING, ST_FAILED };
struct pn_phone { char addr[18]; char name[PN_NAME]; int active; };
struct pn_ui {
    int there;                  /* the file was read */
    int state, pair_left;       /* pair_left: -1 = not visible for pairing */
    int retry;                  /* state=failed: seconds until the radio's start is tried again; -1 = not said */
    int gaveup;                 /* gaveup=1 with notfound: wcpd's safety net gave up; nothing is tried by itself */
    int iosadd;                 /* iosadd=1: the HMI counts the session's device as an iPhone (its page: no name) */
    int hminame;                /* (stock routes) hminame=1: wcpd's iPod name reached the HMI: its own tile shows the name */
    int addonly;                /* addonly=1: card wcp-addonlyvisible (new phones only through Add phone) */
    int pconn;                  /* pressconnect=1: the radio's page 115 waits for Connect for our phone's start */
    char name[PN_NAME], last[PN_NAME], added[PN_NAME];
    int n;
    struct pn_phone ph[PN_MAX_PHONES];
};
/* ---- what run.sh says (sys-state) ---- */
enum { PS_NONE, PS_ADAPTER, PS_STARTING, PS_READY, PS_FAILED };     /* start= values; PS_NONE = not said */
struct pn_sys {
    int there;
    int wireless, adapter, cable, btbusy;   /* wireless/adapter: 1 yes, 0 no; cable: 0 none, 1 CarPlay, 2 Android */
    int bt;                                 /* bt=on|off: 1 on, 0 off, -1 not said */
    int pending;                            /* pending=restart: Wireless was turned on, it starts at the next start */
    char wifi[40], version[40], logs[24];   /* wifi: "" = off */
    int start;                              /* PS_* */
    char startwhy[80];
    /* set by the caller, kept by pn_parse_sys: wcpd's ui.sock answers; a cable phone seen on USB by the
     * add-on itself (usb0 with a link, an Apple or Android-accessory device; held 3 s after it went; or the
     * radio's own cable pop-ups on the screen; 2 = an Android phone); cablestock: the card switch
     * wcp-cablestock, App-Connect exactly stock while a cable phone is there */
    int backend, hwcable, cablestock;
    /* paused: run.sh's paused=disconnect (wireless stopped by a Disconnect tap for this start only);
     * dcpend: set by the caller, kept by pn_parse_sys: a Disconnect tap is on its way to run.sh (shown at once) */
    int paused, dcpend;
    /* set by the caller, kept by pn_parse_sys: the not-found buttons are hmi's own pop-up (its texts name them) */
    int npitems;
    int conn113;    /* (the add-on's own) the radio's connecting pop-up is up but not drawn: our text says it */
    char carname[41];   /* run.sh's carname= ("RCD 330 Air XXXX"); "" = not said (pn_carname: the default name);
                         * 40 bytes + NUL: a VW Bluetooth name is up to 20 characters / 40 bytes of UTF-8 */
};

static void pn_copy(char *d, size_t cap, const char *s, size_t n)
{
    size_t k = 0;
    size_t i = 0;
    for (; i < n && k + 1 < cap; i++) if ((unsigned char)s[i] >= 0x20 && s[i] != 0x7f) d[k++] = s[i];
    /* cut short: never in the middle of a UTF-8 character (drop a lead byte whose continuation bytes did not fit) */
    if (i < n && k && ((unsigned char)s[i] & 0xc0) == 0x80) {
        while (k && ((unsigned char)d[k - 1] & 0xc0) == 0x80) k--;
        if (k && ((unsigned char)d[k - 1] & 0x80)) k--;
    }
    while (k && d[k - 1] == ' ') k--;
    d[k] = 0;
}
static int pn_is_addr(const char *s)        /* "AA:BB:CC:DD:EE:FF": never shown */
{
    if (strlen(s) != 17) return 0;
    for (int i = 0; i < 17; i++) {
        char c = s[i];
        if (i % 3 == 2 ? c != ':' : !((c >= '0' && c <= '9') || (c >= 'A' && c <= 'F') || (c >= 'a' && c <= 'f'))) return 0;
    }
    return 1;
}
/* a phone name's typographic punctuation as plain ASCII: iPhone names carry U+2019 (Test\u2019s iPhone); hmi's
 * text slots and pop-ups and our drawn font may not have it (a gap or box instead). In place: the text only shrinks. */
static void pn_ascii_punct(char *n)
{
    char *w = n;
    for (const unsigned char *r = (const unsigned char *)n; *r; ) {
        char c = 0; int k = 0;
        if (r[0] == 0xe2 && r[1] == 0x80 && r[2]) {
            unsigned x = r[2];
            if (x == 0x98 || x == 0x99 || x == 0x9a || x == 0x9b || x == 0xb2) c = '\'';       /* ‘ ’ ‚ ‛ ′ */
            else if (x == 0x9c || x == 0x9d || x == 0x9e || x == 0x9f || x == 0xb3) c = '"';  /* “ ” „ ‟ ″ */
            else if (x >= 0x90 && x <= 0x95) c = '-';                                       /* hyphens, dashes */
            if (c) k = 3;
        } else if (r[0] == 0xca && (r[1] == 0xbc || r[1] == 0xb9)) { c = '\''; k = 2; }        /* modifier apostrophes */
        else if (r[0] == 0xc2 && r[1] == 0xa0) { c = ' '; k = 2; }                           /* no-break space */
        if (k) { *w++ = c; r += k; } else *w++ = (char)*r++;
    }
    *w = 0;
}
static void pn_fix_name(char *n) { pn_ascii_punct(n); if (!n[0] || pn_is_addr(n)) strcpy(n, T_IPHONE); }

static int pn_key(const char *l, size_t len, const char *k, const char **v, size_t *vn)
{
    size_t kn = strlen(k);
    if (len < kn + 1 || strncmp(l, k, kn) || l[kn] != '=') return 0;
    *v = l + kn + 1; *vn = len - kn - 1;
    return 1;
}

/* Returns 1 if anything changed. Anything malformed is skipped. */
static int pn_parse_ui(struct pn_ui *u, const char *text)
{
    struct pn_ui r;
    memset(&r, 0, sizeof r);
    r.there = 1; r.pair_left = -1; r.retry = -1;
    for (const char *l = text; l && *l; ) {
        const char *e = strchr(l, '\n'), *v;
        size_t len = e ? (size_t)(e - l) : strlen(l), vn;
        if (len >= 6 + 17 + 3 && !strncmp(l, "phone=", 6) && l[23] == '|' && (l[24] == '0' || l[24] == '1') && l[25] == '|') {
            if (r.n < PN_MAX_PHONES) {
                struct pn_phone *p = &r.ph[r.n++];
                memcpy(p->addr, l + 6, 17);
                p->active = l[24] == '1';
                pn_copy(p->name, sizeof p->name, l + 26, len - 26);
                pn_fix_name(p->name);
            }
        } else if (pn_key(l, len, "state", &v, &vn)) {
            r.state = vn == 10 && !strncmp(v, "connecting", 10) ? ST_CONNECTING : vn == 9 && !strncmp(v, "connected", 9) ? ST_CONNECTED :
                      vn == 8 && !strncmp(v, "notfound", 8) ? ST_NOTFOUND : vn == 6 && !strncmp(v, "adding", 6) ? ST_ADDING :
                      vn == 6 && !strncmp(v, "failed", 6) ? ST_FAILED : ST_IDLE;
        } else if (pn_key(l, len, "name", &v, &vn)) pn_copy(r.name, sizeof r.name, v, vn);
        else if (pn_key(l, len, "last", &v, &vn)) pn_copy(r.last, sizeof r.last, v, vn);
        else if (pn_key(l, len, "added", &v, &vn)) pn_copy(r.added, sizeof r.added, v, vn);
        else if (pn_key(l, len, "pair_left", &v, &vn)) {
            int s = 0, ok = vn > 0 && vn < 6;
            for (size_t i = 0; ok && i < vn; i++) { if (v[i] < '0' || v[i] > '9') ok = 0; else s = s * 10 + v[i] - '0'; }
            if (ok) r.pair_left = s;
        } else if (pn_key(l, len, "retry", &v, &vn)) {
            int s = 0, ok = vn > 0 && vn < 6;
            for (size_t i = 0; ok && i < vn; i++) { if (v[i] < '0' || v[i] > '9') ok = 0; else s = s * 10 + v[i] - '0'; }
            if (ok) r.retry = s;
        } else if (pn_key(l, len, "gaveup", &v, &vn)) r.gaveup = vn == 1 && v[0] == '1';
        else if (pn_key(l, len, "pressconnect", &v, &vn)) r.pconn = vn == 1 && v[0] == '1';
        else if (pn_key(l, len, "iosadd", &v, &vn)) r.iosadd = vn == 1 && v[0] == '1';
        else if (pn_key(l, len, "hminame", &v, &vn)) r.hminame = vn == 1 && v[0] == '1';
        else if (pn_key(l, len, "addonly", &v, &vn)) r.addonly = vn == 1 && v[0] == '1';
        l = e ? e + 1 : 0;
    }
    if (r.name[0]) pn_fix_name(r.name);
    if (r.last[0]) pn_fix_name(r.last);
    if (r.added[0]) pn_fix_name(r.added);
    int changed = memcmp(&r, u, sizeof r) != 0;
    *u = r;
    return changed;
}

static int pn_parse_sys(struct pn_sys *s, const char *text)
{
    struct pn_sys r;
    memset(&r, 0, sizeof r);
    r.there = 1; r.wireless = 1; r.adapter = 1; r.bt = -1;
    r.backend = s->backend; r.hwcable = s->hwcable; r.cablestock = s->cablestock; r.dcpend = s->dcpend; r.npitems = s->npitems; r.conn113 = s->conn113;
    for (const char *l = text; l && *l; ) {
        const char *e = strchr(l, '\n'), *v;
        size_t len = e ? (size_t)(e - l) : strlen(l), vn;
        if (pn_key(l, len, "wireless", &v, &vn)) r.wireless = !(vn == 3 && !strncmp(v, "off", 3));
        else if (pn_key(l, len, "adapter", &v, &vn)) r.adapter = vn == 3 && !strncmp(v, "yes", 3);
        else if (pn_key(l, len, "cable", &v, &vn)) r.cable = vn == 7 && !strncmp(v, "carplay", 7) ? 1 : vn == 7 && !strncmp(v, "android", 7) ? 2 : 0;
        else if (pn_key(l, len, "btbusy", &v, &vn)) r.btbusy = vn == 1 && v[0] == '1';
        else if (pn_key(l, len, "bt", &v, &vn)) r.bt = vn == 2 && !strncmp(v, "on", 2);
        else if (pn_key(l, len, "wifi", &v, &vn)) { if (!(vn == 3 && !strncmp(v, "off", 3))) pn_copy(r.wifi, sizeof r.wifi, v, vn); }
        else if (pn_key(l, len, "pending", &v, &vn)) r.pending = vn == 7 && !strncmp(v, "restart", 7);
        else if (pn_key(l, len, "paused", &v, &vn)) r.paused = vn > 0 && !(vn == 1 && v[0] == '0');
        else if (pn_key(l, len, "version", &v, &vn)) pn_copy(r.version, sizeof r.version, v, vn);
        else if (pn_key(l, len, "logs", &v, &vn)) pn_copy(r.logs, sizeof r.logs, v, vn);
        else if (pn_key(l, len, "carname", &v, &vn)) pn_copy(r.carname, sizeof r.carname, v, vn);
        else if (pn_key(l, len, "startwhy", &v, &vn)) pn_copy(r.startwhy, sizeof r.startwhy, v, vn);
        else if (pn_key(l, len, "start", &v, &vn))
            r.start = vn == 7 && !strncmp(v, "adapter", 7) ? PS_ADAPTER : vn == 8 && !strncmp(v, "starting", 8) ? PS_STARTING :
                      vn == 5 && !strncmp(v, "ready", 5) ? PS_READY : vn == 6 && !strncmp(v, "failed", 6) ? PS_FAILED : PS_NONE;
        l = e ? e + 1 : 0;
    }
    int changed = memcmp(&r, s, sizeof r) != 0;
    *s = r;
    return changed;
}

/* the name the iPhone sees: run.sh's carname=, else the default name (an older run.sh, wcp-oldname) */
static const char *pn_carname(const struct pn_sys *s) __attribute__((unused));
static const char *pn_carname(const struct pn_sys *s) { return s->carname[0] ? s->carname : "RCD330 AIR"; }

/* The phone wcpd works with now (connecting, adding, not found, connected), else the one used last. */
static const char *pn_who(const struct pn_ui *u)
{
    if (u->name[0]) return u->name;
    for (int i = 0; i < u->n; i++) if (u->ph[i].active) return u->ph[i].name;
    return u->last[0] ? u->last : u->n ? u->ph[0].name : T_IPHONE;
}

/* ---- may wcpd's word count now? ----
 * Adding a phone (and wcpd's ui-state at all) needs wireless on, the adapter in, our start done (start=ready, or no
 * start= from an older run.sh) and wcpd answering. AB_OK, else why not (for the greyed "Add phone" and its pop-up). */
enum { AB_OK, AB_OFF, AB_NOADAPTER, AB_STARTING, AB_FAILED, AB_NEXTSTART, AB_CABLE };
/* a cable phone (run.sh's cable=, or the add-on's own look: USB, the radio's cable pop-ups) */
static int pn_cable(const struct pn_sys *s) { return s->cable == 1 || s->cable == 2 || s->hwcable; }
/* wireless paused by a Disconnect tap: on its way (shown at once), or run.sh says so (with wireless off) */
static int pn_paused(const struct pn_sys *s) { return s->dcpend || (s->there && s->paused && !s->wireless); }
static int pn_add_block(const struct pn_sys *s)
{
    if (pn_cable(s)) return AB_CABLE;           /* wireless waits while a phone is on the cable */
    if (pn_paused(s)) return AB_OFF;            /* as off: "Turn on" ends the pause */
    if (s->there) {
        if (!s->wireless) return AB_OFF;
        if (!s->adapter) return AB_NOADAPTER;
        if (s->start == PS_FAILED) return AB_FAILED;
        if (s->pending) return AB_NEXTSTART;
        if (s->start == PS_ADAPTER || s->start == PS_STARTING) return AB_STARTING;
    }
    return s->backend ? AB_OK : AB_STARTING;
}
/* wcpd's ui-state as it counts now: kept as it is, or (not live) without anything of wcpd's moment (state, the
 * visible countdown, a phone just added, the retry seconds, which phone is active); the list and its names stay */
static void pn_effective(const struct pn_ui *u, const struct pn_sys *s, struct pn_ui *e)
{
    *e = *u;
    if (pn_add_block(s) == AB_OK) return;
    e->state = ST_IDLE; e->pair_left = -1; e->retry = -1; e->gaveup = 0; e->pconn = 0; e->iosadd = 0; e->hminame = 0; e->name[0] = 0; e->added[0] = 0;
    for (int i = 0; i < e->n; i++) e->ph[i].active = 0;
}
/* what our texts call the cable phone */
static const char *pn_cable_who(const struct pn_sys *s) { return s->cable == 2 || s->hwcable == 2 ? "Android phone" : "iPhone"; }
/* the add-on's own cable look, held CABLE_HOLD_MS after it went (stock settles after a cable is pulled first) */
enum { PN_CABLE_HOLD_MS = 3000, PN_LINE_MAX = 60 };
/* the same with the radio's own cable pop-ups (page 115 "new device", 113 "connecting"): while one is up the
 * cable phone is there; after one was up it stays there up to PN_CABLE_POP_HOLD_MS, until CarPlay shows. Between
 * 115 and 113 (and while the iPhone switches the USB roles on the car) there may be no sign of it at all: the
 * emulator took 19.4 s from 115 to 113 once, and the 3 s hold showed our "no phone" texts meanwhile.
 * seen: USB or run.sh's cable= (the 3 s hold); pop: a cable pop-up up now; carplay: CarPlay on the screen now (the
 * long hold is over: the radio got there). Returns 0 none, 1 seen or held, 2 held only by the pop-up hold. */
enum { PN_CABLE_POP_HOLD_MS = 30000 };
struct pn_cbl { uint64_t last, pop; };
static int pn_cable_hold2(struct pn_cbl *c, int seen, int pop, int carplay, uint64_t now)
{
    if (pop) c->pop = now ? now : 1;
    else if (carplay) c->pop = 0;
    if (seen || pop) { c->last = now ? now : 1; return 1; }
    if (c->last && now - c->last < PN_CABLE_HOLD_MS) return 1;
    return c->pop && now - c->pop < PN_CABLE_POP_HOLD_MS ? 2 : 0;
}

/* ---- the screen's state (spec screens 1-9; plus starting, our start failed, the radio's start failed) ----
 * scr: 1 = App-Connect without a phone (stock "Welcome" screen), 2 = App-Connect with a phone connected. */
enum { SC_NONE, SC_READY = 1, SC_NOADAPTER, SC_OFF, SC_CONNECTING, SC_ADDING, SC_NOTFOUND, SC_WIRELESS, SC_CABLE, SC_ANDROID,
       SC_STARTING, SC_STARTFAIL, SC_RADIOFAIL, SC_PAUSED, SC_OPENING,
       SC_CABLECONN };
static int pn_state(int scr, const struct pn_sys *s, const struct pn_ui *u)
{
    int live = pn_add_block(s) == AB_OK && u->there;
    if (pn_cable(s)) {      /* our texts say so; wcp-cablestock: stock */
        if (s->cablestock || (scr != 1 && scr != 2)) return SC_NONE;
        return s->conn113 ? SC_CABLECONN : SC_CABLE;   /* the radio's connecting pop-up not drawn: we say it */
    }
    if ((scr == 1 || scr == 2) && pn_paused(s)) return SC_PAUSED;
    /* the radio's page 115 waits for Connect for our phone (wcpd's start waits as long as it is up): we say so */
    if ((scr == 1 || scr == 2) && live && u->pconn) return u->state == ST_ADDING ? SC_ADDING : SC_CONNECTING;
    /* retry= with a session: the radio's own CarPlay start (its App key) got no answer, wcpd asks again */
    if (scr == 2) return live && u->state == ST_CONNECTED ? (u->retry > 0 ? SC_RADIOFAIL : SC_WIRELESS) : SC_NONE;
    if (scr != 1) return SC_NONE;
    /* (seen on a real radio) APP pressed on the connected screen: the radio shows the page without a phone for
     * 0.3-0.6 s on its way to CarPlay; with a session running that page must not say "Wireless CarPlay is ready" */
    if (live && u->state == ST_CONNECTED) return u->retry > 0 ? SC_RADIOFAIL : s->conn113 ? SC_CONNECTING : SC_OPENING;
    if (s->there) {
        if (!s->wireless) return SC_OFF;
        if (!s->adapter) return SC_NOADAPTER;
        if (s->start == PS_FAILED) return SC_STARTFAIL;
        if (s->pending) return SC_READY;        /* (its own text: from the next start) */
        if (s->start == PS_ADAPTER || s->start == PS_STARTING || !s->backend) return SC_STARTING;
    }
    if (live && u->state == ST_CONNECTING) return SC_CONNECTING;
    if (live && u->state == ST_ADDING) return SC_ADDING;
    if (live && u->state == ST_NOTFOUND) return SC_NOTFOUND;
    if (live && u->state == ST_FAILED) return SC_RADIOFAIL;
    return s->there ? SC_READY : SC_NONE;       /* run.sh has said nothing yet: the radio's own text stays */
}

/* our start's stage, for the grey line: "Adapter found · Wi-Fi starting · Bluetooth starting", then which
 * of Wi-Fi and Bluetooth are on */
static void pn_stage(const struct pn_sys *s, char *b, size_t n)
{
    if (s->start == PS_ADAPTER) { snprintf(b, n, "Adapter found \xc2\xb7 Wi-Fi starting \xc2\xb7 Bluetooth starting"); return; }
    snprintf(b, n, "Wi-Fi %s \xc2\xb7 Bluetooth %s", s->wifi[0] ? "on" : "starting", s->bt == 1 ? "on" : "starting");
}

/* the line while the radio's page 115 waits for Connect for our phone; a long name: without it (one line) */
static void pn_press_connect(const char *who, char *b, size_t n)
{
    snprintf(b, n, "Press Connect on the radio to finish setting up %s.", who);
    if (strlen(b) > PN_LINE_MAX + 4) snprintf(b, n, "Press Connect on the radio to finish the setup.");
}

/* The centre texts for a state. Native (hmi's own text slots, the radio's font): title and sub (the radio's two
 * welcome lines, 752 px each) and sub2 (a third line under them, 590 px); 0 = leave the radio's own text there.
 * status: a small grey line under them, drawn by the add-on (no fourth text slot), "" = none. UTF-8. */
struct pn_text { const char *title, *sub, *sub2, *status; char b[3][160]; };
static void pn_texts(int st, const struct pn_sys *s, const struct pn_ui *u, struct pn_text *t)
{
    memset(t, 0, sizeof *t);
    t->status = "";
    const char *who = pn_who(u);
    switch (st) {
    case SC_READY:
        if (s->pending) {       /* turned on in a start without our plug-in: it runs from the next start */
            t->title = "Wireless CarPlay is on";
            t->sub = "It starts the next time the radio starts.";
            t->sub2 = "A cable works as before.";
            break;
        }
        t->title = "Wireless CarPlay is ready";
        t->sub = "Your iPhone connects by itself when you start the car.";
        t->sub2 = "A cable works as before.";
        /* no phone known yet: the car is visible for a new iPhone only while Add phone is open */
        if (u->there && u->n == 0 && u->addonly) t->sub = "To add your iPhone, tap Phones, then Add phone.";
        snprintf(t->b[2], sizeof t->b[2], "Adapter ready%s%s%s", s->wifi[0] ? " \xc2\xb7 Wi-Fi " : "", s->wifi,
                 s->bt == 1 ? " \xc2\xb7 Bluetooth on" : "");
        t->status = t->b[2];
        break;
    case SC_STARTING:
        t->title = "Wireless CarPlay is starting\xe2\x80\xa6";
        t->sub = "Your iPhone connects by itself as soon as it is ready.";
        t->sub2 = "A cable works as before.";
        pn_stage(s, t->b[2], sizeof t->b[2]);
        t->status = t->b[2];
        break;
    case SC_STARTFAIL:
        t->title = "Wireless CarPlay could not start";
        t->sub = "Restart the radio with the two knobs.";
        t->sub2 = "A cable works as before.";
        if (s->startwhy[0]) {   /* run.sh's why: up to 60 characters a line, cut at a space; a second line in place of
                                 * "A cable works as before." when it is longer */
            size_t n = strlen(s->startwhy), cut = n;
            if (n > PN_LINE_MAX) {
                cut = PN_LINE_MAX;
                while (cut > 20 && s->startwhy[cut] != ' ') cut--;
                if (s->startwhy[cut] != ' ') cut = PN_LINE_MAX;
            }
            snprintf(t->b[0], sizeof t->b[0], "%.*s", (int)cut, s->startwhy);
            t->sub = t->b[0];
            if (cut < n) {
                const char *r = s->startwhy + cut;
                while (*r == ' ') r++;
                snprintf(t->b[1], PN_LINE_MAX + 1, "%s", r);
                t->sub2 = t->b[1];
            }
        }
        break;
    case SC_NOADAPTER:
        t->title = "Wireless adapter not plugged in";
        t->sub = "Plug the adapter into the USB port for wireless CarPlay.";
        t->sub2 = "Or connect your iPhone with a cable.";
        t->status = "Wireless CarPlay waits for the adapter";
        break;
    case SC_OFF:
        t->title = "Wireless CarPlay is off";
        t->sub = "Turn it on under Wireless.";
        t->sub2 = "A cable works as before.";
        break;
    case SC_CONNECTING:
        snprintf(t->b[0], sizeof t->b[0], "Connecting to %s\xe2\x80\xa6", who);
        t->title = t->b[0];
        t->sub = "Usually takes 10\xe2\x80\x93" "20 seconds.";
        t->sub2 = "CarPlay opens by itself.";
        if (u->pconn) { pn_press_connect(who, t->b[1], sizeof t->b[1]); t->sub = t->b[1]; t->status = t->b[1]; }
        break;
    case SC_ADDING:
        snprintf(t->b[0], sizeof t->b[0], "Adding %s\xe2\x80\xa6", who);
        t->title = t->b[0];
        t->sub = "Confirm on the iPhone if it asks.";
        t->sub2 = "CarPlay opens by itself when it is ready.";
        if (u->pconn) { pn_press_connect(who, t->b[1], sizeof t->b[1]); t->sub = t->b[1]; t->status = t->b[1]; }
        break;
    case SC_NOTFOUND:
        snprintf(t->b[0], sizeof t->b[0], "%s did not answer", who);
        t->title = t->b[0];
        t->sub = "Check that Bluetooth and Wi-Fi are on on the iPhone.";
        t->sub2 = u->gaveup ? "Tap Try again to call it again." : "The radio keeps trying by itself.";   /* the safety net gave up */
        break;
    case SC_RADIOFAIL:      /* the radio's own CarPlay start failed: never "Connecting" meanwhile */
        t->title = "CarPlay could not start on the radio";
        if (u->retry > 0) { snprintf(t->b[1], sizeof t->b[1], "Trying again in %d s.", u->retry); t->sub = t->b[1]; }
        else t->sub = "Trying again by itself.";
        t->sub2 = s->npitems ? "Or choose another phone under Phones." : "Or tap Try again now.";
        if (u->state == ST_CONNECTED) t->status = "CarPlay did not open on the radio \xc2\xb7 trying again";
        break;
    case SC_WIRELESS:   /* how it is connected; with the iOS add the radio's page shows only the CarPlay
                         * tile, no name: ours is the centre line then (without it the radio draws the name itself);
                         * (stock routes) unless wcpd's iPod name reached the HMI (hminame=1): the radio's own tile
                         * shows the name then, ours would be a second one */
        if (u->iosadd && !u->hminame) { snprintf(t->b[0], sizeof t->b[0], "%s", who); t->title = t->b[0]; }
        t->status = "Connected wirelessly";
        break;
    case SC_CABLECONN: {    /* a cable phone connecting (the radio's own pop-up for it is not drawn) */
        int aa = s->cable == 2 || s->hwcable == 2;
        snprintf(t->b[0], sizeof t->b[0], "Connecting to the %s by cable\xe2\x80\xa6", pn_cable_who(s));
        t->title = t->b[0];
        t->sub = "Usually takes 10\xe2\x80\x93" "20 seconds.";
        t->sub2 = aa ? "Android Auto opens by itself." : "CarPlay opens by itself.";
        snprintf(t->b[2], sizeof t->b[2], "%s by cable \xc2\xb7 connecting", pn_cable_who(s));
        t->status = t->b[2];
        break;
    }
    case SC_CABLE: case SC_ANDROID:     /* a cable phone: our layout stays, the radio's cable logic is untouched */
        snprintf(t->b[0], sizeof t->b[0], "%s connected by cable", pn_cable_who(s));
        t->title = t->b[0];
        t->sub = "Wireless CarPlay waits while the cable is in.";
        t->sub2 = "It is back by itself when the cable is out.";
        /* the grey line only on the screen with the phone (its centre is the radio's device name); the screen
         * without a phone has the centre lines above and leaves it empty (set_texts), not said twice */
        t->status = "Wireless CarPlay paused while the cable is in";
        break;
    case SC_PAUSED:     /* Disconnect during a wireless session: paused for this start (the screen without a
                         * phone shows all lines; the one with a phone, while the session ends, its status line) */
        t->title = "Wireless CarPlay is paused";
        t->sub = "It is back by itself at the next start of the car.";
        t->sub2 = "Or turn it on under Wireless.";
        /* (the status line only while the session ends: afterwards the centre lines say it all) */
        t->status = s->dcpend ? "Disconnecting\xe2\x80\xa6 \xc2\xb7 Wireless CarPlay paused" : "";
        break;
    case SC_OPENING:    /* a wireless session runs and the radio passes this page on its way to CarPlay */
        t->title = "";      /* nothing at all on the passing page, no text flash */
        t->sub = "";
        t->sub2 = "";
        break;
    }
}

/* ---- the bar: which of our buttons a point is on (scr 1: Phones slot 2, Wireless 3; scr 2: one further) ---- */
enum { BT_NONE, BT_PHONES, BT_WIRELESS };
static int pn_slot_x(int slot) { return slot ? PN_SLOT0_W + (slot - 1) * PN_SLOT_W : 0; }
static int pn_btn_slot(int scr, int btn) { return (scr == 2 ? 1 : 0) + (btn == BT_PHONES ? 1 : 2); }
static int pn_btn_at(int scr, int x, int y)
{
    if (y < PN_BAR_Y || (scr != 1 && scr != 2)) return BT_NONE;
    for (int b = BT_PHONES; b <= BT_WIRELESS; b++) {
        int x0 = pn_slot_x(pn_btn_slot(scr, b));
        if (x >= x0 && x < x0 + PN_SLOT_W) return b;
    }
    return BT_NONE;
}
/* the radio's Disconnect on App-Connect with a phone (scr 2): bar slot 1. Its touch area in hmi's tables is a
 * group 800 wide placed after Info's (build notes): a press anywhere on the bar right of Info that none of our two
 * buttons takes may reach it. PN_DC_BUTTON: on the button itself; PN_DC_BAR: elsewhere on that area (ours_in: our
 * Phones/Wireless buttons are in the screen; without them their slots are that area too). */
enum { PN_DC_NONE, PN_DC_BUTTON, PN_DC_BAR };
static int pn_dc_at(int x, int y, int ours_in)
{
    if (y < PN_BAR_Y || y >= 480 || x < PN_SLOT0_W || x >= 800) return PN_DC_NONE;
    if (ours_in && pn_btn_at(2, x, y) != BT_NONE) return PN_DC_NONE;
    return x < PN_SLOT0_W + PN_SLOT_W ? PN_DC_BUTTON : PN_DC_BAR;
}
/* our bar buttons' icon branch (2 children: icon, glow + icon): the child for "not pressed" is the branch's
 * stock start value (init) where that is 0 or 1, so the branch put back to stock (on leaving App-Connect) shows the
 * plain icon in App-Connect's first frame (with init 1 = the glow child as "not pressed": a white glow until hmi's next frame) */
static int pn_glow_idle(unsigned init) { return init == 1 ? 1 : 0; }
static int pn_glow_idx(unsigned init, int pressed) { return pressed ? !pn_glow_idle(init) : pn_glow_idle(init); }

/* ---- the pop-ups ---- */
enum { PV_NONE, PV_LIST, PV_ADD, PV_FORGET, PV_WIRELESS, PV_NOADD,   /* PV_NOADD "Add phone" not possible now */
       PV_SETRESET, PV_SETRESTART };   /* the settings page's Reset? and Restart now? (native link only) */
enum pn_act { PA_NONE, PA_REDRAW, PA_SELECT, PA_PAIR, PA_PAIR_CANCEL, PA_FORGET, PA_CONNECT, PA_WL_ON, PA_WL_OFF, PA_WL_RESTART,
              PA_WL_PAUSE /* Disconnect during a wireless session */,
              PA_SETTINGS, PA_SETRESET, PA_SETRESTART, PA_SETCANCEL /* the settings page (native link only) */ };
struct pn_rect { int x, y, w, h; };
/* (Forget is never delayed: a Forget held back while wcpd was down would wait up to 120 s in the add-on
 * and remove the phone after the next Turn on) how a phone action goes to wcpd: WAIT = sent once wcpd answers (up to
 * PENDING_MS; Select, and Add phone); RUNSH = one try now, else run.sh does it itself (Forget, while wcpd
 * is not running); NOW = one try now, else dropped (Try again, Add phone's cancel: never sent later) */
enum { PN_SEND_WAIT, PN_SEND_RUNSH, PN_SEND_NOW };
static int pn_act_send(const char *verb)
{
    if (!strcmp(verb, "select") || !strcmp(verb, "pair")) return PN_SEND_WAIT;
    if (!strcmp(verb, "forget")) return PN_SEND_RUNSH;
    return PN_SEND_NOW;
}
struct pn {
    int view, anchor;           /* anchor: the button the pointer points at (BT_*) */
    int scr;                    /* the screen it was opened on */
    int forget;                 /* PV_FORGET: the phone's row */
    char forget_addr[18], forget_name[PN_NAME];
    char added0[PN_NAME];       /* PV_ADD: added= when it opened (a new value closes it) */
    int add_seen;               /* PV_ADD: pair_left was seen since it opened */
    int banner_off;             /* the banner was closed by the user (until btbusy goes 0 again); native: shown
                                 * for PN_BAN_SHOW_MS on App-Connect, then off the same way */
    int nf_off;                 /* the native "not found" pop-up was answered (any button): not again until the
                                 * state has left not found / the radio's start failed */
    unsigned ban_ms;            /* how long the native banner has been wanted on App-Connect in this busy spell */
    uint64_t ban_t;             /* when that was last counted (0: not wanted at the last look) */
    /* a Wireless switch tap waiting for run.sh: WLP_* and when it was made (pn_wl_begin); taps on the
     * switch and Restart are ignored meanwhile */
    int wlp, wlp_seen;
    uint64_t wlp_t0;
    int settings;               /* the native link's settings page runs: the Wireless pop-up gets a Settings button */
};
enum { WLP_NONE, WLP_OFF, WLP_ON, WLP_RESTART, WLP_PAUSE };
enum { PN_WLP_MAX_MS = 15000, PN_WLP_RESTART_MS = 10000 };

static int pn_shown(const struct pn_ui *u) { return u->n < PN_SHOWN ? u->n : PN_SHOWN; }
static struct pn_rect pn_box(const struct pn *p, const struct pn_ui *u)
{
    struct pn_rect r = { 0, 0, 0, 0 };
    switch (p->view) {
    case PV_LIST: r.w = PN_LIST_W; r.h = PN_HDR_H + (u->n ? pn_shown(u) : 1) * PN_ROW_H + PN_ADD_H + 2; break;   /* none: "No phone yet" */
    case PV_ADD: r.w = PN_ADD_W; r.h = PN_ADD_H2; break;
    case PV_FORGET: r.w = PN_FORGET_W; r.h = PN_FORGET_H; break;
    case PV_WIRELESS: r.w = PN_WL_W; r.h = PN_WL_H; break;
    case PV_NOADD: r.w = PN_FORGET_W; r.h = PN_FORGET_H; break;
    default: return r;
    }
    int cx = pn_slot_x(pn_btn_slot(p->scr, p->anchor)) + PN_SLOT_W / 2;
    r.x = cx - r.w / 2;
    if (r.x < 20) r.x = 20;
    if (r.x + r.w > 780) r.x = 780 - r.w;
    r.y = PN_POP_BOTTOM - r.h;
    return r;
}
static int pn_ptr_x(const struct pn *p) { return pn_slot_x(pn_btn_slot(p->scr, p->anchor)) + PN_SLOT_W / 2; }
static int pn_in(struct pn_rect r, int x, int y) { return x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h; }
/* parts of a box, relative to the screen */
static struct pn_rect pn_close_r(struct pn_rect b) { struct pn_rect r = { b.x + b.w - 52, b.y, 52, PN_HDR_H }; return r; }
static struct pn_rect pn_btn2(struct pn_rect b, int i, int n)     /* buttons along the bottom, right-aligned */
{
    int w = n == 1 ? b.w - 44 : 150;
    struct pn_rect r = { n == 1 ? b.x + 22 : b.x + b.w - 24 - (n - i) * w - (n - 1 - i) * 14, b.y + b.h - 18 - PN_BTN_H, w, PN_BTN_H };
    return r;
}
static struct pn_rect pn_switch_r(struct pn_rect b) { struct pn_rect r = { b.x + b.w - 22 - 64, b.y + 13, 64, 34 }; return r; }
static struct pn_rect pn_nf_r(int i)       /* "Try again now" (0), "Choose another phone" (1) */
{
    int w = PN_NF_W1 + PN_NF_GAP + PN_NF_W2, x0 = 400 - w / 2;
    struct pn_rect r = { i ? x0 + PN_NF_W1 + PN_NF_GAP : x0, PN_NF_Y, i ? PN_NF_W2 : PN_NF_W1, PN_BTN_H };
    return r;
}
static struct pn_rect pn_ban_r(void) { struct pn_rect r = { PN_BAN_X, PN_BAN_Y, PN_BAN_W, PN_BAN_H }; return r; }
static struct pn_rect pn_ban_x(void) { struct pn_rect r = { PN_BAN_X + PN_BAN_W - 58, PN_BAN_Y + 11, 48, 48 }; return r; }

/* a tap on our native button (from hmi's own touch event) */
static enum pn_act pn_button(struct pn *p, int scr, int btn, const struct pn_ui *u)
{
    if (btn == BT_NONE) return PA_NONE;
    int want = btn == BT_PHONES ? PV_LIST : PV_WIRELESS;
    if (p->view != PV_NONE && p->anchor == btn) { p->view = PV_NONE; return PA_REDRAW; }
    p->view = want; p->anchor = btn; p->scr = scr;
    if (want == PV_LIST && u->there && u->state == ST_ADDING && u->pair_left > 0) {   /* already visible: show it */
        p->view = PV_ADD; memcpy(p->added0, u->added, sizeof p->added0); p->add_seen = 1;
    }
    return PA_REDRAW;
}

/* a tap that we own (the touch hook took it): a pop-up is open, or a centre button / the banner was hit.
 * st: the screen state; *phone: the row for PA_SELECT / PA_FORGET (its address in p->forget_addr for forget). */
static enum pn_act pn_tap(struct pn *p, int scr, int st, int x, int y, const struct pn_ui *u, const struct pn_sys *s, int *phone)
{
    *phone = -1;
    if (p->view == PV_NONE) {
        if (s->btbusy && !p->banner_off && pn_in(pn_ban_r(), x, y)) {
            if (pn_in(pn_ban_x(), x, y)) { p->banner_off = 1; return PA_REDRAW; }
            return PA_NONE;
        }
        if ((st == SC_NOTFOUND || st == SC_RADIOFAIL) && scr == 1) {
            if (pn_in(pn_nf_r(0), x, y)) return PA_CONNECT;
            if (pn_in(pn_nf_r(1), x, y)) { p->view = PV_LIST; p->anchor = BT_PHONES; p->scr = scr; return PA_REDRAW; }
        }
        return PA_NONE;
    }
    struct pn_rect b = pn_box(p, u);
    if (!pn_in(b, x, y)) {
        int bt = pn_btn_at(p->scr, x, y);
        if (bt != BT_NONE && bt != p->anchor) return pn_button(p, p->scr, bt, u);
        if (p->view == PV_ADD) { p->view = PV_NONE; return PA_PAIR_CANCEL; }
        p->view = PV_NONE;
        return PA_REDRAW;
    }
    switch (p->view) {
    case PV_LIST: {
        if (y < b.y + PN_HDR_H) { if (pn_in(pn_close_r(b), x, y)) { p->view = PV_NONE; return PA_REDRAW; } return PA_NONE; }
        int row = (y - b.y - PN_HDR_H) / PN_ROW_H;
        if (row >= pn_shown(u)) {
            if (pn_add_block(s) != AB_OK) { p->view = PV_NOADD; return PA_REDRAW; }     /* greyed: why, and Turn on */
            p->view = PV_ADD; memcpy(p->added0, u->added, sizeof p->added0); p->add_seen = 0;
            return PA_PAIR;
        }
        *phone = row;
        if (x >= b.x + b.w - PN_X_ZONE) {
            p->view = PV_FORGET; p->forget = row;
            memcpy(p->forget_addr, u->ph[row].addr, sizeof p->forget_addr);
            memcpy(p->forget_name, u->ph[row].name, sizeof p->forget_name);
            *phone = -1;
            return PA_REDRAW;
        }
        p->view = PV_NONE;
        return PA_SELECT;
    }
    case PV_ADD:
        if (pn_in(pn_btn2(b, 0, 1), x, y) || pn_in(pn_close_r(b), x, y)) { p->view = PV_NONE; return PA_PAIR_CANCEL; }
        return PA_NONE;
    case PV_FORGET:
        if (pn_in(pn_btn2(b, 0, 2), x, y)) { p->view = PV_LIST; return PA_REDRAW; }
        if (pn_in(pn_btn2(b, 1, 2), x, y)) { p->view = PV_LIST; return PA_FORGET; }
        return PA_NONE;
    case PV_WIRELESS:
        if (pn_in(pn_btn2(b, 0, 1), x, y)) { p->view = PV_NONE; return PA_REDRAW; }     /* Close */
        if (p->wlp) return PA_NONE;     /* a tap is still on its way: no second request */
        if (pn_in(pn_switch_r(b), x, y) || (y < b.y + 60)) return s->wireless ? PA_WL_OFF : PA_WL_ON;
        return PA_NONE;
    case PV_NOADD:      /* off: Cancel | Turn on ("Turning on…" while it is on its way); else one Close */
        if (pn_add_block(s) == AB_OFF) {
            if (pn_in(pn_btn2(b, 0, 2), x, y)) { p->view = PV_LIST; return PA_REDRAW; }
            if (pn_in(pn_btn2(b, 1, 2), x, y)) return p->wlp ? PA_NONE : PA_WL_ON;    /* stays open, shows the start live */
        } else if (pn_in(pn_btn2(b, 0, 1), x, y)) { p->view = PV_LIST; return PA_REDRAW; }
        return PA_NONE;
    }
    return PA_NONE;
}

/* The add-on's own pop-ups on hmi's pop-up layer (native path only; drawn ones otherwise).
 * hmi's pop-up layer holds one screen at a time, so one of ours at a time, by priority:
 *   1. a pop-up view the user opened (Forget?, Wireless, Add phone, "not now"; the drawn Phones list): none of these;
 *   2. "not found" (PI_NF, the stock 3-button pop-up: Close | Choose phone | Try again), on App-Connect without a
 *      phone, once per spell: any button answers it (nf_off) until the state leaves not found / start failed;
 *   3. the Bluetooth-busy banner (PI_BAN) and the spinner (PI_SPIN): both are the same stock screen (the "loading"
 *      pop-up: banner frame + line at the top, spinner at the centre), so they show together. The banner only for
 *      PN_BAN_SHOW_MS of being wanted on App-Connect per busy spell (it has no close button), then banner_off.
 * scr: App-Connect alone on top now (1 without a phone, 2 with; 0 otherwise: nothing); st: pn_state(scr);
 * st1: pn_state(1) (the wireless state, whatever page is up); hwc: a cable phone by the add-on's own look;
 * nat: the PI_* the native path may show now (the others are drawn: no banner time is counted for a drawn banner).
 * Called on every look (also while a view is open), so the "answered" mark and the banner time stay current. */
enum { PI_NONE = 0, PI_NF = 1, PI_BAN = 2, PI_SPIN = 4 };
enum { PN_BAN_SHOW_MS = 10000 };
static int pn_item(struct pn *p, int scr, int st, int st1, const struct pn_sys *s, int hwc, int nat, uint64_t now)
{
    if (st1 != SC_NOTFOUND && st1 != SC_RADIOFAIL) p->nf_off = 0;
    int r = PI_NONE;
    if (p->view == PV_NONE && scr) {
        if (scr == 1 && (st == SC_NOTFOUND || st == SC_RADIOFAIL) && !p->nf_off && (nat & PI_NF)) r = PI_NF;
        else if (nat & (PI_BAN | PI_SPIN)) {
            if (s->btbusy && !p->banner_off && !hwc && !pn_cable(s)) r |= PI_BAN;
            if (scr == 1 && (st == SC_CONNECTING || st == SC_ADDING || st == SC_CABLECONN)) r |= PI_SPIN;
        }
    }
    if (r & PI_BAN) {           /* the banner's time on App-Connect */
        if (p->ban_t && now > p->ban_t) p->ban_ms += (unsigned)(now - p->ban_t < 1000 ? now - p->ban_t : 1000);
        p->ban_t = now ? now : 1;
        if (p->ban_ms >= PN_BAN_SHOW_MS) { p->banner_off = 1; p->ban_t = 0; r &= ~PI_BAN; }
    } else p->ban_t = 0;
    return r;
}
/* a button of the native "not found" pop-up (0 Close, 1 Choose phone, 2 Try again): the drawn buttons' actions */
static enum pn_act pn_nf_button(struct pn *p, int btn)
{
    if (btn < 0 || btn > 2 || p->view != PV_NONE) return PA_NONE;
    p->nf_off = 1;
    if (btn == 1) { p->view = PV_LIST; p->anchor = BT_PHONES; p->scr = 1; return PA_REDRAW; }
    return btn == 2 ? PA_CONNECT : PA_REDRAW;
}

/* wcpd's news: the phone was added (closes Add phone), visibility over, a forgotten row gone. 1 = redraw. */
static int pn_follow(struct pn *p, const struct pn_ui *u, const struct pn_sys *s)
{
    int r = 0;
    if (!s->btbusy && p->banner_off) p->banner_off = 0;
    if (!s->btbusy) { p->ban_ms = 0; p->ban_t = 0; }    /* a new busy spell shows the banner again */
    /* a cable with wcp-cablestock: every pop-up goes (App-Connect is stock). Without it the pop-ups stay
     * (they say "wireless paused"); Add phone no longer possible: back to the list, whose greyed "Add phone" says why;
     * possible again: the "not now" pop-up gives way to the list */
    if (pn_cable(s) && s->cablestock && p->view != PV_NONE) { p->view = PV_NONE; return 1; }
    if (p->view == PV_ADD && pn_add_block(s) != AB_OK) { p->view = PV_LIST; return 1; }
    if (p->view == PV_NOADD && pn_add_block(s) == AB_OK) { p->view = PV_LIST; return 1; }
    if (p->view == PV_ADD) {
        if (u->pair_left > 0) p->add_seen = 1;
        if ((u->added[0] && strcmp(u->added, p->added0)) || (p->add_seen && u->pair_left <= 0 && u->state != ST_ADDING)) { p->view = PV_NONE; r = 1; }
    }
    if (p->view == PV_FORGET) {
        int still = 0;
        for (int i = 0; i < u->n; i++) if (!strcmp(u->ph[i].addr, p->forget_addr)) { still = 1; p->forget = i; }
        if (!still) { p->view = PV_LIST; r = 1; }
    }
    return r;
}

/* the Wireless switch: a tap shows at once (switch flipped, "Turning off…"), run.sh confirms by sys-state. */
static void pn_wl_begin(struct pn *p, int act, uint64_t now)
{
    p->wlp = act == PA_WL_ON ? WLP_ON : act == PA_WL_OFF ? WLP_OFF : act == PA_WL_RESTART ? WLP_RESTART : act == PA_WL_PAUSE ? WLP_PAUSE : WLP_NONE;
    p->wlp_t0 = now; p->wlp_seen = 0;
}
/* 1 when the wait just ended (confirmed, or given up after PN_WLP_MAX_MS: then sys-state is shown as it is) */
static int pn_wl_follow(struct pn *p, const struct pn_sys *s, uint64_t now)
{
    if (!p->wlp) return 0;
    int done = now - p->wlp_t0 >= PN_WLP_MAX_MS;
    if (p->wlp == WLP_OFF) done |= s->there && !s->wireless;
    if (p->wlp == WLP_PAUSE) done |= s->there && !s->wireless;     /* (paused= with it) */
    if (p->wlp == WLP_ON) done |= s->there && s->wireless;
    if (p->wlp == WLP_RESTART) {
        if (s->there && (s->start == PS_ADAPTER || s->start == PS_STARTING || s->start == PS_FAILED || !s->wireless)) p->wlp_seen = 1;
        done |= p->wlp_seen || now - p->wlp_t0 >= PN_WLP_RESTART_MS;
    }
    if (done) p->wlp = WLP_NONE;
    return done;
}
static int pn_wl_shown(const struct pn *p, const struct pn_sys *s)     /* the switch as drawn */
{
    return p->wlp == WLP_ON ? 1 : p->wlp == WLP_OFF || p->wlp == WLP_PAUSE ? 0 : s->wireless;
}
static const char *pn_wl_text(const struct pn *p)
{
    return p->wlp == WLP_OFF ? "Turning off\xe2\x80\xa6" : p->wlp == WLP_ON ? "Turning on\xe2\x80\xa6" : p->wlp == WLP_RESTART ? "Restarting\xe2\x80\xa6" :
           p->wlp == WLP_PAUSE ? "Disconnecting\xe2\x80\xa6" : 0;
}
/* why "Add phone" is greyed: one line for the list's add row, a title and a body for its pop-up */
static void pn_block_texts(int ab, const struct pn *p, const struct pn_sys *s, const char **line, const char **title, const char **body, char *b, size_t n)
{
    *line = *title = *body = "";
    switch (ab) {
    case AB_OFF:
        *line = pn_paused(s) ? "Wireless CarPlay is paused \xc2\xb7 turn it on under Wireless" : "Wireless CarPlay is off \xc2\xb7 turn it on under Wireless";
        *title = p->wlp == WLP_ON ? "Turning on\xe2\x80\xa6" : pn_paused(s) ? "Wireless CarPlay is paused" : "Wireless CarPlay is off";
        *body = p->wlp == WLP_ON ? "Adding a phone works once it is ready." : "Turn it on to add a phone.";
        break;
    case AB_NOADAPTER:
        *line = "Wireless adapter not plugged in";
        *title = "Wireless adapter not plugged in";
        *body = "Plug the adapter into the USB port to add a phone.";
        break;
    case AB_STARTING:
        *line = "Wireless CarPlay is starting\xe2\x80\xa6";
        *title = "Wireless CarPlay is starting\xe2\x80\xa6";
        pn_stage(s, b, n);
        *body = b;
        break;
    case AB_FAILED:
        *line = "Wireless CarPlay could not start";
        *title = "Wireless CarPlay could not start";
        *body = s->startwhy[0] ? s->startwhy : "Restart the radio with the two knobs.";
        break;
    case AB_CABLE:
        *line = "Wireless CarPlay waits while a phone is on the cable";
        *title = "A phone is on the cable";
        *body = "Wireless CarPlay waits until the cable is out.";
        break;
    case AB_NEXTSTART:
        *line = "Wireless CarPlay starts at the next start";
        *title = "Wireless CarPlay starts at the next start";
        *body = "Adding a phone works once it runs.";
        break;
    }
}

/* The radio's pictures: bare run-length-packed pixels, 4 bytes each (the former drawn add-on's format). A control byte with the
 * top bit set: "the next pixel, (low 7 bits + 1) times"; without it "(byte + 1) pixels as they are". 1 only if the
 * input is used up exactly and fills the output exactly. */
static int pn_unpack(const uint8_t *in, size_t n, uint8_t *out, size_t cap)
{
    size_t i = 0, o = 0;
    while (i < n && o < cap) {
        unsigned ctl = in[i++], k = (ctl & 0x7f) + 1;
        if (ctl & 0x80) {
            if (i + 4 > n || o + k * 4 > cap) return 0;
            for (unsigned j = 0; j < k; j++, o += 4) memcpy(out + o, in + i, 4);
            i += 4;
        } else {
            if (i + k * 4 > n || o + k * 4 > cap) return 0;
            memcpy(out + o, in + i, k * 4); i += k * 4; o += k * 4;
        }
    }
    return i == n && o == cap;
}

/* UTF-8 -> wchar_t (hmi's text functions take 32-bit characters); at most cap-1, bad bytes as '?' */
static void pn_wide(const char *s, wchar_t *w, size_t cap)
{
    const unsigned char *p = (const unsigned char *)s;
    size_t k = 0;
    while (*p && k + 1 < cap) {
        unsigned c = *p++, n = c < 0x80 ? 0 : c >> 5 == 6 ? 1 : c >> 4 == 14 ? 2 : c >> 3 == 30 ? 3 : 9;
        if (n == 9) { w[k++] = '?'; continue; }
        if (n) c &= 0x3f >> n;
        for (unsigned i = 0; i < n; i++) {
            if ((*p & 0xc0) != 0x80) { c = '?'; break; }
            c = c << 6 | (*p++ & 0x3f);
        }
        w[k++] = (wchar_t)c;
    }
    w[k] = 0;
}

/* "m:ss" */
static void pn_mmss(int s, char *b, size_t n) { if (s < 0) s = 0; snprintf(b, n, "%d:%02d", s / 60, s % 60); }
