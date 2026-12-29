# Architecture

Patchbay is three programs. Each keeps working when the one above it stops.

```text
 window   app/ + ui/   Tauri, HTML, JavaScript   shows the status, sends settings
    │  JSON lines over a Unix socket (docs/PROTOCOL.md)
 engine   engine/      Rust                      mixes sources, plays monitors
    │  a Core Audio property holding the device list
 driver   driver/      C++                       the virtual devices and Pass-Thru
```

| Part | Runs | If it stops |
| --- | --- | --- |
| Window | while it is open | Audio carries on |
| Engine | while a device is on, or the window is open | Mixes and monitors stop. Devices and Pass-Thru carry on |
| Driver | inside a macOS audio process, always | Can stop sound on the whole Mac |

Each has its own page: [the window](FRONTEND.md), [the engine](ENGINE.md) and [the driver](DRIVER.md). The driver is C++ because [libASPL](https://github.com/gavv/libASPL) already solves most of the plug-in interface in C++. The rest is Rust, which Tauri uses too.

## Where sound goes

- **Pass-Thru:** app → driver → apps recording the device. The engine is not involved.
- **Sources:** microphones and captured apps → engine (`audio/graph.rs`) → device → apps recording it.
- **Monitors:** device → engine (`audio/monitor.rs`) → headphones or speakers. Each monitor runs separately from the mix, so a slow output can't interrupt it.

The driver leaves the engine's own sound alone (`own` in the device list). It has already been routed.

## Folders

```text
app/                 the window's shell: starts the engine, "Start at login"
ui/                  the page. main.js: menus, cards, cables, then the status loop
engine/src/
  main.rs            starts everything
  supervise.rs       starts the engine again if it crashes
  log.rs             lines in engine.log
  server.rs          answers the window's requests
  control.rs         once a second, makes the running audio match the settings
  devices.rs         creates, changes and lists the virtual devices
  state.rs           what the threads share
  settings.rs        what the user chose, and reading it from disk
  audio/             runs on, or feeds, the audio threads
    mixer.rs           the mixing itself: no allocation, locks or I/O
    graph.rs           one device's mix
    monitor.rs         one monitor
  macos/             everything that talks to macOS
    hal.rs             Core Audio, and the driver's property
    apps.rs            which processes belong to which app
    permissions.rs     microphone and app capture
driver/
  src/               the plug-in: PatchbayDriver, PassThru, LoopbackRing
  test/host.cpp      stands in for macOS's audio service
  vendor/libASPL     third-party, unchanged
tests/window/        tests of the page, in WebKit
```

In the engine, code uses only its own layer or lower ones: `server` and `control`, then `devices`, `state` and `settings`, then `audio`, then `macos`. `check.sh` fails if `audio` or `macos` reach upwards.

## Decisions worth knowing

**Permission questions are asked before audio starts.** macOS holds the first audio start until the user answers, and until then every request about that device waits too. So the engine asks for the microphone first and waits. App capture can't be checked in advance, so a separate process makes the first capture (`permissions.rs`).

**Reading a virtual device counts as using a microphone.** Monitors need that permission even if no microphone is used.

**The driver never waits for macOS.** macOS may be waiting for the driver at that moment, which once froze all sound. `AsyncHost` queues those calls.

**Resizing keeps the device.** A channel change happens in place, so apps aren't disconnected. Some apps, including Logic Pro, still use the old count until they are reopened.

**A failure ends the whole engine.** Release builds stop at the first panic instead of carrying on without one thread, which would look alive and make no sound. A second small process then starts the engine again, and `running` in the settings brings the sound back.

**Login starts stay alive.** With `--login` the app opens no window, starts the engine and waits for it. The aim is for macOS to keep treating the engine as part of Patchbay.app when it looks up permissions.

## Files on the user's Mac

| Path | What |
| --- | --- |
| `/Applications/Patchbay.app` | window and engine |
| `/Library/Audio/Plug-Ins/HAL/Patchbay.driver` | driver |
| `~/Library/Application Support/Patchbay/routes.json` | settings |
| `~/Library/Application Support/Patchbay/engine.log` | log; `engine.previous.log` is the run before |
| `~/Library/LaunchAgents/io.github.irving-caamal.patchbay.login.plist` | only with **Start at login** on |

The device list itself is stored by macOS for the driver, not in `routes.json`.
