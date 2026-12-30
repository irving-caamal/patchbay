# Patchbay

Route sound between apps, microphones and outputs on your Mac, with virtual audio devices you wire up yourself. Free and open source, for people who want an alternative to Loopback.

> **Early release.** It works on the author's Mac, but few others have used it. Patchbay installs a system audio driver, so try it on a project you have saved before you rely on it. See [what hasn't been tested](#not-tested-yet).

## What it does

- **Virtual devices** with 2 to 64 channels, up to 16 of them. Any app can play to them or record from them.
- **Sources:** mix up to 8 apps, microphones and other inputs into each device, each with its own volume and on/off switch. Mute an app's normal output if you only want to hear it through the device.
- **Pass-Thru:** sound that apps play to the device, connected straight across. Move, cut or blend any channel.
- **Monitors:** hear any channels of the device on up to 4 headphones, speakers or other outputs.
- **One volume** for the whole device.
- **Single-channel cables:** connect any channel to any channel by dragging.
- **Channel counts can change while apps play**, with a pause of about a quarter of a second. Some apps, such as Logic Pro, may need reopening to use the new channels.
- Audio keeps running when you close the window, and devices you left on come back on the next time Patchbay starts.
- **Start at login**, if you turn it on, brings your sound back after a restart without opening the window.

Patchbay makes no network connections and collects nothing.

## Install

You need macOS 14.2 or later.

**Download** the installer (`.pkg`) from the [latest release](https://github.com/irving-caamal/patchbay/releases/latest) and open it. If no release is listed yet, build it yourself as below.

The installer isn't signed with a paid Apple Developer account, so macOS blocks it the first time. Click **Done**, because **Move to Trash** deletes the installer. Then, to allow it, go to *System Settings → Privacy & Security*, scroll down to the message about Patchbay and choose **Open Anyway**.

**Or build it yourself.** You need [Rust](https://rustup.rs) and Apple's command line tools (`xcode-select --install`).

```sh
git clone https://github.com/irving-caamal/patchbay.git
cd patchbay
./install.sh
```

The first build takes a few minutes. Installing the driver needs your password and stops all sound for a few seconds, so save your work and quit audio apps first.

macOS asks for microphone access the first time you turn a device on, and for audio recording the first time you add an app. Patchbay reads its own devices the way a microphone is read, so it needs the first one even if you don't use a microphone. Pass-Thru works without either.

**Update:** open the newer installer, or `git pull` and `./install.sh` again. macOS may ask for microphone and audio permission again after an update.

**Remove:** run `/Applications/Patchbay.app/Contents/Resources/tools/uninstall.sh` in Terminal, or `./uninstall.sh` from the patchbay folder. Add `--settings` to delete your settings too.

## Moving from Loopback

Patchbay can't read Loopback's settings, but you can rebuild a device by hand. Both can be installed at the same time, so keep Loopback until you're happy.

| In Loopback | In Patchbay |
| --- | --- |
| New Virtual Device | **New device**, then choose its channel count |
| Pass-Thru source | Already in every new device |
| Application or device source | **Add a source…** |
| Mute when capturing | **Mute its normal output**, on the app |
| Monitors | Add a monitor, then turn it on |
| Dragging between channels | The same, or click one dot and then the other |

Then choose the Patchbay device in your apps, as you did with Loopback's.

Not in Patchbay yet:

- importing Loopback devices

## If something goes wrong

**All sound on the Mac has stopped.** During development, an early version of the driver could freeze macOS's audio service. The cause was found and is now covered by tests. If it ever happens to you, run this in Terminal. It records what was stuck, removes the driver and restarts sound:

```sh
sudo /Applications/Patchbay.app/Contents/Resources/tools/driver/recover.sh
```

Please then [open an issue](https://github.com/irving-caamal/patchbay/issues).

**A source or monitor is silent.** Check *System Settings → Privacy & Security* and allow Patchbay under *Microphone* and *Screen & System Audio Recording*.

**An app sends no sound to some channels after you change the channel count.** The app may still be using the old count. Quit it completely (⌘Q, not only its window) and open it again. This has happened with Logic Pro.

**Everything is silent after restarting the Mac.** Open Patchbay: the devices you left on start again. To skip that step, turn on **Start at login** at the bottom left. If it is on already, check that Patchbay is allowed in *System Settings → General → Login Items & Extensions*.

**An app can't find a device after you change it.** Choose the device again in that app's audio settings.

The log of the audio process is `~/Library/Application Support/Patchbay/engine.log`. The one from the time before is `engine.previous.log`.

## Not tested yet

- Intel Macs, beyond automatic builds and tests
- **Start at login** with a real logout and login
- muting an app when macOS isn't allowed to capture it
- long recording sessions, and sleep and wake
- headphones disconnecting while they are a monitor
- the fix for apps staying silent after they move to Bluetooth headphones that are also a monitor
- how audio apps other than Logic Pro react when a device's channel count changes

Reports about any of these are very welcome.

## How it works

- `driver/`: a Core Audio driver in C++, built on [libASPL](https://github.com/gavv/libASPL). It provides the virtual devices and Pass-Thru.
- `engine/`: a background process in Rust that mixes sources and monitors.
- `ui/` and `app/`: the window, plain HTML and JavaScript in [Tauri](https://tauri.app).

[docs/](docs/README.md) explains each part and how they fit together. See [CONTRIBUTING.md](CONTRIBUTING.md) to work on it.

## Licence

[MIT](LICENSE). libASPL is MIT too; its licences are in `driver/vendor/libASPL`.

Patchbay is an independent project, not affiliated with or endorsed by Rogue Amoeba. Loopback is their product, and well worth buying if you want something polished and supported.
