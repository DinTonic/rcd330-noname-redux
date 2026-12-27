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

## What the build takes from it

- The whole update, unchanged, as the base of the install package (`out/`): that is why a package must never be shared.
- The radio's kernel image and module symbol CRCs, so the dongle's drivers match the radio's kernel.
- The radio's libraries that the small helpers link against at run time on the radio.
- The radio's screen program, in which the native screen's hook sites are located (by `src/native/locator`); the
  change itself is made on the radio at the flash, from the radio's own copy.

Nothing from the update is committed, and nothing from it is downloaded from anywhere else. The emulator
([docs/testing.md](../docs/testing.md)) stages its radio files from the same update; they stay outside git too.

Everything in this folder except this file is ignored by git.
