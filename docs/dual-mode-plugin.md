# The device plug-in wrapper

`carplayd` starts its AirPlay server only when its device plug-in (`libCarPlayPlatformDevice.so`) reports
"network ready", which on the stock radio happens when a cable iPhone's USB network comes up. Without a cable there
is no such event, so a wireless session needs one. Replacing the radio's plug-in would risk cable CarPlay, so this
project puts a **wrapper** in front of it: `wcpdev.so` (`src/plugin/wcpdev.c`).

Background on the stock plug-in: [device-plugin.md](device-plugin.md).

## In short

- The wrapper loads the radio's own plug-in and passes **every** call through to it, unchanged, first.
- Its one addition is the "network ready" event, and only when **all** of these hold:
  - the translator asked for it (a fresh flag file, below);
  - the dongle's Wi-Fi interface exists;
  - no Apple USB device is on the port;
  - `usb0` is not in use.
- On any doubt the answer is "stock". With no flag file the wrapper does nothing but pass calls through.
- It goes in with **two bind mounts** at each start, made by `wcpbind`: the wrapper over the radio's file, the radio's
  file reachable under another name in RAM. **Nothing is written to flash**; a start without this project's start
  line is fully stock.

Cable CarPlay through the wrapper has run in the car since the first test builds, with normal sound.

## What it guarantees with a cable

1. **Every call is forwarded, always.** Same arguments, same return values; the caller gets the radio's plug-in's
   own handle (the wrapper keeps a small side table keyed by it, it does not wrap it).
2. **No added event unless every condition holds**, checked at the moment of the second or later successful
   "activate network" call of that handle:
   - `/tmp/wcp/wireless-session` exists and is under 60 s old (by `/proc/uptime`);
   - its `pid=` is alive and its `if=` interface exists;
   - `usb0` is absent or idle (its operstate `unknown`, `down`, `lowerlayerdown` or `notpresent`; on this radio
     `usb0` exists from the start, idle until a cable session);
   - no USB device has Apple's vendor ID;
   - the USB device list is readable.
3. **What it never does:** send any other event, drop or delay one, start a thread, run a constructor (the radio's
   CarPlay app loads the same file), or export more than the plug-in's own entry points.
4. **Same libraries:** the radio's list of needed libraries in the same order, plus `libdl` (which both programs load
   anyway), the same soname, glibc symbols up to 2.4 only. The build checks all of this.
5. **Events of the radio's plug-in** can be relayed through a logging function (same thread, same arguments) or handed
   over exactly as stock (`events=0` in `plugin.conf`).

## The wireless path

The added event goes out after the radio's own "activate network" call returned success, never on the first such call
of a handle (that one is inside the device's creation). Then `carplayd` starts its AirPlay server and port 5000
listens. The radio's plug-in keeps its own counters, so it is in its usual state for the next cable session; a second
"network ready" from it is ignored by `carplayd`'s state machine.

The plug-in reports no interface or address to `carplayd`; the AirPlay server listens on all interfaces. So the
translator only has to say which Wi-Fi interface must exist.

## How the translator says "wireless"

A state file in RAM, tied to the translator's process: `/tmp/wcp/wireless-session` with `pid=<wcpd>`,
`if=<Wi-Fi interface>`, `up=<uptime>`, written to a temporary name and renamed, before the radio is asked to start
CarPlay, refreshed every 5 s while waiting, removed at every end.

| Case | What happens |
|---|---|
| Cable iPhone, no translator activity | No file: pure stock path |
| The translator crashed and left the file | Its pid is dead, and after 60 s the file is stale: stock |
| Dongle pulled mid-session | `wlan0` gone; the translator tears the session down and removes the file |
| A wireless session follows a cable one | The file is written fresh; `usb0` is idle again once the cable is out |

## The phone-manager filter

`wcpcm.so` (`src/plugin/wcpcm.c`) keeps the radio's phone manager from taking the dongle for an Android phone (it
otherwise offered the dongle as an Android Auto device and later dropped it off USB).

## Binding

`wcpbind` binds only after it has bound the alias and read it back byte for byte, checked the radio's file's size and
revision, and found that no process maps the plug-in yet. It refuses in update mode. If anything fails it binds
nothing and the start is stock. The start line runs it about 5 seconds after power-on, before `carplayd` starts.

## Logs

| File (card / `car.local`) | Written by |
|---|---|
| `wcp-plugin.txt` / `devplugin.log` | The wrapper inside `carplayd`: every call, every decision (stock or WIRELESS, and why, with `usb0` and Apple-device state), every event |
| `wcp-bind.txt` / `wcpbind.log` | `wcpbind` |

The wrapper logs to RAM; `run.sh` copies the log to the card. Mode decisions and events are synced; plain forwarding
lines are not, to keep the cable path cheap. Each file stops at 1 MiB.

## Risks for cable CarPlay, and how each is prevented

| Risk | Prevention |
|---|---|
| The wrapper cannot load the radio's plug-in: no CarPlay at all until a restart | `wcpbind` checks everything before it binds; the wrapper retries the load at every init and logs the error |
| A stale or forged flag turns a cable session wireless | Fresh flag, live pid, Wi-Fi present, `usb0` idle and no Apple device, all required; the event is only ever added |
| Different library set or symbol resolution | Same needed libraries plus `libdl`, only the plug-in's entry points exported, no constructor; checked by the build |
| A bind during an update puts the wrapper into the radio's files | The start script does not run in update mode, and `wcpbind` refuses there too |
| Bound too late, mixed state | `wcpbind` refuses if any process maps the plug-in |
| Logging slows the cable path | Plain lines unsynced, RAM log, 1 MiB cap |

## Files

- `src/plugin/wcpdev.c`: the wrapper.
- `src/plugin/wcpbind.c`: the bind tool.
- `src/plugin/wcpcm.c`: the phone-manager filter.
- `src/plugin/build.sh`: the ARM build and its checks.
- `src/plugin/test/`: build-machine tests against a stand-in "stock" plug-in (they prove the wrapper's logic, nothing
  about the radio).
