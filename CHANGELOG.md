# Changelog

## Unreleased

- Apps can be muted on their normal output while a device captures them, so you don't hear them twice.
- Each device has a volume for everything it delivers.
- Devices you left on start again when Patchbay does. **Start at login** does that after a restart of the Mac, without opening the window.
- If the audio process crashes, it starts again by itself, even with the window closed.
- The log has times, keeps the previous run, and no longer fills up with one repeated line.
- Capturing an app adds much less delay, and apps that play on a few channels of a large interface are no longer captured very quietly.
- Apps show their own icon, on their cards and in the **Add a source** menu. Everything else has a symbol.
- Fixed: an app stayed silent after it moved to Bluetooth headphones that Patchbay was already playing to. Not yet confirmed with headphones.
- Audio that gets stuck, not only audio that stops, is noticed and restarted.
- Fixed (driver): an app that played to a Patchbay device could only be captured if that device had Pass-Thru on, and at its volume. Now every device gets the app's own sound.
- Fixed (driver): after the Mac or its audio restarted, a device that was not at 48 kHz could run at one rate while its sound had another, and crackle.
- If an app reaches a device both as a source and through Pass-Thru, its card says so.
- Fixed: capturing an app could wait forever for a permission that macOS never asked for.
- An installer for Apple Silicon and Intel, so you no longer have to build Patchbay yourself. It comes with a script that removes it.
- Dots no longer show over the headings while scrolling.
- After a channel count change, the window says to reopen apps that were already using the device. Logic Pro can keep the old count until then.

## 0.6.0

First public version.

- Virtual devices with 2 to 64 channels, sources, monitors, Pass-Thru and single-channel cables.
- Devices change their channel count without disconnecting apps.
- One command each to install, update and remove.
