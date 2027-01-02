# Card switches, settings files and logs

Nothing needs a card to turn on: after the flash, wireless CarPlay (at every start, with the dongle in), the native
App-Connect screen and the settings page are on. Cards are for turning things off, for tuning, and for logs.

The radio looks at an SD card at each start and whenever a card goes in. Nothing on a card is ever run. Use a FAT32
card with the lock switch up (unlocked): a locked card is seen, but nothing can be written to it, so a switch that
acts once cannot be marked as used.

## Switches

Empty files at the root of the card. "Once" = it acts one time and is renamed to `<name>.done` (the setting it made is
kept on the radio, so the card can come out).

| File | Effect | Acts |
|---|---|---|
| `wcp-off` | Wireless CarPlay off at once and at every start, also after a flash. On again: Wireless > **Turn on** on the screen | Once |
| `wcp-nativeui-off` | The radio's own screen program (no Phones/Wireless buttons) from the next start, and the radio's own file put back on flash. Wireless CarPlay keeps working. A flash of a build with a different native screen tries it again | Once |
| `wcp-stockhmi` | The same as `wcp-nativeui-off` | Once |
| `wcp-settingspage-off` / `wcp-settingspage` | The settings page off / on from the next start. Every flash turns it on | Once |
| `wcp-resetsettings` | Deletes the settings made on the settings page; phones and the Wi-Fi password are kept | Once |
| `wcp-pagehook-off` / `wcp-pagehook` | The native screen writes its texts inside the radio's own drawing step (on) or on its own next check (off). Acts within about 2 seconds. Every flash turns it on | Once |
| `wcp-vwkbd-off` / `wcp-vwkbd` | The Car name row and the use of the radio's keyboard for it off / on. Every flash turns it on | Once |
| `wcp-carname.txt` | Not empty: its first line becomes the car's Bluetooth, CarPlay and Wi-Fi name (empty line = back to RCD 330 Air XXXX). For when the keyboard is not wanted | Once |
| `wcp-oldname` / `wcp-oldname-off` | The early names (Bluetooth `RCD330 AIR`, Wi-Fi `RCD330-TEST`) from the next start / this radio's own names again. Wins over the car name | Once |
| `wcp-noracecalm` | The calming of the radio's SD-card watcher is not done while a card with this file is in | While the card is in |
| `wcp-btloopfix-off` / `wcp-btloopfix` | The fix for the radio's own Bluetooth re-init loop off (watch only) / on again (the default). Acts within about 2 seconds; a word already changed goes back. A flash keeps the choice | Once |
| `wcp-nobtloop` | The Bluetooth loop watch does not run at all (or ends, the stock word back) while a card with this file is in | While the card is in |
| `wcp-videoclips` | **Parked car only.** Plays up to three test clips from the card on the CarPlay screen for about 40 seconds, then the iPhone's picture comes back. It does not know the car's speed and has no speed lock. Acts only when the card goes in while wireless CarPlay runs; see [carplay-video.md](carplay-video.md#picture-test-parked-car-only) | Once |
| `wcp-navdemo` | **Parked car only.** Plays a made-up route of 2-3 minutes on the instrument cluster, without the iPhone's data. Needs a changed program in the radio's CAN chip, which no package contains: without it nothing is sent to the cluster and the log says so. Acts only when the card goes in while wireless CarPlay runs, at least 2 minutes after the radio's start; the result is in `wcp-nav.txt` | Once |
| `wcp-rescue` | The radio restarts by itself and runs its updater from the USB stick without the screen program; see [recovery.md](recovery.md). Renamed to `wcp-rescue.used`; `wcp-rescue.txt` says what happened | Once |

Files of test builds before 1.0.0 (for example `wcp-normal`, `wcp-test`, `wcp-nativeui`, `wcp-faststart`) are
ignored: the summary log gets one "no longer used" line, and nothing is renamed.

## Settings files

Small text files at the root of the card. Whenever the radio looks at a **settings card** it **copies these files
from it** and uses them **from the next start** (`wcp-navtest.txt` at once). A settings card is one that carries at least one file this build
still acts on: one of the settings files below, or one of the switches above. On a settings card, a settings file
that is not on it is dropped from the radio, so the card looked at last is the whole truth.

Any other card changes nothing: an empty card, a card with only this project's logs (`wcp-logs/`, `wcp-status.txt`)
or used switches (`*.done`, `*.used`), a card with only old files of test builds, or a music or navigation card. A
flash clears the stored copies (the card in the slot is read again at the next start). Each file may be at most
4 KiB; a bigger one is not taken.

| File | Contents |
|---|---|
| `wcp-ap.txt` | One word per line: `ch36`, `ch40`, `ch44` or `ch48` (first 5 GHz channel; 44 is the default), `wide` (80 MHz first, without the CarPlay profile), `narrow` (no 80 MHz try, 20 MHz), `open` (no password: a diagnostic only, CarPlay will not connect), `nowmmvideo` (the standard WMM rules for normal data instead of the shorter backoff and 3 ms send window), `nokeepawake` (keep-awake off: by default a small packet goes to the iPhone every 20 ms while its screen is still; `keepawake<ms>`, `keepawakesilent`, `keepawakevo` vary it) |
| `wcp-standby.txt` | Seconds the session, Wi-Fi and Bluetooth are kept after the car is switched off (0-3600; default 120) |
| `wcp-country.txt` | Two-letter Wi-Fi country for the driver and the access point (default `GB`) |
| `wcp-country-wait.txt` | Milliseconds the access point waits for the channel list after setting the country (0-5000; default 300) |
| `wcp-audio.txt` | Sound offered to the iPhone and the decoders (default `opus`; also `pcm`, `pcm-typed`, plus tuning words read by `src/wcpd/src/translate/audio.rs`) |
| `wcp-video.txt` | Video buffer sizes, thread priority and the screen latency (`latency=N` ms, default 30; `latency=0` = the iPhone's 75) (tuning; read by `src/wcpd/src/translate/media.rs`) |
| `wcp-earlydongle-off` | (empty) No early dongle start: the dongle's drivers start later in the start-up, as before |
| `wcp-carname-off` | (empty) Your own car name is not used (Bluetooth, CarPlay and Wi-Fi) |
| `wcp-namelive-off` | (empty) A Bluetooth rename waits until no iPhone is connected |
| `wcp-navtest.txt` | A test, off by default: asks the iPhone for its turn directions and logs what comes. With the changed CAN chip program (in no package here) they also show on the instrument cluster, with CarPlay's song and caller, and with the radio's own station or song when CarPlay plays nothing. An install keeps this one setting. One word: `bluetooth` (over the Bluetooth link, which then stays open during CarPlay) or `wifi` (inside the CarPlay session). It starts within about a minute of the card going in, without a restart of the radio: wireless CarPlay restarts once by itself. Start a route in Apple Maps before or during the drive. Once CarPlay has run for a minute it also measures 20 echoes of the radio's CAN chip, once per start. The `wifi` way stops itself until the next start after two CarPlay sessions in a row shorter than 30 seconds, and both when the iPhone rejects it; wireless CarPlay stays on. Two such short sessions also stop the offer of parked video until wireless restarts |

A value from a settings file wins over the settings page, which shows it as "(settings card)".

## Logs on an SD card

Leave any SD card in the radio. Every start gets its own folder, `wcp-logs/001`, `wcp-logs/002`, ... (at most 50 MiB in
all; the oldest go first). New lines go to the card about every 30 seconds, also while wireless CarPlay runs. If the
picture stutters in step with that, take the card out.

The same logs have two sets of names: on the SD card (`wcp-….txt`) and in the `car.local` download (`….log`).

| On the card | In the download | Contents |
|---|---|---|
| `wcp-result.txt` | `result.log` | The start step by step: file checks, the dongle, the access point, standby, the card, timings |
| `wcp-pairing.txt` | `wcpd.log` | The translator: Bluetooth pairing, iAP2, the Wi-Fi hand-over, phones, names |
| `wcp-translate.txt` | `translate.log` | The CarPlay session: its start and end, a summary per session (frame rate, frame rate in motion, gaps, where the CPU went), errors |
| `wcp-wifi.txt` | `hostapd.log` | The access point's start, and phones joining and leaving it |
| `wcp-bt.txt` | `bt.log` | The radio's own Bluetooth program |
| `wcp-cpu.txt` | `cpu.log` | How busy the radio is, per program |
| `wcp-power.txt` | `power.log` | Standby and wake |
| `wcp-nav.txt` | `nav.log` | Only with `wcp-navdemo` (the demo's steps, how often the cluster asked) or `wcp-navtest.txt`: each step of the turn directions test, distances, turn types and counts. Road and place names only as a length |
| `wcp-boot.txt`, `wcp-bind.txt`, `wcp-plugin.txt` | `boot.log`, `wcpbind.log`, `devplugin.log` | The start-up hook and the CarPlay plug-in |
| `wcp-native.txt` | | The native screen: its start, verdict and events |
| `wcp-btloop.txt` | `btloop.log` | The radio's own Bluetooth set-up as `wcp-btloop` saw it: `bt pid … found`, each change of its state words, `set-up round FAILED at step …`, `our word written`, `our word ran` (wanted 4 -> 1), `the next failed round took VW's own quiet branch` (1 -> 3), `stopped in VW's own off state`, `set-up OK`, `stock word back`, and an `after 15 min:` verdict. Its events also go to `radio-summary.txt` as `bt loop fix: …` |
| `wcp-status.txt` | `wcp-status.txt` | A few lines per card event |
| `radio-summary.txt` | `radio/summary.txt` | The radio's own short record of every start and event (kept on the radio) |
| | `radio/history.txt` | Each start's early steps (kept on the radio) |
| `radio-phones.txt` | | The native screen's stored state and its history |
| `prev-*.log.gz` | `previous-drive/` | The previous start's logs |

## Logs over Wi-Fi: `car.local`

While wireless CarPlay runs, open **`http://car.local`** (or `http://192.168.43.1`) in Safari on the iPhone and tap
**Download logs**: this start, the previous drive (kept on the radio) and the newest folders of the SD card, in one
file. AirDrop it to a computer.

The page only reads: it cannot change anything on the radio, and it answers only on the dongle's own Wi-Fi. Password
files are never part of the download. It can be turned off on the settings page.

## Before you share logs

The logs hold personal data: your iPhone's name, its Bluetooth and Wi-Fi addresses, the dongle's address, serial
numbers, the radio's own four-character code, and **a line with the car's Wi-Fi password**. Replace them (for example
with `XX`) before you share a log anywhere.
