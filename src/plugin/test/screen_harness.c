/*
 * BUILD-MACHINE TEST ONLY (native, not ARM). The screen frame counter in wcpdev.c, inside a stand-in
 * "carplayd": this program is linked against the stand-in libAirPlaySupport.so and libCarPlayPlatform.so
 * (screen_fake.c), names itself carplayd, loads the wrapper as libCarPlayPlatform.so does and calls its Init.
 * Usage: screen_harness <wrapper.so> <scratch root> <mode>
 *   on       counter installed; every frame reaches the real function with the same arguments (incl. the 64-bit
 *            value) and its return value comes back; lines in screen.log (window, pause, run summary)
 *   off      counter not installed (plugin.conf screenfps=0 or the stored wcp-noscreenfps): the import slot untouched
 *   relro    the import slot is read-only after start (RELRO + BIND_NOW build of the stand-in): refused
 *   notcp    a process not named carplayd: refused
 */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/prctl.h>
#include <unistd.h>

int aps_frame(void *scr, const void *buf, size_t len, uint64_t lead);
extern void *g_scr;
extern const void *g_buf;
extern size_t g_len;
extern uint64_t g_lead;
extern int g_calls, g_ret;

static int fails, checks;
#define CHECK(c, ...) do { checks++; if (!(c)) { fails++; printf("FAIL %s:%d: ", __FILE__, __LINE__); printf(__VA_ARGS__); printf("\n"); } } while (0)

static void cb(void *ctx, uint32_t e, uint32_t v) { (void)ctx; (void)e; (void)v; }

static int grep(const char *path, const char *s) /* number of lines containing s */
{
    char l[1024]; int n = 0;
    FILE *f = fopen(path, "r");
    if (!f) return -1;
    while (fgets(l, sizeof l, f)) if (strstr(l, s)) n++;
    fclose(f);
    return n;
}

int main(int argc, char **argv)
{
    if (argc != 4) return 2;
    const char *mode = argv[3];
    char log[600], slog[600];
    snprintf(log, sizeof log, "%s/tmp/devplugin.log", argv[2]);
    snprintf(slog, sizeof slog, "%s/tmp/screen.log", argv[2]);
    prctl(PR_SET_NAME, strcmp(mode, "notcp") ? "carplayd" : "carplay_App", 0, 0, 0);
    void *h = dlopen(argv[1], RTLD_LAZY); /* local scope, as libCarPlayPlatform.so */
    if (!h) { printf("FAIL dlopen %s\n", dlerror()); return 1; }
    int (*init)(void **, const void *, const char *, void *, void *) = (int (*)(void **, const void *, const char *, void *, void *))dlsym(h, "CarPlayPlatformDeviceInit");
    void *out = 0;
    int r = init(&out, 0, "lo", (void *)cb, (void *)0x1234);
    CHECK(r == 0, "Init -> %d", r);
    int on = grep(log, "screen counter ON"), no = grep(log, "screen counter not installed");
    printf("[%s] plug-in log: ON lines %d, not-installed lines %d\n", mode, on, no);
    if (!strcmp(mode, "on")) {
        CHECK(on == 1 && no == 0, "want one ON line");
        /* 2.6 s of frames at about 100 fps, a 3.3 s pause, 3 more frames */
        uint64_t big = 0x1122334455667788ULL;
        int calls = 0, bad = 0;
        for (int i = 0; i < 260; i++) {
            char buf[8];
            g_ret = i % 5 ? 0 : -6774;
            uint64_t lead = i % 10 ? big + (uint64_t)i : 0;
            int rr = aps_frame((void *)(uintptr_t)(0x5000 + i), buf, (size_t)(1000 + i), lead);
            calls++;
            if (rr != g_ret || g_scr != (void *)(uintptr_t)(0x5000 + i) || g_buf != buf || g_len != (size_t)(1000 + i) || g_lead != lead) bad++;
            usleep(10000);
        }
        usleep(3300000);
        for (int i = 0; i < 3; i++) { char buf[8]; aps_frame(0, buf, 10, 5); calls++; usleep(10000); }
        CHECK(bad == 0, "%d frames reached the real function changed (or its return value did not come back)", bad);
        CHECK(g_calls == calls, "real function called %d times, want %d", g_calls, calls);
        int win = grep(slog, "screen cable fps="), pause = grep(slog, "screen pause: no frame for 3."),
            ended = grep(slog, "run ended: 260 frames"), start = grep(slog, "frames start");
        printf("[on] screen.log: windows %d, pause %d, run ended %d, starts %d\n", win, pause, ended, start);
        CHECK(win >= 1 && pause == 1 && ended == 1 && start == 2, "screen.log lines");
        CHECK(grep(slog, "nolead=") >= 1 && grep(slog, "err=") >= 1, "fields");
        /* the session's end (ActivateNetwork off): the open window and the run summary at once */
        int (*act)(uintptr_t, uintptr_t, uintptr_t, uintptr_t) = (int (*)(uintptr_t, uintptr_t, uintptr_t, uintptr_t))dlsym(h, "CarPlayDeviceActivateNetwork");
        act((uintptr_t)out, 0, 0, 0);
        CHECK(grep(slog, "run ended: 3 frames") == 1 && grep(slog, "frames stopped (session end") == 1, "flush at the session end");
        /* a second Init (another handle) does not install twice */
        void *o2 = 0; init(&o2, 0, "lo", (void *)cb, 0);
        CHECK(grep(log, "screen counter ON") == 1 && grep(log, "screen counter not installed") <= 0, "installed once");
    } else {
        CHECK(on <= 0 && no == 1, "want one not-installed line");
        int before = g_calls; char buf[4];
        CHECK(aps_frame(0, buf, 1, 1) == g_ret && g_calls == before + 1, "stock call");
        CHECK(access(slog, F_OK) != 0, "no screen.log without the counter");
        const char *want = !strcmp(mode, "off") ? "off (" : !strcmp(mode, "relro") ? "RELRO" : "not inside carplayd";
        CHECK(grep(log, want) == 1, "reason \"%s\" logged", want);
    }
    printf("screen_harness %s: %d checks, %d failed\n", mode, checks, fails);
    return fails ? 1 : 0;
}
