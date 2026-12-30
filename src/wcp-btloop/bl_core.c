/* wcp-btloop: the parts without system calls (see bl_core.h). */
#include "bl_core.h"
#include "rc_core.h"    /* SHA-256 (src/wcp-racecalm) */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

const char *const bl_field_name[BL_NF] = { "cur", "want", "toggle", "init", "config", "step" };

int bl_site_index(const struct bl_spec *s) {
    int i;
    for (i = 0; i < s->nwin; i++)
        if (s->win[i] == s->site_va) return i;
    return -1;
}

int bl_spec_check(const struct bl_spec *s) {
    int i;
    if (!s->exe_path || s->exe_path[0] != '/' || !s->exe_size || !s->exe_sha256 || strlen(s->exe_sha256) != 64) return -1;
    if (s->nwin < 1 || s->nwin > BL_MAXWIN || !s->win || !s->win_stock_sha || !s->win_patched_sha) return -1;
    if (strlen(s->win_stock_sha) != 64 || strlen(s->win_patched_sha) != 64 || !strcmp(s->win_stock_sha, s->win_patched_sha)) return -1;
    for (i = 0; i < s->nwin; i++)
        if ((s->win[i] & 3) || s->win[i] < s->map_start) return -1;
    if (bl_site_index(s) < 0) return -1;
    for (i = 0; i < BL_NF; i++) {
        if (s->f[i].width != 1 && s->f[i].width != 4) return -1;
        if (s->f[i].width == 4 && (s->f[i].va & 3)) return -1;
        if (!s->f[i].va) return -1;
    }
    return 0;
}

void bl_win_sha(const struct bl_spec *s, const uint32_t *words, char out[65]) {
    struct rc_sha256 c;
    unsigned char b[4];
    int i;
    rc_sha256_init(&c);
    for (i = 0; i < s->nwin; i++) {
        b[0] = (unsigned char)words[i]; b[1] = (unsigned char)(words[i] >> 8);
        b[2] = (unsigned char)(words[i] >> 16); b[3] = (unsigned char)(words[i] >> 24);
        rc_sha256_update(&c, b, 4);
    }
    rc_sha256_hex(&c, out);
}

enum bl_win bl_win_judge(const struct bl_spec *s, const uint32_t *words) {
    char h[65];
    bl_win_sha(s, words, h);
    if (!strcmp(h, s->win_stock_sha)) return BL_W_STOCK;
    if (!strcmp(h, s->win_patched_sha)) return BL_W_PATCHED;
    return BL_W_OTHER;
}

int bl_flag_standdown(const char *text) {
    const char *p = text;
    if (!text) return 0;
    while (*p) {
        const char *e = p, *a, *z;
        size_t n;
        while (*e && *e != '\n' && *e != '\r') e++;
        a = p; z = e;
        while (a < z && (*a == ' ' || *a == '\t')) a++;
        while (z > a && (z[-1] == ' ' || z[-1] == '\t')) z--;
        n = (size_t)(z - a);
        if ((n == 16 && !strncmp(a, "FLAG_UPDATE_HOST", 16)) || (n == 15 && !strncmp(a, "FLAG_UPDATE_VIP", 15)) ||
            (n == 22 && !strncmp(a, "FLAG_UPDATE_HOST_ERROR", 22)) || (n >= 14 && !strncmp(a, "FLAG_UPDATE_BT", 14)))
            return 1;
        p = *e ? e + 1 : e;
    }
    return 0;
}

int bl_switch_value(const char *text, int dflt) {
    const char *p = text;
    if (!text) return dflt;
    while (*p == ' ' || *p == '\t' || *p == '\n' || *p == '\r') p++;
    if (!strncmp(p, "on", 2) && (!p[2] || p[2] == ' ' || p[2] == '\t' || p[2] == '\n' || p[2] == '\r')) return 1;
    if (!strncmp(p, "off", 3) && (!p[3] || p[3] == ' ' || p[3] == '\t' || p[3] == '\n' || p[3] == '\r')) return 0;
    return dflt;
}

void bl_init(struct bl_st *s) {
    memset(s, 0, sizeof *s);
    s->quiet_ms = -1;
}

static void round_start(struct bl_st *s, uint32_t step, long long now) {
    s->running = 1; s->step = step; s->step_ms = now; s->rounds++; s->quiet_ms = -1;
    /* a round after the quiet off state: someone asked for "on" again (VW's own re-arm): log the next stop again */
    if (s->stopped) { s->stopped = 0; s->ran = 0; }
}

static void round_fail(struct bl_st *s, long long now) {
    s->fails++;
    s->fail_step = s->step;
    s->fail_held_ms = now - s->step_ms;
    if (s->patched) s->fails_patched++;
}

int bl_observe(struct bl_st *s, const struct bl_obs *o, long long now, unsigned *changed) {
    int ev = 0, i;
    unsigned ch = 0;
    uint32_t cst = o->v[BL_CST], step = o->v[BL_STEP], want = o->v[BL_WANT];
    if (!s->have) ev |= BL_EV_FIRST;
    else
        for (i = 0; i < BL_NF; i++)
            if (o->v[i] != s->last.v[i]) ch |= 1u << i;
    if (ch) ev |= BL_EV_CHANGE;
    /* our word ran: at a failed round it stores "init once" where stock keeps "on" */
    if (s->have && s->patched && s->last.v[BL_WANT] == BL_ON && want == BL_ONCE) { s->ran = 1; ev |= BL_EV_RAN; }
    /* ... and at the next failed round stock code takes its own quiet branch: "off" */
    if (s->have && s->ran && s->last.v[BL_WANT] == BL_ONCE && want == BL_OFF) ev |= BL_EV_TO_OFF;
    /* an init success: "init done", or the configuration finished (latched for the life of this process) */
    if (!s->success && (o->v[BL_INIT] != 0 || cst == BL_CST_DONE)) { s->success = 1; s->success_ms = now; ev |= BL_EV_SUCCESS; }
    if (cst == BL_CST_RUN) {
        if (!s->running) {
            round_start(s, step, now); s->stale = 0; ev |= BL_EV_ROUND;
        } else if (step < s->step) {
            /* a new round began (every round starts at its first step): the last one failed, its end not seen */
            round_fail(s, now); ev |= BL_EV_FAIL;
            round_start(s, step, now); s->stale = 0; ev |= BL_EV_ROUND;
        } else if (step != s->step) {
            s->step = step; s->step_ms = now; s->stale = 0; ev |= BL_EV_STEP;
        } else if (now - s->step_ms > BL_HOLD_FAIL_MS) {
            /* one step for longer than its timer allows: it timed out and a new round stalls at the same step (seen
             * only with slow polls). Counted; no write until a fresh step shows (the round's real age is unknown). */
            round_fail(s, now); ev |= BL_EV_FAIL;
            s->step_ms = now; s->rounds++; s->stale = 1;
        }
    } else if (s->running) {
        s->running = 0; s->quiet_ms = now;
        if (cst != BL_CST_DONE) { round_fail(s, now); ev |= BL_EV_FAIL; }
    } else if (s->quiet_ms < 0) {
        s->quiet_ms = now;
    }
    if (s->ran && !s->stopped && !s->running && want == BL_OFF && s->quiet_ms >= 0 && now - s->quiet_ms >= BL_STOP_MS) {
        s->stopped = 1; ev |= BL_EV_STOPPED;
    }
    s->last = *o; s->have = 1;
    if (changed) *changed = ch;
    return ev;
}

enum bl_act bl_decide(const struct bl_st *s, const struct bl_gate *g, long long now, const char **why) {
    static const char *none = "";
    *why = none;
    if (s->patched) {
        if (s->success) { *why = "an init succeeded"; return BL_UNDO; }
        if (!g->fix) { *why = "the fix is off"; return BL_UNDO; }
        if (g->standdown) { *why = "an update start"; return BL_UNDO; }
        return BL_NONE;
    }
    if (!g->fix || g->standdown || !g->writable || g->writes_left <= 0 || s->success || s->fails < 1 || !s->running || s->stale)
        return BL_NONE;
    if (now - s->step_ms >= BL_WRITE_HOLD_MS) return BL_NONE;
    *why = "a failed round seen and no init success in this process";
    return BL_WRITE;
}

void bl_backoff_parse(const char *text, struct bl_backoff *b) {
    const char *p;
    b->bad = 0; b->left = 0;
    if (!text) return;
    if ((p = strstr(text, "bad="))) b->bad = atoi(p + 4);
    if ((p = strstr(text, "left="))) b->left = atoi(p + 5);
    if (b->bad < 0 || b->bad > 1000) b->bad = 0;
    if (b->left < 0 || b->left > 8) b->left = 0;
}

void bl_backoff_bad(struct bl_backoff *b) {
    int n;
    if (b->bad < 1000) b->bad++;
    n = b->bad >= 4 ? 8 : 1 << (b->bad - 1);
    b->left = n;
}

void bl_backoff_good(struct bl_backoff *b) { b->bad = 0; b->left = 0; }
