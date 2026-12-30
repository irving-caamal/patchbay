# The window

Two parts: `app/` is a small Tauri shell in Rust, and `ui/` is the page it shows. The page is plain HTML, CSS and JavaScript, with no framework, packages or build step.

The window holds no audio state of its own. The engine has the truth, and the page draws whatever the last status says.

## The shell: `app/src/main.rs`

| Command from the page | What it does |
| --- | --- |
| `engine(req)` | Sends one request to the engine and returns its reply. If the engine isn't answering, starts it and tries again |
| `at_login(set)` | Turns **Start at login** on or off, or only reads it when `set` is `null` |
| `icon(path)` | Returns the icon of the app at `path` as a PNG `data:` address, or `null`. macOS finds it, so every kind of app works |

**Starting the engine.** `start_engine` keeps a running engine if it has the same version, and otherwise asks it to quit and starts the one beside it in the app. The engine gets its own session (`setsid`), so it outlives the window.

**Closing the window.** If any device is on, the engine keeps running. If none is, the engine is told to quit.

**Starting at login.** The setting is a file in `~/Library/LaunchAgents` that runs the app with `--login`. No window opens. If `routes.json` has a device that was left on, the shell starts the engine and waits for it; otherwise it exits. The file names this copy of the app, so the checkbox shows off if the app was moved.

## The page: `ui/`

`index.html` has the fixed structure, `style.css` the looks in light and dark, and `main.js` everything else. `main.js` goes in this order:

| Section | Main functions | What it does |
| --- | --- | --- |
| Basics | `call`, `el` | Talk to the shell; create elements |
| Menus | `picker`, `unused` | **Add a source** and **Add a monitor**, with icons and without what is already used. Filled when opened |
| Dots | `port`, `cardPorts`, `deviceCard` | One dot for each channel |
| Cables | `drawCables`, `connect`, `unplug`, `rewire` | Draw, add and remove cables |
| Pointer and keys | `use`, `portAt`, event listeners | Dragging, clicking and the keyboard |
| Cards | `picture`, `newCard`, `advice`, `strips` | Sources and monitors, with their icons and messages |
| Status | `list`, `watchCounts`, `show` | Draw one status |
| Controls | `set`, `atLogin`, event listeners | Send what the user does |
| Loop | the last `setInterval` | Asks for the status ten times a second |

### One turn of the loop

1. `call({})` asks for the status. A turn is skipped while the last one is still waiting.
2. `show(status)` picks the selected device and updates the list, cards, menus and cables.
3. A user's change goes through `set({...})`, which adds the selected device. The reply is a full status too, so it is shown at once.

### Rules that keep it smooth

- **Update, don't rebuild.** Elements are kept in `cards`, `ports` and `cables`. A list is only replaced when its signature (`dataset.sig`) changes. Rebuilding ten times a second would break dragging, focus and open menus.
- **Leave open menus alone.** `menuOpen` stops changes to the channel list while it is open, and the Add menus are only filled when they open.
- **Don't fight the user.** The volume slider and the name aren't overwritten while they have focus.
- **Text goes in as text.** Use `textContent`, never `innerHTML`: device and app names come from outside.

### Dots and cables

A dot remembers where it is in `p.at`: `{ end, id, ch }`.

| `end` | Side | Connects to |
| --- | --- | --- |
| `src` | a source | `in` |
| `in` | the device's left side | `src` |
| `out` | the device's right side | `mon` |
| `mon` | a monitor | `out` |

`id` is the card's id, or `''` for the device. `ch` counts from 0, while the screen counts from 1.

Cables are SVG curves over the board. Each has a visible line and a wider invisible one that is easier to click. `drawCables` works out every position from the dots, so call it after anything moves.

To connect: drag between dots, click one and then the other, or use Enter or Space. To remove a cable: click it, then × or Delete. Escape cancels.

### Messages at the bottom

Only one shows at a time. In order of importance:

1. an error from the last request, for 5 seconds
2. the device's `error`
3. the device's `note`
4. "Too loud"
5. the reminder to reopen apps after a channel change, for 30 seconds
6. otherwise, the tip about cables

Messages about a single source or monitor go on its card (`advice`).

## Adding a control

1. Add the element to `index.html` with a label. Everything must work with the keyboard and a screen reader.
2. Send the change with `set({ ... })`. For a new field, follow [PROTOCOL.md](PROTOCOL.md) first.
3. Draw it from the status in `show`, so that it is right after a restart too.
4. Add a test to `tests/window/tests.js`.

## Trying the page without the engine

Serve `ui/` and open it in a browser:

```sh
python3 -m http.server 8765 --bind 127.0.0.1 --directory ui
```

Then define a stand-in in the browser's console. This one shows a single device; [PROTOCOL.md](PROTOCOL.md) lists the fields. Don't call it `status`, which browsers already use for something else.

```js
const fake = { driver: true, apps: [], mics: [], outputs: [], devices: [{
  uid: 'a', name: 'Test', channels: 2, resizable: true, running: true, active: true, sample_rate: 48000,
  error: null, note: null, out_peak: 0, received_peaks: [0, 0], sources: [], monitors: [],
}] };
window.__TAURI__ = { core: { invoke: async cmd => cmd === 'at_login' ? false : structuredClone(fake) } };
```

This touches no audio.
