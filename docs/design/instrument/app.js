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
  return `<div class="home">${I.mark}<h1>What should Helix work on?</h1><p>Runs keep going while the window is closed. Schedules wake the Mac when they need to.</p>
  <div class="sugs">${['Triage today’s inbox and draft replies', 'Audit dependencies in helix', 'Every weekday at 08:30, summarise new issues'].map(s => `<button class="sug" data-sug="${esc(s)}">${esc(s)}</button>`).join('')}</div></div>`;
}
function stream(m, el) {
  const chat = S.chat, words = blocksHTML(m.b);
  const plain = m.b.map(b => b.s).join(' ').split(' ').length;
  let n = m.n || 0;
  const step = () => {
    if (S.chat !== chat || !el.isConnected) return;
    n += 3; m.n = n;
    const frac = Math.min(1, n / plain);
    el.innerHTML = cutHTML(words, frac) + (frac < 1 ? '<span class="caret"></span>' : '');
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
const at = (ms, f) => S.timers.push(setTimeout(f, reduce ? 0 : ms));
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
  b.hidden = !(S.running && S.view === 'chat');
  if (!b.hidden) b.innerHTML = `<span class="pulse"></span><span class="lbl">${esc(S.label || 'Working')}</span><span class="el">· ${fmt(Math.round((Date.now() - S.t0) / 1000))}</span><span class="esc">esc to stop</span>`;
}
setInterval(() => { if (S.running) { renderStatus(); const h = $('.run .live'); if (h) h.nextElementSibling.textContent = fmt(Math.round((Date.now() - S.t0) / 1000)); } }, 500);

// ---------- composer ----------
function autosize() { input.style.height = 'auto'; input.style.height = Math.min(180, input.scrollHeight) + 'px'; sendState(); }
function sendState() { const b = $('#send'); b.classList.toggle('stop', S.running); b.disabled = !S.running && !input.value.trim(); b.setAttribute('aria-label', S.running ? 'Stop' : 'Send'); }
input.addEventListener('input', autosize);
input.addEventListener('keydown', e => { if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) { e.preventDefault(); send(); } });
$('#composer').addEventListener('submit', e => { e.preventDefault(); S.running ? stop() : send(); });

// ---------- popovers ----------
let openPop = null;
function place(pop, btn) {
  const r = btn.getBoundingClientRect(), w = pop.offsetWidth, cx = r.left + r.width / 2;
  const left = Math.max(8, Math.min(innerWidth - w - 8, cx - w / 2));
  pop.style.left = left + 'px'; pop.style.bottom = (innerHeight - r.top + 8) + 'px';
  pop.style.setProperty('--ax', (cx - left) + 'px');
  pop.style.transformOrigin = `${cx - left}px 100%`;
}
function showPop(pop, btn) {
  if (openPop && openPop !== pop) hidePop(false);
  pop.hidden = false; place(pop, btn); btn.setAttribute('aria-expanded', 'true');
  requestAnimationFrame(() => pop.classList.add('on'));
  openPop = pop; pop._btn = btn;
}
function hidePop(focusBack = true) {
  const pop = openPop; if (!pop) return;
  pop.classList.remove('on'); pop._btn.setAttribute('aria-expanded', 'false');
  closeMenu(); sky(false);
  setTimeout(() => { if (!pop.classList.contains('on')) pop.hidden = true; }, 160);
  if (focusBack) pop._btn.focus();
  openPop = null;
}
addEventListener('resize', () => { if (openPop) place(openPop, openPop._btn); });

// ---------- effort picker ----------
const eff = $('#effPop'), slider = $('#slider'), knob = $('#knob');
const M = () => models[S.model];
const PAD = 9;
const xs = i => { const w = slider.clientWidth - PAD * 2, n = M().steps.length; return PAD + w * i / (n - 1); };
let drag = null;
function paintSlider(x, stretch = 0) {
  const w = slider.clientWidth;
  x ??= S.persist ? w - PAD : xs(S.effort);
  eff.style.setProperty('--kx', `${x}px`);
  eff.style.setProperty('--fx', `${Math.min(w, x + (S.persist ? PAD : 0))}px`);
  eff.style.setProperty('--st', stretch);
}
function renderTicks() {
  if (!slider.clientWidth) return;
  $('#ticks').innerHTML = M().steps.map((s, i) => `<button type="button" class="tk${!S.persist && i === S.effort ? ' on' : ''}" data-step="${i}" style="left:${(xs(i) / slider.clientWidth * 100).toFixed(2)}%" tabindex="-1">${s}</button>`).join('');
}
function effLabel() { return S.persist ? 'Persistent' : M().steps[S.effort]; }
let lastLabel = '';
function renderEffort(animate) {
  const m = M();
  S.effort = Math.min(S.effort, m.steps.length - 1);
  if (!m.persist) S.persist = false;
  $('#mselName').textContent = m.n;
  const v = $('#effVal'), lbl = effLabel();
  if (v.textContent !== lbl) { v.textContent = lbl; if (animate) { v.classList.remove('swap'); void v.offsetWidth; v.classList.add('swap'); } }
  eff.classList.toggle('persist', S.persist);
  $('#swFast').checked = S.fast; $('#swPersist').checked = S.persist;
  $('#optFast').classList.toggle('on', S.fast);
  $('#swPersist').disabled = !m.persist;
  $('#optPersist').style.opacity = m.persist ? '' : '.5';
  $('#optPersist small').textContent = m.persist ? 'Keeps working for up to 24 hours' : 'Not available for this model';
  $('#effReset').disabled = S.effort === m.def && !S.fast && !S.persist;
  slider.setAttribute('aria-valuemax', m.steps.length - (m.persist ? 0 : 1));
  slider.setAttribute('aria-valuenow', S.persist ? m.steps.length : S.effort);
  slider.setAttribute('aria-valuetext', lbl);
  if (!drag && slider.clientWidth) paintSlider();
  renderTicks();
  // composer label
  const btn = $('#modelBtn');
  $('#mName').textContent = m.s;
  const me = $('#mEff');
  if (me.textContent !== lbl) { me.textContent = lbl; me.classList.remove('swap'); void me.offsetWidth; me.classList.add('swap'); }
  btn.classList.toggle('fast', S.fast); btn.classList.toggle('persist', S.persist);
  btn.setAttribute('aria-label', `Model ${m.n}, effort ${lbl}${S.fast ? ', Fast on' : ''}`);
  if (lbl !== lastLabel && openPop === eff) sky(S.persist);
  lastLabel = lbl;
}
function setPersist(on) {
  if (on === S.persist) return;
  if (on) { S.before = S.effort; S.persist = true; S.fast = false; } else { S.persist = false; S.effort = S.before ?? M().steps.length - 1; }
  renderEffort(true); sky(S.persist && openPop === eff);
}
slider.addEventListener('pointerdown', e => {
  e.preventDefault(); slider.setPointerCapture(e.pointerId); slider.focus();
  const r = slider.getBoundingClientRect(), n = M().steps.length, end = r.width - PAD;
  const base = S.persist ? end : xs(S.effort), off = e.clientX - r.left - base, grab = Math.abs(off) < 12 ? off : 0;
  drag = { last: S.persist ? 'p' : S.effort }; eff.classList.add('drag');
  const pos = ev => {
    const raw = ev.clientX - r.left - grab;
    if (raw > end && M().persist) {
      const pull = raw - end, x = end + 16 * pull / (pull + 22), entered = pull >= (drag.last === 'p' ? 8 : 26);
      return { x, v: entered ? 'p' : n - 1, st: Math.min(1, pull / 26) };
    }
    const x = Math.max(PAD, Math.min(end, raw));
    return { x, v: Math.round((x - PAD) / (end - PAD) * (n - 1)), st: 0 };
  };
  const apply = p => {
    if (p.v !== drag.last) { drag.last = p.v; if (p.v === 'p') setPersist(true); else { if (S.persist) S.persist = false; S.effort = p.v; renderEffort(true); } }
    paintSlider(p.x, S.persist ? 1 : p.st);
  };
  apply(pos(e));
  const move = ev => apply(pos(ev));
  slider.addEventListener('pointermove', move);
  slider.addEventListener('pointerup', () => { slider.removeEventListener('pointermove', move); drag = null; eff.classList.remove('drag'); paintSlider(); sky(S.persist && openPop === eff); }, { once: true });
});
slider.addEventListener('keydown', e => {
  const n = M().steps.length;
  if (e.key === 'ArrowRight' || e.key === 'ArrowUp') { e.preventDefault(); if (S.persist) return; if (S.effort < n - 1) { S.effort++; renderEffort(true); } else if (M().persist) setPersist(true); }
  if (e.key === 'ArrowLeft' || e.key === 'ArrowDown') { e.preventDefault(); if (S.persist) setPersist(false); else if (S.effort > 0) { S.effort--; renderEffort(true); } }
  if (e.key === 'Home') { e.preventDefault(); S.persist = false; S.effort = 0; renderEffort(true); }
  if (e.key === 'End') { e.preventDefault(); S.persist = false; S.effort = n - 1; renderEffort(true); }
});
$('#ticks').addEventListener('click', e => { const t = e.target.closest('[data-step]'); if (!t) return; S.persist = false; S.effort = +t.dataset.step; renderEffort(true); slider.focus(); });
$('#swFast').addEventListener('change', e => { S.fast = e.target.checked; if (S.fast && S.persist) setPersist(false); renderEffort(true); });
$('#swPersist').addEventListener('change', e => setPersist(e.target.checked));
$('#effReset').addEventListener('click', () => { S.persist = false; S.fast = false; S.effort = M().def; renderEffort(true); sky(false); slider.focus(); });

// model menu (native menu over the popover)
const menu = $('#mMenu');
function openMenu() {
  menu.innerHTML = models.map((m, i) => `<button type="button" class="mi2" role="menuitemradio" aria-checked="${i === S.model}" data-m="${i}"><span class="ck">${i === S.model ? I.check : ''}</span><span>${m.n}<small>${m.d}</small></span></button>`).join('');
  menu.hidden = false; $('#msel').setAttribute('aria-expanded', 'true');
  $(`[data-m="${S.model}"]`, menu).focus();
}
function closeMenu() { menu.hidden = true; $('#msel').setAttribute('aria-expanded', 'false'); }
$('#msel').addEventListener('click', e => { e.stopPropagation(); menu.hidden ? openMenu() : closeMenu(); });
menu.addEventListener('click', e => { const b = e.target.closest('[data-m]'); if (!b) return; S.model = +b.dataset.m; closeMenu(); renderEffort(true); slider.focus(); });
menu.addEventListener('keydown', e => {
  const items = $$('.mi2', menu), i = items.indexOf(document.activeElement);
  if (e.key === 'ArrowDown' || e.key === 'ArrowUp') { e.preventDefault(); items[(i + (e.key === 'ArrowDown' ? 1 : -1) + items.length) % items.length].focus(); }
  if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); closeMenu(); $('#msel').focus(); }
});
eff.addEventListener('click', e => { if (!e.target.closest('#mMenu,#msel')) closeMenu(); });

$('#modelBtn').addEventListener('click', e => { e.stopPropagation(); if (openPop === eff) return hidePop(); showPop(eff, e.currentTarget); renderEffort(); sky(S.persist); slider.focus({ focusVisible: e.detail === 0 }); });
$('#usageBtn').addEventListener('click', e => { e.stopPropagation(); if (openPop === $('#usePop')) return hidePop(); showPop($('#usePop'), e.currentTarget); });
document.addEventListener('pointerdown', e => { if (openPop && !e.target.closest('.pop') && !e.target.closest('#modelBtn,#usageBtn')) hidePop(false); });

// night sky, drawn only while Persistent is visible
let skyRaf = null;
function sky(on) {
  const cv = $('#sky');
  if (!on) { cancelAnimationFrame(skyRaf); skyRaf = null; return; }
  if (skyRaf) return;
  const dpr = devicePixelRatio || 1, w = cv.clientWidth, h = cv.clientHeight; cv.width = w * dpr; cv.height = h * dpr;
  const g = cv.getContext('2d'); g.setTransform(dpr, 0, 0, dpr, 0, 0);
  const stars = Array.from({ length: 90 }, (_, i) => ({ x: ((i * 71 + i * i * 31) % 293) / 293 * w, y: ((i * 97 + i * i * 53) % 211) / 211 * h, r: i % 13 === 0 ? 1.1 : i % 4 === 0 ? .75 : .45, s: 1 + .25 * (i % 7), o: i * 3, c: i % 9 === 0 ? '196,224,255' : i % 11 === 0 ? '228,206,255' : '255,255,255' }));
  const sparks = [[.1, .1, .9], [.86, .14, .8], [.62, .48, .7], [.93, .62, .9]];
  const draw = t => {
    t = reduce ? 0 : t / 1000; g.clearRect(0, 0, w, h);
    for (const s of stars) { g.fillStyle = `rgba(${s.c},${.3 + .5 * (.5 + .5 * Math.sin(t * s.s + s.o))})`; g.beginPath(); g.arc(s.x, s.y, s.r, 0, 7); g.fill(); }
    for (const [fx, fy, k] of sparks) {
      const x = fx * w, y = fy * h, a = 4 * k, m = 3 * k; g.fillStyle = `rgba(255,255,255,${.5 + Math.sin(t * 1.5 + x) * .3})`;
      g.beginPath(); g.moveTo(x, y - a); g.quadraticCurveTo(x, y, x + m, y); g.quadraticCurveTo(x, y, x, y + a); g.quadraticCurveTo(x, y, x - m, y); g.quadraticCurveTo(x, y, x, y - a); g.fill();
    }
    if (!reduce) skyRaf = requestAnimationFrame(draw);
  };
  skyRaf = requestAnimationFrame(draw);
}

// ---------- quick open ----------
let qItems = [], qIdx = 0;
function qData() {
  return [
    { g: 'Commands', t: 'New chat', k: '⌘N', f: newChat, i: I.plus },
    { g: 'Commands', t: 'Schedules', k: '⌘2', f: () => go('sched'), i: I.clock },
    { g: 'Commands', t: 'Model and effort', k: '⌘M', f: () => { go('chat'); $('#modelBtn').click(); }, i: I.edit },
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
function quick(open = $('#qo').hidden) { $('#qo').hidden = !open; if (open) { hidePop(false); $('#qq').value = ''; qIdx = 0; renderQ(); $('#qq').focus(); } else input.focus(); }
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
$('#vSched').addEventListener('change', e => { const i = e.target.dataset.task; if (i == null) return; const t = tasks[+i]; t.on = e.target.checked; t.next = t.on ? (t.wake ? 'Tonight 02:00' : 'Tomorrow 08:30') : 'Paused'; renderSched(); $(`[data-task="${i}"]`).focus(); });

// ---------- navigation ----------
function show() {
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
  if (mod && k === 'm') { e.preventDefault(); go('chat'); return $('#modelBtn').click(); }
  if (mod && e.key === '\\') { e.preventDefault(); return toggleSide(); }
  if (e.key === 'Escape' && S.running) { e.preventDefault(); return stop(); }
});

// tooltips: native delay, no title attribute flicker
let tipT;
document.addEventListener('pointerover', e => {
  const t = e.target.closest('[data-tip]'); clearTimeout(tipT); $('#tip').hidden = true; if (!t) return;
  tipT = setTimeout(() => { const tip = $('#tip'), r = t.getBoundingClientRect(); tip.textContent = t.dataset.tip; tip.hidden = false; const w = tip.offsetWidth; tip.style.left = Math.max(6, Math.min(innerWidth - w - 6, r.left + r.width / 2 - w / 2)) + 'px'; tip.style.top = (r.bottom + 6 + 24 > innerHeight ? r.top - 30 : r.bottom + 6) + 'px'; }, 650);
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
    grip.addEventListener('pointerup', () => { grip.removeEventListener('pointermove', mv); win.classList.remove('resizing'); try { localStorage.setItem('hx-sidew', w); } catch {} }, { once: true });
  });
  grip.addEventListener('dblclick', () => { setW(256); try { localStorage.removeItem('hx-sidew'); } catch {} });
  grip.addEventListener('keydown', e => { if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') { e.preventDefault(); setW($('.side').getBoundingClientRect().width + (e.key === 'ArrowRight' ? 16 : -16)); } });
}

try { const t = localStorage.getItem('hx-theme'); if (t) document.documentElement.dataset.theme = t; } catch {}
const qs = new URLSearchParams(location.search); if (qs.get('theme')) document.documentElement.dataset.theme = qs.get('theme');
renderEffort();
show();
toBottom();
}
