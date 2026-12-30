// Runs inside the page, after main.js. Each test starts from the same two devices.
const failed = [];
let passed = 0;
const eq = (got, want, what) => {
  if (JSON.stringify(got) !== JSON.stringify(want)) throw new Error(`${what}: got ${JSON.stringify(got)}, wanted ${JSON.stringify(want)}`);
};
const settle = async () => { for (let i = 0; i < 5; i++) await Promise.resolve(); };
const draw = () => show(structuredClone(fake.status));
const note = () => $('#note').textContent;
const dot = (end, id, ch) => ports.get(portKey(end, id, ch));
// Opens a menu afresh and returns the names in it.
const offered = id => {
  const box = $(`${id} + .picker`);
  if (box.matches(':popover-open')) box.hidePopover();
  $(id).click();
  return [...box.querySelectorAll('button')].map(b => b.title);
};

async function test(name, run) {
  fake.reset();
  selected = 'a';
  held = ''; recounted = null; counted.clear(); picked = chosen = null; cardsFor = null;
  draw();
  try { await run(); passed++; } catch (e) { failed.push(`${name}: ${e.message}`); }
}

await test('shows the device, its cards and its cables', () => {
  eq($('#name').value, 'First', 'name');
  eq([...document.querySelectorAll('article b')].map(e => e.textContent), ['Pass-Thru', 'Speakers'], 'cards');
  eq(document.querySelectorAll('.cable').length, 3, 'cables');
  eq(document.querySelectorAll('#received .row').length, 4, 'channels');
});

await test('menus leave out what is already used', () => {
  eq(offered('#addmonitor'), ['Phones'], 'monitors');
  eq(offered('#add'), ['App A', 'Mic'], 'sources');
  eq($('#add + .picker small').textContent, 'playing', 'detail');
  fake.status.outputs = [];
  draw();
  eq([offered('#addmonitor'), $('#addmonitor + .picker').textContent], [[], 'Nothing else to add.'], 'none left');
});

await test('menus show app icons, work with the keyboard and stay still while open', async () => {
  const image = 'data:image/gif;base64,R0lGODlhAQABAAAAACH5BAEKAAEALAAAAAABAAEAAAICTAEAOw==';
  fake.icons = { '/B.app': image };
  fake.status.apps.push({ key: '/B.app', name: 'Beta', playing: false });
  draw();
  offered('#add');
  await settle();
  const box = $('#add + .picker'), items = [...box.querySelectorAll('button')];
  eq(items.map(b => b.querySelector('.icon img')?.src ?? null), [null, image, null], 'icons');
  const press = key => box.dispatchEvent(new KeyboardEvent('keydown', { key }));
  const at = () => document.activeElement.title;
  items[0].focus();
  press('ArrowDown');
  eq(at(), 'Beta', 'down');
  press('ArrowUp'); press('ArrowUp');
  eq(at(), 'Mic', 'around the top');
  press('b');
  eq(at(), 'Beta', 'letter');
  draw();
  eq(items[1].isConnected, true, 'same items after a status');
  box.hidePopover();
});

await test('adding a source sends its kind and target', async () => {
  offered('#add');
  [...document.querySelectorAll('#add + .picker button')].find(b => b.title === 'Mic').click();
  await settle();
  eq(fake.sent, [{ device: 'a', add: { kind: 'mic', target: 'm' } }], 'request');
});

await test('a source cable goes from its channel to the device channel', () => {
  connect(dot('in', '', 3), dot('src', 1, 2)); // in either order
  eq(fake.sent, [{ device: 'a', source: 1, wires: [[0, 0], [1, 1], [2, 3]] }], 'request');
});

await test('a monitor cable goes from the device channel to its channel', () => {
  connect(dot('mon', 2, 1), dot('out', '', 3));
  eq(fake.sent, [{ device: 'a', source: 2, wires: [[0, 0], [3, 1]] }], 'request');
});

await test('connecting twice selects the cable, and unplugging removes only it', () => {
  connect(dot('src', 1, 0), dot('in', '', 0));
  eq([fake.sent, chosen], [[], '1:0:0'], 'selected');
  unplug();
  eq(fake.sent, [{ device: 'a', source: 1, wires: [[1, 1]] }], 'request');
});

await test('cables can be made with the keyboard', () => {
  dot('src', 1, 3).click(); // as Enter and Space do
  dot('in', '', 2).click();
  eq(fake.sent, [{ device: 'a', source: 1, wires: [[0, 0], [1, 1], [3, 2]] }], 'request');
});

await test('a channel change says to reopen apps, on that device only', () => {
  fake.status.devices[0] = fake.device('a', 'First', 18);
  draw();
  eq(note().startsWith('Now 18 channels.'), true, 'note');
  eq($('#tip').hidden, true, 'tip hidden');
  selected = 'b';
  draw();
  eq(note(), '', 'other device');
});

await test('errors come before reminders', () => {
  fake.status.devices[0] = { ...fake.device('a', 'First', 18), error: 'Broken' };
  draw();
  eq(note(), 'Broken', 'note');
});

await test('a refused request is shown', () => {
  fake.status.request_error = 'No';
  draw();
  eq(note(), 'No', 'note');
});

await test('names are shown as text, never as HTML', () => {
  const name = '<img src=x onerror=alert(1)>';
  fake.status.devices[0].name = name;
  fake.status.devices[0].sources.push({ id: 9, kind: 'app', target: '/A.app', name, note: name, on: true, gain: 1, peak: 0, wires: [] });
  draw();
  eq(document.querySelectorAll('img[src=x]').length, 0, 'images');
  eq(cards.get(9).name.textContent, name, 'name');
});

await test('removed sources and devices leave the page', () => {
  fake.status.devices[0].sources = [];
  draw();
  eq([cards.has(1), $('#nosources').hidden, document.querySelectorAll('.cable').length], [false, false, 1], 'source');
  fake.status.devices.shift();
  draw();
  eq([selected, $('#name').value], ['b', 'Second'], 'device');
  fake.status.devices = [];
  draw();
  eq([$('#panel').hidden, $('#empty').hidden], [true, false], 'none left');
});

await test('removing a device takes a second click', () => {
  $('#remove').click();
  eq(fake.sent, [], 'first click');
  $('#remove').click();
  eq(fake.sent, [{ device: 'a', remove: true }], 'second click');
});

await test('start at login shows what really happened', async () => {
  const box = $('#login input');
  box.click();
  await settle();
  eq([box.checked, fake.login], [true, true], 'on');
  fake.loginError = 'Not allowed';
  box.click();
  await settle();
  eq([box.checked, held], [true, 'Not allowed'], 'failed');
  fake.loginError = null;
  await atLogin(false);
});

await test('the headings cover the dots that scroll under them', () => {
  fake.status.devices[0] = fake.device('a', 'First', 18);
  draw();
  const m = $('main'), top = m.getBoundingClientRect().top, bottom = $('.head').getBoundingClientRect().bottom;
  let under = 0;
  const showing = [];
  for (let at = 0; at <= m.scrollHeight - m.clientHeight; at += 7) {
    m.scrollTop = at;
    for (const p of ports.values()) {
      const r = p.getBoundingClientRect(), y = r.top + r.height / 2;
      if (y < top + 1 || y > bottom - 1) continue;
      under++;
      // Both halves: a heading once hid only one of them.
      for (const x of [r.left + 6, r.right - 6]) if (document.elementFromPoint(x, y)?.closest('.port')) showing.push(p.getAttribute('aria-label'));
    }
  }
  m.scrollTop = 0;
  eq([under > 0, [...new Set(showing)]], [true, []], 'dots over the headings');
});

await test('only apps can be muted, and it shows what the engine says', () => {
  const app = { id: 7, kind: 'app', target: '/A.app', name: 'App A', note: null, on: true, gain: 1, mute: false, peak: 0, wires: [[0, 0]] };
  fake.status.devices[0].sources.push(app);
  draw();
  const boxes = document.querySelectorAll('.mute input');
  eq([boxes.length, boxes[0].checked], [1, false], 'boxes');
  boxes[0].click();
  eq(fake.sent, [{ device: 'a', source: 7, mute: true }], 'request');
  app.mute = true;
  draw();
  eq(boxes[0].checked, true, 'shown');
});

await test('the device volume follows the engine and the slider', () => {
  fake.status.devices[0].volume = 0.4;
  draw();
  const slider = $('#volume');
  eq([slider.value, $('#volpct').textContent], ['40', '40%'], 'shown');
  slider.value = 70;
  slider.dispatchEvent(new Event('input'));
  eq(fake.sent, [{ device: 'a', volume: 0.7 }], 'request');
  selected = 'b';
  draw();
  eq(slider.value, '100', 'other device');
});

await test('apps show their own icon, asked for once', async () => {
  const image = 'data:image/gif;base64,R0lGODlhAQABAAAAACH5BAEKAAEALAAAAAABAAEAAAICTAEAOw==';
  fake.icons = { '/Icon.app': image };
  const app = (id, target) => ({ id, kind: 'app', target, name: 'App', note: null, on: true, gain: 1, mute: false, peak: 0, wires: [[0, 0]] });
  fake.status.devices[0].sources.push(app(7, '/Icon.app'), app(8, '/Plain.app'));
  draw();
  await settle();
  selected = 'b';
  draw();
  selected = 'a';
  draw();
  await settle();
  const shown = id => cards.get(id).li.querySelector('.icon img')?.src ?? null;
  eq([shown(7), shown(8), shown(1)], [image, null, null], 'icons');
  eq(fake.iconsAsked.filter(p => p === '/Icon.app').length, 1, 'times asked');
});

await test('silence is only blamed on permission before the first sound', () => {
  const app = { id: 7, kind: 'app', target: '/A.app', name: 'App A', note: null, on: true, gain: 1, mute: false, peak: 0, wires: [[0, 0]] };
  fake.status.devices[0].sources.push(app);
  const why = () => { draw(); cards.get(7).silentSince &&= 1; draw(); return cards.get(7).why.textContent.includes('Screen & System Audio Recording'); };
  eq(why(), true, 'never heard');
  app.peak = 0.1;
  eq(why(), false, 'playing');
  app.peak = 0;
  eq(why(), false, 'paused');
});

await test('every control has a name for screen readers', () => {
  const bare = [...document.querySelectorAll('button, input, select')].filter(e =>
    !(e.getAttribute('aria-label') || e.textContent.trim() || e.closest('label')?.textContent.trim()));
  eq(bare.map(e => e.outerHTML), [], 'without a name');
});

return { passed, failed };
