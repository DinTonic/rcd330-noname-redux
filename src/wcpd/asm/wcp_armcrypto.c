/* Glue for OpenSSL's ARMv7 assembly in asm/openssl (Rust side: src/translate/fastcrypto.rs). No headers:
 * built with the cross compiler only, for the radio (armv7). */

/* OpenSSL's CPU capability word, read by chacha-armv4 and poly1305-armv4 to pick their NEON code
 * (ARMV7_NEON = bit 0, arm_arch.h). Set once from the kernel's HWCAP (fastcrypto.rs). */
unsigned int OPENSSL_armcap_P __attribute__((visibility("hidden"))) = 0;

void wcp_armcap_set(unsigned int v) { OPENSSL_armcap_P = v; }

/* bsaes-armv7's CBC routine (never used by wcpd) calls this for short inputs; it is only here to link. */
void AES_cbc_encrypt(void) { __builtin_trap(); }
