/* BUILD-MACHINE TEST ONLY (run_cm_test.sh): stands in for the radio's libvmf_client.so; prints what reaches it. */
#include <stdio.h>
int nw_vmf_send_basic(char h, const void *pkt)
{
    const unsigned char *k = pkt;
    unsigned len = k[0x18] | (unsigned)k[0x19] << 8;
    printf("sent %d:%d len %u text \"%.*s\"\n", k[0x14], k[0x15], len, (int)len, (const char *)k + 0x1a);
    return h;
}
