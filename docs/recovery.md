# Recovery

Most problems are solved without opening the radio. In order:

1. **Unplug the dongle.** The radio then behaves as stock (cable CarPlay included).
2. **Wireless off:** Wireless > Turn off, or a card with `wcp-off` ([switches-and-logs.md](switches-and-logs.md)).
3. **The radio's own screen:** a card with `wcp-nativeui-off`, then restart with the two knobs.
4. **Back to stock:** flash your plain VW 5624 update ([install.md](install.md#going-back-to-stock)).

Restart the radio only with the two knobs (or by switching it fully off and on). A software restart bypasses the chip
that runs the amplifier and leaves the radio's sound broken until a proper restart; this project never restarts the
radio by itself.

## The native screen goes wrong

The native screen is a change to the radio's screen program, made at the flash. The original is kept twice on the
radio, and every start with the native screen is judged:

- **Bad at once:** the screen program crashes or is missing 30 seconds after the start, draws nothing or stops within
  its first 60 seconds, its buttons stop working after a good start, or the changed file on flash is not the one that
  was written. The native screen is turned off at once; the next start runs the radio's own screen program, rebuilt
  in memory, and writes the radio's own file back onto the flash.
- **Starts that end early** (before the 60-second verdict) change nothing, whether the screen appeared or not: the
  radio also wakes with its screen off (when the car is unlocked, for example), and such starts look the same. A
  screen that stays black is handled with a card (below).
- Flashing the same build again keeps it off; a build with a different native screen tries again.
  `wcp-install.txt` says which.
- A plain VW flash rewrites the file anyway.

This has run in the emulator (crash, restore, damaged undo copy, interrupted flash), not in the car.

## The screen stays black after the flash

1. **Wait a minute.** A crash or a stopped screen program turns the native screen off by itself within about a
   minute; the next start (restart with the two knobs) runs the radio's own screen.
2. **Still black: use a card.** Pull the **dongle out** (with the dongle in, the radio looks at the card only every 20-30
   seconds, later in the start). Put in an SD card with an empty file **`wcp-nativeui-off`**, restart with the knobs,
   wait a minute, restart with the knobs again.

## The radio's updater without its screen: `wcp-rescue`

If the radio still shows no screen, the updater (which needs the screen program) cannot be reached the usual way.

1. Put the update you want (this project's package, or your plain VW 5624 update) alone on a FAT32 USB stick, in the
   radio, **with its file name unchanged**.
2. Dongle out. Put an SD card with an empty file `wcp-rescue` in the radio.
3. Wait up to two minutes: this project's start script arms the updater while the screen is still black, and the radio
   restarts by itself (if the stick goes in later, then). If nothing happens, restart with the two knobs. That start
   runs the radio's updater from the USB stick by itself, without the screen program, and installs the update with the
   radio's own screen program; the native screen stays off after it. The card's file becomes `wcp-rescue.used`, and
   `wcp-rescue.txt` on the card says what happened ("rescue armed" when it worked). It acts once. A card the radio
   cannot write keeps its file and works once too; before using it again, start once with a card without the file.
4. **Take the card out** when the update is done.

This needs this project's files to be installed and its start lines to run. It has run in the emulator, never in the
car.

## When nothing reaches the menu

If the radio does not start far enough for the card watcher, neither the rescue card nor any update can run. Then
only the serial (UART) console inside the radio is left. **Nothing about the console has been tried on this radio**,
and no tested connection or procedure is documented here. A failed write of the car-interface chip may not be
fixable even that way, which is why the flash must have stable power.

<!-- TODO(publish): add a Noname UART pinout and boot procedure only once it has been tried on this radio. -->

This project changes none of the radio's kernel, bootloader, car-interface chip or Bluetooth firmware: on a radio that
is already on 5624 the updater skips those parts.

The Bluetooth loop fix (`wcp-btloop`) changes one instruction of the radio's own Bluetooth program in memory only,
never on flash: every start begins with VW's original. If the radio's own Bluetooth seems wrong, a card with
`wcp-btloopfix-off` (watch only) or `wcp-nobtloop` (not run) and a knob restart give the stock behaviour back.
