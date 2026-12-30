// The window's page. It draws the engine's status ten times a second and sends what the
// user changes. docs/FRONTEND.md explains how; docs/PROTOCOL.md lists the status fields.
// In here `s` is the whole status, `d` the device on screen and `src` a source or monitor.
const $ = s => document.querySelector(s);
const call = req => window.__TAURI__.core.invoke('engine', { req });
// selected: UID on screen. status: the last one. device: its part about that device. held: an error to keep showing until heldUntil.
let selected = null, status = null, device = null, busy = false, menuOpen = false, removing = 0, held = '', heldUntil = 0;

// Apps that were already using a device can keep its old channel count.
const counted = new Map(); // device -> channel count last shown
let recounted = null, recountedUntil = 0;

const cards = new Map(); // source or monitor id -> its elements
let cardsFor = null;

// Creates an element with properties and children.
const el = (tag, props = {}, ...kids) => {
  const e = Object.assign(document.createElement(tag), props);
  e.append(...kids);
  return e;
};

// A button that opens a menu of things to add. Not a <select>, which can't show icons.
// `offers` returns its groups, read each time it opens: [kind, label, [[target, name, detail]]].
function picker(button, offers) {
  const box = el('div', { className: 'picker', popover: 'auto' });
  box.setAttribute('role', 'menu');
  box.setAttribute('aria-label', button.textContent);
  button.after(box);
  button.popoverTargetElement = box;
  button.setAttribute('aria-haspopup', 'menu');
  const item = (kind, [target, name, detail]) => {
    const b = el('button', { title: name }, picture({ kind, target }), el('span', { textContent: name }), ...(detail ? [el('small', { textContent: detail })] : []));
    b.setAttribute('role', 'menuitem');
    b.onclick = () => { box.hidePopover(); set({ add: { kind, target } }); };
    return b;
  };
  box.addEventListener('beforetoggle', e => {
    if (e.newState !== 'open') return;
    const groups = device ? offers(status, device).filter(g => g[2].length) : [];
    box.replaceChildren(...groups.flatMap(([kind, label, items]) => [el('h3', { textContent: label }), ...items.map(i => item(kind, i))]));
    if (!groups.length) box.append(el('p', { textContent: 'Nothing else to add.' }));
    const r = button.getBoundingClientRect();
    Object.assign(box.style, { left: `${r.left}px`, top: `${r.bottom + 4}px`, width: `${r.width}px`, maxHeight: `${innerHeight - r.bottom - 16}px` });
  });
  box.addEventListener('toggle', e => { if (e.newState === 'open') box.querySelector('button')?.focus(); });
  // Arrows move, and a letter goes to the next name that starts with it.
  box.onkeydown = e => {
    const all = [...box.querySelectorAll('button')], at = all.indexOf(document.activeElement);
    const next = { ArrowDown: at + 1, ArrowUp: at - 1, Home: 0, End: all.length - 1 }[e.key];
    let to = next === undefined ? null : all[(next + all.length) % all.length];
    if (e.key.length === 1 && e.key !== ' ' && !e.metaKey && !e.ctrlKey) {
      to = [...all.slice(at + 1), ...all.slice(0, at + 1)].find(b => b.title.toLowerCase().startsWith(e.key.toLowerCase()));
    }
    if (to) { e.preventDefault(); to.focus(); }
  };
  addEventListener('resize', () => { if (box.matches(':popover-open')) box.hidePopover(); });
}

// What this device does not use yet.
const unused = (d, kind, items) => items.filter(i => ![...d.sources, ...d.monitors].some(x => x.kind === kind && x.target === i[0]));
const named = list => list.map(x => [x.uid, x.name]);
picker($('#add'), (s, d) => [
  ['app', 'Apps', unused(d, 'app', s.apps.map(a => [a.key, a.name, a.playing && 'playing']))],
  ['mic', 'Microphones', unused(d, 'mic', named(s.mics))],
  ['pass', 'Sound that apps play to this device', s.driver ? unused(d, 'pass', [['pass', 'Pass-Thru']]) : []],
]);
picker($('#addmonitor'), (s, d) => [['monitor', 'Outputs', unused(d, 'monitor', named(s.outputs))]]);

const chName = ch => `${ch + 1}${[' (L)', ' (R)'][ch] ?? ''}`;

// Dots. `end` says where one is: a source, the device's in or out side, or a monitor.
const ports = new Map();
const portKey = (end, id, ch) => `${end}:${id}:${ch}`;
// Creates a dot and remembers it, replacing any before it at the same place.
function port(end, id, ch) {
  const p = el('button', { className: 'port' });
  p.at = { end, id, ch };
  p.setAttribute('aria-label', `${{ src: 'Source', in: 'Device input', out: 'Device output', mon: 'Monitor' }[end]} channel ${ch + 1}`);
  ports.set(portKey(end, id, ch), p);
  return p;
}
// Drops dots that are about to be removed from the page.
function forget(test) {
  for (const [k, p] of ports) if (test(p.at)) ports.delete(k);
}

// How many channels a card's own side has.
function cardChannels(src, s, d) {
  if (src.kind === 'pass') return d.channels;
  if (src.kind === 'app') return 2;
  const known = (src.kind === 'mic' ? s.mics : s.outputs).find(x => x.uid === src.target)?.channels;
  // While something is disconnected, offer the channels it already uses.
  if (!known) return Math.max(2, ...src.wires.map(w => w[src.kind === 'monitor' ? 1 : 0] + 1));
  // Headphones turn mono during calls. Both sides are then blended, so keep both dots.
  return src.kind === 'monitor' ? Math.max(2, known) : known;
}

// The channel rows of a source or monitor. Long lists start shortened.
function cardPorts(c, src, s, d) {
  const mon = src.kind === 'monitor', count = cardChannels(src, s, d);
  const used = Math.max(0, ...src.wires.map(w => w[mon ? 1 : 0] + 1));
  const some = Math.min(count, Math.max(8, used)), long = count > 16 && some < count;
  const shown = long && !c.all ? some : count, sig = `${shown} ${count}`;
  c.count = count;
  if (c.wires.dataset.sig === sig) return;
  c.wires.dataset.sig = sig;
  forget(a => a.id === src.id);
  const rows = [...Array(shown).keys()].map(ch => {
    const name = el('span', { textContent: chName(ch) }), dot = port(mon ? 'mon' : 'src', src.id, ch);
    if (src.kind === 'pass') return el('li', { className: 'row pass' }, name, el('div', { className: 'meter' }, el('i')), dot);
    return el('li', { className: 'row' }, ...(mon ? [dot, name] : [name, dot]));
  });
  const more = el('button', { className: 'more', textContent: c.all ? 'Show fewer' : `Show all ${count}`, hidden: !long });
  more.onclick = () => { c.all = !c.all; set({}); };
  c.wires.replaceChildren(...rows, more);
}

// The device in the middle: its channel count, volume, levels and both sides' dots.
function deviceCard(s, d) {
  const menu = $('#channels'), sig = JSON.stringify([d.uid, d.channels]);
  if (!menuOpen && menu.dataset.sig !== sig) {
    menu.dataset.sig = sig;
    const counts = [2, 4, 6, 8, 10, 12, 14, 16, 18, 20, 24, 32, 64];
    if (!counts.includes(d.channels)) counts.push(d.channels);
    menu.replaceChildren(...counts.sort((a, b) => a - b).map(n => new Option(n, n)));
    menu.value = d.channels;
  }
  if (document.activeElement !== $('#volume')) $('#volume').value = Math.round(d.volume * 100);
  $('#volpct').textContent = $('#volume').value + '%';
  menu.disabled = !d.resizable;
  $('#olddriver').hidden = !s.driver || d.resizable;
  const ul = $('#received');
  if (ul.children.length !== d.received_peaks.length) {
    forget(a => a.id === '');
    ul.replaceChildren(...d.received_peaks.map((_, ch) => el('li', { className: 'row' },
      port('in', '', ch), el('span', { textContent: chName(ch) }), el('div', { className: 'meter' }, el('i')), port('out', '', ch))));
  }
  d.received_peaks.forEach((p, i) => meter(ul.children[i].querySelector('i'), p));
}

// Cables
const cables = new Map(); // key -> its drawn cable
let picked = null, dragging = false, pointer = [0, 0], chosen = null, loose = null;
const svg = (tag, cls) => {
  const e = document.createElementNS('http://www.w3.org/2000/svg', tag);
  e.setAttribute('class', cls);
  return e;
};
const cardsOf = d => [...d.sources, ...d.monitors];
// Names one cable of the device on screen.
const wireKey = (id, w) => `${id}:${w[0]}:${w[1]}`;
// The two dots a cable joins, left to right. A mono microphone has one dot for both sides.
function endsOf(src, [from, to]) {
  if (src.kind === 'monitor') return [ports.get(portKey('out', '', from)), ports.get(portKey('mon', src.id, to))];
  if (src.kind === 'mic' && from === 1 && cards.get(src.id)?.count === 1) from = 0;
  return [ports.get(portKey('src', src.id, from)), ports.get(portKey('in', '', to))];
}
// The middle of a dot, measured from the board.
function spot(p, box) {
  const r = p.getBoundingClientRect();
  return [r.left + r.width / 2 - box.left, r.top + r.height / 2 - box.top];
}
function curve([x1, y1], [x2, y2]) {
  const bend = Math.max(24, Math.abs(x2 - x1) / 2);
  return `M${x1} ${y1}C${x1 + bend} ${y1} ${x2 - bend} ${y2} ${x2} ${y2}`;
}
const attr = (e, name, v) => { if (e.getAttribute(name) !== v) e.setAttribute(name, v); };

// Whether sound can flow through a card's cables now. Pass-Thru works even while audio is off.
const carries = (src, d) => src.on && (src.kind === 'monitor' ? src.active : src.kind === 'pass' || d.active);

// Places every cable by its dots, and marks dots as used, picked or possible to connect.
// Call it after anything moves.
function drawCables() {
  if (!device) return;
  const box = $('#board').getBoundingClientRect(), seen = new Set(), plugged = new Set();
  let middle = null;
  for (const src of cardsOf(device)) {
    for (const w of src.wires) {
      const [a, b] = endsOf(src, w);
      if (!a?.isConnected || !b?.isConnected) continue;
      const key = wireKey(src.id, w);
      let c = cables.get(key);
      if (!c) {
        c = { g: svg('g', 'cable'), hit: svg('path', 'hit'), line: svg('path', 'line') };
        c.g.append(c.hit, c.line);
        c.hit.onclick = () => { chosen = chosen === key ? null : key; drawCables(); };
        cables.set(key, c);
        $('#cables').append(c.g);
      }
      seen.add(key);
      plugged.add(a).add(b);
      const p = spot(a, box), q = spot(b, box), path = curve(p, q);
      attr(c.hit, 'd', path);
      attr(c.line, 'd', path);
      attr(c.g, 'class', `cable${carries(src, device) ? ' live' : ''}${chosen === key ? ' chosen' : ''}`);
      if (chosen === key) middle = [(p[0] + q[0]) / 2, (p[1] + q[1]) / 2];
    }
  }
  for (const [key, c] of cables) if (!seen.has(key)) { c.g.remove(); cables.delete(key); }
  if (!middle) chosen = null;
  $('#cut').hidden = !middle;
  if (middle) Object.assign($('#cut').style, { left: `${middle[0]}px`, top: `${middle[1]}px` });
  if (picked && !picked.isConnected) picked = null;
  for (const p of ports.values()) {
    p.classList.toggle('plugged', plugged.has(p));
    p.classList.toggle('picked', p === picked);
    p.classList.toggle('fits', !!picked && fits(picked, p));
  }
  document.body.classList.toggle('patching', !!picked);
  if (!loose) $('#cables').append(loose = svg('path', 'loose'));
  loose.style.display = picked ? '' : 'none';
  if (picked) {
    const at = spot(picked, box), to = [pointer[0] - box.left, pointer[1] - box.top];
    attr(loose, 'd', ['src', 'out'].includes(picked.at.end) ? curve(at, to) : curve(to, at));
  }
}

// Which side each side connects to.
const mates = { src: 'in', in: 'src', out: 'mon', mon: 'out' };
const fits = (a, b) => mates[a.at.end] === b.at.end;
// The dot to connect at a place. Anywhere on its row counts, so aiming is easy.
function portAt(x, y) {
  const e = document.elementFromPoint(x, y), row = e?.closest('.row');
  return e?.closest('.port') ?? (row && picked ? [...row.querySelectorAll('.port')].find(p => fits(picked, p)) : null) ?? null;
}
function rewire(src, wires) {
  src.wires = wires; // so that a quick second change builds on this one
  set({ source: src.id, wires });
}
// Joins two dots, in either order. If they are joined already, selects that cable.
function connect(a, b) {
  const card = a.at.id === '' ? b.at : a.at, dev = a.at.id === '' ? a.at : b.at;
  const src = cardsOf(device).find(x => x.id === card.id);
  if (!src) return;
  const [p, q] = src.kind === 'monitor' ? [a, b].sort((m, n) => (m.at.end === 'mon') - (n.at.end === 'mon')) : [a, b].sort((m, n) => (m.at.end === 'in') - (n.at.end === 'in'));
  const old = src.wires.find(w => { const e = endsOf(src, w); return e[0] === p && e[1] === q; });
  if (old) chosen = wireKey(src.id, old);
  else rewire(src, [...src.wires, src.kind === 'monitor' ? [dev.ch, card.ch] : [card.ch, dev.ch]]);
}
// Removes the selected cable.
function unplug() {
  const src = device && cardsOf(device).find(x => x.wires.some(w => wireKey(x.id, w) === chosen));
  if (src) rewire(src, src.wires.filter(w => wireKey(src.id, w) !== chosen));
  chosen = null;
  drawCables();
}
// Join the picked dot to this one, or pick this one instead.
function use(p) {
  chosen = null;
  if (picked && fits(picked, p)) { connect(picked, p); picked = null; } else picked = picked === p ? null : p;
  drawCables();
}
// Dots can be dragged between, or clicked one after the other.
document.addEventListener('pointerdown', e => {
  if (e.button || e.target.closest?.('#cut, .hit')) return;
  pointer = [e.clientX, e.clientY];
  const p = portAt(...pointer);
  if (p) {
    e.preventDefault();
    const before = picked;
    use(p);
    dragging = picked === p && before !== p;
  } else if (picked || chosen) { picked = chosen = null; drawCables(); }
});
document.addEventListener('pointermove', e => {
  pointer = [e.clientX, e.clientY];
  if (picked) drawCables();
});
document.addEventListener('pointerup', e => {
  if (!dragging) return;
  dragging = false;
  const p = portAt(e.clientX, e.clientY);
  if (p === picked) return; // a click: wait for the second dot
  if (p && picked && fits(picked, p)) connect(picked, p);
  picked = null;
  drawCables();
});
document.addEventListener('pointercancel', () => { dragging = false; picked = null; drawCables(); });
// Enter or Space on a dot, which arrive as clicks without a pointer.
document.addEventListener('click', e => { if (!e.detail && e.target.classList?.contains('port')) use(e.target); });
document.addEventListener('keydown', e => {
  if (e.key === 'Escape' && (picked || chosen)) { picked = chosen = null; dragging = false; drawCables(); }
  if ((e.key === 'Delete' || e.key === 'Backspace') && chosen && !e.target.matches?.('#name')) { e.preventDefault(); unplug(); }
});
$('#cut').onclick = unplug;
// Long lists scroll when a cable is held near the top or bottom.
setInterval(() => {
  if (!dragging || !picked) return;
  const m = $('main'), r = m.getBoundingClientRect(), y = pointer[1];
  const by = y < r.top + 60 ? -10 : y > r.bottom - 30 ? 10 : 0;
  if (by) { m.scrollTop += by; drawCables(); }
}, 16);
new ResizeObserver(drawCables).observe($('#board'));

// App icons, by the app's path. Each is asked for once: they are large, so they are not in the status.
const icons = new Map();
function appIcon(path) {
  if (!icons.has(path)) icons.set(path, window.__TAURI__.core.invoke('icon', { path }).catch(() => null));
  return icons.get(path);
}
// The picture on a card: a symbol from the style sheet, which an app's own icon replaces.
function picture(src) {
  const box = el('span', { className: `icon ${src.kind}` });
  box.setAttribute('aria-hidden', 'true');
  if (src.kind === 'app') {
    appIcon(src.target).then(image => {
      if (!image) return;
      box.replaceChildren(el('img', { src: image, alt: '', draggable: false }));
      box.classList.add('own');
    });
  }
  return box;
}

// Creates the card of a source or monitor. `strips` keeps it up to date.
function newCard(src) {
  const c = {
    name: el('b', { textContent: src.name, title: src.name }),
    on: el('input', { type: 'checkbox' }),
    x: el('button', { className: 'x', textContent: '×', title: 'Remove' }),
    bar: el('i'),
    vol: el('input', { type: 'range', min: 0, max: 150 }),
    pct: el('output'),
    why: el('p', { className: 'why' }),
    mute: el('input', { type: 'checkbox' }),
    wires: el('ul', { className: 'wires' }),
    all: false,
    silentSince: 0,
    heard: false,
  };
  c.vol.setAttribute('aria-label', `${src.name} volume`);
  c.x.setAttribute('aria-label', `Remove ${src.name}`);
  const source = src.id;
  c.on.onchange = () => set({ source, on: c.on.checked });
  c.vol.oninput = () => set({ source, gain: c.vol.value / 100 });
  c.vol.onpointerup = () => c.vol.blur();
  c.mute.onchange = () => set({ source, mute: c.mute.checked });
  c.x.onclick = () => set({ source, remove_source: true });
  c.li = el('li', {}, el('article', {},
    el('div', { className: 'top' }, picture(src), c.name, el('label', { className: 'on' }, c.on, ' On'), c.x),
    el('div', { className: 'meter' }, c.bar),
    el('div', { className: 'vol' }, c.vol, c.pct),
    ...(src.kind === 'app' ? [el('label', { className: 'mute', title: 'While audio is on, you hear this app only through this device and its monitors.' }, c.mute, ' Mute its normal output')] : []),
    c.wires,
    c.why));
  return c;
}

// Returns what to tell the user about a card, and whether it is only a hint.
function advice(c, src, s, d) {
  if (src.note) return [src.note, false];
  if (!src.wires.length) return ['Not connected. Drag from one of its dots to a channel of the device.', true];
  const lost = src.wires.filter(w => w[src.kind === 'monitor' ? 0 : 1] >= d.channels).length;
  if (lost) return [`${lost} ${lost > 1 ? 'cables use channels' : 'cable uses a channel'} this device no longer has. Raise its channel count to get ${lost > 1 ? 'them' : 'it'} back.`, true];
  if (src.kind === 'pass') return [d.active ? '' : 'Carries what apps play to this device, even while audio is off here.', true];
  if (src.kind === 'monitor') return [src.on ? '' : 'Switch on to listen. Use headphones if a microphone is in the mix.', true];
  const playing = src.kind === 'app' && s.apps.some(a => a.key === src.target && a.playing);
  // Once heard, silence only means that the app is quiet.
  c.heard ||= src.peak >= 1e-5;
  const silent = !c.heard && d.active && playing && src.on && src.gain > 0 && src.peak < 1e-5;
  c.silentSince = silent ? c.silentSince || Date.now() : 0;
  return [silent && Date.now() - c.silentSince > 4000
    ? 'No sound has arrived yet. If you can hear this app, allow Patchbay in System Settings, Privacy & Security, Screen & System Audio Recording, then stop and start audio.' : '', false];
}

// Adds, updates and removes the cards to match the status.
function strips(s, d) {
  if (cardsFor !== d.uid) {
    cardsFor = d.uid;
    cards.clear();
    ports.clear();
    $('#received').replaceChildren();
    picked = chosen = null;
    $('#sources').replaceChildren();
    $('#monitors').replaceChildren();
  }
  const all = cardsOf(d);
  for (const [id, c] of cards) {
    if (!all.some(x => x.id === id)) { c.li.remove(); cards.delete(id); forget(a => a.id === id); }
  }
  for (const src of all) {
    let c = cards.get(src.id);
    if (!c) {
      const ul = src.kind === 'monitor' ? $('#monitors') : $('#sources');
      cards.set(src.id, c = newCard(src));
      ul.append(c.li);
      if (ul.children.length > 1) c.li.scrollIntoView({ block: 'nearest' });
    }
    meter(c.bar, src.peak);
    cardPorts(c, src, s, d);
    if (src.kind === 'pass') c.wires.querySelectorAll('.meter i').forEach((m, ch) => meter(m, src.peaks[ch] ?? 0));
    c.on.checked = src.on;
    c.mute.checked = !!src.mute;
    c.li.classList.toggle('live', !!src.active);
    if (document.activeElement !== c.vol) c.vol.value = Math.round(src.gain * 100);
    c.pct.textContent = c.vol.value + '%';
    const [why, hint] = advice(c, src, s, d);
    if (c.why.textContent !== why) c.why.textContent = why;
    c.why.hidden = !why;
    c.why.classList.toggle('hint', hint);
  }
  $('#nosources').hidden = d.sources.length > 0;
  $('#nomonitors').hidden = d.monitors.length > 0;
}

// -60 dB to 0 dB
const level = p => p > 0.001 ? Math.min(1, 1 + 20 * Math.log10(p) / 60) : 0;
const meter = (el, p) => { el.style.transform = `scaleX(${level(p)})`; };

// The devices on the left.
function list(s) {
  const ul = $('#devices'), sig = JSON.stringify(s.devices.map(d => [d.uid, d.name]));
  if (ul.dataset.sig !== sig) {
    ul.dataset.sig = sig;
    ul.replaceChildren(...s.devices.map(d => {
      const li = document.createElement('li'), b = document.createElement('button'), t = document.createElement('span');
      t.textContent = d.name;
      b.dataset.uid = d.uid;
      b.append(t);
      b.onclick = () => { $('#name').blur(); selected = d.uid; disarm(); set({}); };
      li.append(b);
      return li;
    }));
  }
  for (const b of ul.querySelectorAll('button')) {
    const d = s.devices.find(d => d.uid === b.dataset.uid);
    b.classList.toggle('live', d.active);
    b.title = d.active ? 'Audio on' : 'Audio off';
    b.setAttribute('aria-current', d.uid === selected);
  }
}

// Notices when a device's channel count changes, whoever changed it.
function watchCounts(s) {
  for (const d of s.devices) {
    if (counted.has(d.uid) && counted.get(d.uid) !== d.channels) { recounted = d.uid; recountedUntil = Date.now() + 30000; }
    counted.set(d.uid, d.channels);
  }
}

// Draws one status.
function show(s) {
  watchCounts(s);
  status = s;
  if (s.created) selected = s.created;
  if (!s.devices.some(d => d.uid === selected)) { selected = s.devices[0]?.uid ?? null; disarm(); }
  device = s.devices.find(d => d.uid === selected) ?? null;
  list(s);
  $('#new').disabled = !s.driver;
  $('#nodriver').hidden = s.driver || !device;
  $('#empty').hidden = !!device;
  $('#empty p').textContent = s.driver ? 'No devices yet. Create one, then choose what it should carry.' : 'Install the Patchbay driver or BlackHole to begin.';
  $('#panel').hidden = !device;
  if (s.request_error) { held = s.request_error; heldUntil = Date.now() + 5000; }
  if (!device) return;
  const d = device;
  document.body.classList.toggle('live', d.active);
  $('#name').disabled = $('#remove').disabled = !s.driver;
  if (document.activeElement !== $('#name')) $('#name').value = d.name;
  $('#power').textContent = d.running ? 'Stop audio' : 'Start audio';
  $('#power').setAttribute('aria-pressed', d.running);
  $('#state').textContent = d.active ? `Running at ${d.sample_rate / 1000} kHz. Closing this window keeps audio on.` : d.running ? 'Starting…' : 'Audio is off';
  strips(s, d);
  $('#output').textContent = d.name;
  deviceCard(s, d);
  drawCables();

  const loud = d.out_peak > 1 ? 'Too loud: the mix is being cut off. Turn a source down.' : '';
  const reopen = recounted === d.uid && Date.now() < recountedUntil
    ? `Now ${d.channels} channels. If an app was already using this device, quit it and open it again so it sees them all.` : '';
  const note = (Date.now() < heldUntil && held) || d.error || d.note || loud || reopen;
  if ($('#note').textContent !== note) $('#note').textContent = note;
  $('#tip').hidden = !!note;
}
const fail = e => { $('#note').textContent = String(e); $('#tip').hidden = true; };
// Settings always go to the device on screen.
const set = req => call(Object.keys(req).length ? { device: selected, ...req } : {}).then(show, fail);

$('#power').onclick = () => set({ running: !device.running });
$('#new').onclick = async () => {
  const names = new Set([...document.querySelectorAll('#devices span')].map(e => e.textContent));
  let name = 'New device', n = 2;
  while (names.has(name)) name = `New device ${n++}`;
  await call({ create: name }).then(show, fail);
  $('#name').focus();
  $('#name').select();
};
$('#name').onkeydown = e => {
  if (e.key === 'Escape') { e.target.value = device.name; e.target.blur(); }
  if (e.key === 'Enter') e.target.blur();
};
$('#name').onblur = e => {
  const rename = e.target.value.trim();
  if (device && rename && rename !== device.name) set({ rename });
};
// Removing takes a second click, because apps using the device will lose it.
function disarm() { clearTimeout(removing); removing = 0; $('#remove').textContent = 'Remove device'; }
$('#remove').onclick = () => {
  if (removing) { disarm(); set({ remove: true }); return; }
  $('#remove').textContent = 'Click again to remove';
  removing = setTimeout(disarm, 4000);
};
$('#volume').oninput = e => set({ volume: e.target.value / 100 });
$('#volume').onpointerup = e => e.target.blur();
$('#channels').onchange = e => set({ channels: +e.target.value });
// Turns Start at login on or off, or with null only reads it.
const atLogin = async set => {
  const box = $('#login input');
  try { box.checked = await window.__TAURI__.core.invoke('at_login', { set }); }
  catch (e) { if (set !== null) box.checked = !set; held = String(e); heldUntil = Date.now() + 5000; }
};
$('#login input').onchange = e => atLogin(e.target.checked);
atLogin(null);
const onSelect = (type, open) => document.addEventListener(type, e => { if (e.target.matches?.('select')) menuOpen = open; }, true);
onSelect('pointerdown', true);
onSelect('keydown', true);
// The page gets no pointer events until a menu closes.
onSelect('focusout', false);
onSelect('change', false);
document.addEventListener('pointermove', () => { menuOpen = false; });
setInterval(async () => {
  if (busy) return;
  busy = true;
  try { show(await call({})); } catch (e) { fail(e); }
  busy = false;
}, 100);
