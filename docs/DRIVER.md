# The driver

`Patchbay.driver` is an AudioServerPlugIn: macOS loads it in one of its own audio processes. It provides the virtual devices and Pass-Thru, and works without the rest of Patchbay.

**A bug here can stop all sound on the Mac.** Read [the rules](#rules) before changing anything.

## Files

| File | What |
| --- | --- |
| `src/PatchbayDriver.cpp` | the devices, their list, and talking to macOS |
| `src/PassThru.hpp` | routing one app's sound between channels, and the level meters |
| `src/LoopbackRing.hpp` | the memory between what is played and what is recorded |
| `test/host.cpp` | stands in for macOS's audio service |
| `vendor/libASPL` | the library that implements the plug-in interface; unchanged |

## Classes in `PatchbayDriver.cpp`

| Class | Role |
| --- | --- |
| `Manager` | Owns the device list: reads it, applies it and stores it |
| `VirtualDevice` | One device: its name, formats, sample rate and channel count |
| `Loopback` | The sound of one device |
| `DeviceStream` | A stream whose rate always matches its device, also when macOS puts back a saved format |
| `App` | One app using a device, and the routing its last sound had |
| `AsyncHost` | Queues calls to macOS, so that the driver never waits for it |

## The path of a sample

1. An app plays to the device. macOS calls `OnWriteClientOutput` with that app's sound alone.
2. Its level is measured, and `PassThru` adds it to the ring at its sample time: between channels, at the chosen volume. A change fades over one block.
3. An app recording the device calls `OnReadClientInput`, which returns the sum for that time. Anything else is silence.

**The driver does the mixing** (`EnableMixing = false`, macOS's `MixOutput` step), because macOS lets other programs capture an app from the same buffer that the driver is given. Routing used to happen in that buffer, in `ProcessOutput`. So an app that played to a device with Pass-Thru off was captured as silence, by every device. Now the buffer is only read. A test checks that.

Apps use blocks of different sizes, so `LoopbackRing::Mix` clears each part of the ring before the first app adds to it, and later apps add to the same part.

The engine's own sound skips step 2. Its process is `own` in the device list.

The ring holds 65,536 frames. Devices are 32-bit float, at 44.1, 48, 88.2 or 96 kHz.

## The device list

The custom property `pbdv` is an array with one dictionary for each device:

| Key | Meaning |
| --- | --- |
| `uid` | starts with `patchbay.` and never changes |
| `name` | what apps show |
| `channels` | an even number from 2 to 64; stereo if missing |
| `thru` | Pass-Thru cables, each `from << 8 \| to`; straight across if missing |
| `gain` | Pass-Thru volume in thousandths, from 0 to 4000 |
| `own` | the process whose sound is never rerouted |

Setting it replaces the whole list. **Any program can set it**, so `Parse` checks everything and refuses the whole list if one part is wrong. macOS stores the list for the driver, so devices survive a restart.

`pbpk` returns `{uid: [level, ...]}`: the loudest sample in each channel since the last read, in thousandths.

`hal::driver` in the engine is the other side of both.

## Rules

1. **Never wait for macOS while it may be waiting for the driver.** This froze all sound once: a device was arriving while the list was being stored. Calls to macOS go through `AsyncHost`. Work that calls back into macOS runs on `Manager`'s queue, never inside a property call.
2. **Change a device's structure only inside `RequestConfigurationChange`.** macOS stops the sound, lets the change run, and starts it again. It may also refuse the change or take its time, and the device may be removed meanwhile.
3. **Keep audio callbacks short.** No allocation, logging or waiting for macOS. `Loopback` has one lock, held only to copy the settings or one block of sound. Don't do anything slow under it.
4. **Never hold `Manager`'s lock while calling macOS.**
5. **Keep reading older lists.** A list without the newer keys must work.

## Why C++

macOS defines the plug-in as a C interface, and libASPL already implements most of it, in C++. A version in Rust would need that part written again, mostly as `unsafe` code, in the place where mistakes cost the most. Reconsider if libASPL stops working on a new macOS, or if this code grows a lot.

## Installing and recovering

`driver/install.sh` copies the driver to `/Library/Audio/Plug-Ins/HAL` and restarts the audio service, which stops all sound for a few seconds. It needs `sudo`, and the main `install.sh` runs it only when the driver changed. The downloadable installer does the same with the scripts in `installer/driver`.

If sound is stuck, `sudo driver/recover.sh` records what the audio service was waiting for in `driver/diagnostics/`, removes the driver and restarts sound. Attach those files to an issue.
