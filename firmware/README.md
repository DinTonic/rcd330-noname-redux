# Firmware

Nothing from Volkswagen, Visteon or Apple is included in this repository, and none will be provided on request.
Use an update file for a radio you own.

Put your stock 5614 update here, unchanged:

```
firmware/
└── std_plus_pss-6_5inch_5614_VW_PQ_ROW_CarPlayCallSoundFixed.tar
```

(VW's own name for it; the name does not matter, the SHA-256 does. On a Mac, `cp -c` makes an APFS clone that takes no
extra space.)

The build accepts exactly one update file: the 5614 6.5" VW PQ ROW update whose SHA-256 is pinned in
`config/pins.env` (`FIRMWARE_SHA256`). It refuses any other file, including other 5614 variants and other software
versions, before it reads anything from it. Check yours first:

```bash
shasum -a 256 firmware/*.tar          # must print the value in config/pins.env
```

To keep the file somewhere else, run `FW=/path/to/update.tar ./build.sh` (and `FW=… scripts/quick-build.sh`).

## VW's 5624 update

The build also accepts VW's stock 5624 6.5" VW PQ ROW update (`std_plus_pss-6.5inch_5624_VW_PQ_ROW.tar`), pinned as
`FIRMWARE_SHA256_5624`. Its VW part has been flashed on a radio; this project's part on 5624 is tested in the emulator
only so far. Keep it in a folder of its own (the build takes exactly one `.tar` from `firmware/`) and point `FW` at it:

```bash
FW=$PWD/firmware/5624/std_plus_pss-6.5inch_5624_VW_PQ_ROW.tar ./build.sh
```

The package is then `out/std_plus_pss-6.5inch_5624_VW_PQ_ROW_WCPFULL.tar`. It installs over 5614 or 5624 alike: it
is the whole 5624 update. Its `opt/stdplus.ini` differs from VW's in three same-length lines:
- `AP_VER` 8.8.9.1 -> 8.8.9.2.
- `UBOOT_VER` `uboot_1.5.2` -> `uboot_1.4.1` and `UIMAGE_VER` `uImage_7.7.12` -> `uImage_5.1.10`. VW's 5624 update
  carries the same `u-boot.bin`, `kernelImage` and `config.txt` as 5614's (boot loader 1.4.1, kernel 5.1.10), and a
  radio on 5624 runs exactly those (read from `/proc/cmdline` and `uname -r` on a car). VW's updater writes both
  again whenever these names differ from the running ones; with VW's names it rewrote them, with the same bytes, at
  every flash. With the real names both are skipped.

Room: a radio has 29660 KiB free flash after the whole 5624 update (measured on a car; 31452 after 5614's). The first
flash, still with VW's boot loader and kernel names, showed only 26752: when the names differ, the updater keeps the boot loader and
kernel it writes in `/sysupdate/system` on flash (4144 KiB there against 1096 KiB with matching names). The room check keeps 20 MiB free for the updater's own backup at later updates
(24 MiB on 5614); the backup takes about 15-17.5 MiB. Our files may take up to 8 MiB on 5624 (6 MiB on 5614, which
then limits a feature both get).

## What the build takes from it

- The whole update, unchanged, as the base of the install package (`out/`): that is why a package must never be shared.
- The radio's kernel image and module symbol CRCs, so the dongle's drivers match the radio's kernel.
- The radio's libraries that the small helpers link against at run time on the radio.
- The radio's screen program, in which the native screen's hook sites are located (by `src/native/locator`); the
  change itself is made on the radio at the flash, from the radio's own copy.

Nothing from the update is committed, and nothing from it is downloaded from anywhere else. The emulator
([docs/testing.md](../docs/testing.md)) stages its radio files from the same update; they stay outside git too.

Everything in this folder except this file is ignored by git.
