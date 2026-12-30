# Firmware

Nothing from Volkswagen, Visteon or Apple is included in this repository, and none will be provided on request.
Use an update file for a radio you own.

Put VW's stock 5624 update here, unchanged:

```
firmware/
└── std_plus_pss-6.5inch_5624_VW_PQ_ROW.tar
```

(VW's own name for it, `FIRMWARE_FILE` in `config/pins.env`; the build finds it here or in one subfolder. On a Mac,
`cp -c` makes an APFS clone that takes no extra space.)

The build accepts exactly one update file: the 5624 6.5" VW PQ ROW update whose SHA-256 is pinned in
`config/pins.env` (`FIRMWARE_SHA256`). It refuses any other file, including other 5624 variants and other software
versions, before it reads anything from it. Check yours first:

```bash
shasum -a 256 firmware/*5624*.tar     # must print the value in config/pins.env
```

To keep the file somewhere else, run `FW=/path/to/update.tar ./build.sh` (and `FW=… scripts/quick-build.sh`).

5614 is no longer a build base. A radio on 5614 installs the 5624 package directly: it is VW's whole 5624 update.

## The package on 5624

The package is `out/std_plus_pss-6.5inch_5624_VW_PQ_ROW_WCPFULL.tar`. Its VW part has been flashed on a radio; this
project's part on 5624 is tested in the emulator. Its `opt/stdplus.ini` differs from VW's in three same-length lines:
- `AP_VER` 8.8.9.1 -> 8.8.9.2.
- `UBOOT_VER` `uboot_1.5.2` -> `uboot_1.4.1` and `UIMAGE_VER` `uImage_7.7.12` -> `uImage_5.1.10`. VW's 5624 update
  carries boot loader 1.4.1 and kernel 5.1.10, and a radio on 5624 runs exactly those (read from `/proc/cmdline` and
  `uname -r` on a car). VW's updater writes both again whenever these names differ from the running ones; with VW's
  names it rewrote them, with the same bytes, at every flash. With the real names both are skipped.

Room: a radio has 29660 KiB free flash after the whole 5624 update (measured on a car). The first flash, still with
VW's boot loader and kernel names, showed only 26752: when the names differ, the updater keeps the boot loader and
kernel it writes in `/sysupdate/system` on flash (4144 KiB there against 1096 KiB with matching names). The room check
keeps 20 MiB free for the updater's own backup at later updates; the backup takes about 15-17.5 MiB. Our files may
take up to 8 MiB.

## What the build takes from it

- The whole update, unchanged, as the base of the install package (`out/`): that is why a package must never be shared.
- The radio's kernel image and module symbol CRCs, so the dongle's drivers match the radio's kernel.
- The radio's libraries that the small helpers link against at run time on the radio.
- The radio's screen program, in which the native screen's hook sites are located (by `src/native/locator`); the
  change itself is made on the radio at the flash, from the radio's own copy.

Nothing from the update is committed, and nothing from it is downloaded from anywhere else. The emulator
([docs/testing.md](../docs/testing.md)) stages its radio files from the same update; they stay outside git too.

Everything in this folder except this file is ignored by git.
