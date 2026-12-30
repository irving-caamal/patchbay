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

1. Write the changes under `## Unreleased` in `CHANGELOG.md`, and push them.
2. Run `./release.sh 0.7.0` with the new version. It sets the version everywhere, runs every check, commits and tags, and asks before it pushes.
3. GitHub builds the installer for Apple Silicon and Intel, and attaches it to a **draft** release.
4. Download that file, install it on a Mac with sound, and publish the draft. The website's download button follows the newest published release by itself. It skips releases marked as a pre-release.

`./package.sh` builds the same installer on your Mac, as `dist/Patchbay-<version>.pkg`. It needs both Rust targets: `rustup target add aarch64-apple-darwin x86_64-apple-darwin`.

The installer isn't signed yet. That needs a paid Apple Developer account.

## The website

`site/` is built with [Astro](https://astro.build) and needs Node 22.23.4 or later. To work on it:

```sh
cd site
npm install
npm run dev
```

Each section of the page is a file in `site/src/components`. A push to `main` that changes `site/` publishes it.
