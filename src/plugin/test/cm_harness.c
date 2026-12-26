/* BUILD-MACHINE TEST ONLY (run_cm_test.sh): plays connect_mgr's name/serial answers into wcpcm.so's
 * nw_vmf_send_basic. Usage: cm_harness <group> <id> <text> <len> */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
int nw_vmf_send_basic(char h, const void *pkt);
int main(int argc, char **argv)
{
    unsigned char b[0x2a0];
    if (argc < 5)
        return 2;
    memset(b, 0, sizeof b);
    b[0] = 2;
    b[0x14] = (unsigned char)atoi(argv[1]);
    b[0x15] = (unsigned char)atoi(argv[2]);
    unsigned len = (unsigned)atoi(argv[4]);
    b[0x18] = len & 0xff;
    b[0x19] = len >> 8;
    memcpy(b + 0x1a, argv[3], strlen(argv[3]) < len ? strlen(argv[3]) : len);
    fflush(stdout);
    return nw_vmf_send_basic(7, b) == 7 ? 0 : 1;
}
