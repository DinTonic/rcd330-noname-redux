# hmi-locator: the native screen's patch, made from your own hmi

The native screen (App-Connect tiles, Phones list, Settings page, pop-ups) is a patch to a RAM copy of the radio's `hmi`
program. This folder makes that patch at build time from **your own copy** of VW's update (the hmi of 5614; 5624's is also known,
see below). It holds no VW bytes,
no code words and no address table: every position is found by rules.

`src/hmiprep/build.sh` runs it by itself (`make-patch <VW's hmi> <hmi.patch>`). You do not call it by hand.

| file | what |
|---|---|
| `make-patch` | the entry point: locate, generate, compile the native link, put the patch together |
| `locate.py` | the rule evaluator (`--explain` prints how each value was found) |
| `rules.loc`, `derive.loc` | the position rules (anchors: imports, strings, C++ classes, Qt meta data, call graph) |
| `screens.loc` | our scene data: screen ids, tags, layouts, measured in the emulator; an `hmi <sha256>` part holds another known hmi's own values |
| `hmiscan.py`, `armshape.py` | generic 32-bit ARM ELF reader and decoder |
| `shapesum.py`, `shapes.txt` | code-shape checks as salted digests (the instructions themselves are not stored) |
| `locator.pin` | SHA-256 of the locator's output, one line per known hmi |
| `lint.py` | proves that no located value or stock word of your hmi is in any file of the repository; `make-patch` runs it every time (a hit = no native patch) |
| `gen/` | the generators (scene parts, guards, the link's headers) and the join |

**Safety.** Every rule must hit exactly once, and the whole output must match `locator.pin`. Anything else (another
software version, a changed file) gives no patch, and the build goes on with VW's own screen and says why. Then
`lint.py` reads every file of the repository for a number that comes from VW's file; a hit ("this value comes from
VW's file") also means no patch. Wireless
CarPlay works the same without the native screen (pair via Settings > General > CarPlay).

**The native link's C sources** (the native screen's own code: Phones list, settings page, pop-ups) are in
`src/native/link`; `HMI_LINK_SRC` points elsewhere. Without them `make-patch` stops with a message and the build
keeps VW's screen.

A new hmi version needs its scene data (an `hmi <sha256>` part in `screens.loc`, where it differs), a new pin line and
its shape digests (`SHAPES_RECORD=<file>` once, review, add the lines that differ).

**Known hmis.** 5614 (built and car-tested). 5624: every rule finds its place and the patch checks out statically;
its scene data was found by walking both files' screen tables side by side. Not yet run in the emulator or the car,
and no 5624 package is built yet.
