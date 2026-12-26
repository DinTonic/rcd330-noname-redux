# The host tests' stand-in hmi: 4096 bytes, a 32-bit little-endian ELF header with three program headers
# (PT_LOAD 0..0x1000 at 0x8000, the spare PT_NOTE, PT_GNU_STACK) and 'h' bytes after them. Written to argv[1].
import struct, sys
b = bytearray(b'h' * 4096)
b[0:16] = b'\x7fELF\x01\x01\x01' + bytes(9)
struct.pack_into('<HHIIIIIHHHHHH', b, 16, 2, 40, 1, 0x8100, 0x34, 0, 0x5000000, 0x34, 32, 3, 40, 0, 0)
ph = [(1, 0, 0x8000, 0x8000, 0x1000, 0x1000, 5, 0x1000), (4, 0x148, 0x8148, 0x8148, 0x20, 0x20, 4, 4),
      (0x6474e551, 0, 0, 0, 0, 0, 6, 4)]
for i, h in enumerate(ph):
    struct.pack_into('<IIIIIIII', b, 0x34 + 32 * i, *h)
open(sys.argv[1], 'wb').write(bytes(b))
