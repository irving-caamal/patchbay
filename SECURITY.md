# Security

Please report security problems privately with **Report a vulnerability** on the repository's Security tab, not in a public issue.

Good to know when looking:

- The driver runs inside macOS's audio service. It reads no files and opens no connections; macOS stores its device list.
- The audio process has the microphone and audio recording permissions. It takes commands over a socket in `~/Library/Application Support/Patchbay`, which only your user account can open.
- Any program running as you can use that socket to change your routing, but not to get at recorded sound. As with any virtual device, an app that has microphone permission can record what you route to it.
- Nothing connects to the internet.
