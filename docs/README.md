# Documentation

Start with the architecture, then read the part you want to change.

| Document | What it answers |
| --- | --- |
| [ARCHITECTURE.md](ARCHITECTURE.md) | What are the parts, how does sound travel, and why is it built this way? |
| [FRONTEND.md](FRONTEND.md) | How does the window draw itself and send changes? |
| [ENGINE.md](ENGINE.md) | How does the engine mix, save settings and recover? |
| [DRIVER.md](DRIVER.md) | How do the virtual devices work, and what must never be done there? |
| [PROTOCOL.md](PROTOCOL.md) | What can the window ask the engine, and what comes back? |
| [ROADMAP.md](ROADMAP.md) | What comes next, in what order, and when is it done? |
| [TESTING.md](TESTING.md) | What is tested, how, and what isn't? |

To install or use Patchbay, see the [main README](../README.md). To contribute, see [CONTRIBUTING.md](../CONTRIBUTING.md).

## Words used in the code

| Word | Meaning |
| --- | --- |
| Device | a virtual audio device, seen by every app as both an input and an output |
| Source | an app or microphone mixed into a device |
| Monitor | an output that plays a device, so you can hear it |
| Pass-Thru | sound that apps play to a device, routed by the driver |
| Wire, cable | a connection between two single channels |
| Route | everything the user chose for one device |
| Strip | the live controls of one source or monitor: on, volume, cables and level |
| Graph | running audio: one device's mix, or one monitor |
| Plan | what a graph was built from; if the plan changes, the graph is rebuilt |
| Tap | macOS's way to capture another app's sound |
| Aggregate | several Core Audio devices joined into one, so that they share a clock |
