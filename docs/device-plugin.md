# Background: the radio's CarPlay device plug-in

What the radio's CarPlay software expects from its device plug-in, `libCarPlayPlatformDevice.so` (CarPlay
210.81, analysed on software 5614), and why "network ready" is the one event a wireless session needs. Behaviour and interfaces only,
worked out by reading the radio's programs and by running them in the emulator; no part of them and no position in
them is in this repository. This project's wrapper is described in [dual-mode-plugin.md](dual-mode-plugin.md).

## Who calls what

```
carplay_App  --TCP 3722: "CarPlayCreate" / "CarPlayStart"-->  carplayd
carplayd     -> the CarPlay device library (create / activate / deactivate / destroy, a small state machine)
             -> the platform library, which loads libCarPlayPlatformDevice.so by name and looks up its entry points
plug-in      -> one callback(ctx, event, value) -> the state machine -> carplayd "device status"
```

- The platform library loads the plug-in at every device creation and looks up **eleven** entry points (init and
  de-init, get info, get/set USB mode, activate network, start/stop Bonjour, open/close iAP2, role switch). If the
  file or any of the eleven is missing, CarPlay does not start. A wrapper must export exactly these.
- The radio's CarPlay app links the plug-in too, but calls nothing in it; so a wrapper must not start threads or run
  constructors.
- The client (`carplay_App`) chooses the network interface name in its create request, not the plug-in.

## What the stock plug-in does

In this build most entry points are stubs. The real work is:

- **activate network (on):** brings the interface up; from the second call on it arms "network ready", and sends it
  at once if a link-up was already seen;
- **a netlink thread**, started at init: on any interface going RUNNING it sends "network ready" (once armed); on a
  netlink failure it sends "network error";
- the USB role switch, iAP2 and USB detection are not done here (the role switch always fails; the USB-scan code is
  never reached). The real USB and iAP2 work happens in the radio's phone manager, its iAP2 daemon and `carplay_App`.

## Events and the state machine

| Event | Meaning |
|---|---|
| `0x0001` / `0x0002` | Activate / deactivate (from `carplayd`) |
| `0x1000`, `0x1001` | USB device attached / detached (also "role switch command sent") |
| `0x1002`, `0x1003` | Role switch done / failed |
| **`0x1004`** | **Network ready** |
| `0x1005` | Network error |
| `0x1008`-`0x100b` | iAP2 authentication / identification OK or failed |

A fresh device starts in the **activate** machine, not in the connection machine: USB attach, role switch and iAP2
are skipped entirely. In that machine:

| State | Event | Result |
|---|---|---|
| start | activate | "activate network (on)", then waiting |
| waiting | **network ready** | `carplayd` gets device status 3 and **starts its AirPlay server**; active |
| waiting | network error | device status 4 |
| waiting / active | deactivate | network off; back to start |
| waiting / active | detached | device status 2 (disconnected) |

A "network ready" that arrives before activate is lost, which is why the stock plug-in only arms it after the second
"activate network" call, and why this project's wrapper adds it at the same moment. Events not listed for a state are
dropped.

## On the `carplayd` side

- The create request (TCP 3722, a plist) carries the interface name; `carplayd` creates the device and the AirPlay
  server and gives the server that interface name.
- Device status 3 starts the server; 2 or 4 fail or clean up a pending start; every status goes back to the client.
- `CarPlayStart` activates the device and starts a timer of about 30 seconds; `CarPlayStop` stops the server and
  deactivates the device.

## What this means for wireless CarPlay

To get from `CarPlayStart` to "AirPlay server started" without a cable, the plug-in only has to send "network ready"
after the second "activate network (on)" call. Nothing else is needed from it: no attach, no role switch, no iAP2
events. The emulator confirmed this first with a stand-in plug-in; on the radio this project keeps the stock plug-in
and wraps it instead, so cable CarPlay stays exactly as it was ([dual-mode-plugin.md](dual-mode-plugin.md)).

The rest of a wireless start comes from the radio's screen software, through the same messages a cable iPhone's
arrival produces ([translator.md](translator.md#the-radio-side)).
