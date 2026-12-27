# Recovery

Most problems are solved without opening the radio. In order:

1. **Unplug the dongle.** The radio then behaves as stock (cable CarPlay included).
2. **Wireless off:** Wireless > Turn off, or a card with `wcp-off` ([switches-and-logs.md](switches-and-logs.md)).
3. **The radio's own screen:** a card with `wcp-nativeui-off`, then restart with the two knobs.
4. **Back to stock:** flash your plain VW 5614 update ([install.md](install.md#going-back-to-stock)).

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
- **Starts that end early** (you restart with the knobs before the 60-second verdict) count **only if the native
  screen never appeared** in them. **Two such starts in a row** bring the radio's own screen back, the same way. A
  knob restart after the screen came up never counts.
- Flashing the same build again keeps it off; a build with a different native screen tries again.
  `wcp-install.txt` says which.
- A plain VW flash rewrites the file anyway.

This has run in the emulator (crash, restore, two starts that never drew, damaged undo copy, interrupted flash), not
in the car.

## The screen stays black after the flash

1. **Restart with the two knobs, twice**, letting each start run until the screen should be up (a minute or so).
   After two starts in a row in which the native screen never appeared, the next start runs the radio's own screen
   (for that start: flash from its menu, or use the card below). A crash or a stopped screen program turns the native
   screen off by itself within about a minute.
2. **Black again on the start after that:** the same again. After three such rounds the native screen is turned off
   for good (until a build with another native screen).
3. **Or, with a card:** pull the **dongle out** (with the dongle in, the radio looks at the card only every 20-30
   seconds, later in the start). Put in an SD card with an empty file **`wcp-nativeui-off`**, restart with the knobs,
   wait a minute, restart with the knobs again.

## The radio's updater without its screen: `wcp-rescue`

If the radio still shows no screen, the updater (which needs the screen program) cannot be reached the usual way.

1. Put the update you want (this project's package, or your plain VW 5614 update) alone on a FAT32 USB stick, in the
   radio, **with its file name unchanged**.
2. Dongle out. Put an SD card with an empty file `wcp-rescue` in the radio.
3. Restart with the two knobs and wait a minute: this project's start script arms the updater while the screen is
   still black. Restart with the knobs again. That start runs the radio's updater from the USB stick by itself,
   without the screen program, and installs the update with the radio's own screen program; the native screen stays
   off after it. The card's file becomes `wcp-rescue.used`, and `wcp-rescue.txt` on the card says what happened
   ("rescue armed" when it worked). It acts once.

This needs this project's files to be installed and its start lines to run. It has run in the emulator, never in the
car.

## When nothing reaches the menu

If the radio does not start far enough for the card watcher, neither the rescue card nor any update can run. Then
only the serial (UART) console inside the radio is left. **Nothing about the console has been tried on this radio**,
and no tested connection or procedure is documented here. A failed write of the car-interface chip may not be
fixable even that way, which is why the flash must have stable power.

<!-- TODO(publish): add a Noname UART pinout and boot procedure only once it has been tried on this radio. -->

This project changes none of the radio's kernel, bootloader, car-interface chip or Bluetooth firmware: on a radio that
is already on 5614 the updater skips those parts.
