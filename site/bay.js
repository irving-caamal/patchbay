// The patchbay at the top: three sounds made here, three places to send them. You hear only the headphones.
const from = [
  { name: 'Drums', color: 'var(--red)' },
  { name: 'Bass', color: 'var(--yellow)' },
  { name: 'Keys', color: 'var(--blue)' },
];
const to = [{ name: 'Headphones', says: 'You hear' }, { name: 'Recording', says: 'The recording gets' }, { name: 'Video call', says: 'The call gets' }];
const cords = new Set(['0-0', '1-0', '2-0', '1-1', '2-1', '2-2']);
const $ = id => document.getElementById(id);
const bay = $('bay'), svg = $('cables'), grabs = $('grabs');
let audio = null, picked = null, drag = null;

function row(side, item, i) {
  const li = document.createElement('li');
  li.innerHTML = `<div><b>${item.name}</b>${side === 'to' ? '<span class="level"><i></i></span>' : ''}</div>`;
  const jack = document.createElement('button');
  jack.className = 'jack';
  jack.dataset.side = side;
  jack.dataset.i = i;
  li[side === 'to' ? 'prepend' : 'append'](jack);
  $(side).append(li);
  item.jack = jack;
  item.level = li.querySelector('i');
}
from.forEach((s, i) => row('from', s, i));
to.forEach((d, i) => row('to', d, i));

const middle = jack => {
  const a = jack.getBoundingClientRect(), b = bay.getBoundingClientRect();
  return [a.x + a.width / 2 - b.x, a.y + a.height / 2 - b.y];
};
// A cable hangs lower the more slack it has.
function hang([x1, y1], [x2, y2]) {
  const w = Math.abs(x2 - x1), sag = Math.min(90, 26 + w * .1), pull = w * .3;
  return `M${x1} ${y1}C${x1 + pull} ${y1 + sag} ${x2 - pull} ${y2 + sag} ${x2} ${y2}`;
}
const cord = (path, color, key = '') =>
  `<g class="cord" data-key="${key}"><path class="shade" d="${path}"/><path class="lead" style="stroke:${color}" d="${path}"/><path class="shine" d="${path}"/></g>`;

function draw() {
  let out = '', reach = '';
  for (const key of cords) {
    const [s, d] = key.split('-');
    const path = hang(middle(from[s].jack), middle(to[d].jack));
    out += cord(path, from[s].color, key);
    reach += `<path class="grab" data-key="${key}" d="${path}"/>`;
  }
  if (drag?.at) {
    const start = middle(drag.jack), source = drag.jack.dataset.side === 'from';
    out += cord(source ? hang(start, drag.at) : hang(drag.at, start), source ? from[drag.jack.dataset.i].color : '#fff');
  }
  svg.innerHTML = out;
  if (!drag?.at) grabs.innerHTML = reach;
}
function tell() {
  const list = d => from.filter((_, s) => cords.has(`${s}-${d}`)).map(s => s.name.toLowerCase());
  const words = names => names.length ? names.join(', ').replace(/, ([^,]*)$/, ' and $1') : 'nothing';
  $('heard').textContent = to.map((d, i) => `${d.says} ${words(list(i))}.`).join(' ');
  for (const [side, items, others] of [['from', from, to], ['to', to, from]]) items.forEach((item, i) => {
    const on = others.filter((_, j) => cords.has(side === 'from' ? `${i}-${j}` : `${j}-${i}`)).map(o => o.name);
    item.jack.setAttribute('aria-label', `${item.name}, ${on.length ? 'connected to ' + on.join(', ') : 'not connected'}`);
  });
}
function change(key, on = !cords.has(key)) {
  if (on) cords.add(key); else cords.delete(key);
  const [s, d] = key.split('-');
  if (audio) audio.sends[s][d].gain.setTargetAtTime(on ? 1 : 0, audio.ctx.currentTime, .01);
  draw(); tell();
}
const pair = (a, b) => {
  if (!a || !b || a.dataset.side === b.dataset.side) return null;
  const [s, d] = a.dataset.side === 'from' ? [a, b] : [b, a];
  return `${s.dataset.i}-${d.dataset.i}`;
};
function pick(jack) {
  picked = jack;
  bay.classList.toggle('aiming', !!jack);
  for (const j of bay.querySelectorAll('.jack')) {
    j.classList.toggle('picked', j === jack);
    j.classList.toggle('fits', !!jack && j.dataset.side !== jack.dataset.side);
  }
}

let dragged = false;
bay.addEventListener('pointerdown', e => {
  const jack = e.target.closest('.jack');
  dragged = false;
  if (jack && e.button === 0) drag = { jack, x: e.clientX, y: e.clientY, id: e.pointerId };
});
addEventListener('pointermove', e => {
  if (!drag || e.pointerId !== drag.id) return;
  if (!drag.at && Math.hypot(e.clientX - drag.x, e.clientY - drag.y) < 6) return;
  if (!drag.at) pick(drag.jack);
  const b = bay.getBoundingClientRect();
  drag.at = [e.clientX - b.x, e.clientY - b.y];
  draw();
});
addEventListener('pointerup', e => {
  if (!drag || e.pointerId !== drag.id) return;
  const { jack, at } = drag;
  drag = null;
  if (!at) return; // a click, handled below
  dragged = true;
  pick(null);
  const key = pair(jack, document.elementFromPoint(e.clientX, e.clientY)?.closest('.jack'));
  if (key) change(key, true); else draw();
});
addEventListener('pointercancel', () => { drag = null; pick(null); draw(); });
bay.addEventListener('click', e => {
  if (dragged) { dragged = false; return; }
  const cable = e.target.closest('.grab');
  if (cable) { pick(null); return change(cable.dataset.key, false); }
  const jack = e.target.closest('.jack');
  if (!jack) return pick(null);
  const key = pair(picked, jack);
  if (key) { pick(null); change(key); } else pick(picked === jack ? null : jack);
});
for (const [type, on] of [['pointerover', true], ['pointerout', false]]) grabs.addEventListener(type, e => {
  svg.querySelector(`[data-key="${e.target.dataset.key}"]`)?.classList.toggle('hot', on);
});
addEventListener('keydown', e => { if (e.key === 'Escape') { drag = null; pick(null); draw(); } });

// Two bars that repeat, played a little ahead of time so that a busy page doesn't make them stumble.
function build() {
  const ctx = new AudioContext(), beat = 60 / 100 / 4;
  const out = from.map(() => ctx.createGain());
  const meters = to.map((_, d) => {
    const meter = ctx.createAnalyser(), end = ctx.createGain();
    meter.fftSize = 1024;
    end.gain.value = d === 0 ? .5 : 0;
    meter.connect(end).connect(ctx.destination);
    return meter;
  });
  const sends = out.map((o, s) => meters.map((m, d) => {
    const send = ctx.createGain();
    send.gain.value = cords.has(`${s}-${d}`) ? 1 : 0;
    o.connect(send).connect(m);
    return send;
  }));
  const hiss = ctx.createBuffer(1, ctx.sampleRate / 4, ctx.sampleRate);
  hiss.getChannelData(0).forEach((_, i, a) => { a[i] = Math.random() * 2 - 1; });
  const fade = (t, level, length, into) => {
    const g = ctx.createGain();
    g.gain.setValueAtTime(0, t);
    g.gain.linearRampToValueAtTime(level, t + .005);
    g.gain.exponentialRampToValueAtTime(.001, t + length);
    g.connect(into);
    return g;
  };
  const tone = (type, note, t, level, length, into, cut) => {
    const o = ctx.createOscillator(), f = ctx.createBiquadFilter();
    o.type = type;
    o.frequency.value = 440 * 2 ** ((note - 69) / 12);
    f.frequency.value = cut;
    o.connect(f).connect(fade(t, level, length, into));
    o.start(t); o.stop(t + length);
    return o;
  };
  const noise = (t, level, length, cut) => {
    const n = ctx.createBufferSource(), f = ctx.createBiquadFilter();
    n.buffer = hiss; f.type = 'highpass'; f.frequency.value = cut;
    n.connect(f).connect(fade(t, level, length, out[0]));
    n.start(t); n.stop(t + length);
  };
  const bass = { 0: 33, 3: 33, 6: 40, 10: 43, 16: 29, 19: 29, 22: 36, 26: 40 };
  const keys = { 0: [57, 60, 64, 67], 7: [57, 60, 64, 67], 16: [57, 60, 65, 69], 23: [55, 60, 64, 69] };
  function step(i, t) {
    if ([0, 7, 8, 16, 23, 24].includes(i)) {
      const kick = tone('sine', 45, t, .8, .28, out[0], 900);
      kick.frequency.setValueAtTime(150, t);
      kick.frequency.exponentialRampToValueAtTime(45, t + .1);
    }
    if (i % 8 === 4) noise(t, .35, .16, 1500);
    if (i % 2 === 0) noise(t, .12, .05, 7000);
    if (bass[i]) tone('sawtooth', bass[i], t, .5, .4, out[1], 480);
    for (const n of keys[i] ?? []) tone('triangle', n, t, .16, .9, out[2], 2400);
  }
  let i = 0, next = 0;
  const ahead = () => {
    if (next < ctx.currentTime) next = ctx.currentTime + .05;
    while (next < ctx.currentTime + .25) { step(i, next); next += beat; i = (i + 1) % 32; }
  };
  const wave = new Float32Array(1024);
  const levels = () => meters.forEach((m, d) => {
    m.getFloatTimeDomainData(wave);
    const peak = audio.on ? wave.reduce((a, v) => Math.max(a, Math.abs(v)), 0) : 0;
    to[d].shown = Math.max(peak, (to[d].shown ?? 0) * .9);
    to[d].level.style.transform = `scaleX(${Math.min(1, to[d].shown).toFixed(3)})`;
  });
  return { ctx, sends, ahead, levels, on: false };
}
$('play').onclick = async () => {
  audio ??= build();
  audio.on = !audio.on;
  $('play').textContent = audio.on ? 'Stop sound' : 'Play sound';
  $('play').setAttribute('aria-pressed', audio.on);
  clearInterval(audio.timer);
  if (!audio.on) return audio.ctx.suspend();
  await audio.ctx.resume();
  audio.ahead();
  audio.timer = setInterval(audio.ahead, 60);
  requestAnimationFrame(function frame() {
    audio.levels();
    if (audio.on || to.some(d => d.shown > .01)) requestAnimationFrame(frame);
  });
};
new ResizeObserver(draw).observe(bay);
draw(); tell();
