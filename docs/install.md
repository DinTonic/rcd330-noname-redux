# Installing

The install package is the **complete VW 5624 update** with this project's files added. Flashing it is a full
reinstall of the radio's software. Read this page to the end first.

## Before you flash

1. **Check the radio.** Settings > System information (or hold **Setup** for 5-6 seconds): part number
   `6RD035187B`, a **Noname** radio (the Desay version has the same part number but uses `.bin` updates; it is not
   for this project), software **5614** or **5624**. A radio on 5614 installs the package directly: it is VW's whole
   5624 update, so the radio ends up on 5624. Earlier builds of this project (built on 5614) ran in a car; the 5624
   package is tested in the emulator.
   - **Older software:** the package should update the radio to 5624 like VW's own 5624 update would, including the
     chip parts (car-interface chip, bootloader, kernel, Bluetooth). Not tried.
   - **Newer software:** the radio's updater has no downgrade protection, so the package would take the radio back
     to 5624, chip parts included. Not tried.
2. **Check the dongle** on a computer ([dongles.md](dongles.md)).
3. **Build** the package ([building.md](building.md)). The build refuses any update file other than the one pinned in
   `config/pins.env`.
4. **Optionally test** it in the emulator ([testing.md](testing.md)).
5. **Note your paired phones.** The update wipes paired phones and the phonebook, like any full reinstall. Your coding
   is carried over the same way a stock install carries it.

## The stick

| Stick or card | Contents |
|---|---|
| Update stick (FAT32) | Only `std_plus_pss-6.5inch_5624_VW_PQ_ROW_WCPFULL.tar` from `out/`, nothing else ending in `.tar`. Check it: `shasum -a 256 /Volumes/<stick>/*.tar` must match `out/SHA256SUMS` |
| Recovery stick (FAT32) | Your plain VW 5624 update, alone. The updater only looks for files named `std_plus_pss-6.5inch*.tar` (with a dot in `6.5inch`): rename your copy if it is named differently |
| SD card (optional, FAT32, unlocked) | Nothing needed. Any card left in the radio receives the logs |

The radio's updater takes any file named `std_plus_pss-6.5inch*.tar` on the stick, so put **exactly one** on it.

## Flash

1. Engine running, or a battery charger on. **No SD card** in the radio. Unplug the dongle.
2. Stick in. Hold **Setup** for 5-6 seconds, then **Update software**, pick the file, confirm.
3. Touch nothing and do not switch off until the radio has restarted by itself, maybe more than once.
4. Stick out.

What the install does: every one of VW's files goes on first, byte for byte, with VW's own scripts. Only if they
succeed does this project's step run: it checks that the radio has room for our files plus 20 MiB to spare, copies
them to `/opt/wcp` and checks each against its checksum, adds two background lines to the radio's start script, and,
in a build with the native screen, changes the radio's screen program (the original is kept twice, and put back by
itself after a bad start). If anything is missing, damaged or short of room, our part is not installed and the radio is a plain
5624. The stick receives `wcp-install.txt`: what the install found and did. It names your radio: keep it private.

Coming from an older VW version: if the radio ran another boot loader or kernel, the first flash writes them, and the
updater keeps their copies (about 3 MiB) on flash until the next flash. If that leaves too little room,
`wcp-install.txt` says so: flash the same package again, and that second flash installs our part.

The version number in the package is one step different from VW's, because the radio refuses an update with the same
version as the installed one. After the install the radio has yet another version, so both this package (again) and
your plain VW update are accepted later.

## After the flash

1. System information shows software **5624** and, under it, a build row (for example `1.0.0`) with its date. A radio
   without our part also shows plain 5624 but no build row: then bring `wcp-install.txt` from the stick.
2. **Without the dongle**, check the radio, its own Bluetooth and cable CarPlay.
3. **Plug in the dongle**, then pair the iPhone ([carplay.md](carplay.md)). Wireless CarPlay is on from the first start;
   no card or restart is needed.
4. **If anything misbehaves:** unplug the dongle. Then Wireless > Turn off, or a card with `wcp-off`. If the screen
   misbehaves: a card with `wcp-nativeui-off`, then restart with the two knobs
   ([switches-and-logs.md](switches-and-logs.md)).

**Restarting the radio:** hold the two knobs until it restarts, or switch it fully off and on. This project never
restarts the radio by itself.

## What a flash keeps

A flash of this package keeps, on the radio's settings flash (`/pss2/wcp`, `/pss2/wcpui`): the remembered phones, the
access point's password, Wireless on or off (`wcp-off` survives a flash), the values set on the settings page, the
car name, and the native screen's undo data.

Coming from a test build before 1.0.0, wireless may be on again after the flash even if you had switched it off
long ago; a card with `wcp-off` turns it off again.

- The settings page is turned on again by every flash.
- The native screen stays off after `wcp-nativeui-off`, a bad native start or a used rescue card, when the flashed
  build carries the same native screen; a build with a different native screen tries it again. `wcp-install.txt` says
  which.
- The stored settings files are cleared: the card in the slot is read again at the next start.

## Going back to stock

Flash your plain VW 5624 update from the recovery stick, the same way. VW's own start script and screen program come
back. `/opt/wcp`, `/opt/wcpui` and `/pss2/wcp` stay on the radio, unused: nothing starts them. This has been done in
the emulator, not yet on a real radio.

## If the radio does not reach its screen

The updater needs the radio's menu. If the screen stays black or frozen after a flash, restart with the two knobs twice:
after two starts in which the native screen never appeared, the next one shows the radio's own screen. See
[recovery.md](recovery.md#the-screen-stays-black-after-the-flash) (two knob restarts, or the dongle out and a card
with `wcp-nativeui-off` or `wcp-rescue`). Beyond that, only the serial console inside the radio is left, and it has
not been tried on this radio. The kernel, bootloader, car-interface chip and Bluetooth firmware are not changed by
this project.
