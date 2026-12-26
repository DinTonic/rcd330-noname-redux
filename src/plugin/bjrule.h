/*
 * carplayd's own Bonjour record kept off the Wi-Fi ("bonjour" block of src/plugin/wcpdev.c): the pure rules, in a
 * header, apart from the radio-only parts (ELF, dlfcn, /proc). NOT RUN ON THE REAL RADIO YET.
 *
 * Background: carplayd's AirPlay server (libAirPlay.so) registers its "_airplay._tcp." record with interface index 0,
 * i.e. on EVERY interface, because the device plug-in gets no interface name. During a wireless session that puts a
 * second AirPlay receiver (carplayd's port, not the translator's) on our Wi-Fi. The plug-in swaps libAirPlay's import
 * slot for DNSServiceRegister at a WIRELESS decision; the hook asks for LocalOnly instead of "every interface" for that
 * one record type (the translator reaches carplayd over the loopback, nothing on the radio browses for it), and passes
 * everything else through unchanged. The slot goes back at every other ActivateNetwork exit, so a cable session
 * registers through the real function with libAirPlay's own arguments (meant to be exactly stock; not yet seen on the
 * car).
 */
#ifndef WCP_BJRULE_H
#define WCP_BJRULE_H

#include <stdint.h>
#include <string.h>

/* dns_sd.h ABI values: kDNSServiceInterfaceIndexAny and kDNSServiceInterfaceIndexLocalOnly ((uint32_t)-1). A LocalOnly
 * record is never sent on any interface (the loopback included); only local clients of the radio's mDNS daemon see it. */
#define BJ_ANY 0u
#define BJ_LOCALONLY ((uint32_t)0xffffffffU)

/* dns_sd.h error codes (DNSServiceErrorType). The first three are the daemon refusing the interface index itself
 * (mDNSResponder answers BadParam for an index it cannot map); only those make the hook try libAirPlay's own index.
 * Every other error (e.g. ServiceNotRunning: the daemon is down, the client library already waited for it) goes back to
 * libAirPlay unchanged: the stock call would fail the same way, and libAirPlay retries by itself. */
#define BJ_ERR_BADPARAM ((int32_t)-65540)
#define BJ_ERR_UNSUPPORTED ((int32_t)-65544)
#define BJ_ERR_BADIFINDEX ((int32_t)-65552)
#define BJ_ERR_NOTRUNNING ((int32_t)-65563)

/* 1 = a LocalOnly registration was refused for its interface index (the fallback case). */
static inline int bj_refused(int32_t r)
{
    return r == BJ_ERR_BADPARAM || r == BJ_ERR_UNSUPPORTED || r == BJ_ERR_BADIFINDEX;
}

/* DNSServiceRegister exactly as dns_sd.h declares it: 12 arguments (on ARM EABI r0-r3 and 8 stack words; port and
 * txtLen each in its own word, port already in network byte order). The return value is DNSServiceErrorType (int32). */
typedef int32_t (*bj_reg_t)(void **sdRef, uint32_t flags, uint32_t ifindex, const char *name, const char *regtype,
                            const char *domain, const char *host, uint16_t port, uint16_t txtlen, const void *txt,
                            void *callback, void *context);

/* 1 = the AirPlay service type: "_airplay._tcp" with or without the trailing dot (libAirPlay passes "_airplay._tcp."),
 * optionally followed by dns_sd's ",subtype" list. Anything else (another type, a domain inside the type, NULL): 0. */
static inline int bj_is_airplay(const char *t)
{
    static const char s[] = "_airplay._tcp";
    if (!t || strncmp(t, s, sizeof s - 1))
        return 0;
    t += sizeof s - 1;
    if (*t == '.')
        t++;
    return *t == 0 || *t == ',';
}

/* The interface index to register with: LocalOnly only for the AirPlay type on "every interface" while the hook is
 * meant to act; a named interface (e.g. usb0's index) and every other type pass through unchanged. */
static inline uint32_t bj_index(int on, const char *regtype, uint32_t idx)
{
    return (on && idx == BJ_ANY && bj_is_airplay(regtype)) ? BJ_LOCALONLY : idx;
}

/* The translator's flag file asks for the hook: "bjlocal=1" as a whole line (LF or CRLF or the end of the text). */
static inline int bj_flag_on(const char *t)
{
    for (const char *p = t; p && *p; p = strchr(p, '\n') ? strchr(p, '\n') + 1 : 0)
        if (!strncmp(p, "bjlocal=1", 9) && (p[9] == '\n' || p[9] == '\r' || p[9] == 0))
            return 1;
    return 0;
}

/* What one register call did, for the plug-in's log line. */
struct bj_res {
    uint32_t idx_in;   /* what libAirPlay asked for */
    uint32_t idx_used; /* what the registration that counts used */
    int rewrote;       /* the first call used LocalOnly */
    int fellback;      /* LocalOnly refused (bj_refused): registered again with libAirPlay's own index (stock) */
    int32_t first;     /* the first call's result (the second one is what bj_call returns) */
};

/* The hook's body. One call with bj_index's choice; if the daemon refuses the rewritten call for its index (bj_refused),
 * the stock call follows (fail-open: the worst case is the stock behaviour, never carplayd without a record because of
 * the hook). Any other error comes back as it is (no second call: it would fail the same way and only make carplayd's
 * server start wait longer). Everything else is passed unchanged, and the real function's result (and what it wrote to
 * *sdRef: dns_sd sets it NULL on an error) comes back unchanged. */
static inline int32_t bj_call(bj_reg_t real, int on, struct bj_res *o, void **ref, uint32_t flags, uint32_t idx,
                              const char *name, const char *regtype, const char *domain, const char *host, uint16_t port,
                              uint16_t txtlen, const void *txt, void *cb, void *ctx)
{
    uint32_t use = bj_index(on, regtype, idx);
    int32_t r = real(ref, flags, use, name, regtype, domain, host, port, txtlen, txt, cb, ctx);
    o->idx_in = idx;
    o->idx_used = use;
    o->rewrote = use != idx;
    o->fellback = 0;
    o->first = r;
    if (r != 0 && use != idx && bj_refused(r)) {
        o->fellback = 1;
        o->idx_used = idx;
        r = real(ref, flags, idx, name, regtype, domain, host, port, txtlen, txt, cb, ctx);
    }
    return r;
}

/* The slot's lifetime, decided per CarPlayDeviceActivateNetwork exit (and DeInit): on only between a WIRELESS decision
 * whose flag asks for it and the next call of any other kind, given back at once (no deferral: a hook left in at a cable
 * start would register carplayd LocalOnly and the cable iPhone could not find it). */
enum { BJ_EV_WIRELESS, BJ_EV_STOCK, BJ_EV_EARLY, BJ_EV_OFF, BJ_EV_DEINIT };
enum { BJ_KEEP, BJ_INSTALL, BJ_RESTORE };
static inline int bj_action(int on, int ev, int want)
{
    if (ev == BJ_EV_WIRELESS && want)
        return on ? BJ_KEEP : BJ_INSTALL;
    return on ? BJ_RESTORE : BJ_KEEP;
}

/* A stock decision (stock or early exit) while a LocalOnly registration made since the last ActivateNetwork(off) may
 * still stand: carplayd stops its server (and its record) before every off, so this needs a decision without an off in
 * between: a network-error event (0x1005) or a role-switch event (0x1001) moves the device state machine back without
 * an off, and carplayd's server stays started (never seen on the car: neither event in any car log). The plug-in cannot
 * re-register for carplayd (that would race with libAirPlay's own server thread); it logs it once. */
static inline int bj_edge(int ev, int live)
{
    return live && (ev == BJ_EV_STOCK || ev == BJ_EV_EARLY);
}

/* 1 = the last path element of `path` is exactly `base` (the radio has /usr/lib/libdns_sd.so as a link to
 * /opt/lib/libdns_sd.so: the file name decides, the path is logged). */
static inline int bj_basename_is(const char *path, const char *base)
{
    if (!path || !base)
        return 0;
    const char *s = strrchr(path, '/');
    return !strcmp(s ? s + 1 : path, base);
}

#endif
