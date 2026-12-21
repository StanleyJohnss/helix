// Helix · Instrument. Interactive mockup; data is fake, layout follows macos/UI.
{
const $ = (s, r = document) => r.querySelector(s);
const $$ = (s, r = document) => [...r.querySelectorAll(s)];
const esc = s => String(s).replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const inl = s => esc(s).replace(/`([^`]+)`/g, '<code>$1</code>').replace(/\*\*([^*]+)\*\*/g, '<b>$1</b>');
const reduce = matchMedia('(prefers-reduced-motion: reduce)').matches;
const svg = (p, vb = '0 0 16 16') => `<svg viewBox="${vb}" aria-hidden="true">${p}</svg>`;
const I = {
  folder: svg('<path d="M2.75 4.75c0-.8.65-1.5 1.5-1.5h2.4l1.35 1.5h3.75c.83 0 1.5.67 1.5 1.5v4.5c0 .83-.67 1.5-1.5 1.5h-7.5c-.85 0-1.5-.67-1.5-1.5Z"/>'),
  chevr: svg('<path d="m6 3.5 4.5 4.5L6 12.5"/>'),
  chevd: svg('<path d="m3.5 6 4.5 4.5L12.5 6"/>'),
  check: svg('<path d="m3.5 8.5 3 3 6-7"/>'),
  file: svg('<path d="M4.25 2.75h4.5l3 3v7.5h-7.5Z"/><path d="M8.5 2.75v3.25h3.25"/>'),
  term: svg('<path d="m3.5 5 3 3-3 3M8.5 11.5h4"/>'),
  edit: svg('<path d="m3 13 .6-2.6 7-7a1.4 1.4 0 0 1 2 2l-7 7Z"/>'),
  globe: svg('<circle cx="8" cy="8" r="5.5"/><path d="M2.5 8h11M8 2.5c1.6 1.7 2.2 3.5 2.2 5.5S9.6 11.8 8 13.5C6.4 11.8 5.8 10 5.8 8S6.4 4.2 8 2.5Z"/>'),
  chat: svg('<path d="M3 4.75c0-.97.78-1.75 1.75-1.75h6.5c.97 0 1.75.78 1.75 1.75v4.5c0 .97-.78 1.75-1.75 1.75H7l-3 2.25V11c-.55-.3-1-.9-1-1.75Z"/>'),
  plus: svg('<path d="M8 3.25v9.5M3.25 8h9.5"/>'),
  clock: svg('<circle cx="8" cy="8" r="5.5"/><path d="M8 5v3.25l2 1.25"/>'),
  mark: '<svg viewBox="0 0 24 24" class="glyph" aria-hidden="true"><rect width="24" height="24" rx="6.5" fill="currentColor" stroke="none"/><path d="M8 4.5c0 3.8 8 3.8 8 7.5s-8 3.7-8 7.5" stroke="var(--canvas)" stroke-width="2.1"/><path d="M16 4.5c0 3.8-8 3.8-8 7.5s8 3.7 8 7.5" stroke="var(--acc)" stroke-width="2.1"/></svg>'
};

// ---------- data ----------
const models = [
  { n: 'GPT-6.3 Astra', s: 'Astra', d: 'Default for long agent runs', steps: ['Low', 'Medium', 'High', 'Extra High', 'Max'], def: 1, persist: true },
  { n: 'GPT-6.3 Astra Mini', s: 'Astra Mini', d: 'Faster, for light tasks', steps: ['Low', 'Medium', 'High'], def: 1, persist: false },
  { n: 'GPT-6.2', s: 'GPT-6.2', d: 'Previous generation', steps: ['Low', 'Medium', 'High'], def: 1, persist: false }
];
const projects = [
  { id: 'helix', name: 'helix', open: true, chats: [ { id: 'wake', t: 'Fix double wake after sleep' }, { id: 'tz', t: 'Planner time zones', unread: true }, { id: 'notes', t: 'Release notes for 0.9' } ] },
  { id: 'site', name: 'helix-site', open: true, chats: [ { id: 'og', t: 'Social preview card' } ] },
  { id: 'research', name: 'research', open: false, chats: [ { id: 'ipc', t: 'Compare Rust IPC crates' } ] }
];
const loose = [ { id: 'trip', t: 'Lisbon trip checklist' } ];
const allChats = () => [...projects.flatMap(p => p.chats.map(c => ({ ...c, p: p.name }))), ...loose.map(c => ({ ...c, p: '' }))];
const projectOf = id => projects.find(p => p.chats.some(c => c.id === id));

const wakeRun = { type: 'run', secs: 134, meta: '3 commands, 1 file changed', open: false, steps: [
  { k: 'file', t: 'Read 3 files', d: 'wake.rs, planner/due.rs, tests/wake.rs', du: '0.2s' },
  { k: 'term', t: '`rg -n "fire_due" service/src`', du: '0.1s', out: 'service/src/wake.rs:88:    let due = planner.fire_due(now)?;\nservice/src/wake.rs:131:        planner.fire_due(resume_at)?;' },
  { k: 'term', t: '`cargo test -p helix-service wake::`', du: 'exit 101', bad: true, out: 'test wake::resume_fires_once ... FAILED\nassertion `left == right` failed\n  left: 2\n right: 1' },
  { k: 'edit', t: 'Edited `service/src/planner/due.rs`', d: '+9 −3', du: '' },
  { k: 'term', t: '`cargo test -p helix-service wake::`', du: '5.9s', out: 'test result: ok. 14 passed; 0 failed; finished in 5.91s' }
] };
const wakeReply = [
  { t: 'p', s: 'The task fired twice because two paths both treat the missed slot as due. `on_wake` replays missed runs, and the regular tick a few milliseconds later still sees the same slot: the replay never recorded which slot it claimed, and `last_fired` was one value shared by every task.' },
  { t: 'p', s: 'I moved the bookkeeping into `fire_due` and keyed it by task, so whichever path runs first claims the slot:' },
  { t: 'code', s: 'let fresh = self.last_fired.get(&task)\n    .map_or(true, |t| *t < slot);\nif !fresh { continue; }\nself.last_fired.insert(task, slot);' },
  { t: 'li', s: '**Test:** `wake::resume_fires_once` sleeps across a due slot on a fake clock and counts runs. It failed with 2 before the change and passes now.' },
  { t: 'li', s: '**Scope:** one file. The schedule format and stored state are unchanged.' },
  { t: 'li', s: '**Not checked:** a real sleep cycle on hardware.' },
  { t: 'p', s: 'Want me to schedule a real sleep test for tonight at 02:00 and report back in this chat?' }
];
const shortConv = {
  tz: ['Schedules created in Lisbon show the wrong hour after I fly to Kyiv. Which zone do we store?', 'Each task stores the zone it was created in (`Europe/Lisbon`) and fires on that wall clock. Nothing moved: only the display looked shifted. I added the zone name next to every time in the list.'],
  notes: ['Draft release notes for 0.9 from the merged PRs.', 'Drafted in `docs/progress.md`: 11 user-facing changes in four groups. I left out three internal refactors and marked two unclear PR titles for you.'],
  og: ['Make the social preview card match the new mark.', 'Rebuilt `social-preview.png` at 1280×640 from the SVG mark and the wordmark. The file is 84 KB.'],
  ipc: ['Compare Rust IPC options for a UI process talking to a per-user service on macOS.', 'For one Mac and one user, a Unix domain socket with length-prefixed frames is the simplest robust choice. XPC adds launchd integration and code-signing checks but ties you to Apple APIs.'],
  trip: ['Make a packing list for four days in Lisbon in late December.', 'Ten items, sorted by bag. Rain jacket and comfortable shoes first: about 15 °C, rain on two of the four days.']
};
const tasks = [
  { name: 'Morning inbox triage', cad: 'Weekdays at 08:30', next: 'Tomorrow 08:30', on: true },
  { name: 'Real sleep test', cad: 'Once', next: 'Tonight 02:00', on: true, wake: true },
  { name: 'Dependency audit', cad: 'Mondays at 10:00', next: 'Mon 10:00', on: true },
  { name: 'Tidy working memory', cad: 'Daily at 23:00', next: 'Paused', on: false }
];

// ---------- state ----------
const S = {
  chat: 'wake', view: 'chat', side: true, model: 0, effort: 2, fast: false, persist: false,
  running: false, runChat: null, t0: 0, timers: [],
  convs: { wake: [ { type: 'user', s: 'After the Mac wakes from sleep, the wake helper sometimes fires the same scheduled task twice. Find the cause and fix it, with a test that fails before the fix.' }, wakeRun, { type: 'reply', b: wakeReply, done: false } ] }
};
for (const [k, [q, a]] of Object.entries(shortConv)) S.convs[k] = [ { type: 'user', s: q }, { type: 'run', secs: 41, meta: '2 commands', open: false, steps: [ { k: 'file', t: 'Read 2 files', du: '0.1s' }, { k: 'term', t: '`rg -n "zone" service/src`', du: '0.1s' } ] }, { type: 'reply', b: [ { t: 'p', s: a } ], done: true } ];
const thread = $('#thread'), scroll = $('#scroll'), input = $('#input');

// ---------- sidebar ----------
function chatRow(c, nested) {
  const live = S.running && S.runChat === c.id;
  const ind = live ? '<span class="ind"><span class="spin"></span></span>' : c.unread ? '<span class="ind unread" aria-label="Unread"></span>' : '';
  return `<button class="row${c.id === S.chat && S.view === 'chat' ? ' on' : ''}" data-chat="${c.id}">${nested ? '' : I.chat}<span>${esc(c.t)}</span>${ind}</button>`;
}
function renderTree() {
  $('#tree').innerHTML = `
    <button class="sh${S.projOpen === false ? ' closed' : ''}" data-sec="proj">Projects${I.chevd}</button>
    <div class="grp${S.projOpen === false ? ' closed' : ''}">${projects.map(p => `<div class="proj"><button class="row" data-proj="${p.id}" aria-expanded="${p.open}">${I.folder}<span>${esc(p.name)}</span></button>${p.open ? `<div class="kids">${p.chats.map(c => chatRow(c, true)).join('')}</div>` : ''}</div>`).join('')}</div>
    <button class="sh${S.chatsOpen === false ? ' closed' : ''}" data-sec="chats">Chats${I.chevd}</button>
    <div class="grp${S.chatsOpen === false ? ' closed' : ''}">${loose.map(c => chatRow(c, false)).join('')}</div>`;
  $('#rowSched').classList.toggle('on', S.view === 'sched');
}
function renderCrumb() {
  const el = $('#crumb');
  if (S.view === 'sched') { el.innerHTML = '<b>Schedules</b>'; return; }
  if (!S.chat) { el.innerHTML = '<b>New chat</b>'; return; }
  const c = allChats().find(x => x.id === S.chat), p = projectOf(S.chat);
  el.innerHTML = `${p ? `<span class="pj">${I.folder}${esc(p.name)}</span><svg class="chev" viewBox="0 0 16 16"><path d="m6 3.5 4.5 4.5L6 12.5"/></svg>` : ''}<b>${esc(c.t)}</b>`;
}

// ---------- thread ----------
const fmt = s => s < 60 ? `${s}s` : `${Math.floor(s / 60)}m ${String(s % 60).padStart(2, '0')}s`;
function runHTML(r, i) {
  const live = r.live;
  const head = live ? `<b class="live">Working</b><small>${fmt(Math.round((Date.now() - S.t0) / 1000))}</small>` : r.stopped ? `<b>Stopped after ${fmt(r.secs)}</b>` : `<b>Worked for ${fmt(r.secs)}</b><small>${esc(r.meta || '')}</small>`;
  return `<div class="run${r.open ? ' open' : ''}" data-run="${i}"><button class="rh" data-act="run" aria-expanded="${!!r.open}">${head}<svg class="chev" viewBox="0 0 16 16"><path d="m6 3.5 4.5 4.5L6 12.5"/></svg></button>
    <div class="steps">${r.steps.map(s => `<div class="st${s.bad ? ' bad' : ''}${s.now ? ' run-now' : ''}">${I[s.k] || I.term}<span class="tt">${inl(s.t)}${s.d ? ` <span class="dd">${esc(s.d)}</span>` : ''}</span>${s.now ? '<span class="spin"></span>' : `<span class="du">${esc(s.du || '')}</span>`}</div>${s.out && s.bad ? `<div class="sto">${esc(s.out)}</div>` : ''}`).join('')}</div></div>`;
}
const blockHTML = b => b.t === 'code' ? `<pre><code>${esc(b.s)}</code></pre>` : b.t === 'li' ? `<li>${inl(b.s)}</li>` : `<p>${inl(b.s)}</p>`;
function blocksHTML(bs) {
  let h = '', list = false;
  for (const b of bs) { if (b.t === 'li' && !list) { h += '<ul>'; list = true; } if (b.t !== 'li' && list) { h += '</ul>'; list = false; } h += blockHTML(b); }
  return h + (list ? '</ul>' : '');
}
function renderThread() {
  if (!S.chat) { thread.classList.add('empty'); thread.innerHTML = homeHTML(); return; }
  thread.classList.remove('empty');
  const conv = S.convs[S.chat] || [];
  thread.innerHTML = conv.map((m, i) => m.type === 'user' ? `<div class="msg user"><div class="bub">${esc(m.s)}</div></div>`
    : m.type === 'run' ? runHTML(m, i)
    : `<div class="msg reply" data-reply="${i}">${m.done ? blocksHTML(m.b) : ''}</div>`).join('');
  conv.forEach((m, i) => { if (m.type === 'reply' && !m.done) stream(m, $(`[data-reply="${i}"]`)); });
}
function homeHTML() {
  return `<div class="home">${I.mark}<h1>New chat</h1><p>Runs keep going with the window closed. Next schedule: Real sleep test, tonight at 02:00.</p>
  <div class="sugs">${[[I.chat, 'Triage today’s inbox and draft replies'], [I.term, 'Audit dependencies in helix'], [I.clock, 'Every weekday at 08:30, summarise new issues']].map(([ic, s]) => `<button class="sug" data-sug="${esc(s)}">${ic}<span>${esc(s)}</span></button>`).join('')}</div></div>`;
}
function stream(m, el) {
  const chat = S.chat, words = blocksHTML(m.b);
  const plain = m.b.map(b => b.s).join(' ').split(' ').length;
  let n = m.n || 0;
  const step = () => {
    if (S.chat !== chat || !el.isConnected) return;
    n += 3; m.n = n;
    const frac = Math.min(1, n / plain);
    el.innerHTML = frac < 1 ? cutHTML(words, frac).replace(/((?:<\/[a-z]+>)*)$/, '<span class="caret"></span>$1') : words;
    if (frac < 1) S.timers.push(setTimeout(step, reduce ? 0 : 28)); else m.done = true;
    if (near) toBottom();
  };
  const near = scroll.scrollHeight - scroll.scrollTop - scroll.clientHeight < 80;
  step();
}
function cutHTML(html, frac) {
  if (frac >= 1) return html;
  const d = document.createElement('div'); d.innerHTML = html;
  const nodes = []; const w = document.createTreeWalker(d, NodeFilter.SHOW_TEXT); while (w.nextNode()) nodes.push(w.currentNode);
  const total = nodes.reduce((a, t) => a + t.data.length, 0); let keep = Math.floor(total * frac);
  for (const t of nodes) { if (keep >= t.data.length) keep -= t.data.length; else { t.data = t.data.slice(0, keep); keep = 0; } }
  const prune = n => { [...n.childNodes].forEach(prune); if (n !== d && !n.textContent && n.nodeName !== 'BR') n.remove(); };
  prune(d); return d.innerHTML;
}
const toBottom = () => { scroll.scrollTop = scroll.scrollHeight; };
scroll.addEventListener('scroll', () => $('.tb-main').classList.toggle('scrolled', scroll.scrollTop > 4), { passive: true });

// ---------- run simulation ----------
const at = (ms, f) => S.timers.push(setTimeout(f, ms));
function send() {
  const text = input.value.trim(); if (!text || S.running) return;
  if (!S.chat) { const id = 'n' + Date.now(); loose.unshift({ id, t: text.length > 34 ? text.slice(0, 32).trim() + '…' : text }); S.chat = id; S.convs[id] = []; }
  const conv = S.convs[S.chat];
  const run = { type: 'run', live: true, open: true, steps: [] };
  conv.push({ type: 'user', s: text }, run);
  input.value = ''; autosize();
  S.running = true; S.runChat = S.chat; S.t0 = Date.now();
  const plan = [
    { k: 'file', t: 'Read 2 files', d: 'README.md, docs/product.md', du: '0.1s', label: 'Reading files' },
    { k: 'term', t: '`rg -n "TODO" macos/UI`', du: '0.2s', label: 'Searching the code' },
    { k: 'globe', t: 'Searched the web', d: 'macOS scheduled wake pmset', du: '1.1s', label: 'Searching the web' },
    { k: 'term', t: '`cargo test -p helix-service`', du: '4.2s', label: 'Running cargo test' }
  ];
  plan.forEach((s, i) => at(400 + i * 900, () => { run.steps.forEach(x => x.now = false); run.steps.push({ ...s, now: true }); S.label = s.label; refresh(); }));
  at(400 + plan.length * 900 + 200, () => {
    run.steps.forEach(x => x.now = false); run.live = false; run.secs = Math.round((Date.now() - S.t0) / 1000); run.meta = '3 commands'; run.open = false;
    conv.push({ type: 'reply', done: false, b: [ { t: 'p', s: 'Checked the scheduler. Nothing fires twice now: the replay and the tick share one claim per task and slot, and the test suite passes.' } ] });
    S.running = false; S.label = ''; refresh(true);
  });
  S.label = 'Thinking'; refresh(true);
}
function stop() {
  if (!S.running) return;
  S.timers.forEach(clearTimeout); S.timers = [];
  const conv = S.convs[S.runChat]; const run = conv.findLast(m => m.type === 'run');
  run.live = false; run.stopped = true; run.secs = Math.round((Date.now() - S.t0) / 1000); run.steps.forEach(x => x.now = false);
  S.running = false; refresh(true);
}
function refresh(all) {
  renderTree();
  if (S.view === 'chat' && S.chat === S.runChat || all) { const near = scroll.scrollHeight - scroll.scrollTop - scroll.clientHeight < 120; renderThread(); if (near || all) toBottom(); }
  renderStatus(); sendState();
}
function renderStatus() {
  const b = $('#status');
  b.hidden = !(S.running && S.view === 'chat' && S.chat === S.runChat);
  if (b.hidden) { b.dataset.l = ''; return; }
  const l = S.label || 'Working';
  if (b.dataset.l !== l) { b.dataset.l = l; b.innerHTML = `<span class="pulse"></span><span class="lbl">${esc(l)}</span><span class="el">${fmt(Math.round((Date.now() - S.t0) / 1000))}</span><kbd class="esc">esc</kbd>`; b.setAttribute('aria-label', `Stop run. ${l}`); }
}
setInterval(() => { if (!S.running) return; const t = fmt(Math.round((Date.now() - S.t0) / 1000)); const el = $('#status .el'); if (el) el.textContent = t; const h = $('.run .live'); if (h) h.nextElementSibling.textContent = t; }, 500);

// ---------- composer ----------
function autosize() { input.style.height = 'auto'; input.style.height = Math.min(180, input.scrollHeight) + 'px'; sendState(); }
const ownsRun = () => S.running && S.chat === S.runChat;
function sendState() { const b = $('#send'), own = ownsRun(); b.classList.toggle('stop', own); b.disabled = own ? false : S.running || !input.value.trim(); b.setAttribute('aria-label', own ? 'Stop' : S.running ? 'Send (another chat is running)' : 'Send'); }
input.addEventListener('input', autosize);
input.addEventListener('keydown', e => { if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) { e.preventDefault(); send(); } });
$('#composer').addEventListener('submit', e => { e.preventDefault(); ownsRun() ? stop() : send(); });

// ---------- popovers ----------
let openPop = null;
function place(pop, btn) {
  const r = btn.getBoundingClientRect(), w = pop.offsetWidth, cx = r.left + r.width / 2;
  const left = Math.max(8, Math.min(innerWidth - w - 8, cx - w / 2));
  pop.style.left = left + 'px'; pop.style.bottom = (innerHeight - r.top + 10) + 'px';
  pop.style.setProperty('--ax', (cx - left) + 'px');
  pop.style.transformOrigin = `${cx - left}px 100%`;
}
function showPop(pop, btn, kbd) {
  if (openPop && openPop !== pop) hidePop(false);
  pop.classList.remove('leaving'); pop.classList.toggle('kbd', !!kbd);
  pop.hidden = false; place(pop, btn); btn.setAttribute('aria-expanded', 'true');
  cancelAnimationFrame(pop._raf); clearTimeout(pop._t);
  pop._raf = requestAnimationFrame(() => { if (openPop === pop) pop.classList.add('on'); });
  openPop = pop; pop._btn = btn; pop._from = document.activeElement;
  if (pop.id === 'usePop' && kbd) pop.querySelector('.link').focus();
}
function hidePop(focusBack = true) {
  const pop = openPop; if (!pop) return;
  if (pop === eff && drag) slider._cancel?.();
  cancelAnimationFrame(pop._raf);
  pop.classList.remove('on'); pop.classList.add('leaving'); pop._btn.setAttribute('aria-expanded', 'false');
  closeMenu();
  pop._t = setTimeout(() => { if (!pop.classList.contains('on')) { pop.hidden = true; pop.classList.remove('leaving'); if (pop === eff) Sky.off(); } }, 130);
  if (focusBack) pop._btn.focus();
  openPop = null;
}
addEventListener('resize', () => { if (openPop) place(openPop, openPop._btn); });

// ---------- effort picker ----------
// Gesture model: effort steps change live while dragging; Persistent is previewed live
// (the sky opens from the knob) and committed only on release.
const eff = $('#effPop'), slider = $('#slider'), knob = $('#knob'), fillEl = $('#fill'), cosmic = $('.cosmic'), skyEl = $('#sky');
const M = () => models[S.model];
const PAD = 9, BAND = 18, LATCH = 44, UNLATCH = 20;
const endX = () => slider.clientWidth - PAD;
const xs = i => { const n = M().steps.length; return PAD + (endX() - PAD) * i / (n - 1); };
const band = (x, d) => (1 - 1 / (x * .55 / d + 1)) * d; // UIScrollView rubber band
let kx = 0, kv = 0, kGoal = 0, kDamp = 40, kRaf = null, drag = null;
const persistView = () => drag ? drag.arm : S.persist;
const goalX = () => S.persist ? endX() : xs(S.effort);

function paintKnob() {
  knob.style.transform = `translateX(${kx}px)`;
  fillEl.style.width = (persistView() ? slider.clientWidth : Math.max(0, Math.min(slider.clientWidth, kx))) + 'px';
  $$('.dt', slider).forEach((d, i) => d.classList.toggle('in', xs(i) < kx - 2 || persistView()));
}
function stopSpring() { cancelAnimationFrame(kRaf); kRaf = null; }
// Damped spring, fixed 240 Hz substeps. damp 40 is critical (taps, keys); 30 lets a release carry a little momentum.
function settle(x, v = 0, damp = 40) {
  kGoal = x; kv = v; kDamp = damp;
  if (reduce || !slider.clientWidth) { stopSpring(); kx = x; kv = 0; paintKnob(); return; }
  if (kRaf) return;
  let t = performance.now();
  const step = now => {
    let dt = Math.min(.034, (now - t) / 1000); t = now;
    while (dt > 0) { const h = Math.min(dt, 1 / 240); kv += (-400 * (kx - kGoal) - kDamp * kv) * h; kx += kv * h; dt -= h; }
    if (Math.abs(kx - kGoal) < .1 && Math.abs(kv) < 4) { kx = kGoal; kv = 0; kRaf = null; paintKnob(); return; }
    paintKnob(); kRaf = requestAnimationFrame(step);
  };
  kRaf = requestAnimationFrame(step);
}
function pulseKnob() { if (reduce) return; knob.classList.remove('pulse'); void knob.offsetWidth; knob.classList.add('pulse'); }

// sky reveal: opacity and mask radius, origin at the knob
function reveal(st, instant) {
  const pr = eff.getBoundingClientRect(), r = slider.getBoundingClientRect();
  const sx = r.left - pr.left + kx, sy = r.top - pr.top + 14;
  skyEl.style.setProperty('--sx', sx + 'px'); skyEl.style.setProperty('--sy', sy + 'px');
  skyEl.style.setProperty('--st', Math.min(1, st * 1.6));
  skyEl.style.setProperty('--rv', (st >= 1 ? 640 : st * 480) + 'px');
  skyEl.classList.toggle('instant', !!instant);
  cosmic.style.opacity = st;
  Sky.origin(sx, sy);
  if (st > 0 && openPop === eff) Sky.on(); else Sky.offSoon();
}

function swapText(el, text, dir) {
  if (el.textContent === text) return;
  el.textContent = text;
  if (!dir || reduce) return;
  el.classList.remove('swap-u', 'swap-d'); void el.offsetWidth; el.classList.add(dir > 0 ? 'swap-u' : 'swap-d');
}
function renderTicks() {
  if (!slider.clientWidth) return;
  const w = slider.clientWidth, steps = M().steps, pv = persistView();
  $('#ticks').innerHTML = steps.map((s, i) => `<button type="button" class="tk${!pv && i === S.effort ? ' on' : ''}" data-step="${i}" style="left:${(xs(i) / w * 100).toFixed(2)}%" tabindex="-1">${s}</button>`).join('');
  $('#dots').innerHTML = steps.map((_, i) => i === 0 || i === steps.length - 1 ? '<i class="dt" hidden></i>' : `<i class="dt" style="left:${xs(i)}px"></i>`).join('');
}
const effLabel = () => persistView() ? 'Persistent' : M().steps[S.effort];
let lastRank = 0;
function renderEffort(dirOrAnimate) {
  const m = M();
  S.effort = Math.min(S.effort, m.steps.length - 1);
  if (!m.persist) S.persist = false;
  const pv = persistView(), lbl = effLabel();
  const rank = pv ? 99 : S.effort, dir = dirOrAnimate ? Math.sign(rank - lastRank) || 1 : 0; lastRank = rank;
  $('#mselName').textContent = m.n;
  swapText($('#effVal'), lbl, drag ? 0 : dir);
  eff.classList.toggle('persist', pv);
  $('#swFast').checked = S.fast && !pv; $('#swPersist').checked = pv;
  $('#swFast').disabled = pv;
  $('#optFast').classList.toggle('on', S.fast && !pv);
  $('#optFast').classList.toggle('dis', pv);
  $('#optFast small').textContent = pv ? 'Off while Persistent is on' : 'Quicker replies, more usage';
  $('#swPersist').disabled = !m.persist;
  $('#optPersist').classList.toggle('dis', !m.persist);
  $('#optPersist small').textContent = m.persist ? 'Up to 24 hours, can wake the Mac' : 'Not available for this model';
  $('#effReset').disabled = S.effort === m.def && !S.fast && !S.persist;
  slider.setAttribute('aria-valuemax', m.steps.length - (m.persist ? 0 : 1));
  slider.setAttribute('aria-valuenow', pv ? m.steps.length : S.effort);
  slider.setAttribute('aria-valuetext', lbl);
  renderTicks();
  if (!drag) { if (dirOrAnimate) settle(goalX()); else { stopSpring(); kx = goalX(); paintKnob(); } }
  if (!drag && slider.clientWidth) reveal(pv ? 1 : 0);
  // composer label
  const btn = $('#modelBtn');
  swapText($('#mName'), m.s, dirOrAnimate ? 1 : 0);
  swapText($('#mEff'), lbl, dir);
  btn.classList.toggle('fast', S.fast && !pv); btn.classList.toggle('persist', pv);
  btn.setAttribute('aria-label', `Model ${m.n}, effort ${lbl}${S.fast && !pv ? ', Fast on' : ''}`);
  // the popover stays put; only its arrow follows the trigger when an icon appears or goes
  if (openPop === eff) { const r = btn.getBoundingClientRect(), left = parseFloat(eff.style.left) || 0; eff.style.setProperty('--ax', Math.max(16, Math.min(eff.offsetWidth - 16, r.left + r.width / 2 - left)) + 'px'); }
}
function setPersist(on, toMax) {
  if (on === S.persist) return;
  if (on) { S.before = S.effort; S.persist = true; S.effort = M().steps.length - 1; Sky.burst(); }
  else { S.persist = false; S.effort = toMax ? M().steps.length - 1 : S.before ?? M().steps.length - 1; }
  renderEffort(true);
}

slider.addEventListener('pointerdown', e => {
  if (e.button || drag) return;
  e.preventDefault(); try { slider.setPointerCapture(e.pointerId); } catch {} slider.focus({ focusVisible: false });
  stopSpring();
  const r = slider.getBoundingClientRect(), n = M().steps.length, end = endX(), cap = M().persist;
  const off = e.clientX - r.left - kx, onKnob = Math.abs(off) < 14, grab = onKnob ? off : 0;
  drag = { id: e.pointerId, arm: S.persist, from: S.persist, startEffort: S.effort, x0: e.clientX, moved: !onKnob, v: S.persist ? 'p' : S.effort, lx: e.clientX, lt: e.timeStamp, vel: 0 };
  eff.classList.add('drag');
  const calc = cx => {
    const raw = cx - r.left - grab;
    if (raw > end) { const pull = raw - end; return { x: end + band(pull, cap ? BAND : 5), pull: cap ? pull : 0, v: n - 1 }; }
    if (raw < PAD) return { x: PAD - band(PAD - raw, 5), pull: 0, v: 0 };
    const i = Math.round((raw - PAD) / (end - PAD) * (n - 1)), d = raw - xs(i), k = .4 * Math.max(0, 1 - Math.abs(d) / 7);
    return { x: raw - d * k, pull: 0, v: i }; // soft detent near each stop
  };
  const apply = p => {
    if (!drag.moved) return; // a click on the knob changes nothing
    kx = p.x;
    const pr = Math.min(1, p.pull / LATCH);
    knob.style.setProperty('--pull', pr);
    const arm = cap && (drag.arm ? p.pull >= UNLATCH : p.pull >= LATCH); // hysteresis: 44px to enter, below 20px to leave
    const v = arm ? 'p' : p.v;
    if (v !== drag.v) { drag.v = v; drag.arm = arm; if (v !== 'p') S.effort = v; pulseKnob(); renderEffort(true); }
    paintKnob();
    const st = drag.arm ? 1 : pr * .85;
    eff.classList.toggle('night', st >= .6);
    reveal(st, true);
    Sky.warp(p.pull > 0 ? pr * .45 : 0);
  };
  apply(calc(e.clientX));
  const move = ev => {
    if (ev.pointerId !== drag.id) return;
    if (!drag.moved && Math.abs(ev.clientX - drag.x0) < 4) return;
    drag.moved = true;
    const dt = ev.timeStamp - drag.lt; if (dt > 0) drag.vel = .7 * drag.vel + .3 * ((ev.clientX - drag.lx) / dt * 1000);
    drag.lx = ev.clientX; drag.lt = ev.timeStamp; apply(calc(ev.clientX));
  };
  const finish = commit => ev => {
    if (!drag || (ev && ev.pointerId !== undefined && ev.pointerId !== drag.id)) return;
    slider.removeEventListener('pointermove', move); slider.removeEventListener('pointerup', onUp); slider.removeEventListener('pointercancel', onCancel); slider.removeEventListener('lostpointercapture', onCancel);
    const g = drag, idle = ev ? ev.timeStamp - g.lt : 999;
    const vel = idle > 70 ? 0 : Math.max(-600, Math.min(600, g.vel));
    drag = null; eff.classList.remove('drag', 'night'); knob.style.setProperty('--pull', 0); Sky.warp(0);
    if (!commit) { S.effort = g.startEffort; S.persist = g.from; }
    else if (g.moved) {
      if (g.arm && !S.persist) { S.before = g.startEffort; S.persist = true; S.effort = M().steps.length - 1; Sky.burst(); }
      else if (!g.arm && S.persist) S.persist = false;
    }
    renderEffort(true);
    settle(goalX(), commit ? vel : 0, 30);
  };
  const onUp = finish(true), onCancel = finish(false);
  slider.addEventListener('pointermove', move);
  slider.addEventListener('pointerup', onUp);
  slider.addEventListener('pointercancel', onCancel);
  slider.addEventListener('lostpointercapture', onCancel);
  slider._cancel = () => onCancel();
});
slider.addEventListener('keydown', e => {
  const n = M().steps.length;
  if (e.key === 'ArrowRight' || e.key === 'ArrowUp') { e.preventDefault(); if (S.persist) return; if (S.effort < n - 1) { S.effort++; renderEffort(true); } else if (M().persist) setPersist(true); }
  if (e.key === 'ArrowLeft' || e.key === 'ArrowDown') { e.preventDefault(); if (S.persist) setPersist(false, true); else if (S.effort > 0) { S.effort--; renderEffort(true); } }
  if (e.key === 'Home') { e.preventDefault(); S.persist = false; S.effort = 0; renderEffort(true); }
  if (e.key === 'End') { e.preventDefault(); S.persist = false; S.effort = n - 1; renderEffort(true); }
});
$('#ticks').addEventListener('click', e => { const t = e.target.closest('[data-step]'); if (!t) return; S.persist = false; S.effort = +t.dataset.step; renderEffort(true); slider.focus(); });
$('#swFast').addEventListener('change', e => { S.fast = e.target.checked; renderEffort(true); });
$('#swPersist').addEventListener('change', e => setPersist(e.target.checked));
$('#effReset').addEventListener('click', () => { S.persist = false; S.fast = false; S.effort = M().def; renderEffort(true); slider.focus(); });

// model menu (native menu over the popover: appears instantly)
const menu = $('#mMenu');
function openMenu() {
  menu.innerHTML = models.map((m, i) => `<button type="button" class="mi2" role="menuitemradio" aria-checked="${i === S.model}" data-m="${i}"><span class="ck">${i === S.model ? I.check : ''}</span><span>${m.n}<small>${m.d}</small></span></button>`).join('');
  menu.hidden = false; $('#msel').setAttribute('aria-expanded', 'true');
  $(`[data-m="${S.model}"]`, menu).focus();
}
function closeMenu() { menu.hidden = true; $('#msel').setAttribute('aria-expanded', 'false'); }
$('#msel').addEventListener('click', e => { e.stopPropagation(); menu.hidden ? openMenu() : closeMenu(); });
menu.addEventListener('click', e => { const b = e.target.closest('[data-m]'); if (!b) return; const i = +b.dataset.m; if (i !== S.model) { if (S.persist || S.effort >= models[i].steps.length) S.effort = models[i].def; S.persist = false; S.model = i; } closeMenu(); renderEffort(true); slider.focus(); });
menu.addEventListener('keydown', e => {
  const items = $$('.mi2', menu), i = items.indexOf(document.activeElement);
  if (e.key === 'ArrowDown' || e.key === 'ArrowUp') { e.preventDefault(); items[(i + (e.key === 'ArrowDown' ? 1 : -1) + items.length) % items.length].focus(); }
  if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); closeMenu(); $('#msel').focus(); }
});
eff.addEventListener('click', e => { if (!e.target.closest('#mMenu,#msel')) closeMenu(); });

$('#modelBtn').addEventListener('click', e => { e.stopPropagation(); if (openPop === eff) return hidePop(); showPop(eff, e.currentTarget, e.detail === 0); renderEffort(); slider.focus({ focusVisible: e.detail === 0 }); });
$('#usageBtn').addEventListener('click', e => { e.stopPropagation(); if (openPop === $('#usePop')) return hidePop(); showPop($('#usePop'), e.currentTarget, e.detail === 0); });
document.addEventListener('pointerdown', e => { if (openPop && !e.target.closest('.pop') && !e.target.closest('#modelBtn,#usageBtn')) hidePop(false); });

// ---------- the sky: one WebGL fragment shader ----------
// Layered star grid that loops in depth, a faint two-tone nebula, and a warp that
// stretches stars radially away from the knob while you pull past Max.
const Sky = (() => {
  const cv = skyEl;
  let gl = null, U = {}, raf = null, last = 0, depth = 0, warp = 0, warpT = 0, boost = 0, ox = 0, oy = 0, tOff = null, failed = false;
  const VS = 'attribute vec2 p;void main(){gl_Position=vec4(p,0.,1.);}';
  const FS = `precision highp float;
uniform vec2 R;uniform vec2 O;uniform float T,D,W;
float h(vec2 p){p=fract(p*vec2(233.34,851.73));p+=dot(p,p+23.45);return fract(p.x*p.y);}
float n(vec2 p){vec2 i=floor(p),f=fract(p);f=f*f*(3.-2.*f);return mix(mix(h(i),h(i+vec2(1,0)),f.x),mix(h(i+vec2(0,1)),h(i+vec2(1,1)),f.x),f.y);}
float fbm(vec2 p){float v=0.,a=.5;for(int i=0;i<3;i++){v+=a*n(p);p=p*2.02+7.1;a*=.5;}return v;}
void main(){
  float s=min(R.x,R.y);
  vec2 uv=(gl_FragCoord.xy-O)/s;
  vec2 q=gl_FragCoord.xy/R;
  vec3 col=mix(vec3(.030,.038,.105),vec3(.055,.045,.150),q.y*.8+q.x*.2);
  float nb=fbm(q*vec2(2.2,1.6)+vec2(T*.012,-T*.008));
  float nb2=fbm(q*vec2(1.4,2.4)-vec2(T*.009,T*.006)+3.7);
  col+=vec3(.20,.13,.42)*pow(nb,2.6)*.55+vec3(.04,.22,.30)*pow(nb2,3.)*.45;
  float st=1.+W*5.;
  vec2 rd=length(uv)>1e-4?normalize(uv):vec2(1,0);
  for(int L=0;L<4;L++){
    float fl=float(L);
    float dp=fract(fl*.25+D);
    float sc=mix(16.,1.2,dp);
    float fade=dp*(1.-smoothstep(.86,1.,dp));
    vec2 g=uv*sc+fl*41.3;
    vec2 id=floor(g);
    for(int y=-1;y<=1;y++)for(int x=-1;x<=1;x++){
      vec2 c=id+vec2(x,y);
      float r=h(c);
      vec2 sp=c+vec2(h(c+3.1),h(c+7.7));
      vec2 d=g-sp;
      vec2 dr=vec2(dot(d,rd)/st,dot(d,vec2(-rd.y,rd.x)));
      float sz=fract(r*345.67);
      float glow=(.010+.030*sz*sz)/length(dr);
      glow*=1.-smoothstep(0.,.55,length(dr));
      float tw=.75+.25*sin(T*(.6+1.6*fract(r*91.))+r*40.);
      vec3 tint=mix(vec3(.78,.86,1.),vec3(1.,.92,.82),fract(r*13.7));
      col+=tint*glow*fade*tw*(.42+.4*sz);
    }
  }
  vec2 e=q-.5;col*=1.-dot(e,e)*.55;
  gl_FragColor=vec4(col,1.);
}`;
  function init() {
    if (gl || failed) return !!gl;
    gl = cv.getContext('webgl', { antialias: false, premultipliedAlpha: false, alpha: false });
    cv.addEventListener('webglcontextlost', ev => { ev.preventDefault(); cancelAnimationFrame(raf); raf = null; gl = null; failed = true; cv.classList.add('flat'); }, { once: true });
    if (!gl) { failed = true; cv.classList.add('flat'); return false; }
    const sh = (t, src) => { const s = gl.createShader(t); gl.shaderSource(s, src); gl.compileShader(s); return s; };
    const pr = gl.createProgram(); gl.attachShader(pr, sh(gl.VERTEX_SHADER, VS)); gl.attachShader(pr, sh(gl.FRAGMENT_SHADER, FS)); gl.linkProgram(pr);
    if (!gl.getProgramParameter(pr, gl.LINK_STATUS)) { failed = true; gl = null; cv.classList.add('flat'); return false; }
    gl.useProgram(pr);
    const b = gl.createBuffer(); gl.bindBuffer(gl.ARRAY_BUFFER, b); gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
    const loc = gl.getAttribLocation(pr, 'p'); gl.enableVertexAttribArray(loc); gl.vertexAttribPointer(loc, 2, gl.FLOAT, false, 0, 0);
    for (const k of ['R', 'O', 'T', 'D', 'W']) U[k] = gl.getUniformLocation(pr, k);
    return true;
  }
  function draw(now) {
    const dpr = Math.min(2, devicePixelRatio || 1), w = Math.round(cv.clientWidth * dpr), hgt = Math.round(cv.clientHeight * dpr);
    if (!w || !hgt) return;
    if (cv.width !== w || cv.height !== hgt) { cv.width = w; cv.height = hgt; gl.viewport(0, 0, w, hgt); }
    const dt = last ? Math.min(.05, (now - last) / 1000) : 0; last = now;
    warp += (warpT - warp) * (1 - Math.exp(-dt * 9));
    boost *= Math.exp(-dt * 2.4);
    const wv = Math.min(1.4, warp * .7 + boost);
    if (!reduce) depth += dt * (.012 + wv * .32);
    gl.uniform2f(U.R, w, hgt); gl.uniform2f(U.O, ox * dpr, hgt - oy * dpr);
    gl.uniform1f(U.T, reduce ? 4 : now / 1000); gl.uniform1f(U.D, depth); gl.uniform1f(U.W, reduce ? 0 : wv);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  }
  const loop = now => { draw(now); raf = reduce ? null : requestAnimationFrame(loop); };
  return {
    on() { clearTimeout(tOff); if (!init()) return; if (!raf) { last = 0; raf = requestAnimationFrame(loop); } },
    off() { clearTimeout(tOff); cancelAnimationFrame(raf); raf = null; },
    offSoon() { clearTimeout(tOff); tOff = setTimeout(() => this.off(), 700); },
    warp(v) { warpT = v; if (reduce && gl) requestAnimationFrame(draw); },
    burst() { if (!reduce) boost = 1.15; },
    origin(x, y) { ox = x; oy = y; }
  };
})();
addEventListener('visibilitychange', () => { if (document.hidden) Sky.off(); else if (openPop === eff && persistView()) Sky.on(); });

// ---------- quick open ----------
let qItems = [], qIdx = 0;
function qData() {
  return [
    { g: 'Commands', t: 'New chat', k: '⌘N', f: newChat, i: I.plus },
    { g: 'Commands', t: 'Schedules', k: '⌘2', f: () => go('sched'), i: I.clock },
    { g: 'Commands', t: 'Model and effort', k: '⇧⌘E', f: () => { go('chat'); $('#modelBtn').click(); }, i: I.edit },
    ...allChats().map(c => ({ g: 'Chats', t: c.t, sub: c.p, f: () => openChat(c.id), i: I.chat }))
  ];
}
function renderQ() {
  const q = $('#qq').value.trim().toLowerCase();
  qItems = qData().filter(x => !q || x.t.toLowerCase().includes(q));
  qIdx = Math.min(qIdx, Math.max(0, qItems.length - 1));
  let g = '';
  $('#ql').innerHTML = qItems.map((x, i) => (x.g !== g ? `<div class="qg">${g = x.g}</div>` : '') + `<button class="qi${i === qIdx ? ' on' : ''}" data-q="${i}" role="option">${x.i}<span>${esc(x.t)}</span>${x.sub ? `<small>${esc(x.sub)}</small>` : ''}${x.k ? `<kbd>${x.k}</kbd>` : ''}</button>`).join('') || '<div class="qg">No matches</div>';
}
let qFrom = null;
function quick(open = $('#qo').hidden) { $('#qo').hidden = !open; if (open) { qFrom = document.activeElement; hidePop(false); $('#qq').value = ''; qIdx = 0; renderQ(); $('#qq').focus(); } else (qFrom && qFrom.isConnected && qFrom !== document.body ? qFrom : input).focus(); }
$('#qq').addEventListener('input', () => { qIdx = 0; renderQ(); });
$('#qq').addEventListener('keydown', e => {
  if (e.key === 'ArrowDown' || e.key === 'ArrowUp') { e.preventDefault(); qIdx = (qIdx + (e.key === 'ArrowDown' ? 1 : -1) + qItems.length) % qItems.length; renderQ(); $('.qi.on')?.scrollIntoView({ block: 'nearest' }); }
  if (e.key === 'Enter') { e.preventDefault(); const x = qItems[qIdx]; quick(false); x?.f(); }
});
$('#ql').addEventListener('click', e => { const b = e.target.closest('[data-q]'); if (!b) return; const x = qItems[+b.dataset.q]; quick(false); x.f(); });
$('#qo').addEventListener('pointerdown', e => { if (e.target.id === 'qo') quick(false); });

// ---------- schedules ----------
function renderSched() {
  $('#vSched').innerHTML = `<div class="sched"><h2>Schedules</h2><p>Helix runs these in the background and wakes the Mac when a task needs it.</p>
  <div class="tasks">${tasks.map((t, i) => `<div class="task${t.on ? '' : ' off'}"><div><b>${esc(t.name)}</b><small>${esc(t.cad)}${t.wake ? ' · <span class="wk">wakes the Mac</span>' : ''}</small></div><span class="nx">${esc(t.next)}</span><input type="checkbox" class="sw" data-task="${i}" ${t.on ? 'checked' : ''} aria-label="${esc(t.name)}"></div>`).join('')}</div></div>`;
}
$('#vSched').addEventListener('change', e => { const i = e.target.dataset.task; if (i == null) return; const t = tasks[+i]; t.on = e.target.checked; t.next0 ??= t.on ? t.next : { 'Morning inbox triage': 'Tomorrow 08:30', 'Real sleep test': 'Tonight 02:00', 'Dependency audit': 'Mon 10:00', 'Tidy working memory': 'Tonight 23:00' }[t.name]; if (!t.on && t.next !== 'Paused') t.next0 = t.next; t.next = t.on ? t.next0 : 'Paused'; renderSched(); $(`[data-task="${i}"]`).focus(); });

// ---------- navigation ----------
function show() {
  if (openPop) hidePop(false);
  $('#vChat').hidden = S.view !== 'chat'; $('#vSched').hidden = S.view !== 'sched';
  if (S.view === 'sched') renderSched(); else renderThread();
  renderTree(); renderCrumb(); renderStatus(); sendState();
}
function openChat(id) { S.chat = id; S.view = 'chat'; const c = allChats().find(x => x.id === id); if (c) { const src = projects.flatMap(p => p.chats).concat(loose).find(x => x.id === id); src.unread = false; } show(); toBottom(); input.focus(); }
function newChat() { S.chat = null; S.view = 'chat'; show(); input.focus(); }
function go(v) { S.view = v; show(); if (v === 'chat') input.focus(); }
function toggleSide() { const w = $('#win'); if (matchMedia('(max-width:760px)').matches) w.classList.toggle('peek'); else w.classList.toggle('noside'); }

document.addEventListener('click', e => {
  const t = e.target.closest('[data-chat],[data-act],[data-proj],[data-sec],[data-sug],.status');
  if (!t) return;
  if (t.matches('.status')) return stop();
  const d = t.dataset;
  if (d.chat) return openChat(d.chat);
  if (d.proj) { const p = projects.find(x => x.id === d.proj); p.open = !p.open; return renderTree(); }
  if (d.sec === 'proj') { S.projOpen = S.projOpen === false; return renderTree(); }
  if (d.sec === 'chats') { S.chatsOpen = S.chatsOpen === false; return renderTree(); }
  if (d.sug) { input.value = d.sug; autosize(); return input.focus(); }
  switch (d.act) {
    case 'new': return newChat();
    case 'find': return quick(true);
    case 'schedules': return go('sched');
    case 'side': return toggleSide();
    case 'run': { const i = +t.closest('.run').dataset.run; const r = S.convs[S.chat][i]; r.open = !r.open; t.closest('.run').classList.toggle('open', r.open); t.setAttribute('aria-expanded', r.open); return; }
    case 'theme': { const r = document.documentElement, dark = matchMedia('(prefers-color-scheme: dark)').matches; const cur = r.dataset.theme || (dark ? 'dark' : 'light'); r.dataset.theme = cur === 'dark' ? 'light' : 'dark'; try { localStorage.setItem('hx-theme', r.dataset.theme); } catch {} return; }
  }
});

document.addEventListener('keydown', e => {
  const mod = e.metaKey || e.ctrlKey, k = e.key.toLowerCase();
  if (!$('#qo').hidden) { if (e.key === 'Escape') { e.preventDefault(); quick(false); } return; }
  if (e.key === 'Escape' && openPop) { e.preventDefault(); if (!menu.hidden) { closeMenu(); return $('#msel').focus(); } return hidePop(); }
  if (mod && k === 'k') { e.preventDefault(); return quick(true); }
  if (mod && k === 'n') { e.preventDefault(); return newChat(); }
  if (mod && k === '1') { e.preventDefault(); return go('chat'); }
  if (mod && k === '2') { e.preventDefault(); return go('sched'); }
  if (mod && e.shiftKey && k === 'e') { e.preventDefault(); go('chat'); return $('#modelBtn').click(); }
  if (mod && e.key === '\\') { e.preventDefault(); return toggleSide(); }
  if (e.key === 'Escape' && ownsRun() && S.view === 'chat') { e.preventDefault(); return stop(); }
});

// tooltips: native delay, no title attribute flicker
let tipT, tipWarm = 0;
document.addEventListener('pointerover', e => {
  const t = e.target.closest('[data-tip]'), wasOpen = !$('#tip').hidden; clearTimeout(tipT); $('#tip').hidden = true; if (wasOpen) tipWarm = Date.now(); if (!t) return;
  tipT = setTimeout(() => { const tip = $('#tip'), r = t.getBoundingClientRect(); tip.textContent = t.dataset.tip; tip.hidden = false; const w = tip.offsetWidth; tip.style.left = Math.max(6, Math.min(innerWidth - w - 6, r.left + r.width / 2 - w / 2)) + 'px'; tip.style.top = (r.bottom + 6 + 24 > innerHeight ? r.top - 30 : r.bottom + 6) + 'px'; }, Date.now() - tipWarm < 600 ? 0 : 700);
});
document.addEventListener('pointerdown', () => { clearTimeout(tipT); $('#tip').hidden = true; });

// sidebar resize
{
  const win = $('#win'), grip = $('#grip');
  const setW = w => { w = Math.round(Math.max(220, Math.min(380, w))); document.documentElement.style.setProperty('--sidew', w + 'px'); return w; };
  try { const w = +localStorage.getItem('hx-sidew'); if (w) setW(w); } catch {}
  grip.addEventListener('pointerdown', e => {
    e.preventDefault(); grip.setPointerCapture(e.pointerId); win.classList.add('resizing');
    const x0 = e.clientX, w0 = $('.side').getBoundingClientRect().width; let w = w0;
    const mv = ev => { w = setW(w0 + ev.clientX - x0); };
    grip.addEventListener('pointermove', mv);
    const done = () => { grip.removeEventListener('pointermove', mv); grip.removeEventListener('pointerup', done); grip.removeEventListener('pointercancel', done); win.classList.remove('resizing'); try { localStorage.setItem('hx-sidew', w); } catch {} };
    grip.addEventListener('pointerup', done); grip.addEventListener('pointercancel', done);
  });
  grip.addEventListener('dblclick', () => { setW(256); try { localStorage.removeItem('hx-sidew'); } catch {} });
  grip.addEventListener('keydown', e => { if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') { e.preventDefault(); setW($('.side').getBoundingClientRect().width + (e.key === 'ArrowRight' ? 16 : -16)); } });
}

try { const t = localStorage.getItem('hx-theme'); if (t) document.documentElement.dataset.theme = t; } catch {}
const qs = new URLSearchParams(location.search); if (qs.get('theme')) document.documentElement.dataset.theme = qs.get('theme');
show();
requestAnimationFrame(() => renderEffort());
toBottom();
}
