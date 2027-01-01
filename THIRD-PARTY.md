# Third-party code and licences

This project as a whole is licensed under the **GNU General Public License, version 3** ([LICENSE](LICENSE);
`GPL-3.0-only`, see "Licence identifier" below). It builds on the work listed here. Each entry says what is used, where
it ends up, and under which licence.

No files from Volkswagen, Visteon or Apple are in this repository or in anything it publishes. The install package is
built by each user from their own radio update file and must not be shared.

## Code in this repository that comes from other projects

| Origin | Licence | Used in |
|---|---|---|
| **wcp** from [mofman/vw-rcd330-desay-b-version-air](https://github.com/mofman/vw-rcd330-desay-b-version-air) | GPL-3.0 | `src/wcpd` started as a port of it: `main.rs`, `bt.rs`, `session.rs`, `proto.rs`, `control.rs`, `ui.rs`, `phones.rs`, `ssp_agent.rs` (marked in their first lines), and `src/rtk-btfw`, `src/wcp-eject`. All modified for this radio. Other early files of `wcpd` (`hci.rs`, `mfi.rs`) may also carry code from it |
| [lvalen91/carplayd](https://github.com/lvalen91/carplayd) | Unlicense (public domain dedication) | `src/wcpd/src/ssp_agent.rs` came from it via wcp. At build time it is cloned at the commit in `config/pins.env` into the git-ignored `carplayd/`: `wcpd` links its iAP2 library (`carplay-iap2-core`) and compiles three of its Bluetooth modules (`bt_bringup.rs`, `rfcomm.rs`, `sdp_server.rs`). Several docs cite it as a protocol reference |
| [DinTonic/rcd330-desay-redux](https://github.com/DinTonic/rcd330-desay-redux), branch `feat/mcu-bridge`, commit `ff0938a11cf5de8147925338d05cf4f0dc9d5950` (Artem Dorosh) | GPL-3.0-or-later | `src/wcpd/src/nav/bap.rs` and `src/wcpd/src/nav/navsd.rs` started as its `bap.rs` and `navsd.rs` (turn directions on the instrument cluster). Both modified, as their first lines say. Its manoeuvre table credits livi-aa-stack and AAtoKombi; where those values first came from has not been checked |
| [MIGINC/BAP_RE](https://github.com/MIGINC/BAP_RE) (Copyright (c) 2025 Max) | MIT | a few recorded CAN frames of a Passat B7, as test data in `src/wcpd/src/nav/bap.rs`; licence text below the table |
| `carlink_linux` (Secure Simple Pairing auto-accept agent) | **not yet determined** | `src/wcpd/src/ssp_agent.rs` is described in its first lines as a port of it (via carplayd and wcp) |
| [OpenSSL](https://github.com/openssl/openssl) 3.5.10 (release tarball, SHA-256 `809c73022dfbda5dc7c6c6908cb838d59cbbace61c02f4e6b5cbf0b3c456ca03`): `chacha-armv4.pl`, `poly1305-armv4.pl`, `aes-armv4.pl`, `bsaes-armv7.pl` (CRYPTOGAMS by Andy Polyakov), `arm-xlate.pl`, `arm_arch.h`, `LICENSE.txt` | Apache-2.0 | Unchanged copies in `src/wcpd/asm/openssl/`. `src/wcpd/build.rs` turns them into ARMv7 assembly and links them into the radio's `wcpd` for the screen re-wrap (ChaCha20, Poly1305, AES-128-CTR with NEON) |
| Linux kernel (`include/linux/compiler-gcc4.h`) | GPL-2.0 | `kernel/patches/compiler-gcc9.h` is an adapted copy, so the 3.0 kernel builds with GCC 9 |
| Linux kernel (`drivers/bluetooth/btrtl.c`) | GPL-2.0 (see "Licence identifier") | `src/rtk-btfw/rtk_btfw.c` follows its firmware selection and download steps |

MIGINC/BAP_RE, MIT License, Copyright (c) 2025 Max:

> Permission is hereby granted, free of charge, to any person obtaining a copy
> of this software and associated documentation files (the "Software"), to deal
> in the Software without restriction, including without limitation the rights
> to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
> copies of the Software, and to permit persons to whom the Software is
> furnished to do so, subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in all
> copies or substantial portions of the Software.
>
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
> IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
> FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
> AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
> LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
> OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
> SOFTWARE.

`src/wcpd/src/hap.rs` (the AirPlay pair-setup and pair-verify) follows the conventions of the open implementations
that work with iPhones, [shairport-sync](https://github.com/mikebrady/shairport-sync) and the
[pair_ap](https://github.com/ejurgensen/pair_ap) library it uses (MIT; itself adapted from csrp and esp-homekit).

It was compared with pair_ap at commit `77b29bd726b34466ecbbafad000faf52d928c255` (2026-10-10): by structure
(`pair_homekit.c`, `pair-tlv.c`) and by every string literal of `hap.rs` against all of pair_ap's `.c` and `.h` files.
Result: no copied or translated code was found.
`hap.rs` is written in Rust with its own small SRP-6a server on `num-bigint`, a single-pass TLV8 reader, and MFi
pair-setup (pairing methods 1 and 4), which pair_ap's server side does not have. pair_ap is C built on csrp's SRP
verifier, with linked-list TLV helpers and pair-add, pair-remove and pair-list, which `hap.rs` does not have. What
the two share are protocol constants that any implementation must use: the RFC 5054 3072-bit SRP group (generator 5),
the HomeKit key-derivation and nonce labels (`Pair-Setup-Encrypt-Salt`, `PV-Msg02`, `Control-Salt` and so on) and the
TLV8 type numbers. No attribution notice is therefore needed for pair_ap. Had code been taken from it, its MIT licence
would allow that in this GPL-3.0 project, provided its copyright and permission notice were kept.

`src/wcpd/src/translate/video/` (CarPlay video while parked) is our own code. The message formats, stream identifiers and
the proxy's use of TLS were learned from `video_probe.c` and `vp_player.c` of
[mofman/vw-rcd330-desay-b-version-air](https://github.com/mofman/vw-rcd330-desay-b-version-air) (Copyright Andrew
Moffett, GPL-3.0). No code was copied.

## Patches against other projects (in this repository)

| Patches | Target | Licence |
|---|---|---|
| `kernel/patches/0*.patch` | Linux 3.0.35 ([boundarydevices/linux-imx6](https://github.com/boundarydevices/linux-imx6), `imx_3.0.35_4.1.0`, commit in `config/pins.env`) | GPL-2.0, as the kernel |
| `kernel/patches/1*.patch` | Realtek RTL8821CU driver ([axiomware/RTL8821CU_driver_v5.8.1](https://github.com/axiomware/RTL8821CU_driver_v5.8.1), commit in `config/pins.env`) | GPL-2.0, as the driver (the repository has no licence file; GPL-2.0 per its source headers) |
| `config/hostapd-country-wait.patch` | hostapd 2.10 | BSD-3-Clause, as hostapd |
| `src/wcpd/codec/ffmpeg-tx-no-double.patch` | FFmpeg 9.0.3 (`libavutil/tx.c`: the double-precision transforms taken out; neither AAC decoder uses them) | LGPL-2.1-or-later, as FFmpeg |
| `config/hostapd.config`, `config/busybox.config`, `config/busybox-full-emulator.config` | build configurations for hostapd and BusyBox | configuration files for those projects |

## Built from source and shipped in the install package (not in this repository)

Downloaded by `scripts/fetch-deps.sh` and `scripts/build-all.sh` (git commits in `config/pins.env`, release tarballs by
SHA-256 in `scripts/fetch-deps.sh`, or Ubuntu 24.04's source packages where noted) and built inside the build container. Anyone who distributes a built package must also
offer the corresponding sources, as these licences require (see the note at the end).

| Project | Licence | Where it goes |
|---|---|---|
| Linux 3.0.35 modules (`cfg80211`, Bluetooth, RFCOMM, `btusb`) | GPL-2.0 | `/opt/wcp/*.ko` |
| RTL8821CU driver (axiomware/RTL8821CU_driver_v5.8.1, with the patches above) | GPL-2.0 (per its source headers) | `/opt/wcp/fast/8821cu.ko` |
| BusyBox 1.36.1 (Ubuntu 24.04 source package) | GPL-2.0 | `/opt/wcp/busybox` (also the access point's `udhcpd`) |
| hostapd 2.10 (Ubuntu 24.04 `wpa` source package) with libnl 3.7.0 (Ubuntu `libnl3`) | BSD-3-Clause (hostapd); LGPL-2.1 (libnl, linked statically) | `/opt/wcp/hostapd` |
| musl 1.2.4 (Ubuntu 24.04 source package) | MIT | linked statically into the programs above and `wcpd` |
| Rust crates (RustCrypto `ed25519-dalek`, `x25519-dalek`, `chacha20poly1305`, `hkdf`, `sha1`, `sha2`, `aes`, `ctr`; `num-bigint`; `libc`; versions and checksums in `src/wcpd/Cargo.lock`) | MIT or Apache-2.0 (and BSD-3-Clause for the dalek crates) | linked statically into `wcpd` |
| FFmpeg 9.0.3, only the AAC decoder `aac` (libavcodec + libavutil) | LGPL-2.1-or-later (built without `--enable-gpl` / `--enable-nonfree`) | linked statically into `wcpd`; see "Audio decoders" |
| libopus 1.6.1 (fixed point) | BSD-3-Clause | linked statically into `wcpd`; see "Audio decoders" |
| Realtek Bluetooth firmware `rtl8821c_fw.bin`, `rtl8821c_config.bin` (Ubuntu's `linux-firmware-realtek`) | Realtek's firmware licence in linux-firmware (redistributable, not GPL) | `/opt/wcp/` |

The Ubuntu source packages are taken as Ubuntu 24.04 ships them and are not pinned by hash.

## Audio decoders: exact sources and build settings

`wcpd` statically links FFmpeg's AAC decoder (`aac`, float) and libopus, through the small C file
`src/wcpd/codec/wcp_codec.c` (this project, GPL-3.0). No fdk-aac and no other GPL-incompatible code is in it.

| Library | Exact source (unmodified release tarball) | SHA-256 |
|---|---|---|
| FFmpeg 9.0.3 | https://ffmpeg.org/releases/ffmpeg-9.0.3.tar.xz (release signature checked once with FFmpeg's release key FCF986EA15E6E293A5644F10B4322F04D67658D8) | `ca9648b3add91f598ae8fecdddc18d8e58adc210efff22fd14a3ed39664aa7da` |
| libopus 1.6.1 | https://downloads.xiph.org/releases/opus/opus-1.6.1.tar.gz | `6ffcb593207be92584df15b32466ed64bbec99109f007c82205f0194572411a1` |

`scripts/fetch-deps.sh codecs` downloads and checks both. libopus is unchanged; FFmpeg has the one patch above. Build
settings (radio build with the musl cross compiler):

- libopus: `-march=armv7-a -marm -O2 -ffunction-sections -fdata-sections`.
- FFmpeg and `wcp_codec.c`: `-march=armv7-a -mtune=cortex-a9 -marm -mfpu=neon -mfloat-abi=softfp -ffunction-sections
  -fdata-sections`, `--optflags=-O2`, ARM assembly on.

```
opus:   ./configure --host=arm-linux-gnueabi --enable-fixed-point --disable-shared --enable-static \
            --disable-extra-programs --disable-doc --disable-intrinsics
ffmpeg: ./configure --enable-cross-compile --arch=arm --target-os=linux --cross-prefix=arm-linux-gnueabi- --optflags=-O2 \
            --disable-everything --enable-decoder=aac --disable-programs --disable-doc --disable-avdevice \
            --disable-avformat --disable-avfilter --disable-swscale --disable-swresample --disable-network \
            --disable-autodetect --disable-iconv --disable-pthreads --disable-debug --enable-static --disable-shared
```

Licences in short:

- FFmpeg as configured here is LGPL-2.1-or-later. LGPL-2.1 code may be used in a GPL-3.0 program. The LGPL's relinking
  condition for a static library is met by the complete source of `wcpd` (this repository) plus the build scripts:
  anyone can rebuild `wcpd` against a changed FFmpeg.
- libopus is BSD-3-Clause: its copyright notice, conditions and disclaimer must go with any binary distribution.

## Build tools (not shipped)

| Project | Licence | Use |
|---|---|---|
| Ubuntu 24.04 packages in `docker/*.Dockerfile` (GCC 9 ARM cross compiler, Rust 1.91, Python, autotools) | various (GPL, MIT/Apache-2.0, PSF, ...) | the build container |

## Emulator and tests (not shipped)

| Project | Licence | Use |
|---|---|---|
| [dmaniaa/rcd330-fw](https://github.com/dmaniaa/rcd330-fw) | MIT | the emulator that boots the radio's own software; fetched by `emulator/docker-build.sh` at a pinned commit |
| [dmaniaa/qemu-rcd330](https://github.com/dmaniaa/qemu-rcd330) (QEMU) | GPL-2.0 (QEMU as a whole) | the emulator's machine model; fetched by `emulator/docker-build.sh` at a pinned commit |
| The configure edit made by `emulator/build.sh` | GPL-2.0, as QEMU | makes QEMU's test-only Python check optional on macOS |
| Homebrew packages (meson, ninja, pkgconf, glib, pixman, libusb, dtc) | various | building the emulator on a Mac |
| BusyBox 1.20.2 | GPL-2.0 | the rehearsal runs the start scripts under the radio's own shell version; built by `scripts/build-bb120.sh` from the release pinned in `config/pins.env` |
| Python packages; the distribution's `ffmpeg` (the clips in `tests/sim/audio/` are synthetic tones made with it) | various | tests |


## If you distribute a built package

The install package contains VW's whole update and must not be shared at all. If any part of this project's output is
distributed on its own, the sources above must be offered with it (GPL-2.0 for the kernel modules, the driver and
BusyBox; LGPL-2.1 for FFmpeg and libnl), and the licence texts of the BSD/MIT parts (libopus, musl, hostapd) included.

## Licence identifier

mofman's project states GPL-3.0, but no copy available to this project says whether "or any later version" applies.
This project therefore uses the narrower `GPL-3.0-only` (for example in `src/wcpd/Cargo.toml`). If mofman's project
allows later versions, this can be widened.

The GPL-2.0-only kernel code is used only in the kernel modules and kernel patches, which are separate works licensed
under GPL-2.0 like the kernel. `src/rtk-btfw` is a userspace program that follows the steps of the kernel's `btrtl.c`
and is credited to that file. It is linked with `hmiprep`, `wcp-racecalm` and `wcp-eject` into one executable
(`src/wcp-multi`). Whether any text was copied from `btrtl.c` (GPL-2.0) has not been checked against the kernel sources;
that should be reviewed before relying on the GPL-3.0 terms for this file and the combined executable.
