# Security

## What runs on the radio, and when

- After the flash, a short watcher looks for an SD card at every start, and the native screen (Phones and Wireless
  buttons, the settings page) runs inside the radio's screen program. The wireless side (USB dongle, Wi-Fi access
  point, Bluetooth pairing for iPhones, the translator) runs at every start with the dongle plugged in, unless it is
  turned off (Wireless > Turn off, or a `wcp-off` card).
- The access point's password is made once at random and kept on the radio (`/pss2/wcp/ap-password`). The iPhone gets
  it over Bluetooth after pairing; you never type it. It also appears in the logs: remove it before you share logs.
- There is no SSH or other login. The log page (`http://car.local/`, read only) is reachable only on the access point.
- Remembered phones are stored in `/pss2/wcp`. A flash of VW's plain update leaves them on the radio, unused.

## Known limitations

- This is hobby software. It has run on one car radio and has had no independent security review.
- Anyone within Wi-Fi range who knows the access point's password can reach the access point.
- The radio's own software is old (Linux 3.0, libraries of its time) and is outside this project's control.

## Reporting a vulnerability

Please do not post security problems publicly. Use GitHub's private vulnerability reporting for this repository (the
**Security** tab, then **Report a vulnerability**). Say what is affected, how to reproduce it, and which version you
used. This is a hobby project, so please allow some time for an answer.
