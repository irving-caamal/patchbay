# The engine

`patchbay-engine` does everything that needs sound but not the driver: it mixes apps and microphones into devices, plays monitors, and keeps the settings. [ARCHITECTURE.md](ARCHITECTURE.md) lists its files and layers, and [PROTOCOL.md](PROTOCOL.md) its requests.

## Starting

`patchbay-engine` runs as two processes. The one that is started only supervises (`supervise.rs`): it runs itself again with `--run`, and that one does the work. If the working one crashes, it is started again after a second. After 5 crashes in a minute the supervisor gives up. Being asked to quit, or `SIGTERM`, ends both.

The working process, in `main.rs`:

1. With `--ask-for-app-capture` instead, it only makes one capture and exits (see [Permissions](#permissions)).
2. If another engine answers on the socket, it exits. Only one runs at a time.
3. It opens the socket, in a folder only the user can read.
4. It loads `routes.json`. Devices that were on start again.
5. It starts the control and level threads, and answers connections.

If any thread fails, the whole process ends and is started again. Release builds use `panic = "abort"` for this.

## The log

Use `log!`, or `log_repeating!` for anything the control loop could say every second; that one writes the same line at most once a minute. Never log from an audio thread. The window's shell opens `engine.log` when it starts the engine, and keeps the one before as `engine.previous.log`.

## Threads

- **Control** (`control.rs`) owns all running audio. Nothing else starts or stops it.
- **One per connection** (`server.rs`) changes settings, saves them, and wakes control.
- **Levels** (`devices.rs`) reads Pass-Thru meters ten times a second, only while a window is asking.
- **Audio threads** belong to macOS. They call `io_proc` and `monitor_proc`.

What they share is in `State` (`state.rs`). Volume, on/off, cables and levels are atomics, so audio threads never wait for a lock.

## Capturing apps

An app is captured from the devices it plays to, with one tap for each of their output streams (`Place::Stream`). `capture_from` in `control.rs` chooses them:

- An app that isn't playing is expected on the default output.
- The control loop looks ten times a second at where captured apps play, because an app that moves to another device is missing from the mix until its capture follows. That rebuilds the mix, which interrupts it briefly.
- A pause, or leaving one of several devices, changes nothing.
- Aggregate and Multi-Output devices, devices we can't identify, and more than 8 streams use `Place::Everywhere`. That captures from every device at once, but macOS adds about 45 ms on the way in and out, and averages all channels. An app that plays on 2 of a device's 64 is then 32 times quieter.

The mixer turns all the channels into left and right: odd ones left, even ones right, without averaging.

## Muting apps

macOS does the muting, through the app's tap (`Tap::update`). It lasts only while we read the tap, so if the engine stops or crashes, the app is heard again.

Without permission macOS gives us silence instead of an error. An app muted then would be heard nowhere. So `make_plan` mutes an app only after sound from it has arrived (`Strip::heard`), which can take a second after audio starts. Turning the source off also unmutes the app. macOS skips a moment of the device's mix at each change, so don't mute and unmute during a recording.

## The control loop

It runs once a second, or at once when a request wakes it:

1. List the devices, apps and virtual devices macOS has now.
2. Give new devices their Pass-Thru, and repeat the routing if the driver lost it.
3. For each device that should be on, make a `Plan`: the device, its microphones, its apps and their channel counts.
4. Compare it with the plan of the running graph. The same: keep it, and update each app's processes. Different: stop the old graph and build a new one.
5. Do the same for monitors, after every mix, because a Bluetooth output can take seconds.
6. Publish a `Snapshot`, which is what the window sees.

Because it always compares what is wanted with what is running, a microphone being unplugged, an app opening or macOS restarting its audio needs no special case. A graph whose callbacks have stopped, or mostly skip time, for 5 seconds (`Pulse`) is rebuilt too. If that doesn't help, the next tries wait longer, up to 80 seconds (`Repairs`).

One order matters. If a mix starts capturing from a Bluetooth output while the same device is already playing to that output, macOS gets stuck: a few callbacks a second, all silent, and no error. So those monitors stop before the mix is rebuilt and start again after it.

Volume, on/off for sources, and cables don't change the plan, so they never interrupt sound.

## Mixing

`audio/mixer.rs` is the only code that touches samples. It allocates nothing, takes no locks and does no I/O.

- Each source is a `Channel`, reading its input streams through its `Strip`.
- Volume and cable changes fade over one block, so they don't click. A replaced cable fades out before the new one fades in.
- Mixes run in blocks of 256 frames instead of Core Audio's usual 512, for less delay (`BLOCK` in `graph.rs`).
- A mono microphone feeds both sides. On a mono output, left and right are blended.
- The result is limited to full scale. The level before that is kept, to say "Too loud".

**Clocks.** Every device has its own clock, and they drift apart. A mix is an aggregate in which the virtual device is the clock; a monitor is one in which the output is. macOS resamples the rest (`drift`).

## Limits

| What | Most | Where |
| --- | --- | --- |
| Devices | 16 | `server.rs`, and the driver |
| Channels in a device | 64 | `server.rs`, `mixer.rs`, and the driver |
| Apps and microphones in a device | 8 | `settings.rs` |
| Monitors of a device | 4 | `settings.rs` |
| Cables of one source or monitor | 128 | `mixer.rs`, and the driver for Pass-Thru |
| Output streams to capture one app from | 8; above that, `Place::Everywhere` | `control.rs` |
| Volume | 200%; the window offers up to 150% | `mixer.rs`, `ui/main.js` |

## Settings

`routes.json` maps each device's UID to its `Route`:

```json
{
  "patchbay.default": {
    "running": true,
    "next_id": 2,
    "pass_added": true,
    "volume": 1.0,
    "sources": [
      { "id": 1, "kind": "monitor", "target": "BuiltInSpeakerDevice", "name": "MacBook Pro Speakers",
        "on": true, "gain": 1.0, "mute": false, "links": [[0, 0], [1, 1]] }
    ]
  }
}
```

- `running`: whether the device is on. Files from before this was saved start off.
- `next_id`: ids are never reused, so an old request can't change a new source.
- `pass_added`: Pass-Thru was added once. If the user removes it, it stays removed.
- `volume`: of the whole device, from 0 to 1. The mixer applies it to sources, and the driver to Pass-Thru, as part of its volume.
- `mute`: keep this app from its normal output while it is captured.
- `links`: the cables, `[from, to]` from 0. Older files have `wires`, with pairs of channels.

The file is replaced in one step, so a crash can't leave half of it. A file that can't be read is kept as `routes.damaged.json`. Names, channel counts and the devices themselves are kept by the driver.

Files from every past version must keep loading. The tests in `settings.rs` have examples.

## Permissions

macOS holds the first use of a microphone or app capture until the user answers, and holds other requests about the same device too. `macos/permissions.rs` avoids freezing:

- **Microphone:** asked for before any audio starts. Until it is answered the device shows a note, and Pass-Thru keeps working. Monitors need it too, because reading a virtual device counts as using a microphone.
- **App capture:** macOS has no way to check it in advance. The engine runs itself again with `--ask-for-app-capture`, and that process waits for the answer instead. The app joins the mix afterwards. It is told process IDs, because Core Audio's own numbers differ between programs. If it fails, the engine tries again every few seconds.

macOS ties both to the app's signature. A build you make yourself has a new one each time, so it may ask again.

## `unsafe` code

It is needed to call macOS, and is mostly in `macos/hal.rs`, the two audio callbacks and the output side of the mixer. `hal.rs` wraps what must be cleaned up (`Tap`, `Aggregate`, `Io`) so that dropping it stops and removes it. Keep the order of the fields in `Graph` and `MonitorGraph`: Rust drops them in that order, and sound must stop before its device goes away.

## Adding a kind of setting

1. Add the field to `Request` and handle it in `handle` (`server.rs`).
2. Add it to `Route` or `Source` (`settings.rs`), with a default for older files and a test.
3. If audio has to be rebuilt when it changes, add it to the `Plan`. If not, make it an atomic in `Strip`.
4. Return it from `status`, and describe it in [PROTOCOL.md](PROTOCOL.md).
