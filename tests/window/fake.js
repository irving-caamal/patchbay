// Stands in for the engine. `fake.status` is what the page is told; `fake.sent` is what it asked for.
const fake = {
  sent: [],
  login: false,
  loginError: null,
  icons: {},
  iconsAsked: [],
  device: (uid, name, channels) => ({
    uid, name, channels, resizable: true, running: true, active: true, volume: 1, sample_rate: 48000, error: null, note: null,
    out_peak: 0, received_peak: 0, received_peaks: Array(channels).fill(0),
    sources: [{ id: 1, kind: 'pass', target: 'pass', name: 'Pass-Thru', note: null, on: true, gain: 1, peak: 0, peaks: Array(channels).fill(0), wires: [[0, 0], [1, 1]] }],
    monitors: [{ id: 2, kind: 'monitor', target: 'o', name: 'Speakers', note: null, on: true, active: true, gain: 1, peak: 0, wires: [[0, 0]] }],
  }),
  reset() {
    fake.sent = [];
    fake.status = {
      driver: true, apps: [{ key: '/A.app', name: 'App A', playing: true }], mics: [{ uid: 'm', name: 'Mic', channels: 1 }],
      outputs: [{ uid: 'o', name: 'Speakers', channels: 2 }, { uid: 'p', name: 'Phones', channels: 2 }],
      devices: [fake.device('a', 'First', 4), fake.device('b', 'Second', 2)],
    };
  },
};
fake.reset();
window.fake = fake;
window.__TAURI__ = { core: { invoke: async (command, { req, set, path } = {}) => {
  if (command === 'icon') {
    fake.iconsAsked.push(path);
    return fake.icons[path] ?? null;
  }
  if (command === 'at_login') {
    if (fake.loginError) throw fake.loginError;
    if (set !== null) fake.login = set;
    return fake.login;
  }
  if (Object.keys(req).length) fake.sent.push(req);
  return structuredClone(fake.status);
} } };
