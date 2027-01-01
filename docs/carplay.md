# Using wireless CarPlay

## Names

The car appears as **RCD 330 Air XXXX** in Bluetooth, CarPlay and Wi-Fi. XXXX is your radio's own four-character
code, the same at every start. You can give the car your own name on the settings page (below): it is the Bluetooth,
CarPlay and Wi-Fi name. The radio's own Bluetooth name (Setup > Bluetooth) is a different thing and is never changed.
Up to 1.0.1 a timing race could save the text typed for the car name as the radio's own Bluetooth name; if that
happened, set it back in Setup > Bluetooth > Name.

The Wi-Fi name keeps only the letters A-Z and a-z, the digits, spaces and `-` of the car name; other characters
(accents, dots, apostrophes, emoji) are left out, and it is cut at 32 characters. "Dad's Golf" gives the Wi-Fi name
`Dads Golf`, "Müller GTI" gives `Mller GTI`. When nothing is left (a name in Cyrillic, say), the Wi-Fi name is
RCD 330 Air XXXX.

## First pairing

1. Car and radio on, dongle plugged in. Wait about a minute.
2. On the iPhone open **Settings > General > CarPlay**. **RCD 330 Air XXXX** appears under **Available Cars** (Other
   Cars on some iOS versions). Start here, not from Settings > Bluetooth: from the Bluetooth list the iPhone looks for
   ordinary Bluetooth audio, and no CarPlay prompt comes.
   If it does not appear, open **APP > Phones > Add phone** on the radio: with the native screen the car is visible
   to a new iPhone only while Add phone is open.
3. Tap it, then **Pair** if asked. The radio confirms by itself.
4. Choose **Use CarPlay**. Allowing CarPlay while the phone is locked makes reconnecting automatic.
5. The radio sends its Wi-Fi details over Bluetooth and the iPhone joins the car's Wi-Fi. You never type a password.
   CarPlay opens on the screen.

If the iPhone still remembers the car or its Wi-Fi from before a flash or another dongle, forget both on the iPhone
(Settings > General > CarPlay > the car > Forget This Car, and the Wi-Fi network) and pair again.

## Every day

- At each start the radio reconnects to the phone it knows. CarPlay opens by itself, about 32-35 seconds after the
  car is switched on in the starts measured so far.
- Video, touch, music and Siri go over Wi-Fi. Phone calls over wireless CarPlay have not been tried yet.
- **Car off:** a short stop keeps the session (Keep connected, 2 minutes by default). After that Wi-Fi and Bluetooth
  go off until the radio wakes, and CarPlay reconnects by itself.
- **Cable:** the car has one USB port. Dongle in = wireless; dongle out, cable in = stock cable CarPlay. A cable iPhone
  always wins, and pulling the dongle stops the wireless side cleanly.

## App-Connect

App-Connect (the APP key) has two buttons of this project in the radio's own bar, with the radio's own look:

- **Phones** lists the phones the car knows (up to five). Tap one to hand the car to it, forget one, or **Add phone** to
  make the car visible to a new iPhone. After forgetting, also forget the car on that iPhone.
- **Wireless** opens a pop-up: **Turn off** / **Turn on**, and **Settings**.
- **Disconnect** (the radio's own button) during a wireless session pauses wireless; the dongle keeps power.
  **Turn on**, a tap on your iPhone in Phones, or the next start brings it back.
- The middle of the screen says what wireless CarPlay is doing and what comes next.

With the native screen off (`wcp-nativeui-off`, or after a native start went wrong) App-Connect is the radio's own,
without these buttons, and wireless CarPlay still works.

## Settings page

Wireless > **Settings**:

| Row | Effect |
|---|---|
| Car name | Your own Bluetooth, CarPlay and Wi-Fi name, typed with the radio's keyboard (OK saves, Back keeps the old one). Bluetooth shows it at once, CarPlay at the next connection, Wi-Fi at the next start of wireless (radio start, Wireless off and on, Restart); a running session is never dropped. Empty = RCD 330 Air XXXX |
| Wireless CarPlay | On or off at once |
| Keep connected | Off / 1 / 2 / 5 minutes after the car is switched off |
| Wi-Fi channel | Automatic, 36, 40, 44 or 48 (all 5 GHz; 44 is the default) |
| Log page on the iPhone | `car.local` on or off |
| Reset settings | Back to the defaults; phones and the Wi-Fi password are kept |

Keep connected, the Wi-Fi channel and the car's new Wi-Fi name count from the next Restart, Turn on or start; after
a change of one of them Back asks "Restart now" or "Later". A value set by a settings file on a card wins and shows "(settings card)".

## If something goes wrong

Leave an SD card in the radio (it gets every start's logs), or download them from `http://car.local`; see
[switches-and-logs.md](switches-and-logs.md).

| What you see | What to do |
|---|---|
| No **RCD 330 Air XXXX** on the iPhone | Open Phones > Add phone on the radio; check the dongle is in and known ([dongles.md](dongles.md)); restart the radio with the two knobs |
| Pairs, but CarPlay never opens | Collect the logs: `wcpd.log` / `wcp-pairing.txt` and `translate.log` / `wcp-translate.txt` show how far the set-up got |
| CarPlay comes back only after a long wait after Turn off / Turn on | The radio holds the Wi-Fi details until 12 s after the iPhone left (in the car logs most quicker tries failed); if it still takes long, collect the logs |
| The status says the adapter's Bluetooth did not start | Wireless: Turn off, then Turn on; or unplug and replug the dongle |
| The App-Connect screen looks wrong or flickers | A card with `wcp-pagehook-off` (acts within seconds); if that is not enough, `wcp-nativeui-off` and the two knobs |
| You want stock CarPlay | Wireless > Turn off (or a card with `wcp-off`) and use the cable |

Before you share logs, remove your iPhone's name, Bluetooth and Wi-Fi addresses, serial numbers and the line with the
car's Wi-Fi password.
