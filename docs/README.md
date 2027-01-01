# Documentation

Guides for wireless CarPlay on the Volkswagen RCD 330 "Noname" (`6RD035187B`, software 5624; a radio on 5614 installs it directly).

## Using it

| Guide | Contents |
|---|---|
| [install.md](install.md) | Before flashing, the stick, flashing through Update software, the first start, going back to stock |
| [carplay.md](carplay.md) | Pairing an iPhone, everyday use, App-Connect, several phones, troubleshooting |
| [switches-and-logs.md](switches-and-logs.md) | Every card switch, the settings files, the log files, the log page at `car.local` |
| [dongles.md](dongles.md) | Which dongle to use, checking it, its virtual CD |
| [recovery.md](recovery.md) | When the radio does not reach its menu: the rescue card, and what is not known |
| [status.md](status.md) | What has run in the car (and in which build), known limits, ideas |

## Developing it

| Guide | Contents |
|---|---|
| [how-it-works.md](how-it-works.md) | How a session is set up, the parts, start-up and safety |
| [building.md](building.md) | Full and quick builds, what the build does, the boot gate |
| [testing.md](testing.md) | The rehearsal, the native macOS emulator, the emulator boot gate, the desk test |
| [developing.md](developing.md) | Conventions, package safety rules, where things live |
| [translator.md](translator.md) | The translator (`wcpd --translate`) in detail, and its logs |
| [dual-mode-plugin.md](dual-mode-plugin.md) | The CarPlay device plug-in wrapper |
| [airplay-server.md](airplay-server.md), [device-plugin.md](device-plugin.md) | Background on the radio's AirPlay server and device plug-in |
| [clean-restart.md](clean-restart.md) | Why the radio is restarted with the two knobs |
| [carplay-video.md](carplay-video.md) | Frame rate and smoothness: measurements and what limits them |
| [parked-video.md](parked-video.md) | CarPlay video while parked: the iPhone's side, in development (nothing is shown yet) |

Also: [../CHANGELOG.md](../CHANGELOG.md) (what each release contains), [../CONTRIBUTING.md](../CONTRIBUTING.md)
(branches, pull requests, test reports in Discussions).
