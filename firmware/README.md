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

## VW's 5624 update (emulator-tested only)

The build also accepts VW's stock 5624 6.5" VW PQ ROW update (`std_plus_pss-6.5inch_5624_VW_PQ_ROW.tar`), pinned as
`FIRMWARE_SHA256_5624`. It has been built and tested in the emulator only, never on a radio. Keep it in a folder of its
own (the build takes exactly one `.tar` from `firmware/`) and point `FW` at it:

```bash
FW=$PWD/firmware/5624/std_plus_pss-6.5inch_5624_VW_PQ_ROW.tar ./build.sh
```

The package is then `out/std_plus_pss-6.5inch_5624_VW_PQ_ROW_WCPFULL.tar`, for radios already on 5624 (its
`opt/stdplus.ini` changes only `AP_VER`, 8.8.9.1 -> 8.8.9.2). Boot loader and kernel: VW's 5624 update carries the
same `u-boot.bin`, `kernelImage` and `config.txt` as 5614's. VW's updater writes them again whenever the running
versions (`uboot_version=` in `/proc/cmdline`, and `uname -r`) differ from the names in the update's `stdplus.ini`.
5624's names (`uboot_1.5.2`, `uImage_7.7.12`) don't match the files it carries (1.4.1, 5.1.10), so on a radio running
those, VW's own 5624 update rewrites both, with the same bytes, at every flash; this package does the same, no more.
`wcp-install.txt` on the stick shows the running versions (`/proc/cmdline`, `/proc/version`).

## What the build takes from it

- The whole update, unchanged, as the base of the install package (`out/`): that is why a package must never be shared.
- The radio's kernel image and module symbol CRCs, so the dongle's drivers match the radio's kernel.
- The radio's libraries that the small helpers link against at run time on the radio.
- The radio's screen program, in which the native screen's hook sites are located (by `src/native/locator`); the
  change itself is made on the radio at the flash, from the radio's own copy.

Nothing from the update is committed, and nothing from it is downloaded from anywhere else. The emulator
([docs/testing.md](../docs/testing.md)) stages its radio files from the same update; they stay outside git too.

Everything in this folder except this file is ignored by git.
