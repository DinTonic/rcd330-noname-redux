/*
 * wcp-btloop: the parts without system calls. See btloop.c for what the tool does. Nothing of the radio's is in this
 * file: the program's identity, the word we change and the data words we read come from a header made at build time
 * (spec.py) from your update file.
 */
#ifndef BL_CORE_H
#define BL_CORE_H
#include <stddef.h>
#include <stdint.h>

/* The data words of the radio's Bluetooth program the watch reads (read only, through /proc/<pid>/mem). */
enum { BL_CUR = 0,   /* its current state */
       BL_WANT,      /* the state it wants (the init-error branch reads it: "on" = retry, anything else = stop) */
       BL_TOG,       /* the RAM copy of the menu's Bluetooth on/off toggle */
       BL_INIT,      /* "module init done": set when an init succeeds, cleared by standby */
       BL_CST,       /* its configuration status: 0 idle (or just failed), 1 running, 2 configured */
       BL_STEP,      /* the configuration step that runs (each step has a 10 s timer; a timeout fails the init) */
       BL_NF };
extern const char *const bl_field_name[BL_NF];
enum { BL_ON = 4, BL_ONCE = 1, BL_OFF = 3 };   /* values of BL_WANT the log names */
enum { BL_CST_IDLE = 0, BL_CST_RUN = 1, BL_CST_DONE = 2 };

struct bl_field { uint32_t va; uint32_t width; };   /* width 1 or 4 (little endian) */

#define BL_MAXWIN 32
/* Everything about the one program we change, made at build time (spec.py), never in the source. */
struct bl_spec {
    const char *exe_path;        /* where the program runs from */
    uint32_t exe_size;
    const char *exe_sha256;      /* 64 lower-case hex digits */
    uint32_t map_start;          /* start of its code mapping (r-xp, file offset 0): file offset = va - map_start */
    uint32_t site_va;            /* the one word we change */
    uint32_t new_word;           /* our word (the stock word is read from the program FILE at run time, for undo) */
    const uint32_t *win; int nwin;   /* the words hashed in memory (the site among them) */
    const char *win_stock_sha;   /* SHA-256 of the window's words (each 4 bytes little endian, in order), stock */
    const char *win_patched_sha; /* the same with our word at the site */
    struct bl_field f[BL_NF];
};

/* 0 when the spec is usable (window 1..BL_MAXWIN aligned words with the site among them, fields of width 1 or 4) */
int bl_spec_check(const struct bl_spec *s);
int bl_site_index(const struct bl_spec *s);   /* index of the site in win[], or -1 */
void bl_win_sha(const struct bl_spec *s, const uint32_t *words, char out[65]);
enum bl_win { BL_W_STOCK = 0, BL_W_PATCHED, BL_W_OTHER };
enum bl_win bl_win_judge(const struct bl_spec *s, const uint32_t *words);

/* /sysupdate/flag.ini: 1 when it asks for an update start we must stand down in (host, VIP, host error, or any
 * Bluetooth update flag: that start runs the radio's Bluetooth program while the updater flashes its chip) */
int bl_flag_standdown(const char *text);
/* the stored switch's text ("on ..." / "off ..."): 1 on, 0 off; anything else (or NULL: no file) = dflt */
int bl_switch_value(const char *text, int dflt);

/* ---- the watch: one observation every poll, events for the log, the decision to write or undo ---- */
struct bl_obs { uint32_t v[BL_NF]; };

struct bl_st {
    int have;                    /* an observation was made */
    struct bl_obs last;
    int success;                 /* an init success was seen in this process (latched: never cleared) */
    long long success_ms;
    int running;                 /* a configuration round runs (status 1 seen, its end not yet) */
    uint32_t step;               /* its step */
    long long step_ms;           /* when that step was first seen */
    int stale;                   /* a failure was counted from a step held too long: no write until a fresh step */
    int rounds;                  /* rounds seen starting */
    int fails;                   /* failed rounds seen */
    uint32_t fail_step;          /* the step the last failed round stalled at */
    long long fail_held_ms;      /* how long it was seen held */
    int patched;                 /* our word is in place */
    int fails_patched;           /* failed rounds while our word was in place */
    int ran;                     /* wanted went 4 -> 1 at a failed round while patched: our word ran */
    int stopped;                 /* after our word ran: wanted 3, no round for BL_STOP_MS (the quiet off state) */
    long long quiet_ms;          /* since when no round runs */
};
/* events (bits) from one observation */
enum { BL_EV_FIRST = 1, BL_EV_CHANGE = 2, BL_EV_ROUND = 4, BL_EV_STEP = 8, BL_EV_FAIL = 16, BL_EV_SUCCESS = 32,
       BL_EV_RAN = 64, BL_EV_TO_OFF = 128, BL_EV_STOPPED = 256 };
/* times (ms) */
enum { BL_HOLD_FAIL_MS = 13000,  /* one step seen for longer: its 10 s timer has run out (a round failed unseen) */
       BL_WRITE_HOLD_MS = 6000,  /* write only while the running step is younger: its timer is far from running out */
       BL_STOP_MS = 30000 };
void bl_init(struct bl_st *s);
/* one poll's observation at now_ms; returns the events (bits); *changed gets the fields that changed (bits 1<<field) */
int bl_observe(struct bl_st *s, const struct bl_obs *o, long long now_ms, unsigned *changed);

/* the gates for a write, from the tool (identity, update flags, the switch, the back-off) */
struct bl_gate {
    int fix;            /* the fix is on (stored switch / default), no off file, not a back-off start */
    int standdown;      /* an update start (/sysupdate/flag.ini): never write, undo */
    int writable;       /* the process's identity checked (stock or our word) and its memory writable */
    int writes_left;    /* writes still allowed for this process */
};
enum bl_act { BL_NONE = 0, BL_WRITE, BL_UNDO };
/* why[] gets a short reason for a write or an undo */
enum bl_act bl_decide(const struct bl_st *s, const struct bl_gate *g, long long now_ms, const char **why);

/* ---- the back-off ("bad=<n> left=<n>"): after a start where bt ended or was stopped after our write, the next
 * 1, 2, 4, then 8 starts are watch only; a good patched start clears it. */
struct bl_backoff { int bad; int left; };
void bl_backoff_parse(const char *text, struct bl_backoff *b);
void bl_backoff_bad(struct bl_backoff *b);
void bl_backoff_good(struct bl_backoff *b);
#endif
