# Changelog

## Unreleased

- Apps can be muted on their normal output while a device captures them, so you don't hear them twice.
- Each device has a volume for everything it delivers.
- Devices you left on start again when Patchbay does. **Start at login** does that after a restart of the Mac, without opening the window.
- If the audio process crashes, it starts again by itself, even with the window closed.
- The log has times, keeps the previous run, and no longer fills up with one repeated line.
- Fixed: capturing an app could wait forever for a permission that macOS never asked for.
- Dots no longer show over the headings while scrolling.
- After a channel count change, the window says to reopen apps that were already using the device. Logic Pro can keep the old count until then.

## 0.6.0

First public version.

- Virtual devices with 2 to 64 channels, sources, monitors, Pass-Thru and single-channel cables.
- Devices change their channel count without disconnecting apps.
- One command each to install, update and remove.
