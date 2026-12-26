/* skip113.h (stock routes): the radio skips its own "Connecting through Apple CarPlay" pop-up (page 113)
 * for our wireless phones, the way it already does after a Connect tap. Nothing here has run on the car.
 *
 * The HMI keeps one byte per phone start, "page 113 already shown". Its Connect button sets it and shows 113 at once;
 * the later start step (201:8 [5,1], "identified") then starts CarPlay and, finding the byte set, clears it and shows
 * no second 113. No message sets the byte. Here: on hmi's own VMF thread, just before its handler of 201:8 [5,1] for a
 * WCP- serial (only wcpd sends those), the byte goes 0 -> 1 (only from 0: a 1 the HMI set itself is its own), so the
 * step starts CarPlay without the pop-up. Right after the handler: still 1 (the step did not reach that branch, e.g.
 * a new phone's page 115) -> back to 0. So our 1 never outlives the handler call.
 * Two backstops for a 1 the HMI set itself for a WCP- phone (Connect tap: the step had already run, so nothing
 * consumes it until the stock iOS remove at the session's end): it is cleared when the next serial (201:4) is another
 * one, before the HMI handles it, and by the worker when the wireless session is over or wcpd is gone. Left set, it
 * would hide page 113 for the next phone, a cable phone too (seen in the emulator).
 * Cable phones (serials never WCP-) are never touched by the set; nothing here sends or changes a message.
 * Pure functions on a byte and two texts: the host test (test/host_test.c) runs them. mark.h calls them. */
#ifndef SKIP113_H
#define SKIP113_H
#include <stdint.h>
#include <string.h>

enum { SK_NOTHING = 0, SK_SET, SK_KEPT_HMI, SK_CLEARED_OLD };
enum { SK_SERIAL_MAX = 50 };    /* the HMI reads a serial text up to 50 bytes */

__attribute__((unused)) static int sk_ours(const char *s) { return s && s[0] == 'W' && s[1] == 'C' && s[2] == 'P' && s[3] == '-'; }

/* hmi's VMF thread, before its own handler. shown: the byte; cur: the HMI's current serial (the last 201:4).
 * SK_SET: we set it (sk_after must run); SK_KEPT_HMI: [5,1] for ours with the HMI's own 1 (left alone);
 * SK_CLEARED_OLD: a WCP- phone's leftover 1 cleared before another serial; SK_NOTHING: anything else. */
__attribute__((unused)) static int sk_before(volatile uint8_t *shown, const char *cur, unsigned grp, unsigned sub, const uint8_t *d, unsigned len)
{
    if (grp == 201 && sub == 8 && d && len >= 2 && d[0] == 5 && d[1] == 1 && sk_ours(cur)) {
        if (*shown) return SK_KEPT_HMI;
        *shown = 1;
        return SK_SET;
    }
    if (grp == 201 && sub == 4 && d && *shown && sk_ours(cur)) {
        unsigned n = len < SK_SERIAL_MAX ? len : SK_SERIAL_MAX;
        size_t sl = strnlen((const char *)d, n);
        if (sl != strnlen(cur, SK_SERIAL_MAX) || memcmp(d, cur, sl)) { *shown = 0; return SK_CLEARED_OLD; }
    }
    return SK_NOTHING;
}
/* right after the handler, with sk_before's answer: 1 = the HMI used our 1 (no 113, CarPlay started by its step),
 * 0 = unused, cleared now, -1 = nothing of ours */
__attribute__((unused)) static int sk_after(volatile uint8_t *shown, int before)
{
    if (before != SK_SET) return -1;
    if (*shown) { *shown = 0; return 0; }
    return 1;
}
/* the worker: no wireless session (any more) or wcpd gone -> a 1 left for a WCP- serial goes. 1 = cleared */
__attribute__((unused)) static int sk_idle(volatile uint8_t *shown, const char *cur, int session_alive)
{
    if (session_alive || !*shown || !sk_ours(cur)) return 0;
    *shown = 0;
    return 1;
}
/* the wireless session's flag (src/plugin/wcpdev.c, written by wcpd: "pid=N" first): alive = there and its pid runs.
 * text: the file's start (zero-terminated) or 0 when there is none; pid_runs: asks whether a pid runs. */
__attribute__((unused)) static int sk_session_alive(const char *text, int (*pid_runs)(long))
{
    if (!text || strncmp(text, "pid=", 4)) return 0;
    long pid = 0;
    const char *p = text + 4;
    if (*p < '1' || *p > '9') return 0;
    for (; *p >= '0' && *p <= '9' && pid < 100000000; p++) pid = pid * 10 + (*p - '0');
    if (*p >= '0' && *p <= '9') return 0;       /* too long for a pid */
    return pid_runs(pid);
}
#endif
