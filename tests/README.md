# Tests

Since 24 Dec 2026 the automatic tests check one thing: **the radio still starts after a knob restart, with no hang
and no boot loop** (owner: "i just want to make sure that i can boot into the radio after a knob restart and that i
dont get a hang or like a bootloop, everything else i will test manually"). Wireless sessions, sound, logs, the
screens' looks, settings, speed and reconnect are tested by hand in the car. The tests for those were removed.

The boot gate, step by step: [emulator/fast/boot-gate.txt](emulator/fast/boot-gate.txt).

- Package rehearsal (install and start scripts on a fake radio folder): `tests/rehearse.sh`, run through
  `scripts/quick-build.sh --full` (or `--check <sections>`).

| Folder | What it tests | Runs on |
|---|---|---|
| [emulator/fast/](emulator/fast/) | The boot gate's emulator runs: install, cold start, CarPlay start path, driver load, safe start, hmi fallbacks, Setup -> update | Native Mac emulator |
| [emulator/update-test/](emulator/update-test/README.md) | Our packages through the radio's own updater (install, reflash, back to stock); the layer the fast runs boot | Native Mac emulator |
| [emulator/](emulator/README.md) | The whole radio's software in the emulator; shared helpers | Native Mac emulator |
| [emulator/phones-poc/](emulator/phones-poc/) | `gl_extras.c`, a helper the emulator layer builds | Native Mac emulator |
| [sim/audio/](sim/audio/) | Synthetic test clips for wcpd's own unit tests (`cargo test`, not part of the gate) | Build container |

Program host tests that run inside their own builds: `src/hmiprep/test/` (src/hmiprep/build.sh
and src/wcp-multi/build.sh), `src/wcp-racecalm/test/`. Kept outside the gate (run by hand when wanted): wcpd's unit
tests (`WCP_CARGO_TEST=1 scripts/build-all.sh wcpd` or `cargo test --release` in `src/wcpd/`), the plug-in host tests
in `src/plugin/test/` (no build runs them yet), and the desk test with a real dongle
([tests/desk-test/desk-test.sh](desk-test/desk-test.sh), for builds that change the Wi-Fi driver). How to run the emulator:
[docs/testing.md](../docs/testing.md).
