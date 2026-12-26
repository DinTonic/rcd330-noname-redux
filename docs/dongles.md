# Dongles

The radio needs **one USB dongle with both Wi-Fi and Bluetooth**: the iPhone sets up CarPlay over Bluetooth, then
streams over 5 GHz Wi-Fi. The radio's own Bluetooth module cannot do the set-up part (its Bluetooth program never
offers the link the iPhone needs), and the radio has no Wi-Fi.

## Supported: Realtek RTL8821CU

Wi-Fi 5 (802.11ac, 5 GHz) plus Bluetooth. This is the only chip the build supports: its driver is built for the
radio's Linux 3.0 kernel with this project's patches (`kernel/`).

| Dongle | State |
|---|---|
| ALFA Network RTL8821CU dongle, showing as `0bda:c820` | Used in the car (exact ALFA model not recorded) |
| Other RTL8821CU dongles (other `0bda:c8xx` / `0bda:b8xx` IDs) | Should work; untested |

Many "AC600 / 600 Mbps Wi-Fi + Bluetooth" dongles use this chip, but listings are often wrong. Check that the chipset
says **RTL8821CU**, not 8811CU, 8811AU or 8812BU.

**Not suitable:** Wi-Fi-only chips (RTL8811AU/CU, RTL8812AU/BU), Wi-Fi 6 chips that need a newer kernel, and two
dongles at once. The radio has one USB port: the dongle takes it, so a cable iPhone needs the dongle out.

## Checking a dongle

Plug it into a Mac and run `system_profiler SPUSBHostDataType` (or System Information > USB), or `lsusb` on Linux:

1. If it shows as a CD (`0bda:1a2b`, a small "WiFi Cdrom" disk), it has a virtual CD with Windows drivers. The radio
   ejects it at every start ([below](#the-virtual-cd)). To look further, eject the disk and check again.
2. Note the Wi-Fi ID (for example `0bda:c820`).
3. Bluetooth should be part of the same device.

The desk test ([testing.md](testing.md#desk-test)) goes further: it runs this project's drivers and Bluetooth with your
dongle on the emulated radio.

## The virtual CD

"Driver-free" dongles first appear as a small CD (`0bda:1a2b`) and become Wi-Fi and Bluetooth only after it is
ejected. The radio looks for that CD at each start and every few seconds afterwards, and ejects it (up to three
tries). A dongle that can start straight as Wi-Fi saves a step that can fail; tools exist to change the dongle's
default permanently (for example [rtl-nocd](https://github.com/mofman/rtl-nocd)), but that has not been tried with this
project.

## What the radio does with the dongle

- It hides the dongle from the radio's own phone manager, which would otherwise take it for an Android phone.
- It loads the drivers and the Bluetooth firmware when the dongle is on USB, starts the access point and the
  translator, and stops them cleanly when the dongle is pulled out. A dongle plugged in later, or again, is picked up.
- The dongle's power saving and USB autosuspend are off while it runs.
