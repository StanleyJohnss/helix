// Helix · Instrument. Interactive mockup; data is fake, layout follows macos/UI.
{
const $ = (s, r = document) => r.querySelector(s);
const $$ = (s, r = document) => [...r.querySelectorAll(s)];
const esc = s => String(s).replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const inl = s => esc(s).replace(/`([^`]+)`/g, '<code>$1</code>').replace(/\*\*([^*]+)\*\*/g, '<b>$1</b>').replace(/~([^~]+)~/g, '<s>$1</s>').replace(/ ?\{\{ev:(\d+)\}\}/g, (m, n) => evRef(n));
const evLabel = { current: 'Current', past: 'Before the fix', stale: 'Stale', open: 'Not checked' };
function evRef(n) { const e = EV[n]; if (!e) return ''; const al = e.state === 'open' ? `${e.claim}: not checked yet` : `${e.claim}: observed ${e.at} on ${e.on}${e.state === 'stale' ? ', changed since' : ''}`; return ` <button class="evref s-${e.state}" data-ev="${n}" aria-label="${esc(al)}" data-tip="${e.state === 'open' ? 'Not checked yet' : `Observed ${e.at} · ${e.on}${e.state === 'stale' ? ' · changed since' : ''}`}">${e.state === 'open' ? 'open' : e.at}</button>`; }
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
  moon: svg('<path d="M12.5 9.6A5 5 0 0 1 6.4 3.5a5 5 0 1 0 6.1 6.1Z"/>'),
  agent: svg('<circle cx="4.5" cy="4" r="1.6"/><circle cx="11.5" cy="12" r="1.6"/><path d="M4.5 5.6v2.2c0 1.6 1.3 2.6 2.9 2.6h2.5"/><path d="M4.5 7.5V13"/>'),
  inf: '<svg viewBox="0 0 20 12" class="infg" aria-hidden="true"><path d="M10 6C8.4 3.9 7.1 2.75 5.6 2.75a3.25 3.25 0 0 0 0 6.5C7.1 9.25 8.4 8.1 10 6Zm0 0c1.6 2.1 2.9 3.25 4.4 3.25a3.25 3.25 0 0 0 0-6.5C12.9 2.75 11.6 3.9 10 6Z"/></svg>',
  archive: svg('<rect x="2.5" y="3" width="11" height="3" rx="1"/><path d="M3.5 6v6c0 .6.4 1 1 1h7c.6 0 1-.4 1-1V6M6.5 8.5h3"/>'),
  mark: '<svg viewBox="0 0 24 24" class="glyph" aria-hidden="true"><rect width="24" height="24" rx="6.5" fill="currentColor" stroke="none"/><path d="M8 4.5c0 3.8 8 3.8 8 7.5s-8 3.7-8 7.5" stroke="var(--canvas)" stroke-width="2.1"/><path d="M16 4.5c0 3.8-8 3.8-8 7.5s8 3.7 8 7.5" stroke="var(--acc)" stroke-width="2.1"/></svg>'
};

// ---------- data ----------
const models = [
  { n: 'GPT-6.3 Astra', s: 'Astra', d: 'Default for long agent runs', steps: ['Low', 'Medium', 'High', 'Extra High', 'Max'], def: 1, persist: true },
  { n: 'GPT-6.3 Astra Mini', s: 'Astra Mini', d: 'Faster, for light tasks', steps: ['Low', 'Medium', 'High'], def: 1, persist: false },
  { n: 'GPT-6.2', s: 'GPT-6.2', d: 'Previous generation', steps: ['Low', 'Medium', 'High'], def: 1, persist: false }
];
const projects = [
  { id: 'helix', name: 'helix', open: true, chats: [ { id: 'wake', t: 'Fix double wake after sleep' }, { id: 'sleep', t: 'Real sleep test', wait: '02:00' }, { id: 'tz', t: 'Planner time zones', unread: true }, { id: 'notes', t: 'Release notes for 0.9' } ] },
  { id: 'site', name: 'helix-site', open: true, chats: [ { id: 'og', t: 'Social preview card' } ] },
  { id: 'research', name: 'research', open: false, chats: [ { id: 'ipc', t: 'Compare Rust IPC crates' } ] }
];
const loose = [ { id: 'trip', t: 'Lisbon trip checklist' } ];
const allChats = () => [...projects.flatMap(p => p.chats.map(c => ({ ...c, p: p.name }))), ...loose.map(c => ({ ...c, p: '' }))];
const projectOf = id => projects.find(p => p.chats.some(c => c.id === id));

// Evidence: every claim is tied to the moment and the file version it was observed on.
const EV = {
  1: { claim: 'The test fails before the fix', obs: '`wake::resume_fires_once` counted 2 runs', src: '`cargo test` · exit 101', at: '12:59', on: 'due.rs before the edit', state: 'past' },
  2: { claim: 'The test passes after the fix', obs: '14 passed, 0 failed', src: '`cargo test` · background job 4', at: '13:01', on: 'due.rs @ 3f9a2c1', state: 'current' },
  3: { claim: 'One fire after a real sleep', obs: '1 run at 02:00:04 after 2h 18m asleep', src: '`helix-test sleep-cycle`', at: '02:00', on: 'Mac on AC power', state: 'current' },
  4: { claim: 'Stored schedule format unchanged', obs: '`schema.sql` had no diff', src: '`git diff --stat`', at: '13:01', on: 'working tree @ 3f9a2c1', state: 'stale', why: '`schema.sql` changed at 13:20 in “Planner time zones”' },
  5: { claim: 'Real sleep cycle on hardware', obs: 'Not observed in this run', src: '', at: '', on: '', state: 'open', why: 'Moved to “Real sleep test”, tonight 02:00' },
  6: { claim: 'One fire on battery', obs: 'Waiting for tonight’s run', src: '', at: '', on: '', state: 'open', why: 'Checked after 02:00 tonight' },
  7: { claim: 'Still one run this morning', obs: '1 run recorded since yesterday', src: '`helix-test sleep-cycle --since yesterday`', at: '09:15', on: 'service log', state: 'current' }
};

// A run is one line of typed events: actions, goal versions, memory edits, waits, sleep, agents, questions.
const wakeRun = { type: 'run', secs: 134, meta: '3 commands · 1 memory edit · goal v2', open: false, steps: [
  { k: 'goal', t: 'Goal v1', d: 'fix the double fire after wake, test first', du: '12:58' },
  { k: 'file', t: 'Read 3 files', d: 'wake.rs, planner/due.rs, tests/wake.rs', du: '0.2s' },
  { k: 'term', t: '`rg -n "fire_due" service/src`', du: '0.1s', out: 'service/src/wake.rs:88:    let due = planner.fire_due(now)?;\nservice/src/wake.rs:131:        planner.fire_due(resume_at)?;' },
  { k: 'term', t: '`cargo test -p helix-service wake::`', du: 'exit 101', bad: true, out: 'test wake::resume_fires_once ... FAILED\nassertion `left == right` failed\n  left: 2\n right: 1' },
  { k: 'goal', t: 'Goal v2', d: 'from your message, queued into this run', du: '12:59', msg: 'Keep the stored schedule format.' },
  { k: 'mem', t: 'Astra hid 2 test logs from its context', d: '−14.2k tokens, originals kept', du: '13:00' },
  { k: 'edit', t: 'Edited `service/src/planner/due.rs`', d: '+9 −3', du: '' },
  { k: 'wait', t: 'Waited for `cargo test` in the background', d: 'no model requests', du: '5.9s' },
  { k: 'resume', t: 'Resumed when the command finished', d: '14 passed', du: '13:01' },
  { k: 'agent', t: 'Agent checked the pmset log', d: 'one wake at 02:00:03, no duplicate', du: '48s' }
] };
const wakeReply = [
  { t: 'p', s: 'The task fired twice because two paths both treat the missed slot as due. `on_wake` replays missed runs, and the regular tick a few milliseconds later still sees the same slot: the replay never recorded which slot it claimed, and `last_fired` was one value shared by every task.' },
  { t: 'p', s: 'I moved the bookkeeping into `fire_due` and keyed it by task, so whichever path runs first claims the slot:' },
  { t: 'code', s: 'let fresh = self.last_fired.get(&task)\n    .map_or(true, |t| *t < slot);\nif !fresh { continue; }\nself.last_fired.insert(task, slot);' },
  { t: 'li', s: '**Test:** `wake::resume_fires_once` sleeps across a due slot on a fake clock and counts runs. It failed with 2 before the change {{ev:1}} and passes now {{ev:2}}.' },
  { t: 'li', s: '**Scope:** one file. The schedule format and stored state are unchanged {{ev:4}}.' },
  { t: 'li', s: '**Not checked:** a real sleep cycle on hardware {{ev:5}}.' },
  { t: 'p', s: 'I set up “Real sleep test” for tonight at 02:00. It wakes the Mac and reports in that chat.' }
];
const sleepRun = { type: 'run', secs: 0, open: true, head: ['Worked overnight', '4h 14m across sleep'], steps: [
  { k: 'goal', t: 'Goal v1', d: 'sleep across 02:00 twice, on AC then battery, one fire each time', du: '21:47' },
  { k: 'clock', t: 'Schedule “Real sleep test” requested a Mac wake for 01:59', d: 'wake helper', du: '21:48' },
  { k: 'wait', t: 'Waited until 02:00', d: 'no model requests', du: '21:48' },
  { k: 'sleep', t: 'Mac asleep', d: '23:41 → 01:59, 2h 18m', du: '' },
  { k: 'resume', t: 'Resumed on the timer', d: '4 s late', du: '02:00' },
  { k: 'term', t: '`pmset -g log | rg "Wake from"`', du: '0.3s' },
  { k: 'term', t: '`helix-test sleep-cycle --count`', d: '1 run at 02:00:04', du: '1.2s' },
  { k: 'mem', t: 'Astra updated its notes', d: 'run 1 of 2 passed on AC power', du: '02:01' },
  { k: 'ask', t: 'Asked whether you can unplug for run 2', d: 'only run 2 waited for the answer', du: '02:01', msg: 'Yes, I’ll unplug at 23:00' }
] };
const WAIT_NOTE = 'If the Mac is asleep, Helix continues when it’s available';
const sleepWait = { type: 'run', open: true, waiting: true, head: ['Waiting', 'until 02:00 · Local continuation'], steps: [
  { k: 'wait', t: 'Waiting until 02:00', d: 'no model requests', live: true, du: '09:14' }
] };
const sleepReply = [ { t: 'p', s: 'Run 1 of 2 passed {{ev:3}}: after 2h 18m of sleep the task fired once, 4 seconds after 02:00. I’ll repeat it on battery tonight and post the result here.' } ];

// What the inspector reads for a chat: run state, goal versions, Astra's memory, evidence.
const INS = {
  wake: {
    state: 'Completed', k: 'done', cond: 'Worked for 2m 14s', mode: 'Local continuation', started: 'Today 12:58', elapsed: '2m 14s', req: 18, dec: [61, 2048],
    goals: [ { v: 1, at: '12:58', t: 'After the Mac wakes from sleep, the wake helper sometimes fires the same scheduled task twice. Find the cause and fix it, with a test that fails before the fix.' }, { v: 2, at: '12:59', t: 'Keep the stored schedule format.' } ],
    bg: [ { k: 'agent', t: 'Check the pmset log', s: 'Done · 48s' }, { k: 'term', t: 'cargo test -p helix-service', s: 'Done · 5.9s' } ],
    mem: { ver: 14, at: '13:01', win: 192, hidden: 14.2, comp: [ ['Your instructions', 2.1], ['Goal and your messages', 0.9], ['Astra’s notes', 1.8], ['Kept sources', 21.6], ['Recent turns', 46.6] ],
      note: [ ['Goal', ['Fix the double fire after wake, test first', 'Keep the stored schedule format (v2)']], ['Facts', ['`on_wake` replays the missed slot and the tick sees it again (wake.rs:88, :131)', '`last_fired` was shared by every task']], ['Disproved', ['~Clock skew after sleep~ (pmset shows one wake)']], ['Next', ['Real sleep cycle on hardware']] ],
      edits: [ { v: 14, op: 'Edited notes', d: 'added “Next”', at: '13:01' }, { v: 13, op: 'Hid 2 blocks', d: 'test logs, −14.2k tokens', at: '13:00', act: 'Show again' }, { v: 12, op: 'Kept as evidence', d: 'due.rs lines 80–140', at: '12:59' }, { v: 11, op: 'Struck a hypothesis', d: 'clock skew, disproved by pmset', at: '12:59' } ],
      archive: [412, '38 MB'] },
    ev: [2, 1, 4, 5]
  },
  sleep: {
    state: 'Waiting', k: 'wait', cond: 'until 02:00 · ' + 'if the Mac is asleep, it continues when available', mode: 'Local continuation', started: 'Yesterday 21:47', elapsed: '11h 27m, 4h 14m working', req: 23, dec: [88, 2048],
    goals: [ { v: 1, at: 'Yesterday 21:47', t: 'Run the real sleep test: let the Mac sleep across 02:00 and check the task fires once. Then repeat on battery the next night.' } ],
    bg: [ { k: 'clock', t: 'Chat timer · 02:00', s: 'No Mac wake' }, { k: 'clock', t: 'Schedule wake · 01:59', s: 'Requested, not guaranteed' } ],
    mem: { ver: 21, at: '02:01', win: 192, hidden: 22.4, comp: [ ['Your instructions', 2.1], ['Goal and your messages', 0.6], ['Astra’s notes', 2.4], ['Kept sources', 9.8], ['Recent turns', 18.3] ],
      note: [ ['Goal', ['Two real sleep cycles across 02:00: AC, then battery']], ['Results', ['Run 1, AC power: one fire at 02:00:04 after 2h 18m asleep']], ['Waiting on', ['Run 2 on battery, tonight 02:00. You unplug at 23:00']] ],
      edits: [ { v: 21, op: 'Edited notes', d: 'run 1 result', at: '02:01' }, { v: 19, op: 'Compacted', d: 'kept goal, notes and 6 sources', at: '02:00', act: 'Restore' }, { v: 17, op: 'Hid 1 block', d: 'pmset output, −22.4k tokens', at: '02:00', act: 'Show again' } ],
      archive: [1287, '112 MB'] },
    ev: [3, 6]
  }
};
const shortConv = {
  tz: ['Schedules created in Lisbon show the wrong hour after I fly to Kyiv. Which zone do we store?', 'Each task stores the zone it was created in (`Europe/Lisbon`) and fires on that wall clock. Nothing moved: only the display looked shifted. I added the zone name next to every time in the list.'],
  notes: ['Draft release notes for 0.9 from the merged PRs.', 'Drafted in `docs/progress.md`: 11 user-facing changes in four groups. I left out three internal refactors and marked two unclear PR titles for you.'],
  og: ['Make the social preview card match the new mark.', 'Rebuilt `social-preview.png` at 1280×640 from the SVG mark and the wordmark. The file is 84 KB.'],
  ipc: ['Compare Rust IPC options for a UI process talking to a per-user service on macOS.', 'For one Mac and one user, a Unix domain socket with length-prefixed frames is the simplest robust choice. XPC adds launchd integration and code-signing checks but ties you to Apple APIs.'],
  trip: ['Make a packing list for four days in Lisbon in late December.', 'Ten items, sorted by bag. Rain jacket and comfortable shoes first: about 15 °C, rain on two of the four days.']
};
const tasks = [
  { name: 'Morning inbox triage', cad: 'Weekdays at 08:30', next: 'Tomorrow 08:30', on: true },
  { name: 'Real sleep test', cad: 'Tonight, then done', next: 'Tonight 02:00', on: true, wake: true },
  { name: 'Dependency audit', cad: 'Mondays at 10:00', next: 'Mon 10:00', on: true },
  { name: 'Tidy working memory', cad: 'Daily at 23:00', next: 'Paused', on: false }
];

// ---------- state ----------
const S = {
  chat: 'wake', view: 'chat', side: true, ins: innerWidth > 1100, tab: 'run', model: 0, effort: 2, fast: false, persist: false,
  running: false, runChat: null, t0: 0, timers: [],
  convs: { wake: [ { type: 'user', s: 'After the Mac wakes from sleep, the wake helper sometimes fires the same scheduled task twice. Find the cause and fix it, with a test that fails before the fix.' }, wakeRun, { type: 'reply', b: wakeReply, done: false } ] }
};
S.convs.sleep = [ { type: 'user', s: 'Run the real sleep test: let the Mac sleep across 02:00 and check the task fires once. Then repeat on battery the next night.' }, sleepRun, { type: 'reply', b: sleepReply, done: true }, sleepWait ];
for (const [k, [q, a]] of Object.entries(shortConv)) S.convs[k] = [ { type: 'user', s: q }, { type: 'run', secs: 41, meta: '2 commands', open: false, steps: [ { k: 'file', t: 'Read 2 files', du: '0.1s' }, { k: 'term', t: '`rg -n "zone" service/src`', du: '0.1s' } ] }, { type: 'reply', b: [ { t: 'p', s: a } ], done: true } ];
const thread = $('#thread'), scroll = $('#scroll'), input = $('#input');

// ---------- sidebar ----------
function chatRow(c, nested) {
  const live = S.running && S.runChat === c.id;
  const ind = live ? '<span class="ind"><span class="spin"></span></span>' : c.wait ? `<span class="wt" aria-label="Waiting until ${c.wait}">${I.clock}${c.wait}</span>` : c.unread ? '<span class="ind unread" aria-label="Unread"></span>' : '';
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
const NODE = { goal: '<i class="n-goal"></i>', mem: '<i class="n-mem"></i>', wait: '<i class="n-wait"></i>', resume: '<i class="n-res"></i>', ask: '<i class="n-ask">?</i>', sleep: I.moon, agent: I.agent };
function stepHTML(s) {
  const cls = ['st', 'k-' + s.k, s.bad && 'bad', s.now && 'run-now', s.live && 'live'].filter(Boolean).join(' ');
  const right = s.now ? '<span class="spin"></span>' : `<span class="du">${esc(s.du || '')}</span>`;
  return `<div class="${cls}"><span class="nd">${NODE[s.k] || I[s.k] || I.term}</span><span class="tt">${inl(s.t)}${s.d ? ` <span class="dd">${inl(s.d)}</span>` : ''}</span>${right}</div>${s.msg ? `<div class="stmsg"><span>You</span>${esc(s.msg)}</div>` : ''}${s.out && s.bad ? `<div class="sto">${esc(s.out)}</div>` : ''}`;
}
function runHTML(r, i) {
  const head = r.live ? `<b class="live">Working</b><small>${fmt(Math.round((Date.now() - S.t0) / 1000))}</small>`
    : r.waiting ? `<b class="wait">${esc(r.head[0])}</b><small>${esc(r.head[1])}</small>`
    : r.head ? `<b>${esc(r.head[0])}</b><small>${esc(r.head[1])}</small>`
    : r.stopped ? `<b>Stopped after ${fmt(r.secs)}</b>` : `<b>Worked for ${fmt(r.secs)}</b><small>${esc(r.meta || '')}</small>`;
  return `<div class="run${r.open ? ' open' : ''}${r.waiting ? ' waiting' : ''}" data-run="${i}"><button class="rh" data-act="run" aria-expanded="${!!r.open}">${head}<svg class="chev" viewBox="0 0 16 16"><path d="m6 3.5 4.5 4.5L6 12.5"/></svg></button>
    <div class="steps">${r.steps.map(stepHTML).join('')}</div></div>`;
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
  const w = conv.findLast(m => m.waiting);
  if (w) { w.waiting = false; w.head = ['Woke on your message', 'the 02:00 timer was cleared']; w.steps = [ { k: 'wait', t: 'Waited until your message', d: 'no model requests', du: '09:15' }, { k: 'resume', t: 'Resumed on your message', d: 'Astra will set the timer again', du: '09:15' } ]; S.rewait = S.chat; }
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
    if (S.rewait && S.convs[S.rewait] === conv) { conv.push({ type: 'run', open: true, waiting: true, head: ['Waiting', 'until 02:00 · Local continuation'], steps: [ { k: 'wait', t: 'Waiting until 02:00 again', d: 'no model requests', live: true, du: '09:16' } ] }); S.rewait = null; }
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
  renderStatus(); sendState(); renderIns();
}
function renderStatus() {
  const b = $('#status');
  const wr = S.view === 'chat' && !ownsRun() && (S.convs[S.chat] || []).some(m => m.waiting);
  if (wr) { b.hidden = false; if (b.dataset.l !== 'wait') { b.dataset.l = 'wait'; b.classList.add('st-wait'); b.innerHTML = `<span class="infw">${I.clock}</span><span class="lbl">Waiting until 02:00</span><span class="el">no model requests</span><button type="button" class="wakeb" data-act="wake">Wake</button>`; b.setAttribute('aria-label', 'Waiting until 02:00. ' + WAIT_NOTE); b.dataset.tip = WAIT_NOTE; } return; }
  b.classList.remove('st-wait');
  b.hidden = !(S.running && S.view === 'chat' && S.chat === S.runChat);
  if (b.hidden) { b.dataset.l = ''; return; }
  const l = S.label || 'Working';
  if (b.dataset.l !== l) { b.dataset.l = l; b.innerHTML = `<span class="pulse"></span><span class="lbl">${esc(l)}</span><span class="el">${fmt(Math.round((Date.now() - S.t0) / 1000))}</span><kbd class="esc">esc</kbd>`; b.setAttribute('aria-label', `Stop run. ${l}`); }
}
setInterval(() => { if (!S.running) return; const t = fmt(Math.round((Date.now() - S.t0) / 1000)); const el = $('#status:not(.st-wait) .el'); if (el) el.textContent = t; const h = $('.rh b.live'); if (h && h.nextElementSibling) h.nextElementSibling.textContent = t; }, 500);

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
function renderSvc() {
  const on = tasks.filter(t => t.on), nxt = on.filter(t => !t.wake)[0], wk = on.find(t => t.wake);
  $('#svcList').innerHTML = `<div class="svr"><span class="svi">${I.clock}</span><span><b>Real sleep test</b><small>Chat waiting until 02:00</small></span></div>${nxt ? `<div class="svr"><span class="svi svi-c"></span><span><b>${esc(nxt.name)}</b><small>${esc(nxt.next)}</small></span></div>` : ''}${wk ? `<div class="svr"><span class="svi svi-p"><svg viewBox="0 0 16 16" aria-hidden="true"><path d="M8 2.5v4M4.6 4.4a5 5 0 1 0 6.8 0"/></svg></span><span><b>Mac wake requested</b><small>Tonight 01:59 for ${esc(wk.name)} · not guaranteed</small></span></div>` : ''}`;
  $('#svcStop small').textContent = `Pauses 1 waiting run and ${on.length} schedule${on.length === 1 ? '' : 's'}`;
  $('#svcBtn small').textContent = `1 waiting${wk ? ' · wake at 01:59' : ''}`;
}
$('#svcBtn').addEventListener('click', e => { e.stopPropagation(); renderSvc(); if (openPop === $('#svcPop')) return hidePop(); showPop($('#svcPop'), e.currentTarget, e.detail === 0); });
$('#usageBtn').addEventListener('click', e => { e.stopPropagation(); if (openPop === $('#usePop')) return hidePop(); showPop($('#usePop'), e.currentTarget, e.detail === 0); });
document.addEventListener('pointerdown', e => { if (openPop && !e.target.closest('.pop') && !e.target.closest('#modelBtn,#usageBtn,#svcBtn')) hidePop(false); });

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


// ---------- inspector: run, memory, evidence ----------
function insFor(id) {
  const live = S.running && S.runChat === id;
  if (INS[id]) return live ? { ...INS[id], state: 'Running', k: 'run', cond: S.label || 'Working', elapsed: fmt(Math.round((Date.now() - S.t0) / 1000)) } : INS[id];
  const conv = S.convs[id] || [], first = conv.find(m => m.type === 'user'), run = conv.find(m => m.type === 'run');
  return { state: S.running && S.runChat === id ? 'Running' : 'Completed', k: S.running && S.runChat === id ? 'run' : 'done', cond: run && run.secs ? `Worked for ${fmt(run.secs)}` : 'Working', mode: 'Local continuation', started: 'Today', elapsed: run && run.secs ? fmt(run.secs) : '—', req: 3, dec: [4, 2048],
    goals: first ? [ { v: 1, at: 'Today', t: first.s } ] : [], bg: [], mem: null, ev: [] };
}
const stateGlyph = k => k === 'wait' ? `<span class="ig ig-wait">${I.clock}</span>` : k === 'run' ? '<span class="ig ig-run"><span class="spin"></span></span>' : `<span class="ig ig-done">${I.check}</span>`;
function insRun(d) {
  const pct = Math.max(1, d.dec[0] / d.dec[1] * 100).toFixed(1);
  return `<section class="isec"><div class="istate">${stateGlyph(d.k)}<div class="isx"><b>${esc(d.state)}</b><small>${esc(d.cond)}</small></div>${d.k === 'wait' ? '<button type="button" class="pbtn" data-act="wake">Wake</button>' : ''}</div>
    <dl class="kv"><div><dt>Mode</dt><dd>${esc(d.mode)}</dd></div><div><dt>Started</dt><dd>${esc(d.started)}</dd></div><div><dt>Elapsed</dt><dd>${esc(d.elapsed)}</dd></div><div><dt>Model requests</dt><dd class="num">${d.req}${d.k === 'wait' ? ' <small>· none while waiting</small>' : ''}</dd></div></dl>
    <div class="ll"><span>Decisions</span><span class="num">${d.dec[0]} <small>of ${d.dec[1].toLocaleString('en')}</small></span></div><div class="bar"><i class="used" style="--v:${pct}%"></i></div></section>
  <section class="isec"><h3>Goal</h3>${d.goals.map(g => `<div class="gl"><span class="gv">v${g.v}</span><div><p>${esc(g.t)}</p><small>${g.v === 1 ? 'Your request' : 'Added while it ran'} · ${esc(g.at)}</small></div></div>`).join('')}<p class="ihint">Kept word for word, separate from Astra’s notes.</p></section>
  ${d.bg.length ? `<section class="isec"><h3>Agents and commands</h3>${d.bg.map(b => `<div class="bgr">${I[b.k] || I.term}<span>${esc(b.t)}</span><small>${esc(b.s)}</small></div>`).join('')}</section>` : ''}`;
}
function insMem(d) {
  const m = d.mem;
  if (!m) return `<div class="ins-empty"><b>No working notes</b><p>Astra didn’t need memory for this task. Short tasks usually run on the plain conversation.</p></div>`;
  const tot = m.comp.reduce((a, c) => a + c[1], 0);
  return `<section class="isec"><div class="ush"><b>Next request</b><span class="num">${tot.toFixed(1)}k <small>of ${m.win}k</small></span></div>
    <div class="comp" role="img" aria-label="Context composition">${m.comp.map((c, i) => `<i class="c${i}" style="flex:${c[1]}"></i>`).join('')}<i class="cfree" style="flex:${m.win - tot}"></i></div>
    <ul class="legend">${m.comp.map((c, i) => `<li><i class="lsw c${i}"></i><span>${c[0]}</span><span class="num">${c[1]}k</span></li>`).join('')}<li class="hid"><i class="lsw hatch"></i><span>Hidden by Astra, not sent</span><span class="num">${m.hidden}k</span></li></ul></section>
  <section class="isec"><div class="ush"><b>Astra’s notes</b><span class="sub">Version ${m.ver} · ${m.at}</span></div><div class="note">${m.note.map(([h, items]) => `<h4>${h}</h4><ul>${items.map(x => `<li>${inl(x)}</li>`).join('')}</ul>`).join('')}</div><p class="ihint">Astra writes these itself. Helix saves every version.</p></section>
  <section class="isec"><h3>Changes by Astra</h3>${m.edits.map(e => `<div class="edr"><span class="evv">v${e.v}</span><span class="edt"><b>${esc(e.op)}</b><small>${esc(e.d)} · ${e.at}</small></span>${e.act ? `<span class="rev">${e.act === 'Restore' ? 'Originals kept' : 'Reversible'}</span>` : ''}</div>`).join('')}<p class="ihint">Astra hides, restores and reverts these itself. Opening an older version leaves the context as it is.</p></section>
  <section class="isec arch">${I.archive}<span class="isx"><b>Archive</b><small>${m.archive[0].toLocaleString('en')} records · ${m.archive[1]} · Astra searches this chat and conversations in helix</small></span></section>`;
}
function insEv(d) {
  if (!d.ev.length) return `<div class="ins-empty"><b>No recorded evidence</b><p>Claims in replies link here with the time and file version they were observed on.</p></div>`;
  const order = ['current', 'stale', 'past', 'open'];
  return order.map(st => { const items = d.ev.filter(n => EV[n].state === st); if (!items.length) return '';
    return `<section class="isec"><h3>${evLabel[st]}</h3>${items.map(n => { const e = EV[n]; return `<div class="evi s-${e.state}" data-evi="${n}"><b>${esc(e.claim)}</b><p>${inl(e.obs)}</p>${e.at ? `<small>${inl(e.src)} · ${e.at} · ${esc(e.on)}</small>` : ''}${e.why ? `<small class="why">${inl(e.why)}</small>` : ''}</div>`; }).join('')}</section>`; }).join('');
}
function renderIns() {
  const w = $('#win'); w.classList.toggle('insp', S.ins);
  $('#insBtn').setAttribute('aria-pressed', S.ins);
  if (!S.ins) return;
  $$('#ins [data-tab]').forEach(b => { b.setAttribute('aria-selected', b.dataset.tab === S.tab); b.tabIndex = b.dataset.tab === S.tab ? 0 : -1; });
  const body = $('#insBody'); body.setAttribute('aria-labelledby', 'tab-' + S.tab);
  if (S.view !== 'chat' || !S.chat) { body.innerHTML = '<div class="ins-empty"><b>No run selected</b><p>Open a chat to see its run, Astra’s memory and the evidence behind its replies.</p></div>'; return; }
  const d = insFor(S.chat);
  body.innerHTML = S.tab === 'mem' ? insMem(d) : S.tab === 'ev' ? insEv(d) : insRun(d);
}
function openIns(tab, ev) {
  S.ins = true; if (tab) S.tab = tab; renderIns();
  if (ev) { const el = $(`[data-evi="${ev}"]`); if (el) { el.scrollIntoView({ block: 'nearest' }); el.classList.remove('flash'); void el.offsetWidth; el.classList.add('flash'); } }
}
$('#ins').addEventListener('click', e => { const t = e.target.closest('[data-tab]'); if (t) { S.tab = t.dataset.tab; renderIns(); t.focus(); } });
$('#ins').addEventListener('keydown', e => { const t = e.target.closest('[data-tab]'); if (!t || !['ArrowLeft', 'ArrowRight'].includes(e.key)) return; const tabs = ['run', 'mem', 'ev'], i = tabs.indexOf(S.tab); S.tab = tabs[(i + (e.key === 'ArrowRight' ? 1 : 2)) % 3]; renderIns(); $(`#ins [data-tab="${S.tab}"]`).focus(); });

// Wake: the user ends a wait early; the run resumes, checks, and waits again.
function wakeRun_() {
  const conv = S.convs[S.chat] || [], w = conv.findLast(m => m.waiting);
  if (!w || S.waking) return;
  S.waking = true; setTimeout(() => { S.waking = false; }, 1200);
  w.waiting = false; w.head = ['Woke early', 'you pressed Wake at 09:15']; w.steps[0] = { k: 'wait', t: 'Waited until you pressed Wake', d: 'no model requests', du: '09:15' };
  w.steps.push({ k: 'resume', t: 'Resumed early by you', d: 'Helix told Astra the old 02:00 deadline', du: '09:15' }, { k: 'term', t: '`helix-test sleep-cycle --count --since yesterday`', d: 'still 1 run', du: '0.9s' });
  conv.push({ type: 'reply', done: false, b: [ { t: 'p', s: 'Nothing changed since last night: still one run recorded {{ev:7}}. I set the 02:00 timer again.' } ] });
  conv.push({ type: 'run', open: true, waiting: true, head: ['Waiting', 'until 02:00 · Local continuation'], steps: [ { k: 'wait', t: 'Waiting until 02:00 again', d: 'no model requests', live: true, du: '09:15' } ] });
  if (INS[S.chat] && !INS[S.chat].ev.includes(7)) INS[S.chat].ev.unshift(7);
  hidePop(false); $('#status').dataset.l = ''; renderThread(); renderStatus(); renderIns(); toBottom();
}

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
  setTimeout(renderIns);
  $('#vChat').hidden = S.view !== 'chat'; $('#vSched').hidden = S.view !== 'sched';
  if (S.view === 'sched') renderSched(); else renderThread();
  renderTree(); renderCrumb(); renderStatus(); sendState();
}
function openChat(id) { S.chat = id; S.view = 'chat'; const c = allChats().find(x => x.id === id); if (c) { const src = projects.flatMap(p => p.chats).concat(loose).find(x => x.id === id); src.unread = false; } show(); toBottom(); input.focus(); }
function newChat() { S.chat = null; S.view = 'chat'; show(); input.focus(); }
function go(v) { S.view = v; show(); if (v === 'chat') input.focus(); }
function toggleSide() { const w = $('#win'); if (matchMedia('(max-width:760px)').matches) w.classList.toggle('peek'); else w.classList.toggle('noside'); }

document.addEventListener('click', e => {
  const ev = e.target.closest('[data-ev]'); if (ev) { if (!matchMedia('(max-width:900px)').matches) openIns('ev', ev.dataset.ev); return; }
  const t = e.target.closest('[data-chat],[data-act],[data-proj],[data-sec],[data-sug],.status');
  if (!t) return;
  if (t.matches('.status')) { if (ownsRun()) stop(); return; }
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
    case 'ins': S.ins = !S.ins; return renderIns();
    case 'wake': return wakeRun_();
    case 'memory': hidePop(false); return openIns('mem');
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
  if (mod && e.altKey && e.code === 'KeyI') { e.preventDefault(); S.ins = !S.ins; return renderIns(); }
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
