# For coding agents

Patchbay is a macOS virtual audio router: a C++ driver, a Rust engine and a Tauri window. Read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) before changing code, and [docs/PROTOCOL.md](docs/PROTOCOL.md) before changing requests or the status. [docs/README.md](docs/README.md) lists the page for each part and explains the words used in the code.

## Commands

| Command | Safe to run any time? |
| --- | --- |
| `./check.sh` | Yes. All checks; needs no sound hardware. Must pass |
| `cargo test --locked --workspace` | Yes. The quick check for Rust changes |
| `tests/window/run.sh` | Yes. The quick check for changes in `ui/` |
| `./build.sh`, `./package.sh` | Yes. They write only to `target/` and `dist/` |
| `./install.sh`, `./uninstall.sh`, `./stop.sh` | **Ask first.** They stop the user's sound |
| `./release.sh` | **Never.** It publishes. Give the user the command |
| `sudo …` | **Never.** Give the user the command |

## Rules

- People use this Mac's sound for work. Don't start or stop audio, change devices or play test sounds without asking, and never while a recording app is open.
- Running the engine, even from `target/`, changes the real driver's devices. For tests use the unit tests or a stand-in.
- Nothing on an audio thread may allocate, log or wait. In the engine that is `audio/mixer.rs`, `io_proc` and `monitor_proc`, which take no locks either. The driver's audio callbacks have one short lock; do nothing slow under it.
- In the engine, use `log!` and `log_repeating!`, not `eprintln!`.
- In the driver, never call macOS directly from a callback; use `AsyncHost`. Read the rules in [docs/DRIVER.md](docs/DRIVER.md#rules) first.
- Engine layers only use lower ones. `check.sh` enforces part of this.
- `routes.json` files from every past version must still load. Add a test when its format changes.
- Never ship a build with the `test-recording` feature.
- Leave `driver/vendor/` unchanged.
- Don't change bundle or signing identifiers: macOS ties permissions to them.

## Where to change things

| To change | Start in |
| --- | --- |
| Something on screen | `ui/main.js`, `ui/index.html` |
| A request | `engine/src/server.rs`, `docs/PROTOCOL.md`, then `ui/main.js` |
| What is saved | `engine/src/settings.rs` |
| When audio starts, stops or rebuilds | `engine/src/control.rs` |
| How sound is mixed | `engine/src/audio/mixer.rs` |
| Pass-Thru or the devices themselves | `driver/src/`, `engine/src/devices.rs` |
| Permission questions | `engine/src/macos/permissions.rs` |
| Starting at login | `app/src/main.rs` |

## Done means

`./check.sh` passes, new behaviour has a test, `CHANGELOG.md` says what users will notice, and anything only a real Mac with sound can show is listed as untested.
