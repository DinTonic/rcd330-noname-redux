# Contributing

Thank you for helping. Two things help most: a careful report from a real radio, and small, tested changes.

## Branches

- **`feat/<topic>`** for every change, from `develop`.
- **Pull request into `develop`**, merged as a **squash**: one commit per pull request, and the PR title is its whole
  message. So the title is short and plain and says what the change does, at most about 60 characters: "Faster
  reconnect after replugging the dongle", "Fix: cut-off pop-up text". No list of everything, no beta number; the
  details go in the PR's text and the changelog.
- **`develop` into `main`** by a pull request, also merged as a **squash** (one commit per release), only after that
  build has run in a car. `main` is then merged back into `develop`.
  Releases are tagged on `main` (`v1.0.0`, then `v1.1.0`, ...); test builds from `develop` are numbered
  `1.1.0-beta.N`. Releases carry source only, never a package. Every release gets a section in
  [CHANGELOG.md](CHANGELOG.md).
- No force-pushes and no branch deletion on `main` or `develop`; every change goes through a pull request.

## Before you open a pull request

1. Read [docs/building.md](docs/building.md) and [docs/testing.md](docs/testing.md).
2. Keep the change small. Say what you tested and where: unit tests, the rehearsal, the emulator, a real radio.
   Say plainly what has **not** run on a real radio.
3. Run the boot gate if you touched anything that runs on the radio: `scripts/quick-build.sh --full`, then the
   emulator steps you can run ([docs/testing.md](docs/testing.md#the-boot-gate) says which ones need maintainer-only
   material). Run `cargo test --release` in `src/wcpd` (in the build container) if you touched `wcpd`.
4. Check that CI is green on your pull request (it runs only what needs no VW file: `wcpd`'s tests, the host tests,
   script syntax).
5. Fill in the pull request template, and run the pre-push scan below.

The whole path from a change to `main`, step by step: [docs/building.md](docs/building.md#making-a-change-end-to-end).

## Never commit

- Anything from the radio's update or the radio itself: firmware, packages (`*.tar`), the radio's binaries or
  libraries, its `stdplus.ini`, emulator radio files, `out/`, `firmware/*` (except its README).
- Reverse-engineering details of the radio's programs: code addresses, offsets into its binaries, tables of positions.
  The native screen finds its hook sites at build time; keep it that way.
- Personal data: phone names, Bluetooth and Wi-Fi addresses (MACs), IPv6 link-local addresses, serial numbers, Wi-Fi
  passwords, USB device IDs of your own sticks, home-folder paths, email addresses. Tests use made-up values (for example
  MACs `02:00:00:00:00:xx`, `fe80::1:2:3:4`, "Test’s iPhone").
- Car logs and `wcp-install.txt` files.

## Pre-push scan

From the repository root, each must print nothing:

```bash
git ls-files | grep -E '\.(tar|tar\.gz|tar\.xz|ko|bin|img|pyc)$|stdplus\.ini|^out/|^firmware/[^R]'
git grep -nIE '([0-9A-Fa-f]{2}:){5}[0-9A-Fa-f]{2}' -- . ':!*.lock' ':!CONTRIBUTING.md' | grep -v '02:00:00:00:00:'
git grep -nIiE 'fe80::' -- . ':!CONTRIBUTING.md' | grep -viE 'fe80::(1:2:3:4|200:ff:fe00:)'
git grep -nI '/Users/\|/home/[a-z]' -- . ':!CONTRIBUTING.md'
git log --format='%ae %ce' origin/develop..HEAD | sort -u        # only the address you mean to publish
```

The locator lint proves that no number from VW's program (a located position, an offset, a stock code word) is in
any file of the repository. It needs your own hmi and must end with `0 hits`; every native build also runs it:

```bash
tar -xf firmware/*5624*.tar -O opt/hmi > /tmp/hmi && python3 src/native/locator/lint.py /tmp/hmi .; rm -f /tmp/hmi
```

## Reports from a real radio

Issues are off in this repository. **Test reports go to GitHub Discussions**, category **Test reports**: its form
asks for everything below. Security problems go through **Security > Report a vulnerability** (private).

A useful report has the radio's part number and software version, the build number (System information), the
dongle and its USB ID, the iPhone model and iOS version, what you did, what you saw, and the logs
([docs/switches-and-logs.md](docs/switches-and-logs.md)). **Remove personal data first**: your iPhone's name,
Bluetooth and Wi-Fi addresses, serial numbers, the radio's own code, and the line with the car's Wi-Fi password.
Never attach a package or any file from the radio's update.

## Licence

By contributing you agree that your contribution is licensed under the project's licence (GPL-3.0).
