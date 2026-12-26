/* the add-on's phone mark (wcpui/mark.h: heal + guard) and page-113 skip
 * (wcpui/skip113.h, its rules unchanged: the same file) inside hmi, for native mode (no add-on loaded).
 * No positions in this file: os_hmi.c
 * gives them (hmi_mk(), from hmi_gen.h), the host test fakes them.
 * Only serials that start with "WCP-" are touched (only wcpd sends those; a cable phone's serial never does).
 * Threads (as mark.h):
 *   hmi's VMF thread  link_mk_recv: the list owner's receiver, slot 3 of our copy of its function table (the link
 *                     thread swaps the owner's table pointer after hmi draws, one aligned store, as the add-on):
 *                     heal, then page 113's "already shown" byte set just before the stock handler, cleared right after.
 *   hmi's threads     link_mk_refuse: the list setter's entry (a static hmi.patch branch to os_hmi.c's stub);
 *                     link_mk_pop_ok: the 20 s start timer's two pop-up calls (static branches; only
 *                     suppressed while the plug-in's flag is there too). Both pass straight
 *                     through until the link thread arms them (zeroed data: off from hmi's first instruction).
 *   link thread       mark_tick: the two off files (at start, then every 2 s), arming after hmi draws (core.c calls it
 *                     only then), the idle rule (sk_idle: a WCP- phone's 1 goes once the session is over or wcpd gone).
 * hmi's threads never wait and never touch a file: atomics and link_stats counters only. */
#include "link.h"
#include "skip113.h"
#include <stdio.h>
#include <string.h>

/* the off switches markoff (wcp-mark-off), skip113off (wcp-skip113-off) and wcp-nomarkguard are gone: the mark
 * heal + guard and the page-113 skip have run on the car; g_off stays 0 */
#define P_SKFLAG "/tmp/wcp/wireless-session"  /* the plug-in's flag (wcpd's pid first): a wireless start or session */
#define ST link_stats
enum { MK_OPTS_MS = 2000, SK_FLAG_MS = 500 };

static const struct hmi_mk *g_mk;               /* set by the link thread before anything is armed */
static int mk_on;                               /* MKS_HEAL | MKS_GUARD | MKS_SKIP: read by hmi's threads (one load) */
static int sk_busy;                             /* hmi's VMF thread is in the owner's receiver with the skip on */
static uintptr_t mk_proxy;                      /* the list owner, as its receiver last saw it */
static int mk_wflag;                            /* the plug-in's flag there (mark_tick, each round) */
/* hmi's threads: the switches once per call (acquire: g_mk was stored before any of them went on). The counters are
 * stats only, each written by one kind of call: plain increments (a lost count would be harmless; smaller code) */
static int on(void) { return __atomic_load_n(&mk_on, __ATOMIC_ACQUIRE); }

/* ---- hmi's VMF thread: the list owner's receiver (mark.h mk_recv) ---- */
void link_mk_recv(void *inst, unsigned grp, unsigned sub, const uint8_t *data, unsigned len)
{
    int f = on();
    const struct hmi_mk *m = g_mk;
    uintptr_t p = (uintptr_t)inst;
    __atomic_store_n(&mk_proxy, p, __ATOMIC_RELAXED);
    /* heal: a 201:4 with a WCP- serial (a whole text within the HMI's 50 bytes) whose record says "none": the HMI's
     * own setter writes CarPlay for it first (it acts on the current serial: that text, its real length) */
    if ((f & MKS_HEAL) && grp == 201 && sub == 4 && data && len >= 5 && sk_ours((const char *)data)
        && memchr(data, 0, len < 50 ? len : 50)) {
        const char *s = (const char *)data;
        for (uint32_t k = 0; k < m->rec_n; k++) {
            if (strncmp((const char *)(p + m->rec_serial + k * m->rec_stride), s, 50)) continue;
            if (*(volatile uint32_t *)(p + m->rec_choice + k * m->rec_stride) == 0) {
                size_t sl = strnlen(s, 50);
                memset((void *)(p + m->serial), 0, 50);
                memcpy((void *)(p + m->serial), s, sl < 50 ? sl + 1 : 50);
                ST.mk_healed++;
                m->set(inst, 1);
            }
            break;
        }
    }
    if (!(f & MKS_SKIP)) { m->recv(inst, grp, sub, data, len); return; }
    /* page 113: skip113.h's rule around the stock handler; the idle rule keeps off while this runs */
    __atomic_store_n(&sk_busy, 1, __ATOMIC_SEQ_CST);
    volatile uint8_t *b = (volatile uint8_t *)(p + m->shown);
    int k = sk_before(b, (const char *)(p + m->serial), grp, sub, data, len);
    if (k == SK_SET) ST.sk_sets++;
    else if (k == SK_KEPT_HMI) ST.sk_kept++;
    else if (k == SK_CLEARED_OLD) ST.sk_olds++;
    m->recv(inst, grp, sub, data, len);
    int a = sk_after(b, k);
    if (a > 0) ST.sk_used++;
    else if (a == 0) ST.sk_unused++;
    __atomic_store_n(&sk_busy, 0, __ATOMIC_RELEASE);
}

/* ---- hmi's threads: the stubs' C halves (os_hmi.c) ---- */
/* the setter with choice 0 (the stub asks only then): 1 = refused (the stub returns to the caller at once) */
int link_mk_refuse(void *proxy, uint32_t lr)
{
    (void)lr;
    if (!(on() & MKS_GUARD) || !sk_ours((const char *)((uintptr_t)proxy + g_mk->serial))) return 0;
    ST.mk_refused++;
    return 1;
}
/* the start timer's pop-up: 0 = not shown (our serial), 1 = shown as always */
int link_mk_pop_ok(uint32_t mgr, uint32_t id)
{
    (void)mgr; (void)id;
    uintptr_t p = __atomic_load_n(&mk_proxy, __ATOMIC_RELAXED);
    /* only while the plug-in's flag is there too (a wireless start or session): a WCP- serial the owner
     * still holds when a cable phone's timer fires gets VW's pop-up */
    if (!(on() & MKS_GUARD) || !__atomic_load_n(&mk_wflag, __ATOMIC_ACQUIRE) || !p || !sk_ours((const char *)(p + g_mk->serial))) return 1;
    ST.mk_pops++;
    return 0;
}

/* ---- the link thread ---- */
static int g_wrap;          /* 0 out, 1 in, -1 refused for this start (or no positions) */
static int g_hooks;         /* hmi_mk_hooks(): 1 ours, 0 stock (this hmi.patch has no mark lines), -1 neither */
static int g_off;           /* MKS_MARKOFF | MKS_SKIPOFF: the off files */
static uint32_t t_sw, t_flag;

static int pid_runs(long pid)
{
    char d[32];
    snprintf(d, sizeof d, "/proc/%ld", pid);
    return pid > 0 && os_exists(d);
}
void mark_tick(uint32_t now)
{
    if (!g_mk) {
        if (g_wrap) return;                     /* no positions in this build */
        const struct hmi_mk *m = hmi_mk();
        if (!m) { g_wrap = -1; ST.mk_state = MKS_NONE; return; }
        g_hooks = hmi_mk_hooks();
        __atomic_store_n(&g_mk, m, __ATOMIC_RELEASE);
        t_sw = now - MK_OPTS_MS;
    }
    /* the receiver wrap serves the heal (mark on) and the skip (skip on); in while either wants it (as mark.h).
     * the skip only with the guard: without it a failed wireless start (113 never up) would reach
     * hmi's "clear the CarPlay mark"; so markoff (or no mark lines: g_hooks 0) turns the skip off too */
    int guard = g_hooks == 1 && !(g_off & MKS_MARKOFF), skip = guard && !(g_off & MKS_SKIPOFF);
    int want = g_hooks >= 0 && (!(g_off & MKS_MARKOFF) || skip);
    if (!want && g_wrap == 1) { mark_off(); g_wrap = 0; }
    else if (want && g_wrap == 0) g_wrap = hmi_mk_wrap(1);   /* 0: the owner not there yet, asked again next round */
    int f = 0;
    if (g_wrap == 1) f = (g_off & MKS_MARKOFF ? 0 : MKS_HEAL) | (skip ? MKS_SKIP : 0);
    if (guard) f |= MKS_GUARD;
    __atomic_store_n(&mk_wflag, guard && os_exists(P_SKFLAG), __ATOMIC_RELEASE);   /* one access() a round */
    __atomic_store_n(&mk_on, f, __ATOMIC_RELEASE);
    uintptr_t p = __atomic_load_n(&mk_proxy, __ATOMIC_RELAXED);
    volatile uint8_t *b = (volatile uint8_t *)(p + g_mk->shown);
    const char *cur = (const char *)(p + g_mk->serial);
    int byte = p && *b && sk_ours(cur);
    ST.mk_state = (uint32_t)(f | g_off | (g_wrap == 1 ? MKS_WRAP : 0) | (g_hooks == 1 ? MKS_HOOKS : g_hooks ? 0 : MKS_NOHOOKS) |
                             (g_wrap < 0 || g_hooks < 0 ? MKS_REFUSED : 0) | (p ? MKS_OWNER : 0) | (byte ? MKS_BYTE : 0));
    /* the idle rule (mark.h sk_tick): a 1 left for a WCP- serial goes once the wireless session is over or wcpd is
     * gone; the flag at most twice a second, only while such a 1 is there, never while the receiver runs */
    if (!(f & MKS_SKIP) || !byte || __atomic_load_n(&sk_busy, __ATOMIC_ACQUIRE) || now - t_flag < SK_FLAG_MS) return;
    t_flag = now;
    char fl[64];
    int alive = sk_session_alive(!os_read(P_SKFLAG, fl, sizeof fl) && fl[0] ? fl : 0, pid_runs);
    if (!__atomic_load_n(&sk_busy, __ATOMIC_SEQ_CST) && sk_idle(b, cur, alive)) ST.sk_idles++;
}
void mark_off(void)                             /* everything out: the owner's table as it was, the stubs pass through */
{
    __atomic_store_n(&mk_on, 0, __ATOMIC_SEQ_CST);
    __atomic_store_n(&mk_wflag, 0, __ATOMIC_SEQ_CST);
    if (g_wrap == 1) { hmi_mk_wrap(0); g_wrap = 0; }
    ST.mk_state &= ~(uint32_t)(MKS_WRAP | MKS_HEAL | MKS_GUARD | MKS_SKIP);
}
