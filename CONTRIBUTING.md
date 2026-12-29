# Contributing

Bug reports, fixes and test results from other Macs are all welcome.

## Finding your way

- [docs/](docs/README.md): how each part works. Start with the [architecture](docs/ARCHITECTURE.md).
- [AGENTS.md](AGENTS.md): the short version, for coding agents.

## Building and testing

`./build.sh` builds the app and the driver into `dist/`. `./check.sh` runs every check that needs no sound hardware, and must pass before a change is merged. It takes a few minutes the first time. GitHub runs it on Apple Silicon and Intel.

## Changing the driver

A bug in the driver can stop all sound on a Mac, so please keep to these rules:

- **Never wait on macOS while macOS may be waiting on the driver.** This froze the audio service once. Calls to the host go through `AsyncHost`, which queues them.
- **Change a device's structure only when macOS says so.** Use `RequestConfigurationChange`; sound is stopped only while that change runs.
- **No allocation or slow work on the audio thread.**
- Add a test to `driver/test/host.cpp`. It stands in for macOS's audio service, including the queues behind that freeze, and runs with the address and thread sanitizers.
- Try it on your own Mac with your work saved and audio apps closed. `sudo driver/recover.sh` gets sound back.

## Testing with real sound

See [docs/TESTING.md](docs/TESTING.md#with-real-sound).

## Releasing

Set the same version in `app/Cargo.toml`, `engine/Cargo.toml`, `app/tauri.conf.json`, `app/Info.plist` and `driver/Info.plist`; `check.sh` compares them. Raise `CFBundleVersion` in both plists, and add the changes to `CHANGELOG.md`.
