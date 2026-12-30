# Roadmap

The aim: the best free replacement for Loopback, for musicians, podcasters and streamers. Easy enough to use without reading anything, and safe to rely on during a recording.

In order. Each step is finished, tested with real sound and documented before the next.

| | Feature | Why it matters | Done when |
| --- | --- | --- | --- |
| 1 | Mute an app's normal output while capturing it | Otherwise you hear it twice: directly, and through the monitor | It works with sound, and an app is never silent because Patchbay stopped or lacks permission |
| 2 | Volume of the whole device | One control for everything other apps receive | It changes sources and Pass-Thru together, without clicks |
| 3 | Import devices from Loopback | Switching takes a minute instead of an evening | Names, channels, Pass-Thru, apps, inputs, monitors, cables and volumes arrive; anything that can't is listed; Loopback's own file is never changed |
| 4 | Survive real life | Nobody returns to a tool that failed during a show | Sleep and wake, unplugged headphones, sample-rate changes and 8 hours of sound all pass |
| 5 | Say when there is a new version | People stay on old, broken versions | Off until the user agrees, because Patchbay makes no network connections today |

Steps 1 and 2 work with real sound. Still to check: muting when audio capture is not allowed, and a clean switch without the short gap macOS makes now.

To fix: while the Mac sleeps with its lid closed, macOS wakes for a moment every 15 minutes without running any audio. The engine takes that for stuck audio and restarts its graphs each time. It should wait instead.

## Needs something other than code

- **A download that just opens.** macOS blocks apps that aren't signed with a paid Apple Developer account. `package.sh` already builds the installer. Until it can be signed, people have to allow it by hand in System Settings.
- **Trust.** It comes from people using Patchbay on many Macs, and from fixing what they report.

## Not planned

- Effects, equalisers and recording. Other apps do these well, and can use a Patchbay device.
- Windows and Linux. The driver and most of the engine are specific to macOS.
