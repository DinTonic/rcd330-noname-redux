<!-- Pull requests go into `develop` (merged as a squash). `develop` goes into `main` only after a car test.
     The title becomes the commit message: short and plain, what the change does (about 60 characters, no beta number). -->

## What changes

<!-- One or two sentences: what and why. -->

## What ran

- [ ] Unit / host tests for the parts I touched (`cargo test --release` in `src/wcpd`, `src/hmiprep/test/host_test.sh`, plug-in tests, ...)
- [ ] `scripts/quick-build.sh --full` (rehearsal: 0 failures, every run finished)
- [ ] Emulator boot gate steps I could run (list them; the install, s3, s8 and s11 need maintainer-only material)
- [ ] Run on a real radio (say which build, which iPhone and iOS, which dongle)

**Not run on a real radio:** <!-- say plainly what has not run in a car -->

## Checklist

- [ ] No file from Volkswagen, Visteon or Apple; no package, firmware or emulator work folder
- [ ] No code addresses, offsets or position tables of the radio's programs
- [ ] No personal data (phone names, MAC or link-local addresses, serials, passwords, your own USB IDs, home paths)
- [ ] The pre-push scan in CONTRIBUTING.md prints nothing
- [ ] User-facing change: docs updated, and a line under "Unreleased" in CHANGELOG.md
