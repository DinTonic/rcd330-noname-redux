/* BUILD-MACHINE TEST ONLY. Two stand-ins, built from this one file (run_host_test.sh):
 *   -DPLAT: libCarPlayPlatform.so, defines CarPlayScreenProcessData and records its arguments;
 *   -DAPS:  libAirPlaySupport.so, calls it through its PLT (lazy binding, no RELRO, like the radio's 5614 file;
 *           a second build with RELRO + BIND_NOW must make the wrapper refuse). */
#include <stddef.h>
#include <stdint.h>
#ifdef PLAT
void *g_scr;
const void *g_buf;
size_t g_len;
uint64_t g_lead;
int g_calls, g_ret = 7;
int CarPlayScreenProcessData(void *scr, const void *buf, size_t len, uint64_t lead)
{
    g_scr = scr; g_buf = buf; g_len = len; g_lead = lead; g_calls++;
    return g_ret;
}
#endif
#ifdef APS
int CarPlayScreenProcessData(void *scr, const void *buf, size_t len, uint64_t lead);
int aps_frame(void *scr, const void *buf, size_t len, uint64_t lead) { return CarPlayScreenProcessData(scr, buf, len, lead); }
#endif
