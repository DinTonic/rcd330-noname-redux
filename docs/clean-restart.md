# Restarting the radio

**This project never restarts the radio by itself.** Restart it with the two knobs (hold them until it restarts), or
by switching it fully off and on.

## Why not a software restart

The radio has two processors: the i.MX6, which runs Linux and everything this project adds, and a second chip (the
"car-interface chip", often called the VIP) that runs power, the audio amplifier, the tuner and the car's bus. A plain
Linux `reboot` restarts only the i.MX6; the second chip is not told. In the car that broke the sound afterwards:
first cuts and crackle, then total silence, even on FM, until a proper restart. A knob restart goes through the second
chip and was always clean.

## A clean restart message exists, but is not used

The radio's own screen software can ask the second chip for the same restart the knobs trigger: a message on the
radio's internal bus (VMF group 143, message 39, payload `[26, 2]`, "remote power key, long press"). In the emulator,
with the radio's own firmware for the second chip, sending it ran the same routines in the same order as holding the
emulated power knob, and wrote the same "manual reset" counter.

Do **not** send these instead:

| Message | What it does |
|---|---|
| 143:39 `[26, 0]` or `[26, 1]` | Power key short press: the radio goes off or on, no restart |
| 143:25 `[1]` | The updater's message: puts the second chip into its update loader |
| a plain `reboot` | Linux only: broke the sound in the car |

It is not used because the emulator cannot show the last step (it does not model the chip resetting itself, nor its
wire to the i.MX6), so whether the whole radio comes back, and with good sound, is inferred, not seen. Every restart
also writes the second chip's settings memory once. Until it has been tried in a car, the rule stays: the two knobs.

## What this means elsewhere

- After a flash the radio's own updater restarts the radio (through the second chip); nothing of this project is
  involved.
- Switches that act "from the next start" wait for you to restart with the knobs.
- Nothing turns wireless off by itself, and nothing restarts the radio after a failure; a failure is logged and the
  radio keeps running.
