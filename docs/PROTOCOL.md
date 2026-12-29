# Messages between the window and the engine

The engine listens on `~/Library/Application Support/Patchbay/engine.sock`, in a folder only its user can open. Send one JSON object per line; each gets one line back with the full status. A connection can stay open for more requests.

This is internal and may change in any version. A test reads every request example here, so the examples stay valid.

Try it:

```sh
echo '{}' | nc -w 2 -U ~/Library/Application\ Support/Patchbay/engine.sock
```

## Requests

Every field is optional, and unknown fields are refused. Channels count from 0.

Status only:

```json request
{}
```

Create a device. The reply has its UID in `created`:

```json request
{"create": "Podcast"}
```

Change a device. `channels` is even, from 2 to 64. `volume` is from 0 to 1 and covers everything the device delivers:

```json request
{"device": "patchbay.default", "running": true}
{"device": "patchbay.default", "rename": "Show"}
{"device": "patchbay.default", "channels": 18}
{"device": "patchbay.default", "volume": 0.8}
{"device": "patchbay.default", "remove": true}
```

Add a source or monitor. `target` is an app's `key`, or the `uid` of a microphone or output:

```json request
{"device": "patchbay.default", "add": {"kind": "app", "target": "/Applications/Logic Pro.app"}}
{"device": "patchbay.default", "add": {"kind": "mic", "target": "BuiltInMicrophoneDevice"}}
{"device": "patchbay.default", "add": {"kind": "monitor", "target": "BuiltInSpeakerDevice"}}
{"device": "patchbay.default", "add": {"kind": "pass", "target": "pass"}}
```

Change one, by its `id` in the status. `gain` is from 0 to 2, where 1 is unchanged:

```json request
{"device": "patchbay.default", "source": 1, "on": true}
{"device": "patchbay.default", "source": 1, "gain": 0.8}
{"device": "patchbay.default", "source": 1, "mute": true}
{"device": "patchbay.default", "source": 1, "wires": [[16, 0], [17, 1]]}
{"device": "patchbay.default", "source": 1, "remove_source": true}
```

`mute` is for apps only: it keeps the app from its normal output while the device captures it.

`wires` replaces all of its cables, up to 128. Each is `[from, to]`: from the source to the device or, for a monitor, from the device to the output.

Stop the engine. Settings are kept, so devices left on start again with it:

```json request
{"quit": true}
```

## Status

| Field | Meaning |
| --- | --- |
| `version`, `pid` | of the engine |
| `driver` | whether Patchbay's driver is installed; otherwise BlackHole devices are listed |
| `apps` | `key`, `name`, `playing` |
| `mics`, `outputs` | `uid`, `name`, `channels`; outputs also have `virtual` |
| `devices` | see below |
| `created` | UID of the device this request created |
| `request_error` | why this request failed, in words for the user |

Each device:

| Field | Meaning |
| --- | --- |
| `uid`, `name`, `channels` | |
| `resizable` | whether `channels` can change |
| `running` | the user wants it on |
| `volume` | of the whole device, from 0 to 1 |
| `active` | its mix is running now |
| `sample_rate` | in Hz; 0 while off |
| `error`, `note` | for the user: something failed, or something is being waited for |
| `sources`, `monitors` | see below |
| `out_peak` | the mix before limiting; above 1 is too loud |
| `received_peak`, `received_peaks` | what other apps get from the device, overall and by channel |
| `callbacks`, `discontinuities` | audio blocks handled, and gaps noticed |

Each source or monitor has `id`, `kind`, `target`, `name`, `note`, `on`, `gain`, `mute`, `peak` and `wires`. Pass-Thru adds `peaks` by channel. Monitors add `active` and `discontinuities`. Peaks are linear: 1 is full scale.

## The engine and the driver

The driver has two custom Core Audio properties, described at the top of `driver/src/PatchbayDriver.cpp`. `pbdv` is the device list: setting it creates, renames, resizes, routes and removes devices. `pbpk` returns the levels of sound from apps. `hal::driver` in `engine/src/macos/hal.rs` is the only code that uses them.
