/*
 * wcp-racecalm, the parts without system calls (host unit tests: src/wcp-racecalm/test/test_core.c).
 * See racecalm.c for what the tool does.
 */
#ifndef RC_CORE_H
#define RC_CORE_H
#include <stddef.h>
#include <stdint.h>

/* A word of the watcher's program in memory that must read exactly this (the code around a change). */
struct rc_word { uint32_t va; uint32_t want; };
/* A word we change: stock value, calm value. */
struct rc_patch { uint32_t va; uint32_t stock; uint32_t calm; };

/* Everything about the one program we change. Made at build time from the update file (sites.py), never
 * written in the source: the program's path, size and SHA-256, where its code is mapped, the words to check
 * and the words to change. */
struct rc_spec {
    const char *exe_path;
    uint32_t exe_size;
    const char *exe_sha256;     /* 64 lower-case hex digits */
    uint32_t map_start;         /* start of its r-xp mapping in /proc/<pid>/maps (offset 0) */
    const struct rc_word *check; int ncheck;
    const struct rc_patch *patch; int npatch;
};

/* What a process is, from its /proc/<pid>/cmdline (NUL-separated). */
enum rc_kind {
    RC_NOT_RACE = 0,    /* not the watcher program */
    RC_CARD_ADD,        /* the SD card's watcher (argv[1] mmcblkN or mmcblkNpM, argv[2] "add", or "true": the copy the
                         * watcher starts of itself, which keeps polling; seen in the emulator): the only ones we change */
    RC_CARD_OTHER,      /* an SD card instance doing something else (e.g. "remove"): left alone */
    RC_STICK,           /* a USB stick's watcher (argv[1] sdX or sdXN): never touched (the updater needs it) */
    RC_OTHER_DEV        /* the watcher for anything else: left alone */
};
/* dev gets argv[1] (cut to devn - 1 bytes), act argv[2] (cut to actn - 1 bytes); both may be NULL. */
enum rc_kind rc_classify(const char *cmdline, size_t len, const char *exe_base, char *dev, size_t devn,
                         char *act, size_t actn);

/* State of the words read from memory: chk[i] for spec->check[i], pat[i] for spec->patch[i]. */
enum rc_state {
    RC_STOCK = 0,       /* every check word as expected, every patch word its stock value */
    RC_CALM,            /* every check word as expected, every patch word its calm value (done before) */
    RC_MISMATCH         /* anything else: left alone */
};
/* *bad: the index of the first word that does not fit (check words 0.., patch words ncheck..), or -1. */
enum rc_state rc_judge(const struct rc_spec *s, const uint32_t *chk, const uint32_t *pat, int *bad);

/* One line of /proc/<pid>/maps: 1 when it is the r-xp, offset-0 mapping of path starting at start and
 * covering [lo, hi] (inclusive, word addresses). */
int rc_maps_line_ok(const char *line, const char *path, uint32_t start, uint32_t lo, uint32_t hi);

/* Field 3 (state letter) and field 22 (start time, clock ticks) of /proc/<pid>/stat; 0 when parsed. */
int rc_parse_stat(const char *buf, char *state, unsigned long long *starttime);

/* SHA-256 */
struct rc_sha256 { uint32_t h[8]; uint64_t len; unsigned char buf[64]; size_t n; };
void rc_sha256_init(struct rc_sha256 *c);
void rc_sha256_update(struct rc_sha256 *c, const void *data, size_t len);
void rc_sha256_hex(struct rc_sha256 *c, char out[65]);

#endif
