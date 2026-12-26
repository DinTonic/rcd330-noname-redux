/* Host unit tests for wcp-racecalm's matching (rc_core.c): made-up words only, nothing of the radio's.
 *   cc -O2 -Wall -I.. -o /tmp/t test_core.c ../rc_core.c && /tmp/t        (or: sh run_tests.sh) */
#include <stdio.h>
#include <string.h>
#include "rc_core.h"

static int fails, runs;
#define CHECK(c) do { runs++; if (!(c)) { fails++; printf("FAIL line %d: %s\n", __LINE__, #c); } } while (0)

static enum rc_kind cls(const char *argv0, const char *a1, const char *a2, char *dev, char *act) {
    char b[256]; size_t n = 0;
    const char *v[4] = { argv0, a1, a2, "/devices/x" };
    int i;
    for (i = 0; i < 4 && v[i]; i++) { strcpy(b + n, v[i]); n += strlen(v[i]) + 1; }
    return rc_classify(b, n, "race_daemon", dev, 24, act, 12);
}

static const struct rc_word CK[] = { { 0x1000, 0xe51f0010 }, { 0x1004, 0xeb000123 }, { 0x2000, 0x11111111 } };
static const struct rc_patch PT[] = { { 0x1ff0, 100000, 1000000 }, { 0x2ff0, 100000, 1000000 } };
static const struct rc_spec SP = { "/usr/bin/w", 10, "00", 0x8000, CK, 3, PT, 2 };

int main(void) {
    char dev[24], act[12], st = 0;
    unsigned long long t = 0;
    int bad;
    uint32_t chk[3] = { 0xe51f0010, 0xeb000123, 0x11111111 }, pat[2] = { 100000, 100000 };
    struct rc_sha256 c;
    char hex[65];
    static char big[1001];

    /* which watcher instance */
    CHECK(cls("/usr/bin/race_daemon", "mmcblk0p1", "add", dev, act) == RC_CARD_ADD && !strcmp(dev, "mmcblk0p1") && !strcmp(act, "add"));
    CHECK(cls("/usr/bin/race_daemon", "mmcblk0", "add", dev, act) == RC_CARD_ADD);
    CHECK(cls("race_daemon", "mmcblk12p3", "add", dev, act) == RC_CARD_ADD);
    CHECK(cls("/usr/bin/race_daemon", "mmcblk0", "true", dev, act) == RC_CARD_ADD && !strcmp(act, "true"));   /* its own copy */
    CHECK(cls("/usr/bin/race_daemon", "sda1", "true", dev, act) == RC_STICK);
    CHECK(cls("/usr/bin/race_daemon", "mmcblk0", "truex", dev, act) == RC_CARD_OTHER);
    CHECK(cls("/usr/bin/race_daemon", "mmcblk0p1", "remove", dev, act) == RC_CARD_OTHER);
    CHECK(cls("/usr/bin/race_daemon", "mmcblk0p1", NULL, dev, act) == RC_CARD_OTHER);
    CHECK(cls("/usr/bin/race_daemon", "sda1", "add", dev, act) == RC_STICK && !strcmp(dev, "sda1"));
    CHECK(cls("/usr/bin/race_daemon", "sda", "add", dev, act) == RC_STICK);
    CHECK(cls("/usr/bin/race_daemon", "sdab12", "add", dev, act) == RC_STICK);
    CHECK(cls("/usr/bin/race_daemon", "sd", "add", dev, act) == RC_OTHER_DEV);
    CHECK(cls("/usr/bin/race_daemon", "sdA1", "add", dev, act) == RC_OTHER_DEV);
    CHECK(cls("/usr/bin/race_daemon", "mmcblk", "add", dev, act) == RC_OTHER_DEV);
    CHECK(cls("/usr/bin/race_daemon", "mmcblkp1", "add", dev, act) == RC_OTHER_DEV);
    CHECK(cls("/usr/bin/race_daemon", "mmcblk0p", "add", dev, act) == RC_OTHER_DEV);
    CHECK(cls("/usr/bin/race_daemon", "mmcblk0p1x", "add", dev, act) == RC_OTHER_DEV);
    CHECK(cls("/usr/bin/race_daemon", "../mmcblk0p1", "add", dev, act) == RC_OTHER_DEV);
    CHECK(cls("/usr/bin/race_daemon", NULL, NULL, dev, act) == RC_OTHER_DEV);
    CHECK(cls("/usr/bin/race_daemonX", "mmcblk0p1", "add", dev, act) == RC_NOT_RACE);
    CHECK(cls("/bin/sh", "mmcblk0p1", "add", dev, act) == RC_NOT_RACE);
    CHECK(rc_classify("race_daemon\0mmcblk0p1\0add", 25, "race_daemon", dev, 24, act, 12) == RC_NOT_RACE);   /* no last NUL */
    CHECK(rc_classify("", 0, "race_daemon", dev, 24, act, 12) == RC_NOT_RACE);
    CHECK(cls("/usr/bin/race_daemon", "mmcblk0p1aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "add", dev, act) == RC_OTHER_DEV && strlen(dev) == 23);

    /* the words */
    CHECK(rc_judge(&SP, chk, pat, &bad) == RC_STOCK && bad == -1);
    pat[0] = pat[1] = 1000000;
    CHECK(rc_judge(&SP, chk, pat, &bad) == RC_CALM && bad == -1);
    pat[1] = 100000;                                     /* half changed: refused */
    CHECK(rc_judge(&SP, chk, pat, &bad) == RC_MISMATCH && bad == 4);
    pat[0] = 100000; pat[1] = 200000;                    /* another value */
    CHECK(rc_judge(&SP, chk, pat, &bad) == RC_MISMATCH && bad == 4);
    pat[1] = 100000;
    chk[1] ^= 1;                                         /* the code around it differs */
    CHECK(rc_judge(&SP, chk, pat, &bad) == RC_MISMATCH && bad == 1);
    chk[1] ^= 1; chk[2] = 0;
    CHECK(rc_judge(&SP, chk, pat, &bad) == RC_MISMATCH && bad == 2);
    chk[2] = 0x11111111; pat[0] = 0;
    CHECK(rc_judge(&SP, chk, pat, &bad) == RC_MISMATCH && bad == 3);
    {   struct rc_spec e = SP; e.ncheck = 0;             /* an empty table never matches */
        pat[0] = 100000;
        CHECK(rc_judge(&e, chk, pat, &bad) == RC_MISMATCH); e = SP; e.npatch = 0;
        CHECK(rc_judge(&e, chk, pat, &bad) == RC_MISMATCH); }

    /* its code mapping */
    CHECK(rc_maps_line_ok("00008000-0000c000 r-xp 00000000 1f:03 123        /usr/bin/w\n", "/usr/bin/w", 0x8000, 0x9000, 0xbffc));
    CHECK(!rc_maps_line_ok("00008000-0000c000 r-xp 00000000 1f:03 123        /usr/bin/w\n", "/usr/bin/w", 0x8000, 0x9000, 0xc000));
    CHECK(!rc_maps_line_ok("00008000-0000c000 r-xp 00000000 1f:03 123        /usr/bin/w\n", "/usr/bin/w", 0x9000, 0x9000, 0xb000));
    CHECK(!rc_maps_line_ok("00008000-0000c000 rwxp 00000000 1f:03 123        /usr/bin/w\n", "/usr/bin/w", 0x8000, 0x9000, 0xb000));
    CHECK(!rc_maps_line_ok("00008000-0000c000 r-xp 00001000 1f:03 123        /usr/bin/w\n", "/usr/bin/w", 0x8000, 0x9000, 0xb000));
    CHECK(!rc_maps_line_ok("00008000-0000c000 r-xp 00000000 1f:03 123        /usr/bin/w (deleted)\n", "/usr/bin/w", 0x8000, 0x9000, 0xb000));
    CHECK(!rc_maps_line_ok("00008000-0000c000 r-xp 00000000 1f:03 123        /usr/bin/xw\n", "/usr/bin/w", 0x8000, 0x9000, 0xb000));
    CHECK(!rc_maps_line_ok("00008000-0000c000 r-xp 00000000 1f:03 123        /usr/bin/w\n", "/usr/bin/w", 0x8000, 0x7000, 0xb000));
    CHECK(!rc_maps_line_ok("garbage", "/usr/bin/w", 0x8000, 0x9000, 0xb000));

    /* /proc/<pid>/stat */
    CHECK(rc_parse_stat("801 (race_daemon) S 1 801 801 0 -1 4194560 100 0 0 0 19 113 0 0 19 -1 1 0 812 1000 2 0", &st, &t) == 0 && st == 'S' && t == 812);
    CHECK(rc_parse_stat("5 (a b) c)) T 1 5 5 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 99999 1 1 0", &st, &t) == 0 && st == 'T' && t == 99999);
    CHECK(rc_parse_stat("5 (x) S 1 2 3", &st, &t) != 0);
    CHECK(rc_parse_stat("no paren", &st, &t) != 0);

    /* SHA-256 (FIPS 180-2 examples) */
    rc_sha256_init(&c); rc_sha256_update(&c, "abc", 3); rc_sha256_hex(&c, hex);
    CHECK(!strcmp(hex, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"));
    rc_sha256_init(&c); rc_sha256_hex(&c, hex);
    CHECK(!strcmp(hex, "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"));
    rc_sha256_init(&c); rc_sha256_update(&c, "abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq", 56); rc_sha256_hex(&c, hex);
    CHECK(!strcmp(hex, "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"));
    memset(big, 'a', sizeof big);                        /* 1,000,000 x 'a', fed in odd pieces */
    rc_sha256_init(&c);
    { int k; for (k = 0; k < 1000; k++) rc_sha256_update(&c, big, k % 2 ? 999 : 1001); }
    rc_sha256_hex(&c, hex);
    CHECK(!strcmp(hex, "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"));

    printf("wcp-racecalm core: %d checks, %d failed\n", runs, fails);
    return fails != 0;
}
