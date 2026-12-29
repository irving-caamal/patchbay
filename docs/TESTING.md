# Testing

`./check.sh` runs everything that needs no sound hardware. GitHub runs it for every change, on Apple Silicon and Intel.

| Check | Covers |
| --- | --- |
| Versions | the five files with a version agree |
| Links | documents only link to files that exist |
| Layers | the engine's `audio` and `macos` don't use the layers above |
| `clippy` | Rust warnings count as errors |
| Rust tests | mixing, settings from every past version, limits, the examples in these documents, starting at login, recovering from crashes |
| Window tests | the real page in WebKit, as in the app: menus, cables, messages, keyboard, names for screen readers |
| Driver tests | the real driver code against a stand-in for macOS's audio service |
| The same, with sanitizers | memory errors (`address`) and data races (`thread`) |

The driver tests run five times for each build, because some mistakes only show up now and then. `ROUNDS=1 ./check.sh` is quicker while you work.

## The driver's stand-in

`driver/test/host.cpp` loads the driver through the same C interface as macOS. It copies the queues that were behind the freeze, and every call waits for its reply as macOS's do, so a driver that waits at the wrong moment hangs the test.

It covers looping sound back on every channel, Pass-Thru, sample rates, channel changes while playing, changes that macOS delays or refuses, broken device lists, and devices that come and go during sound.

## The window

`tests/window/run.sh` opens `ui/index.html` in WebKit without showing it. `fake.js` stands in for the engine and records what the page asks for; `tests.js` has the tests. Add one there for each new control.

They don't cover how the page looks, or dragging with a real pointer. [FRONTEND.md](FRONTEND.md#trying-the-page-without-the-engine) shows how to try it by hand.

## With real sound

Do this on a Mac where losing sound for a moment is fine, with recording apps closed.

`cargo build --release --features patchbay-engine/test-recording` adds a request that records what a device delivers. **Never give that build to anyone:** any program could record through Patchbay's microphone permission. A test makes sure that normal builds refuse the request.

Check `pmset -g systemstate` first. With the lid closed, a Mac can be awake without running audio, and every test then hears silence.

Before a release, try at least:

- [ ] a tone through every channel of a device, straight and moved to other channels
- [ ] changing the channel count while it plays
- [ ] a source, a microphone and a monitor together
- [ ] capturing an app in an engine that has run for a while, not only in a new one
- [ ] an app with **Mute its normal output**: heard only through the monitor, and normally again after Stop audio and after `kill -ABRT`
- [ ] the same with audio capture not allowed: the app must stay audible
- [ ] the device volume, with a source and Pass-Thru playing
- [ ] both permission questions left unanswered for a while, then allowed
- [ ] closing the window with audio on
- [ ] `kill -ABRT` on the `patchbay-engine --run` process: sound comes back within a few seconds
- [ ] logging out and in with **Start at login** on

## Not covered

The [README](../README.md#not-tested-yet) lists what nobody has tried yet. Reports are welcome.
