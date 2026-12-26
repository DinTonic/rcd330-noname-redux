/* The native link inside the changed hmi: kernel calls for files and sockets, hmi's own functions for the screen.
 * Positions only from the generated header (HL_*, hmi_link.h, made by the locator at build time).
 * Kernel calls are made directly (ARM EABI numbers): no errno, no hmi library state, no cancellation points.
 * pthread_create and the graphics lock go through hmi's own libc (PLT). */
#include "link.h"
#include "hmi_link.h"
#include "hmi_page.h"    /* the settings page map (gen_settings.py) */
#include "hmi_gen.h"     /* the add-on's derived header: npop.h's NP_* places (hmi is the known 5614 file: hmiprep's SHA-256) */
#include <stdio.h>
#include <string.h>

#define U32(a) (*(volatile uint32_t *)(uintptr_t)(a))
#define U8(a) (*(volatile uint8_t *)(uintptr_t)(a))

/* ---- kernel calls ---- */
static long sc(long n, long a, long b, long c, long d, long e)
{
    register long r0 __asm__("r0") = a, r1 __asm__("r1") = b, r2 __asm__("r2") = c, r3 __asm__("r3") = d,
                  r4 __asm__("r4") = e, r7 __asm__("r7") = n;
    __asm__ volatile("svc 0" : "+r"(r0) : "r"(r1), "r"(r2), "r"(r3), "r"(r4), "r"(r7) : "memory", "cc");
    return r0;
}
enum { NR_READ = 3, NR_WRITE = 4, NR_OPEN = 5, NR_CLOSE = 6, NR_UNLINK = 10, NR_ACCESS = 33, NR_RENAME = 38, NR_POLL = 168,
       NR_FUTEX = 240, NR_CLOCK_GETTIME = 263, NR_SOCKET = 281, NR_CONNECT = 283, NR_SEND = 289, NR_RECV = 291 };
enum { O_RD = 0, O_WR = 1, O_CREAT_ = 0100, O_TRUNC_ = 01000, O_NONBLOCK_ = 04000, O_CLOEXEC_ = 02000000,
       AF_UNIX_ = 1, SOCK_STREAM_ = 1, SOCK_NONBLOCK_ = 04000, SOCK_CLOEXEC_ = 02000000,
       MSG_DONTWAIT_ = 0x40, MSG_NOSIGNAL_ = 0x4000, EAGAIN_ = 11, EINTR_ = 4, ENOENT_ = 2,
       FUTEX_WAIT_PRIVATE_ = 128, FUTEX_WAKE_PRIVATE_ = 129 };
struct ts { long s, ns; };

uint32_t os_now_ms(void)
{
    struct ts t = { 0, 0 };
    sc(NR_CLOCK_GETTIME, 1 /* CLOCK_MONOTONIC */, (long)&t, 0, 0, 0);
    return (uint32_t)t.s * 1000u + (uint32_t)(t.ns / 1000000);
}
void os_wait(volatile int *word, int seen, int ms)
{
    struct ts t = { ms / 1000, (ms % 1000) * 1000000L };
    sc(NR_FUTEX, (long)word, FUTEX_WAIT_PRIVATE_, seen, (long)&t, 0);
}
void os_wake(volatile int *word) { sc(NR_FUTEX, (long)word, FUTEX_WAKE_PRIVATE_, 1, 0, 0); }
int os_read(const char *path, char *buf, int cap)
{
    long fd = sc(NR_OPEN, (long)path, O_RD | O_NONBLOCK_ | O_CLOEXEC_, 0, 0, 0);
    if (fd < 0) return -1;
    int n = 0;
    while (n < cap - 1) {
        long r = sc(NR_READ, fd, (long)(buf + n), cap - 1 - n, 0, 0);
        if (r == -EINTR_) continue;
        if (r <= 0) break;
        n += (int)r;
    }
    sc(NR_CLOSE, fd, 0, 0, 0, 0);
    buf[n] = 0;
    return 0;
}
int os_exists(const char *path) { return sc(NR_ACCESS, (long)path, 0, 0, 0, 0) == 0; }
int os_request(const char *name, const char *line)
{
    char tmp[64], dst[64];
    snprintf(dst, sizeof dst, "/tmp/run/wcp/%s", name);
    snprintf(tmp, sizeof tmp, "%s.new", dst);
    long fd = sc(NR_OPEN, (long)tmp, O_WR | O_CREAT_ | O_TRUNC_ | O_CLOEXEC_, 0644, 0, 0);
    if (fd < 0) return -1;
    long n = (long)strlen(line), w = sc(NR_WRITE, fd, (long)line, n, 0, 0);
    sc(NR_CLOSE, fd, 0, 0, 0, 0);
    return w == n && sc(NR_RENAME, (long)tmp, (long)dst, 0, 0, 0) == 0 ? 0 : -1;
}
int os_unrequest(const char *name)          /* the take-back (core.c req_withdraw decides) */
{
    char dst[64];
    snprintf(dst, sizeof dst, "/tmp/run/wcp/%s", name);
    long r = sc(NR_UNLINK, (long)dst, 0, 0, 0, 0);
    return r == 0 ? 0 : r == -ENOENT_ ? 1 : -1;
}
int os_sock(void)
{
    static const char path[] = "/tmp/run/wcp/ui.sock";
    struct { uint16_t fam; char p[108]; } a;
    long fd = sc(NR_SOCKET, AF_UNIX_, SOCK_STREAM_ | SOCK_NONBLOCK_ | SOCK_CLOEXEC_, 0, 0, 0);
    if (fd < 0) return -1;
    memset(&a, 0, sizeof a);
    a.fam = AF_UNIX_;
    memcpy(a.p, path, sizeof path);
    if (sc(NR_CONNECT, fd, (long)&a, (long)(2 + sizeof path), 0, 0) != 0) {   /* a local connect: now or not at all */
        sc(NR_CLOSE, fd, 0, 0, 0, 0);
        return -1;
    }
    return (int)fd;
}
int os_send(int fd, const char *b, int n)
{
    long r = sc(NR_SEND, fd, (long)b, n, MSG_DONTWAIT_ | MSG_NOSIGNAL_, 0);
    return r < 0 ? -1 : (int)r;
}
int os_recv(int fd, char *b, int n)
{
    long r = sc(NR_RECV, fd, (long)b, n, MSG_DONTWAIT_, 0);
    return r >= 0 ? (int)r : r == -EAGAIN_ || r == -EINTR_ ? -1 : -2;
}
void os_close(int fd) { sc(NR_CLOSE, fd, 0, 0, 0, 0); }
/* the add-on's cable_hw (full.c) with kernel calls: usb0 with a link, else an Apple device
 * (idVendor 05ac) or a phone in Android accessory mode (18d1:2d00-2d05) among /sys/bus/usb/devices (interfaces, the
 * names with ':', have no idVendor: skipped). */
enum { NR_GETDENTS64 = 217, O_DIRECTORY_ = 040000 /* ARM's */ };
/* the same pass also reports the dongle (run.sh usbscan's IDs) and goes on past an Apple
 * device; usb0 with a link still answers 1 without the scan (the adapter look then says 1: no claim it is gone) */
int os_cable_hw(int *adapter)
{
    static char dents[2048];
    char o[24], p[96], v[16];
    *adapter = 1;
    if (!os_read("/sys/class/net/usb0/operstate", o, sizeof o)) {
        o[strcspn(o, "\r\n")] = 0;
        if (o[0] && strcmp(o, "unknown") && strcmp(o, "down") && strcmp(o, "lowerlayerdown") && strcmp(o, "notpresent")) return 1;
    }
    long fd = sc(NR_OPEN, (long)"/sys/bus/usb/devices", O_RD | O_DIRECTORY_ | O_CLOEXEC_, 0, 0, 0);
    if (fd < 0) return 0;
    int yes = 0, ad = 0, ok = 1;
    for (long n; (n = sc(NR_GETDENTS64, fd, (long)dents, sizeof dents, 0, 0)) != 0; ) {
        if (n < 0) { ok = 0; break; }
        for (long i = 0; i + 19 < n; ) {
            uint16_t rl = (uint16_t)(dents[i + 16] & 0xff) | (uint16_t)((dents[i + 17] & 0xff) << 8);   /* linux_dirent64 */
            const char *nm = dents + i + 19;
            if (rl < 20 || i + rl > n) break;
            i += rl;
            if (nm[0] == '.' || strchr(nm, ':') || strlen(nm) > 40) continue;
            snprintf(p, sizeof p, "/sys/bus/usb/devices/%s/idVendor", nm);
            if (os_read(p, v, sizeof v)) continue;
            if (!strncmp(v, "05ac", 4)) { yes = 1; continue; }
            int bda = !strncmp(v, "0bda", 4);
            if (!bda && strncmp(v, "18d1", 4)) continue;
            snprintf(p, sizeof p, "/sys/bus/usb/devices/%s/idProduct", nm);
            if (os_read(p, v, sizeof v)) continue;
            if (bda) { if (!strncmp(v, "1a2b", 4) || !strncmp(v, "c8", 2) || !strncmp(v, "b8", 2)) ad = 1; continue; }
            if (!yes && !strncmp(v, "2d0", 3) && v[3] >= '0' && v[3] <= '5' && (v[4] == 0 || v[4] == '\n')) yes = 2;
        }
    }
    sc(NR_CLOSE, fd, 0, 0, 0, 0);
    *adapter = ok ? ad : 1;                 /* a failed read never claims the dongle gone */
    return yes;
}

/* ---- hmi ---- */
typedef int (*mtx_fn)(void *);
typedef int (*text_lit_fn)(int layout, const wchar_t *text);
typedef int (*branch_fn)(uint32_t tag, int idx);
typedef int (*alpha_fn)(uint32_t tag, uint32_t alpha);
typedef void (*click_fn)(void *proxy);
static const struct { uint32_t layout, buf, max; } g_slots[SL_N] = HL_SLOTS;
static const uint32_t g_br[BR_N] = HL_BRANCHES;
static const int g_glow_init[2] = HL_GLOW_INIT;

int hmi_nlayers(void) { return (int)HL_NLAYERS; }
int hmi_layer(int i) { uint8_t s = U8(HL_LAYERS + (unsigned)i); return s == 0xff ? -1 : s; }
int hmi_scr_a(void) { return (int)HL_SCR_A; }
int hmi_scr_p(void) { return (int)HL_SCR_P; }
int hmi_scr_sysinfo(void) { return (int)HL_SCR_SYSINFO; }
int hmi_scr_115(void) { return (int)HL_SCR_115; }
int hmi_scr_113(void) { return (int)HL_SCR_113; }
int hmi_scr_carplay(void) { return (int)HMI_SCR_CARPLAY; }      /* the add-on's (hmi_gen.h) */
uint32_t hmi_touch_tag(void) { return HL_TOUCH_TAG; }
int hmi_gfx_up(void)
{
    uint32_t a = U32(HL_FBO_A), b = U32(HL_FBO_B);
    if (!a || !b || a == HL_FBO_NONE || b == HL_FBO_NONE) return 0;
    for (int i = 0; i < (int)HL_NLAYERS; i++) if (hmi_layer(i) >= 0) return 1;
    return 0;
}
int hmi_lock_nests(void) { return (U32(HL_MUTEX + 12) & 0x7f) == 1; /* PTHREAD_MUTEX_RECURSIVE (glibc __kind) */ }
void hmi_lock(void) { ((mtx_fn)(uintptr_t)HL_PLT_LOCK)((void *)(uintptr_t)HL_MUTEX); }
void hmi_unlock(void) { ((mtx_fn)(uintptr_t)HL_PLT_UNLOCK)((void *)(uintptr_t)HL_MUTEX); }
int hmi_text_same(int slot, const wchar_t *w)
{
    const volatile uint32_t *b = (const volatile uint32_t *)(uintptr_t)g_slots[slot].buf;
    for (uint32_t i = 0; i < g_slots[slot].max; i++) { if (b[i] != (uint32_t)w[i]) return 0; if (!w[i]) return 1; }
    return 1;
}
void hmi_text(int slot, const wchar_t *w)
{
    static wchar_t pad[256];            /* hmi copies the layout's whole length from the caller (P: add-on lab_lit) */
    memset(pad, 0, sizeof pad);
    for (uint32_t i = 0; i < g_slots[slot].max && i < 255 && w[i]; i++) pad[i] = w[i];
    ((text_lit_fn)(uintptr_t)HL_SET_TEXT_LIT)((int)g_slots[slot].layout, pad);
}
void hmi_branch(int br, int idx) { ((branch_fn)(uintptr_t)HL_SET_BRANCH)(g_br[br], idx); }
int hmi_branch_live(int br) { return br >= 0 && br < BR_N ? hmi_br_get(g_br[br]) : -1; }
int hmi_glow_init(int which) { return g_glow_init[which ? 1 : 0]; }
int hmi_frame(int l1, int top)          /* the add-on's frame request: one group's alpha +1 and back */
{
    uint32_t tag, at;
    if (l1 == 1) { tag = HL_INFO_TAG; at = HL_INFO_ALPHA; }
    else if (l1 == 2) { tag = HL_APPCP_TAG; at = HL_APPCP_ALPHA; }
    else if (top == (int)HL_SCR_SYSINFO) { tag = HL_SYSINFO_TAG; at = HL_SYSINFO_ALPHA; }
    else return 1;
    uint8_t a = U8(at);
    ((alpha_fn)(uintptr_t)HL_ALPHA_SET)(tag, (uint32_t)(a ^ 1));
    int moved = U8(at) == (uint8_t)(a ^ 1);   /* the add-on's check (full.c ask_frame): the value follows */
    ((alpha_fn)(uintptr_t)HL_ALPHA_SET)(tag, a);
    return moved && U8(at) == a;
}
void hmi_click(void)
{
    void *proxy = (void *)(uintptr_t)U32(U32(HL_AUDIO_PTR_LIT));
    if (proxy) ((click_fn)(uintptr_t)HL_CLICK)(proxy);
}

/* ---- the add-on's native pop-ups (wcpui/npop.h, unchanged) inside hmi: what npop.h needs from full.c ---- */
typedef int (*text_id_fn)(int layout, int id);
#define LOAD(v) __atomic_load_n(&(v), __ATOMIC_ACQUIRE)
#define STORE(v, x) __atomic_store_n(&(v), (x), __ATOMIC_RELEASE)
#define SET_LIT(l, w) ((text_lit_fn)(uintptr_t)HMI_SET_TEXT_LIT)((int)(l), (w))
#define SET_ID(l, i) ((text_id_fn)(uintptr_t)HMI_SET_TEXT_ID)((int)(l), (i))
#define SET_BRANCH(t, i) ((branch_fn)(uintptr_t)HMI_SET_BRANCH)((t), (i))
/* hmi's graphics lock through the link's own calls (hmi's pthread_mutex_lock/unlock PLT, the same mutex) */
typedef struct link_mtx link_mtx_t;
#define pthread_mutex_t link_mtx_t
static int link_mtx_lock(link_mtx_t *m) { (void)m; hmi_lock(); return 0; }
static int link_mtx_unlock(link_mtx_t *m) { (void)m; hmi_unlock(); return 0; }
#define pthread_mutex_lock(m) link_mtx_lock(m)
#define pthread_mutex_unlock(m) link_mtx_unlock(m)
/* g_frames: the add-on counts hmi's frames (its swap hook); the link has no swap hook, so it counts the frames it asked
 * hmi for while ours waits to be taken in (np_tick's 50 ms answers): "hmi drew and still did not take ours in" */
static unsigned g_frames;
extern volatile int link_wake_word;
static void wake(void) { __atomic_add_fetch(&link_wake_word, 1, __ATOMIC_ACQ_REL); os_wake(&link_wake_word); }
static void native_click(void) { hmi_click(); }
/* a pop-up's template put back only once hmi no longer draws ours (npop.h np_undo; the add-on's build: as before) */
#define NP_UNDO_LATER 1
/* ours in the middle between the bars (npop.h np_layout). A template line's place is set through its text node's
 * tag: dynamic text kind, index = layout - 6 for every layout from 0x769 up to at least 0xa35 (the three templates' lines
 * lie in it; runtime dumps of 0x73/0xd7 and NP_LOAD_TXT agree; npop.h moves nothing unless the kept places are the
 * template's column, 40 px apart) */
#define NP_MOVE_DOWN 1
#define NP_TXT_TAG(layout) ((layout) >= 0x769u && (layout) <= 0xa35u ? 0x45100000u | ((uint32_t)(layout) - 6u) : 0u)
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wsign-compare"
#include "npop.h"
#pragma GCC diagnostic pop

void hmi_np_want(const struct np_req *r) { np_want(r); }
int hmi_np_tick(int l1_ok, uint32_t now)
{
    unsigned shows = NPS.shows, yields = NPS.yields, downs = NPS.downs;
    int relaid = NPS.st == NPS_OPEN && NPS.dirty;       /* a live update is due in this tick */
    int w = np_tick(l1_ok, now);
    int l1 = hmi_layer(1) == (int)HL_SCR_A ? 1 : hmi_layer(1) == (int)HL_SCR_P ? 2 : 0;
    int changed = NPS.shows != shows || NPS.yields != yields || NPS.downs != downs || (relaid && !NPS.dirty);
    int waiting = NPS.st == NPS_OPEN && !NPS.taken;     /* shown, hmi has not taken it in yet (any kind, spinner too) */
    /* a frame after any change of ours and while hmi has not taken ours in (the emulator's hmi draws only on a
     * change); those frames are npop's g_frames: 3 of them and still not taken in = a strike (np_tick) */
    if (l1 && (changed || waiting)) {
        hmi_lock(); hmi_frame(l1, -1); hmi_unlock();
        if (waiting) __atomic_add_fetch(&g_frames, 1, __ATOMIC_RELAXED);
    }
    return w;
}
int hmi_np_take(void) { return np_take(); }
int hmi_np_note(uint32_t tag, const uint32_t d[3]) { return np_note(tag, d); }
int hmi_np_gave_up(int kind) { return np_gave_up(kind); }
void hmi_np_off(void) { np_off(); }
int hmi_np_layer(void) { return (int)NPT[0].layer; }
uint32_t hmi_np_stat(int which)
{
    switch (which) {
    case 0: return NPS.shows;
    case 1: return NPS.yields;
    case 2: return NPS.downs;
    case 3: return NPS.presses;
    case 4: return NPS.broken;
    default: return NPS.st == NPS_OPEN ? (uint32_t)NPS.shown_kind + 1 : 0;
    }
}

/* ---- the Phones list: hmi's engine calls by tag / layout (the add-on's NP_* calls, P car/emulator)
 * and the live branch/state values: the u16 each setter compares before it stores (static read of the 5614 setters;
 * no stock getter exists for them) ---- */
typedef int (*show_fn)(int scr, int arg);
typedef int (*xy_fn)(uint32_t tag, int x, int y);
typedef int (*getxy_fn)(uint32_t tag, int16_t *x, int16_t *y);
typedef int (*state_fn)(uint32_t tag, int idx);
typedef int (*text_id_fn)(int layout, int id);
static const struct hmi_list_map g_list_map = HL_LIST_MAP;
static const uint32_t g_list_rec[4] = HL_LIST_REC;
/* the list only with phones.patch in this hmi: our screen's record as that patch writes it (read-only text) */
const struct hmi_list_map *hmi_list_map(void)
{
    const volatile uint32_t *r = (const volatile uint32_t *)(uintptr_t)HL_LIST_REC_VA;
    for (int i = 0; i < 4; i++) if (r[i] != g_list_rec[i]) return 0;
    return &g_list_map;
}
void hmi_show(int scr) { ((show_fn)(uintptr_t)HL_SHOW)(scr, 0); }
void hmi_hide(int scr) { ((show_fn)(uintptr_t)HL_HIDE)(scr, 0); }
static int live_u16(uint32_t tag, uint32_t kind, uint32_t base, uint32_t max)
{
    uint32_t i = tag & 0xfffffu;
    if ((tag & 0x0f000000u) != kind || i > max) return -1;
    return *(const volatile uint16_t *)(uintptr_t)(base + i * 2);
}
int hmi_br_get(uint32_t tag) { return live_u16(tag, 0x01000000u, HL_BR_RAM, HL_BR_MAX); }
void hmi_br_set(uint32_t tag, int v) { ((branch_fn)(uintptr_t)HL_SET_BRANCH)(tag, v); }
int hmi_st_get(uint32_t tag) { return live_u16(tag, 0x03000000u, HL_ST_RAM, HL_ST_MAX); }
void hmi_st_set(uint32_t tag, int v) { ((state_fn)(uintptr_t)HL_SET_STATE)(tag, v); }
int hmi_xy_get(uint32_t tag, int *x, int *y)
{
    int16_t a = INT16_MIN, b = INT16_MIN;
    ((getxy_fn)(uintptr_t)HL_GET_XY)(tag, &a, &b);      /* its return value is not relied on (as the add-on) */
    if (a == INT16_MIN || b == INT16_MIN) return -1;        /* a place it did not give is not kept */
    *x = a; *y = b;
    return 0;
}
void hmi_xy_set(uint32_t tag, int x, int y) { ((xy_fn)(uintptr_t)HL_SET_XY)(tag, x, y); }
static uint32_t tl(uint32_t l) { return HL_TL + l * HL_TL_STRIDE; }
int hmi_lit_max(uint32_t l) { return U8(tl(l) + 6); }
int hmi_lit_id(uint32_t l) { return ((const volatile int32_t *)(uintptr_t)HL_TEXT_IDS)[l]; }
static const volatile uint32_t *lit_buf(uint32_t l) { return (const volatile uint32_t *)(uintptr_t)(HL_TEXT_BUF + U32(tl(l)) * 4); }
void hmi_lit_read(uint32_t l, wchar_t *w, int cap)
{
    const volatile uint32_t *b = lit_buf(l);
    int n = 0, max = hmi_lit_max(l);
    for (; n < cap - 1 && n < max && b[n]; n++) w[n] = (wchar_t)b[n];
    w[n] = 0;
}
int hmi_lit_same(uint32_t l, const wchar_t *w)
{
    const volatile uint32_t *b = lit_buf(l);
    int max = hmi_lit_max(l);
    for (int i = 0; i < max; i++) { if (b[i] != (uint32_t)w[i]) return 0; if (!w[i]) return 1; }
    return 1;
}
void hmi_lit_set(uint32_t l, const wchar_t *w)
{
    static wchar_t pad[256];            /* hmi copies the layout's whole length from the caller (P: add-on lab_lit) */
    int max = hmi_lit_max(l);
    memset(pad, 0, sizeof pad);
    for (int i = 0; i < max && i < 255 && w[i]; i++) pad[i] = w[i];
    ((text_lit_fn)(uintptr_t)HL_SET_TEXT_LIT)((int)l, pad);
}
void hmi_lit_set_id(uint32_t l, int id) { ((text_id_fn)(uintptr_t)HL_SET_TEXT_ID)((int)l, id); }

/* ---- the list's layout (gen_lay.py's table: VW's values, P-emu full1/sess2 as shell pokes) and the gate word.
 * Stretch: npop.h's scale setter and scale record (np_dyn_img: what hmi's scale core takes; floats passed as their bits,
 * soft-float ABI). Tint / text colour: VW's locked wrappers (lock, API, unlock, as SET_BRANCH); their live words are the
 * ones the impls compare before they store (gen_addrs.py: impl literals, every instruction around them asserted). ---- */
typedef int (*word_fn)(uint32_t tag, uint32_t v);
static const uint8_t g_lay_op[HL_LAY_N] = HL_LAY_OP;
static const uint32_t g_lay_tag[HL_LAY_N] = HL_LAY_TAG, g_lay_val[HL_LAY_N] = HL_LAY_VAL;
int hmi_list_lay(const uint8_t **op, const uint32_t **tag, const uint32_t **val)
{
    *op = g_lay_op; *tag = g_lay_tag; *val = g_lay_val;
    return HL_LAY_N;
}
int hmi_list_gate(void) { return U32(HL_GATE_VA) == HL_GATE_NEW; }   /* the word in hmi's own (RAM copy) image */
/* ---- the settings page (hmi_page.h, made by gen_settings.py at build time): its map only with
 * settings.patch's record of our screen in this hmi, its gate word read from hmi's own image ---- */
static const struct hmi_page_map g_page_map = HP_PAGE_MAP;
static const uint32_t g_page_rec[4] = HP_REC;
static const uint8_t g_play_op[HP_LAY_N] = HP_LAY_OP, g_play_own[HP_LAY_N] = HP_LAY_OWN;
static const uint32_t g_play_tag[HP_LAY_N] = HP_LAY_TAG, g_play_val[HP_LAY_N] = HP_LAY_VAL;
const struct hmi_page_map *hmi_page_map(void)
{
    const volatile uint32_t *r = (const volatile uint32_t *)(uintptr_t)HP_REC_VA;
    for (int i = 0; i < 4; i++) if (r[i] != g_page_rec[i]) return 0;
    return &g_page_map;
}
int hmi_page_gate(void) { return U32(HP_GATE_VA) == HP_GATE_NEW; }
int hmi_page_lay(const uint8_t **op, const uint32_t **tag, const uint32_t **val, const uint8_t **own)
{
    *op = g_play_op; *tag = g_play_tag; *val = g_play_val; *own = g_play_own;
    return HP_LAY_N;
}
/* ---- VW's own keyboard for our car name (kbd.c; positions from gen_addrs.py's KB_ part, private) ---- */
extern char link_kbd_tail_stub[], link_kbd_ok_stub[], link_kbd_entry_stub[], link_kbd_back_stub[], link_kbd_fill_stub[];
static int br_to(uint32_t site, const void *to, uint32_t op)   /* hmi's word at site is that branch (b / bl) to `to` */
{
    uint32_t w = U32(site), d = (uint32_t)((uintptr_t)to - (site + 8));
    return (w & 0xff000000u) == op && (w & 0x00ffffffu) == ((d >> 2) & 0x00ffffffu);
}
int hmi_kbd_ok(void)
{
    return br_to(HL_KB_S_T, link_kbd_tail_stub, 0xea000000u) && br_to(HL_KB_S_OK, link_kbd_ok_stub, 0xeb000000u)
        && br_to(HL_KB_S_EN, link_kbd_entry_stub, 0xeb000000u) && br_to(HL_KB_S_BK, link_kbd_back_stub, 0xeb000000u)
        && br_to(HL_KB_S_FILL, link_kbd_fill_stub, 0xeb000000u);
}
int hmi_kbd_scr(void) { return HL_KB_SCR; }
int hmi_kbd_open(void)
{
    typedef void *(*get_t)(void);
    typedef void (*set_t)(void *, int);
    void *kd = ((get_t)(uintptr_t)HL_KB_INST)();
    if (!kd) return -1;
    ((set_t)(uintptr_t)HL_KB_SETMODE)(kd, 0);           /* as VW's Name row: keypad mode 0, +0x8a 1, then show 0xf5 */
    kd = ((get_t)(uintptr_t)HL_KB_INST)();
    if (!kd) return -1;
    ((set_t)(uintptr_t)HL_KB_SET8A)(kd, 1);
    void *disp = ((get_t)(uintptr_t)HL_KB_DISP)();
    if (!disp) return -1;
    ((set_t)(uintptr_t)HL_KB_SHOW)(disp, HL_KB_SCR);
    return 0;
}
static int heap_ptr(uint32_t p) { return p >= 0x8000u && p < 0xbf000000u && !(p & 1u); }
int hmi_kbd_page_ok(void *page)
{
    uint32_t p = (uint32_t)(uintptr_t)page;
    return heap_ptr(p) && !(p & 3u) && U8(p + HL_KB_P_SCR) == HL_KB_SCR && U8(p + HL_KB_P_8A) == 1 && U8(p + HL_KB_P_MODE) == 0;
}
int hmi_kbd_text(void *page, uint16_t *w, int cap)
{
    uint32_t d = U32((uint32_t)(uintptr_t)page + HL_KB_P_TEXT);   /* Qt 4 QString::Data: ref, alloc, size, data, ... */
    if (!heap_ptr(d) || (d & 3u)) return -1;
    int32_t n = (int32_t)U32(d + 8);
    uint32_t a = U32(d + 12);
    if (n < 0 || n > cap || !heap_ptr(a)) return -1;
    for (int i = 0; i < n; i++) w[i] = *(volatile uint16_t *)(uintptr_t)(a + 2u * (uint32_t)i);
    return n;
}
int hmi_sc_get(uint32_t tag, uint32_t *sx, uint32_t *sy)
{
    if (!np_dyn_img(tag)) return -1;
    const volatile uint32_t *r = ((np_scale_rec_fn)(uintptr_t)HMI_NP_SCALE_REC)(tag);
    if (!r) return -1;
    *sx = r[0]; *sy = r[4];
    return 0;
}
void hmi_sc_set(uint32_t tag, uint32_t sx, uint32_t sy)
{
    union { uint32_t u; float f; } a = { sx }, b = { sy };
    NP_SCALE(tag, a.f, b.f);
}
int hmi_tint_get(uint32_t tag, uint32_t *c)
{
    uint32_t i = tag & 0xfffffu;
    if ((tag & 0x4f000000u) != 0x42000000u || i > HL_TINT_MAX) return -1;   /* dyn pictures only (as the impl's branch) */
    *c = U32(HL_TINT_PIC + i * 4);
    return 0;
}
void hmi_tint_set(uint32_t tag, uint32_t c) { ((word_fn)(uintptr_t)HL_SET_TINT)(tag, c); }
int hmi_tcol_get(uint32_t tag, uint32_t *c)
{
    uint32_t i = tag & 0xfffffu, k = tag & 0x4f000000u;
    if ((k != 0x44000000u && k != 0x45000000u) || i > HL_TCOL_MAX) return -1;   /* dyn texts (kinds 4, 5) */
    *c = U32(HL_TCOL_BASE + i * 16);
    return 0;
}
void hmi_tcol_set(uint32_t tag, uint32_t c) { ((word_fn)(uintptr_t)HL_SET_TCOL)(tag, c); }

/* ---- the two hooks' C halves (stubs.S calls them) ---- */
typedef int (*create_fn)(void *th, const void *attr, void *(*fn)(void *), void *arg);
static uint32_t g_thread[2];            /* pthread_t (4 bytes on ARM glibc; room to spare) */
static int g_booted;
void link_boot(void)                    /* main's thread, once, just before hmi's event loop */
{
    if (__atomic_exchange_n(&g_booted, 1, __ATOMIC_ACQ_REL)) return;
    ((create_fn)(uintptr_t)HL_PLT_CREATE)(g_thread, 0, link_main, 0);
}

/* ---- the phone mark and the page-113 skip (mark.c): the list owner's places from
 * the add-on's header (hmi_gen.h's MK_/SK_ part, the hand file's checks), the vtable wrap (mark.h's, one aligned store
 * of the owner's table pointer; no code bytes), and the stubs of the 3 static branches hmi.patch puts at the setter's
 * entry and the 20 s timer's two pop-up calls (mkpatch.py; the add-on's cave after hmi's code is stage 1's area here).
 * Without the MK_/SK_ part: hmi_mk() = 0, no stubs, mkpatch.py writes no mark lines. ---- */
#if defined(HMI_MK_SET) && defined(HMI_MK_POP) && defined(HMI_MK_POPFN) && defined(HMI_MK_GUARD) && defined(HMI_MK_INST) && \
    defined(HMI_MK_VTBL) && defined(HMI_MK_VTBL6) && defined(HMI_MK_RECV) && defined(HMI_MK_SERIAL) && \
    defined(HMI_MK_REC_SERIAL) && defined(HMI_MK_REC_CHOICE) && defined(HMI_MK_REC_N) && defined(HMI_MK_REC_STRIDE) && \
    defined(HMI_SK_SHOWN)
typedef void (*mk_recv_fn)(void *, unsigned, unsigned, const uint8_t *, unsigned);
typedef void (*mk_set_fn)(void *, unsigned);
static const struct hmi_mk g_mkpos = { HMI_MK_SERIAL, HMI_SK_SHOWN, HMI_MK_REC_SERIAL, HMI_MK_REC_CHOICE, HMI_MK_REC_N,
                                       HMI_MK_REC_STRIDE, (mk_recv_fn)(uintptr_t)HMI_MK_RECV, (mk_set_fn)(uintptr_t)HMI_MK_SET };
const struct hmi_mk *hmi_mk(void) { return &g_mkpos; }

/* the stubs (static branches from hmi's code): VW's registers, flags and lr as VW's code expects them.
 * setter (r0 list owner, r1 choice, lr caller), reached by "b": choice 0 and ours -> back to the caller; else the moved
 * first word (cmp r1, #1: the setter's next words use its flags; mkpatch.py and hmi_mk_hooks() check it is VW's) and
 * on at the setter's second word (ldr/bx keep the flags).
 * pop-up (r0, r1 its arguments, lr back into the timer), reached by "bl": ours -> not shown (P: the timer reloads r0
 * by a call right after, its result is not used), else on to VW's pop-up function with VW's registers and lr. */
void link_mk_set_stub(void), link_mk_pop_stub(void);
extern const uint32_t link_mk_moved[];
const uint32_t link_mk_set4 = HMI_MK_SET + 4, link_mk_popfn = HMI_MK_POPFN;
__asm__(
    "    .pushsection .text.mkstubs, \"ax\", %progbits\n    .arm\n    .align 2\n"
    "    .global link_mk_set_stub\n    .type link_mk_set_stub, %function\n"
    "link_mk_set_stub:\n"
    "    cmp r1, #0\n    bne 1f\n"
    "    push {r0, r1, r2, r3, ip, lr}\n    mov r1, lr\n    bl link_mk_refuse\n    cmp r0, #0\n"
    "    pop {r0, r1, r2, r3, ip, lr}\n    bxne lr\n"
    "1:  ldr ip, 2f\n    ldr ip, [ip]\n"
    "    .global link_mk_moved\n"
    "link_mk_moved:\n    cmp r1, #1\n    bx ip\n"
    "2:  .word link_mk_set4\n"
    "    .size link_mk_set_stub, . - link_mk_set_stub\n"
    "    .global link_mk_pop_stub\n    .type link_mk_pop_stub, %function\n"
    "link_mk_pop_stub:\n"
    "    push {r0, r1, r2, r3, ip, lr}\n    bl link_mk_pop_ok\n    cmp r0, #0\n    pop {r0, r1, r2, r3, ip, lr}\n"
    "    bxeq lr\n"
    "    ldr ip, 3f\n    ldr ip, [ip]\n    bx ip\n"
    "3:  .word link_mk_popfn\n"
    "    .size link_mk_pop_stub, . - link_mk_pop_stub\n"
    "    .popsection\n");

static uint32_t mk_br(uint32_t from, uint32_t to, uint32_t op) { return op | (((to - (from + 8)) >> 2) & 0x00ffffffu); }
int hmi_mk_hooks(void)
{
    static const uint32_t pop[2] = HMI_MK_POP, g[] = HMI_MK_GUARD;     /* g[1]: VW's word at the setter's entry (g[0]) */
    uint32_t q = (uint32_t)(uintptr_t)link_mk_pop_stub;
    if (g[0] != HMI_MK_SET || link_mk_moved[0] != g[1]) return -1;     /* the stub's moved word is not VW's */
    if (U32(HMI_MK_SET) == g[1]) return 0;      /* VW's word: this hmi.patch has no mark lines (the stubs unused) */
    return U32(HMI_MK_SET) == mk_br(HMI_MK_SET, (uint32_t)(uintptr_t)link_mk_set_stub, 0xea000000u) &&
           U32(pop[0]) == mk_br(pop[0], q, 0xeb000000u) && U32(pop[1]) == mk_br(pop[1], q, 0xeb000000u) ? 1 : -1;
}
static uint32_t g_mkvt[6];              /* our copy of the owner's function table (with the 2 words before it) */
int hmi_mk_wrap(int in)
{
    static const uint32_t v6[6] = HMI_MK_VTBL6;
    uint32_t inst = U32(HMI_MK_INST), ours = (uint32_t)(uintptr_t)&g_mkvt[2];
    if (!in) {
        if (inst && U32(inst) == ours) __atomic_store_n((volatile uint32_t *)(uintptr_t)inst, HMI_MK_VTBL, __ATOMIC_SEQ_CST);
        return 1;
    }
    if (inst && U32(inst) == ours) return 1;
    /* (the table's own words are VW's: hmiprep checked the whole changed copy's SHA-256 before hmi started) */
    if (!inst || U32(inst) != HMI_MK_VTBL) return 0;        /* not there (or not built) yet: asked again next round */
    for (int i = 0; i < 6; i++) g_mkvt[i] = v6[i];
    g_mkvt[5] = (uint32_t)(uintptr_t)link_mk_recv;
    __atomic_store_n((volatile uint32_t *)(uintptr_t)inst, ours, __ATOMIC_SEQ_CST);
    return 1;
}
#else
const struct hmi_mk *hmi_mk(void) { return 0; }
int hmi_mk_hooks(void) { return -1; }
int hmi_mk_wrap(int in) { (void)in; return -1; }
#endif
