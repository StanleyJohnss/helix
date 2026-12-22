// Helix · Instrument. Interactive mockup; data is fake, layout follows macos/UI.
{
const $ = (s, r = document) => r.querySelector(s);
const $$ = (s, r = document) => [...r.querySelectorAll(s)];
const { icon, glyph, mark, hydrate, Braid, reduce, work: W } = HX;
hydrate();
const esc = s => String(s).replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const inl = s => esc(s).replace(/`([^`]+)`/g, '<code>$1</code>').replace(/\*\*([^*]+)\*\*/g, '<b>$1</b>').replace(/~([^~]+)~/g, '<s>$1</s>').replace(/ ?\{\{ev:(\d+)\}\}/g, (m, n) => evRef(n));
const plain = s => String(s).replace(/[`*~]/g, '');
const evLabel = { current: 'Current', past: 'Before the fix', stale: 'Stale', open: 'Not checked' };
const evTip = e => e.state === 'open' ? 'Not checked yet' : `Observed ${e.at}, ${e.on}${e.state === 'stale' ? ', changed since' : ''}`;
function evRef(n) { const e = EV[n]; return e ? ` <button class="evref s-${e.state}" data-ev="${n}" aria-label="${esc(e.claim + ': ' + evTip(e))}" data-tip="${esc(evTip(e))}">${e.state === 'open' ? 'open' : e.at}</button>` : ''; }
const fmt = s => s < 60 ? `${s}s` : s < 3600 ? `${Math.floor(s / 60)}m ${String(s % 60).padStart(2, '0')}s` : `${Math.floor(s / 3600)}h ${Math.floor(s % 3600 / 60)}m`;
const plural = (n, w) => `${n} ${w}${n === 1 ? '' : 's'}`;

// ---------- keyed DOM patch: nodes survive a snapshot, so state changes can animate ----------
function morph(el, html) {
  const t = document.createElement('template'); t.innerHTML = html;
  const flips = new Map($$('[data-flip]', el).map(n => [n.dataset.key, n.getBoundingClientRect().top]));
  sync(el, t.content);
  if (!reduce && flips.size) $$('[data-flip]', el).forEach(n => {
    const from = flips.get(n.dataset.key); if (from == null) return;
    const d = from - n.getBoundingClientRect().top;
    if (Math.abs(d) > 1) n.animate([{ transform: `translateY(${d}px)` }, { transform: 'none' }], { duration: 360, easing: 'cubic-bezier(.16,1,.3,1)' });
  });
}
function sync(a, b) {
  const keyed = new Map(); for (const n of a.children) if (n.dataset && n.dataset.key) keyed.set(n.dataset.key, n);
  let cur = a.firstChild;
  for (const nb of [...b.childNodes]) {
    const k = nb.dataset && nb.dataset.key; let hit = k ? keyed.get(k) : null; if (hit) keyed.delete(k);
    if (!hit && !k && cur && cur.nodeType === nb.nodeType && cur.nodeName === nb.nodeName && !(cur.dataset && cur.dataset.key)) hit = cur;
    if (!hit) { a.insertBefore(nb, cur); if (k && a.dataset?.quiet == null && nb.classList && patched) nb.classList.add('in'); continue; }
    if (hit !== cur) a.insertBefore(hit, cur); else cur = cur.nextSibling;
    if (hit.nodeType === 3) { if (hit.data !== nb.data) hit.data = nb.data; continue; }
    for (const at of [...hit.attributes]) if (!nb.hasAttribute(at.name)) hit.removeAttribute(at.name);
    for (const at of nb.attributes) if (hit.getAttribute(at.name) !== at.value) hit.setAttribute(at.name, at.value);
    if (nb.dataset.skip == null) sync(hit, nb);
  }
  while (cur) { const n = cur.nextSibling; cur.remove(); cur = n; }
}
let patched = false; // no entrances on the first paint

// ---------- data ----------
const models = [
  { n: 'GPT-6.3 Astra', s: 'Astra', d: 'Default for long agent runs', steps: ['Low', 'Medium', 'High', 'Extra High', 'Max'], def: 1, persist: true },
  { n: 'GPT-6.3 Astra Mini', s: 'Astra Mini', d: 'Faster, for light tasks', steps: ['Low', 'Medium', 'High'], def: 1, persist: false },
  { n: 'GPT-6.2', s: 'GPT-6.2', d: 'Previous generation', steps: ['Low', 'Medium', 'High'], def: 1, persist: false }
];
const projects = [
  { id: 'helix', name: 'helix', open: true, chats: [ { id: 'cold', t: 'Cold start under 400 ms' }, { id: 'sleep', t: 'Real sleep test', wait: '02:00' }, { id: 'wake', t: 'Fix double wake after sleep' }, { id: 'tz', t: 'Planner time zones', unread: true }, { id: 'notes', t: 'Release notes for 0.9' } ] },
  { id: 'site', name: 'helix-site', open: true, chats: [ { id: 'og', t: 'Social preview card' } ] },
  { id: 'research', name: 'research', open: false, chats: [ { id: 'ipc', t: 'Compare Rust IPC crates' } ] }
];
const loose = [ { id: 'trip', t: 'Lisbon trip checklist' } ];
const allChats = () => [...projects.flatMap(p => p.chats.map(c => ({ ...c, p: p.name }))), ...loose.map(c => ({ ...c, p: '' }))];
const projectOf = id => projects.find(p => p.chats.some(c => c.id === id));
const chatRec = id => projects.flatMap(p => p.chats).concat(loose).find(c => c.id === id);

// Evidence: every claim is tied to the moment and the file version it was observed on.
const EV = {
  1: { claim: 'The test fails before the fix', obs: '`wake::resume_fires_once` counted 2 runs', src: '`cargo test`, exit 101', at: '12:59', on: 'due.rs before the edit', state: 'past' },
  2: { claim: 'The test passes after the fix', obs: '14 passed, 0 failed', src: '`cargo test`', at: '13:01', on: 'due.rs @ 3f9a2c1', state: 'current' },
  3: { claim: 'One fire after a real sleep', obs: '1 run at 02:00:04 after 2h 18m asleep', src: '`helix-test sleep-cycle`', at: '02:00', on: 'Mac on AC power', state: 'current' },
  4: { claim: 'Stored schedule format unchanged', obs: '`schema.sql` had no diff', src: '`git diff --stat`', at: '13:01', on: 'working tree @ 3f9a2c1', state: 'stale', why: '`schema.sql` changed at 13:20 in “Planner time zones”' },
  5: { claim: 'Real sleep cycle on hardware', obs: 'Not observed in this run', src: '', at: '', on: '', state: 'open', why: 'Moved to “Real sleep test”, tonight 02:00' },
  6: { claim: 'One fire on battery', obs: 'Waiting for tonight’s run', src: '', at: '', on: '', state: 'open', why: 'Checked after 02:00 tonight' },
  7: { claim: 'Still one run this morning', obs: '1 run recorded since yesterday', src: '`helix-test sleep-cycle --since yesterday`', at: '09:15', on: 'service log', state: 'current' },
  8: { claim: 'Cold start is 232 ms', obs: 'Median 232 ms, p95 244 ms over 40 runs', src: '`helix-bench cold-start`', at: '14:09', on: 'release build @ 81c0e4d', state: 'current' },
  9: { claim: 'Cold start with full history', obs: 'Median 562 ms over 5 runs', src: '`helix-bench cold-start --full-history`', at: '14:09', on: 'release build @ 81c0e4d', state: 'current' },
  10: { claim: 'IPC protocol unchanged', obs: '`docs/ipc.md` and `ipc.rs` have no diff', src: '`git diff --stat`', at: '14:09', on: 'working tree @ 81c0e4d', state: 'current' },
  11: { claim: 'Under 400 ms on 8 GB Macs', obs: 'No such Mac here', src: '', at: '', on: '', state: 'open', why: 'This Mac has 32 GB' },
  12: { claim: 'Cold start was 1,412 ms', obs: 'Median of 5 runs', src: '`helix-bench cold-start --runs 5`', at: '14:04', on: 'main @ 77d10b2', state: 'past' },
  13: { claim: 'The migration check costs 610 ms', obs: '610 ms of 702 ms before the socket opens', src: 'Agent “Trace service launch”', at: '14:06', on: 'migrate.rs before the edit', state: 'past' }
};
const WAIT_NOTE = 'If the Mac is asleep, Helix continues when it’s available';
const wakeRun = { type: 'run', secs: 134, meta: '1 agent, 3 commands', open: false, items: 'wake', steps: [
  { k: 'goal', t: 'Goal saved', d: 'word for word, apart from Astra’s notes', du: '12:58' },
  { k: 'file', t: 'Read 3 files', d: 'wake.rs, due.rs, tests/wake.rs', du: '0.2s' },
  { k: 'term', t: '`cargo test -p helix-service wake::`', du: 'exit 101', bad: true, out: 'test wake::resume_fires_once ... FAILED\nassertion `left == right` failed\n  left: 2\n right: 1' },
  { k: 'goal', t: 'Goal updated by your message', du: '12:59', msg: 'Keep the stored schedule format.' },
  { k: 'fold', t: 'Hid 2 test logs from its own context', d: '−14.2k tokens, originals kept', du: '13:00' },
  { k: 'edit', t: 'Edited `service/src/planner/due.rs`', d: '+9 −3' },
  { k: 'job', id: 'ct' },
  { k: 'open', id: 'pm' },
  { k: 'close', id: 'pm' }
] };
const wakeReply = [
  { t: 'p', s: 'The task fired twice because two paths both treat the missed slot as due. `on_wake` replays missed runs, and the regular tick a few milliseconds later still sees the same slot: the replay never recorded which slot it claimed, and `last_fired` was one value shared by every task.' },
  { t: 'p', s: 'I moved the bookkeeping into `fire_due` and keyed it by task, so whichever path runs first claims the slot:' },
  { t: 'code', s: 'let fresh = self.last_fired.get(&task)\n    .map_or(true, |t| *t < slot);\nif !fresh { continue; }\nself.last_fired.insert(task, slot);' },
  { t: 'li', s: '**Test:** `wake::resume_fires_once` sleeps across a due slot on a fake clock and counts runs. It failed with 2 before the change {{ev:1}} and passes now {{ev:2}}.' },
  { t: 'li', s: '**Scope:** one file. The schedule format and stored state are unchanged {{ev:4}}.' },
  { t: 'li', s: '**Not checked:** a real sleep cycle on hardware {{ev:5}}.' }
];
const sleepRun = { type: 'run', secs: 0, open: true, head: ['Worked overnight', '4h 14m across sleep'], steps: [
  { k: 'goal', t: 'Goal saved', d: 'sleep across 02:00 twice, on AC then battery', du: '21:47' },
  { k: 'clock', t: 'Schedule requested a Mac wake for 01:59', d: 'not guaranteed', du: '21:48' },
  { k: 'wait', t: 'Waited until 02:00', d: 'no model requests', du: '21:48' },
  { k: 'moon', t: 'Mac asleep', d: '23:41 to 01:59, 2h 18m' },
  { k: 'resume', t: 'Resumed on the timer', d: '4 s late', du: '02:00' },
  { k: 'term', t: '`helix-test sleep-cycle --count`', d: '1 run at 02:00:04', du: '1.2s' },
  { k: 'memory', t: 'Updated its notes', d: 'run 1 of 2 passed on AC power', du: '02:01' },
  { k: 'ask', t: 'Asked whether you can unplug for run 2', d: 'only run 2 waited for the answer', du: '02:01', msg: 'Yes, I’ll unplug at 23:00' }
] };
const waitEntry = at => ({ type: 'run', open: true, waiting: true, head: ['Waiting', 'until 02:00'], steps: [], at });
const sleepReply = [ { t: 'p', s: 'Run 1 of 2 passed {{ev:3}}: after 2h 18m of sleep the task fired once, 4 seconds after 02:00. I’ll repeat it on battery tonight and post the result here.' } ];

// What the panel reads for a chat: goal versions, Astra's memory, evidence.
const INS = {
  cold: {
    mode: 'Local continuation', started: 'Today 14:04', req: 41, dec: [118, 2048],
    goals: [ { v: 1, at: '14:04', t: 'Cold start of the app takes 1.4 s. Find where the time goes and bring it under 400 ms.' }, { v: 2, at: '14:07', t: 'Don’t touch the IPC protocol.' } ],
    mem: { ver: 9, at: '14:07', win: 192, hidden: 18.3, comp: [ ['Your instructions', 2.1], ['Goal and your messages', 0.5], ['Astra’s notes', 1.4], ['Results from agents', 6.2], ['Kept sources', 12.9], ['Recent turns', 31.8] ],
      note: [ ['Goal', ['Cold start under 400 ms, from 1,412 ms', 'No changes to the IPC protocol (v2)']], ['Facts', ['`store::migrate` costs 610 ms on every launch', 'The window waits for full history before it draws']], ['Disproved', ['~Dynamic linking is slow~ (41 ms in total)']], ['Next', ['Benchmark again when all three agents return']] ],
      edits: [ { v: 9, i: 'fold', op: 'Hid 2 traces', d: '−18.3k tokens', at: '14:06', rev: 'Reversible' }, { v: 8, i: 'memory', op: 'Edited notes', d: 'added the migration result', at: '14:06' }, { v: 7, i: 'evidence', op: 'Kept as evidence', d: 'flamegraph summary, 40 lines', at: '14:06' }, { v: 6, i: 'memory', op: 'Struck a hypothesis', d: 'dynamic linking', at: '14:05' } ],
      archive: [188, '21 MB'] },
    ev: [12, 13]
  },
  wake: {
    state: 'done', mode: 'Local continuation', started: 'Today 12:58', elapsed: '2m 14s', req: 18, dec: [61, 2048],
    goals: [ { v: 1, at: '12:58', t: 'After the Mac wakes from sleep, the wake helper sometimes fires the same scheduled task twice. Find the cause and fix it, with a test that fails before the fix.' }, { v: 2, at: '12:59', t: 'Keep the stored schedule format.' } ],
    mem: { ver: 14, at: '13:01', win: 192, hidden: 14.2, comp: [ ['Your instructions', 2.1], ['Goal and your messages', 0.9], ['Astra’s notes', 1.8], ['Results from agents', 0.4], ['Kept sources', 21.6], ['Recent turns', 46.2] ],
      note: [ ['Goal', ['Fix the double fire after wake, test first', 'Keep the stored schedule format (v2)']], ['Facts', ['`on_wake` replays the missed slot and the tick sees it again', '`last_fired` was shared by every task']], ['Disproved', ['~Clock skew after sleep~ (pmset shows one wake)']], ['Next', ['Real sleep cycle on hardware']] ],
      edits: [ { v: 14, i: 'memory', op: 'Edited notes', d: 'added “Next”', at: '13:01' }, { v: 13, i: 'fold', op: 'Hid 2 test logs', d: '−14.2k tokens', at: '13:00', rev: 'Reversible' }, { v: 12, i: 'evidence', op: 'Kept as evidence', d: 'due.rs lines 80 to 140', at: '12:59' }, { v: 11, i: 'memory', op: 'Struck a hypothesis', d: 'clock skew', at: '12:59' } ],
      archive: [412, '38 MB'] },
    ev: [2, 1, 4, 5]
  },
  sleep: {
    state: 'wait', mode: 'Local continuation', started: 'Yesterday 21:47', elapsed: '11h 27m, 4h 14m working', req: 23, dec: [88, 2048],
    goals: [ { v: 1, at: 'Yesterday 21:47', t: 'Run the real sleep test: let the Mac sleep across 02:00 and check the task fires once. Then repeat on battery the next night.' } ],
    mem: { ver: 21, at: '02:01', win: 192, hidden: 22.4, comp: [ ['Your instructions', 2.1], ['Goal and your messages', 0.6], ['Astra’s notes', 2.4], ['Results from agents', 0], ['Kept sources', 9.8], ['Recent turns', 18.3] ],
      note: [ ['Goal', ['Two real sleep cycles across 02:00: AC, then battery']], ['Results', ['Run 1, AC power: one fire at 02:00:04']], ['Waiting on', ['Run 2 on battery, tonight 02:00. You unplug at 23:00']] ],
      edits: [ { v: 21, i: 'memory', op: 'Edited notes', d: 'run 1 result', at: '02:01' }, { v: 19, i: 'archive', op: 'Compacted', d: 'kept goal, notes and 6 sources', at: '02:00', rev: 'Originals kept' }, { v: 17, i: 'fold', op: 'Hid pmset output', d: '−22.4k tokens', at: '02:00', rev: 'Reversible' } ],
      archive: [1287, '112 MB'] },
    ev: [3, 6]
  }
};
const shortConv = {
  tz: ['Schedules created in Lisbon show the wrong hour after I fly to Kyiv. Which zone do we store?', 'Each task stores the zone it was created in (`Europe/Lisbon`) and fires on that wall clock. Nothing moved: only the display looked shifted. The list shows the zone next to each time.'],
  notes: ['Draft release notes for 0.9 from the merged PRs.', 'Drafted in `docs/progress.md`: 11 user-facing changes in four groups. I left out three internal refactors and marked two unclear PR titles for you.'],
  og: ['Make the social preview card match the new mark.', 'Rebuilt `social-preview.png` at 1280×640 from the SVG mark and the wordmark. The file is 84 KB.'],
  ipc: ['Compare Rust IPC options for a UI process talking to a per-user service on macOS.', 'For one Mac and one user, a Unix domain socket with length-prefixed frames is the simplest robust choice. XPC adds launchd integration and code-signing checks but ties you to Apple APIs.'],
  trip: ['Make a packing list for four days in Lisbon in late December.', 'Ten items, sorted by bag. Rain jacket and comfortable shoes first: about 15 °C, rain on two of the four days.']
};
const tasks = [
  { name: 'Morning inbox triage', cad: 'Weekdays at 08:30, Europe/Lisbon', next: 'Tomorrow 08:30', on: true, i: 'inbox' },
  { name: 'Real sleep test', cad: 'Tonight 02:00, Europe/Lisbon', next: 'Tonight 02:00', on: true, wake: true, i: 'moon' },
  { name: 'Dependency audit', cad: 'Mondays at 10:00, Europe/Lisbon', next: 'Mon 10:00', on: true, i: 'file' },
  { name: 'Tidy working memory', cad: 'Daily at 23:00, Europe/Lisbon', next: 'Paused', on: false, was: 'Tonight 23:00', i: 'memory' }
];

// ---------- state ----------
const S = {
  chat: 'cold', view: 'chat', ins: innerWidth > 1180, tab: 'run', item: null, model: 0, effort: 2, fast: false, persist: false,
  runs: {}, drafts: {}, tops: {}, ask: true,
  convs: {
    cold: [ { type: 'user', s: INS.cold.goals[0].t }, { type: 'live', open: true }, { type: 'reply', b: null, late: true } ],
    wake: [ { type: 'user', s: INS.wake.goals[0].t }, wakeRun, { type: 'reply', b: wakeReply, done: true } ],
    sleep: [ { type: 'user', s: INS.sleep.goals[0].t }, sleepRun, { type: 'reply', b: sleepReply, done: true }, waitEntry('09:14') ]
  }
};
for (const [k, [q, a]] of Object.entries(shortConv)) S.convs[k] = [ { type: 'user', s: q }, { type: 'run', secs: 41, meta: '2 commands', open: false, steps: [ { k: 'file', t: 'Read 2 files', du: '0.1s' }, { k: 'term', t: '`rg -n "zone" service/src`', du: '0.1s' } ] }, { type: 'reply', b: [ { t: 'p', s: a } ], done: true } ];
const thread = $('#thread'), scroll = $('#scroll'), input = $('#input');
const coldLive = () => !W.root().finished;
const waitingIn = id => (S.convs[id] || []).some(m => m.waiting);
const typedRun = id => S.runs[id];
// one state per chat, used by the sidebar, the shelf, the toolbar and the panel
function chatState(id) {
  if (typedRun(id)) return { state: 'run', label: S.runs[id].label, agents: [] };
  if (id === 'cold') { const r = W.root(); if (!r.finished) return { state: r.asking ? 'ask' : r.state, label: r.label, note: r.asking && r.liveA.length ? `Has a question, ${plural(r.liveA.length, 'agent')} working` : r.asking ? 'Has a question for you' : r.label, agents: r.liveA, cmds: r.liveC, root: r }; return { state: r.state, agents: [], finished: true }; }
  if (waitingIn(id)) return { state: 'wait', label: 'Waiting until 02:00', timer: '02:00', agents: [] };
  return { state: 'done', agents: [] };
}
const itemsIn = id => id === 'cold' ? W.items() : (W.past[id]?.its || []);
const findItem = id => itemsIn(S.chat).find(i => i.id === id);

// ---------- sidebar ----------
function chatRow(c, nested) {
  const st = chatState(c.id), on = c.id === S.chat && S.view === 'chat';
  let r = '';
  if (st.state === 'run' || st.state === 'ask' || (st.state === 'wait' && !st.timer)) r = `<span class="rt">${st.agents.length ? `<span class="pips" aria-label="${plural(st.agents.length, 'agent')} working">${st.agents.map(a => `<i style="--h:var(--${a.hue})"></i>`).join('')}</span>` : ''}${glyph(st.state, 'mint', { label: 1 })}</span>`;
  else if (st.timer) r = `<span class="rt wt num" aria-label="Waiting until ${st.timer}">${st.timer}${glyph('wait')}</span>`;
  else if (c.unread) r = '<span class="rt"><i class="unread" aria-label="Unread result"></i></span>';
  return `<button class="row${on ? ' on' : ''}" data-key="c-${c.id}" data-chat="${c.id}"${on ? ' aria-current="page"' : ''}>${nested ? '' : icon('chat')}<span>${esc(c.t)}</span>${r}</button>`;
}
function renderTree() {
  const sec = (id, name, closed, body) => `<button class="sh${closed ? ' closed' : ''}" data-key="s-${id}" data-sec="${id}" aria-expanded="${!closed}">${name}${icon('chevd', 's12')}</button><div class="grp${closed ? ' closed' : ''}" data-key="g-${id}">${body}</div>`;
  morph($('#tree'), sec('proj', 'Projects', S.projOpen === false, projects.map(p => `<div class="proj" data-key="p-${p.id}"><button class="row" data-proj="${p.id}" aria-expanded="${p.open}">${icon('folder')}<span>${esc(p.name)}</span></button>${p.open ? `<div class="kids">${p.chats.map(c => chatRow(c, true)).join('')}</div>` : ''}</div>`).join('')) + sec('chats', 'Chats', S.chatsOpen === false, loose.map(c => chatRow(c, false)).join('')));
  $('#rowSched').classList.toggle('on', S.view === 'sched');
  renderSvc();
}
function renderSvc() {
  const act = allChats().map(c => ({ c, st: chatState(c.id) })).filter(x => ['run', 'wait', 'ask'].includes(x.st.state));
  const busy = act.filter(x => !x.st.timer).length, wt = act.length - busy, on = tasks.filter(t => t.on), next = on.find(t => !t.wake), wk = on.find(t => t.wake);
  const head = busy ? `${plural(busy, 'chat')} working` : wt ? 'Nothing running' : 'All quiet';
  morph($('#svcBtn'), `${glyph(busy ? 'run' : wt ? 'wait' : 'done')}<span class="svt"><b>${head}</b><small>${wt ? `${wt} waiting, ` : ''}${plural(on.length, 'schedule')}</small></span>${icon('chevu', 's12')}`);
  $('#svcBtn').setAttribute('aria-label', `Background work: ${head}`);
  morph($('#svcList'), act.map(({ c, st }) => `<button type="button" class="svr" data-key="${c.id}" data-chat="${c.id}">${glyph(st.state)}<span><b>${esc(c.t)}</b><small>${esc(st.note || st.label)}</small></span>${st.agents.length ? `<span class="pips">${st.agents.map(a => `<i style="--h:var(--${a.hue})"></i>`).join('')}</span>` : ''}</button>`).join('')
    + (next ? `<button type="button" class="svr" data-key="nx" data-act="schedules">${icon('clock')}<span><b>${esc(next.name)}</b><small>${esc(next.next)}</small></span></button>` : '')
    + (wk ? `<button type="button" class="svr" data-key="wk" data-act="schedules">${icon('power')}<span><b>Mac wake requested</b><small>Tonight 01:59 for “${esc(wk.name)}”, not guaranteed</small></span></button>` : ''));
  $('#svcStop small').textContent = `Pauses ${plural(act.length, 'run')} and ${plural(on.length, 'schedule')}`;
}
function renderCrumb() {
  const el = $('#crumb');
  if (S.view === 'sched') { el.innerHTML = '<b>Schedules</b>'; return; }
  if (!S.chat) { el.innerHTML = '<b>New chat</b>'; return; }
  const c = allChats().find(x => x.id === S.chat), p = projectOf(S.chat);
  el.innerHTML = `${p ? `<span class="pj">${esc(p.name)}</span><span class="sl">/</span>` : ''}<b>${esc(c.t)}</b>`;
}

// ---------- thread ----------
const ICON = { goal: 'goal', file: 'file', term: 'term', edit: 'edit', globe: 'globe', wait: 'wait', resume: 'resume', moon: 'moon', memory: 'memory', fold: 'fold', ask: 'ask', clock: 'clock', halt: 'stop' };
const youSaid = m => `<div class="you"><span>You</span>${esc(m)}</div>`;
function evRow(s, i, its) {
  const key = s.id ? `${s.k}-${s.id}` : s.uid ? `e-${s.uid}` : `e-${s.at ?? i}-${s.k}`, it = s.id && its.find(x => x.id === s.id);
  if (s.k === 'say') return `<div class="ev say" data-key="${key}" data-rk="dot"><span class="tx">${inl(s.t)}</span></div>`;
  if (s.k === 'open' && it) { const run = it.state === 'run';
    return `<button type="button" class="ev ag" data-key="${key}" data-rk="open" data-id="${it.id}" data-hue="${it.hue}" data-open="${it.id}" style="--h:var(--${it.hue})">${glyph(it.state, it.hue)}<span class="tx"><b>${esc(it.title)}</b> <span class="dd${run ? ' lit' : ''}">${run ? esc(plain(it.label)) : it.state === 'stop' ? 'Stopped by you' : 'Agent returned'}</span></span><span class="du num" ${run ? `data-since="${it.start}"` : ''}>${fmt(it.secs)}</span>${icon('chevr', 's12 go')}</button>`; }
  if (s.k === 'close' && it) return `<button type="button" class="ev ret${it.state === 'stop' ? ' cut' : ''}" data-key="${key}" data-rk="close" data-id="${it.id}" data-hue="${it.hue}" data-open="${it.id}" style="--h:var(--${it.hue})">${icon(it.state === 'stop' ? 'stop' : 'merge')}<span class="tx">${it.state === 'stop' ? `You stopped “${esc(it.title)}”. Its edits stay in the project.` : inl(it.result)}</span>${icon('chevr', 's12 go')}</button>`;
  if (s.k === 'job' && it) { const run = it.state === 'run';
    return `<button type="button" class="ev job" data-key="${key}" data-rk="dot" data-open="${it.id}">${run ? glyph('run', 'machine') : icon('term')}<span class="tx"><code>${esc(it.cmd)}</code> <span class="dd num">${run ? esc(it.label) : it.state === 'stop' ? 'stopped by you' : esc(plain(it.out[it.out.length - 1] || ''))}</span></span><span class="du num${it.state === 'fail' ? ' bad' : ''}" ${run ? `data-since="${it.start}"` : ''}>${fmt(it.secs)}</span>${icon('chevr', 's12 go')}</button>`; }
  return `<div class="ev k-${s.k}${s.bad ? ' bad' : ''}" data-key="${key}" data-rk="${s.k === 'wait' ? 'wait' : s.k === 'moon' ? 'moon' : s.k === 'goal' ? 'goal' : s.k === 'halt' ? 'halt' : 'dot'}">${icon(ICON[s.k] || 'term')}<span class="tx">${inl(s.t)}${s.d ? ` <span class="dd">${inl(s.d)}</span>` : ''}</span><span class="du num${s.bad ? ' bad' : ''}">${s.now ? '' : esc(s.du || '')}</span></div>${s.msg ? `<div class="sub" data-key="${key}-m">${youSaid(s.msg)}</div>` : ''}${s.out && s.bad ? `<div class="sub" data-key="${key}-o"><pre>${esc(s.out)}</pre></div>` : ''}`;
}
function runShell(i, r, state, head, small, steps, its, tail) {
  return `<div class="run${r.open ? ' open' : ''}" data-key="run-${i}" data-run="${i}"><button type="button" class="rh" data-act="run" aria-expanded="${!!r.open}">${glyph(state)}<b>${esc(head)}</b><small class="num">${small}</small>${icon('chevr', 's12 chev')}</button><div class="fold"><div class="steps"><svg class="rail" data-skip aria-hidden="true"></svg>${steps.map((s, j) => evRow(s, j, its)).join('')}${tail || ''}</div></div></div>`;
}
function runHTML(m, i) {
  if (m.type === 'live') {
    const r = W.root(), t = Math.round(r.t), nA = r.its.filter(x => x.kind === 'agent').length, nC = r.its.length - nA;
    if (r.finished) return runShell(i, m, r.state, r.state === 'stop' ? `Stopped after ${fmt(t)}` : `Worked for ${fmt(t)}`, `${plural(nA, 'agent')}, ${plural(nC, 'command')}`, W.steps(), r.its);
    const tail = `<div class="ev now" data-key="tail" data-rk="now">${glyph(r.state)}<span class="tx"><span class="${r.state === 'run' ? 'lit' : 'dd'}">${esc(r.label)}</span>${r.state === 'wait' ? ' <span class="dd">no model requests</span>' : ''}</span></div>`;
    return runShell(i, m, r.state, r.state === 'run' ? 'Working' : r.state === 'ask' ? 'Needs your answer' : 'Waiting', `<span data-since="0">${fmt(t)}</span>`, W.steps(), r.its, tail);
  }
  if (m.waiting) return `<div class="run" data-key="run-${i}"><div class="rh flat">${glyph('wait')}<b>Waiting until 02:00</b><small>no model requests</small></div></div>`;
  const live = m.live, t = live ? Math.round((Date.now() - S.runs[S.chat].t0) / 1000) : m.secs;
  const tail = live ? `<div class="ev now" data-key="tail" data-rk="now">${glyph('run')}<span class="tx lit">${esc(S.runs[S.chat]?.label || 'Thinking')}</span></div>` : '';
  return runShell(i, m, live ? 'run' : m.stopped ? 'stop' : 'done', live ? 'Working' : m.head ? m.head[0] : m.stopped ? `Stopped after ${fmt(t)}` : `Worked for ${fmt(t)}`, live ? `<span class="tel">${fmt(t)}</span>` : esc(m.head ? m.head[1] : m.meta || ''), m.steps, m.items ? W.past[m.items].its : [], tail);
}
function barsHTML(b) { return `<div class="bars">${b.rows.map(([l, v, h, id]) => `<${id ? `button type="button" data-open="${id}"` : 'div'} class="brow${h === 'left' ? ' left' : ''}" style="--h:var(--${h === 'left' ? 'mint' : h})"><span>${esc(l)}</span><i style="--v:${v / b.rows[0][1] * 100}%"></i><b class="num">${h === 'left' ? '' : '−'}${v} ms</b></${id ? 'button' : 'div'}>`).join('')}</div>`; }
const blockHTML = b => b.t === 'code' ? `<pre><code>${esc(b.s)}</code></pre>` : b.t === 'bars' ? barsHTML(b) : b.t === 'li' ? `<li>${inl(b.s)}</li>` : `<p>${inl(b.s)}</p>`;
function blocksHTML(bs) {
  let h = '', list = false;
  for (const b of bs) { if (b.t === 'li' && !list) { h += '<ul>'; list = true; } if (b.t !== 'li' && list) { h += '</ul>'; list = false; } h += blockHTML(b); }
  return h + (list ? '</ul>' : '');
}
function renderThread() {
  if (!S.chat) { thread.className = 'thread empty'; thread.dataset.chat = ''; morph(thread, homeHTML()); return; }
  thread.className = 'thread';
  if (thread.dataset.chat !== S.chat) { thread.innerHTML = ''; thread.dataset.chat = S.chat; patched = false; }
  const conv = S.convs[S.chat] || [];
  const late = conv.find(m => m.late); if (late) { const r = W.root(); if (r.finished && r.state === 'done') { late.late = false; late.b = W.reply(); late.done = !!W.live.frozen; conv.find(m => m.type === 'live').open = false; INS.cold.ev = W.evidence(); } }
  morph(thread, conv.map((m, i) => m.type === 'user' ? `<div class="msg user" data-key="m-${i}"><div class="bub">${esc(m.s)}</div></div>`
    : m.type === 'run' || m.type === 'live' ? runHTML(m, i)
    : m.late ? '' : `<div class="msg reply" data-key="m-${i}" data-reply="${i}"${m.done ? '' : ' data-skip'}>${m.done ? blocksHTML(m.b) : ''}</div>`).join(''));
  patched = true;
  conv.forEach((m, i) => { if (m.type === 'reply' && !m.done && !m.late && !m.busy) stream(m, i); });
  $$('.run.open .steps', thread).forEach(drawRail);
}
// The rail: Astra's strand on the left, one lane per agent from the row where it starts to the row where it returns.
function drawRail(el) {
  const svg = $('.rail', el), rows = $$(':scope > .ev', el).filter(r => r.dataset.rk); if (!svg || !rows.length) return;
  const lanes = [], lane = {}; let max = 0;
  for (const r of rows) { const { rk, id } = r.dataset; if (rk === 'open') { let l = lanes.findIndex(x => !x); if (l < 0) l = lanes.length; lanes[l] = id; lane[id] = l; max = Math.max(max, l + 1); } if (rk === 'close') lanes[lane[id]] = null; }
  const gw = 20 + max * 9; el.style.setProperty('--gw', gw + 'px');
  const H = el.offsetHeight, y = r => r.offsetTop + 15, x0 = 6, X = l => 15 + l * 9;
  let p = '', dots = ''; const open = {};
  for (let i = 0; i < rows.length - 1; i++) { const a = y(rows[i]), b = y(rows[i + 1]), k = rows[i].dataset.rk; p += `<path class="r0 ${k}" d="M${x0} ${a}V${b}"/>`; }
  for (const r of rows) {
    const { rk, id, hue } = r.dataset, c = y(r);
    if (rk === 'open') { open[id] = [c, hue]; dots += `<circle cx="${X(lane[id])}" cy="${c}" r="2.5" style="fill:var(--${hue})"/>`; continue; }
    if (rk === 'close' && open[id]) { const [s, h] = open[id], x = X(lane[id]); p += `<path class="ra" style="--h:var(--${h})" d="M${x0} ${s - 17}C${x0} ${s - 7} ${x} ${s - 10} ${x} ${s}V${c - 17}C${x} ${c - 7} ${x0} ${c - 10} ${x0} ${c}"/>`; delete open[id]; dots += `<circle cx="${x0}" cy="${c}" r="2.5" style="fill:var(--${h})"/>`; continue; }
    if (rk === 'halt') { for (const [k, [s, h]] of Object.entries(open)) { const x = X(lane[k]); p += `<path class="ra" style="--h:var(--${h})" d="M${x0} ${s - 17}C${x0} ${s - 7} ${x} ${s - 10} ${x} ${s}V${c}"/>`; dots += `<rect x="${x - 2.5}" y="${c - 2.5}" width="5" height="5" rx="1.2" style="fill:var(--${h})"/>`; delete open[k]; } dots += `<rect x="${x0 - 3}" y="${c - 3}" width="6" height="6" rx="1.4" class="dd0"/>`; continue; }
    if (rk === 'goal') dots += `<rect x="${x0 - 3}" y="${c - 3}" width="6" height="6" rx="1.4" transform="rotate(45 ${x0} ${c})" class="dg"/>`;
    else if (rk === 'wait') dots += `<circle cx="${x0}" cy="${c}" r="2.8" class="do"/>`;
    else if (rk !== 'now') dots += `<circle cx="${x0}" cy="${c}" r="2" class="dd0"/>`;
  }
  for (const [id, [s, h]] of Object.entries(open)) { const x = X(lane[id]); p += `<path class="ra on" style="--h:var(--${h})" d="M${x0} ${s - 17}C${x0} ${s - 7} ${x} ${s - 10} ${x} ${s}V${H - 4}"/>`; }
  svg.setAttribute('viewBox', `0 0 ${gw} ${H}`); svg.setAttribute('width', gw); svg.setAttribute('height', H); svg.innerHTML = p + dots;
}
function homeHTML() {
  const cards = allChats().map(c => ({ c, st: chatState(c.id) })).filter(x => ['run', 'wait', 'ask'].includes(x.st.state) || x.c.unread);
  return `<div class="home" data-key="home">${mark}<h1>What should Astra take on?</h1>
  ${cards.length ? `<div class="away"><h2>Since you were last here</h2>${cards.map(({ c, st }) => `<button type="button" class="aw" data-key="aw-${c.id}" data-chat="${c.id}">${glyph(c.unread ? 'done' : st.state)}<span><b>${esc(c.t)}</b><small>${esc(c.unread ? 'Finished, not read yet' : st.note || st.label)}</small></span>${st.agents.length ? `<span class="pips">${st.agents.map(a => `<i style="--h:var(--${a.hue})"></i>`).join('')}</span>` : ''}${icon('chevr', 's12 go')}</button>`).join('')}</div>` : ''}</div>`;
}
function stream(m, i) {
  m.busy = true; const chat = S.chat, words = blocksHTML(m.b), total = m.b.map(b => b.s || '').join(' ').split(' ').length;
  let n = m.n || 0;
  const step = () => {
    const el = $(`[data-reply="${i}"]`); if (S.chat !== chat || !el) { m.busy = false; m.n = n; return; }
    const near = nearEnd(); n += 3; const frac = Math.min(1, n / total);
    const doc = document.createElement('template'); doc.innerHTML = frac < 1 ? cutHTML(words, frac).replace(/((?:<\/[a-z]+>)*)$/, '<span class="caret"></span>$1') : words; sync(el, doc.content);
    if (frac < 1) setTimeout(step, reduce ? 0 : 28); else { m.done = true; m.busy = false; }
    if (near) toBottom();
  };
  step();
}
function cutHTML(html, frac) {
  const d = document.createElement('div'); d.innerHTML = html;
  const nodes = []; const w = document.createTreeWalker(d, NodeFilter.SHOW_TEXT); while (w.nextNode()) nodes.push(w.currentNode);
  let keep = Math.floor(nodes.reduce((a, t) => a + t.data.length, 0) * frac);
  for (const t of nodes) { if (keep >= t.data.length) keep -= t.data.length; else { t.data = t.data.slice(0, keep); keep = 0; } }
  const prune = n => { [...n.childNodes].forEach(prune); if (n !== d && !n.textContent && n.nodeName !== 'I') n.remove(); };
  prune(d); $$('.brow', d).forEach(b => { if (!$('span', b)) b.remove(); });
  return d.innerHTML;
}
const nearEnd = () => scroll.scrollHeight - scroll.scrollTop - scroll.clientHeight < 120;
const toBottom = () => { scroll.scrollTop = scroll.scrollHeight; };
scroll.addEventListener('scroll', () => $('.tb-main').classList.toggle('scrolled', scroll.scrollTop > 4), { passive: true });

// ---------- shelf: what is happening right now, joined to the composer ----------
function chipsHTML(list) {
  return list.map(i => `<button type="button" class="chip" data-key="ch-${i.id}" data-open="${i.id}" aria-label="${esc(`${i.title}, working: ${plain(i.label)}`)}" data-tip="${esc(i.title)}" style="--h:var(--${i.hue})">${glyph('run', i.hue)}<span>${esc(i.title)}</span></button>`).join('');
}
function renderShelf() {
  const el = $('#shelf'), id = S.chat, st = id && S.view === 'chat' ? chatState(id) : null;
  if (!st || !['run', 'wait', 'ask'].includes(st.state)) { el.hidden = true; morph(el, ''); return; }
  el.hidden = false;
  const r = st.root, q = r && r.asking, busy = r ? [...r.liveA, ...r.liveC] : [];
  const rs = r ? r.state : st.state;
  const line = `<div class="sl1" data-key="l">${glyph(rs)}<span class="lbl${rs === 'run' ? ' lit' : ''}">${esc(st.label)}</span>${st.timer ? '<span class="el">no model requests</span>' : r ? `<span class="el num" data-since="0">${fmt(Math.round(r.t))}</span>` : `<span class="el num tel">${fmt(Math.round((Date.now() - S.runs[id].t0) / 1000))}</span>`}<span class="grow"></span><span class="chips" data-n="${busy.length}">${chipsHTML(busy)}</span>${rs === 'wait' && !q ? `<button type="button" class="btn wk1" data-act="wake" data-tip="${st.timer ? WAIT_NOTE : 'Resume Astra now. Agents keep working'}">Wake</button>` : ''}</div>`;
  const Q = W.QUESTION;
  const card = q ? `<div class="qcard${S.ask ? '' : ' shut'}" data-key="q"><div class="qin2"><div class="qh">${icon('ask')}<b>${esc(Q.text)}</b><button type="button" class="ib sm" data-act="askfold" aria-expanded="${S.ask}" aria-label="${S.ask ? 'Collapse question' : 'Show question'}">${icon(S.ask ? 'chevd' : 'chevu', 's14')}</button></div><div class="qb"><div><div class="qo2">${Q.options.map((o, i) => `<button type="button" class="qop" data-ans="${i}"><i class="rad"></i><span>${esc(o)}</span>${o === Q.rec ? '<small>Recommended</small>' : ''}</button>`).join('')}<label class="qop own"><i class="rad"></i><input id="ownAns" name="answer" data-skip autocomplete="off" placeholder="Something else" aria-label="Answer in your own words"></label></div><p><span>${esc(Q.why)} ${busy.length ? 'Everything else keeps going.' : 'The rest is done.'}</span><button type="button" class="lnk" data-ans="skip">Skip</button></p></div></div></div></div>` : '';
  morph(el, card + line);
}
// a late answer, or one to a cancelled run, changes nothing
function answer(v) {
  if (!W.root().asking) return; W.live.skipped = v === 'skip'; W.live.answer = v === 'skip' ? 'skip' : typeof v === 'number' ? W.QUESTION.options[v] : v; W.live.answerAt = W.now(); say(v === 'skip' ? 'Question skipped' : 'Answer sent'); refresh(); toBottom(); input.focus();
}

// ---------- typed runs in other chats ----------
function send() {
  const text = input.value.trim(); if (!text) return; delete S.drafts[slot()];
  if (S.chat === 'cold' && coldLive()) { pulse(); W.live.extra.push({ at: W.now(), s: { k: 'goal', t: 'Queued into this run', d: 'Astra reads it with its next request', msg: text } }); INS.cold.goals.push({ v: INS.cold.goals.length + 1, at: 'just now', t: text }); input.value = ''; autosize(); refresh(); toBottom(); return; }
  if (typedRun(S.chat)) return;
  if (!S.chat) { const id = 'n' + Date.now(); loose.unshift({ id, t: text.length > 34 ? text.slice(0, 32).trim() + '…' : text }); S.chat = id; S.convs[id] = []; }
  const conv = S.convs[S.chat], w = conv.findLast(m => m.waiting), run = { type: 'run', live: true, open: true, steps: [] };
  if (w) { w.waiting = false; w.head = ['Woke on your message', 'the 02:00 timer was cleared']; w.open = false; w.steps = [ { k: 'wait', t: 'Waited until your message', d: 'no model requests', du: '09:15' }, { k: 'resume', t: 'Resumed on your message', d: 'Astra will set the timer again', du: '09:15' } ]; }
  conv.push({ type: 'user', s: text }, run); input.value = ''; autosize();
  const id = S.chat, me = S.runs[id] = { t0: Date.now(), label: 'Thinking', timers: [] }, at = (ms, f) => me.timers.push(setTimeout(f, ms));
  const plan = [
    { k: 'file', t: 'Read 2 files', d: 'README.md, docs/product.md', du: '0.1s', label: 'Reading files' },
    { k: 'term', t: '`rg -n "TODO" macos/UI`', du: '0.2s', label: 'Searching the code' },
    { k: 'globe', t: 'Searched the web', d: 'macOS scheduled wake pmset', du: '1.1s', label: 'Searching the web' },
    { k: 'term', t: '`cargo test -p helix-service`', du: '4.2s', label: 'Running cargo test' }
  ];
  plan.forEach((s, i) => at(400 + i * 900, () => { run.steps.push(s); me.label = s.label; refresh(); }));
  at(400 + plan.length * 900 + 200, () => {
    run.live = false; run.secs = Math.round((Date.now() - me.t0) / 1000); run.meta = '2 commands'; run.open = false;
    conv.push({ type: 'reply', done: false, b: [ { t: 'p', s: 'Checked the scheduler. Nothing fires twice now: the replay and the tick share one claim per task and slot, and the test suite passes.' } ] });
    if (w) conv.push(waitEntry('09:16'));
    delete S.runs[id]; if (S.chat !== id || S.view !== 'chat') chatRec(id).unread = true; refresh();
  });
  refresh(); toBottom();
}
function stop() {
  if (S.chat === 'cold' && coldLive()) { W.live.stoppedAll = W.now(); say('Run stopped'); refresh(); return; }
  const me = typedRun(S.chat); if (!me) return;
  me.timers.forEach(clearTimeout);
  const run = S.convs[S.chat].findLast(m => m.live);
  run.live = false; run.stopped = true; run.secs = Math.round((Date.now() - me.t0) / 1000);
  delete S.runs[S.chat]; say('Run stopped'); refresh(); // the timer goes with the run
}
// ends the current wait; the next one is a new wait
function pulse() { const r = W.root(), cur = r.segs[r.segs.length - 1]; if (cur.s !== 'wait') return false; W.live.pulses.push(W.now()); return true; }
function wake() {
  hidePop(false);
  if (S.chat === 'cold') { const r = W.root(); if (r.state !== 'wait') return; const t = W.now(); if (!pulse()) return; W.live.extra.push({ at: t, s: { k: 'resume', t: 'You woke Astra early', d: 'it checked progress and waits again' } }); refresh(); toBottom(); return; }
  const conv = S.convs[S.chat] || [], w = conv.findLast(m => m.waiting); if (!w || S.waking) return;
  S.waking = true; setTimeout(() => { S.waking = false; }, 1200);
  w.waiting = false; w.open = true; w.head = ['Woke early', 'you pressed Wake at 09:15'];
  w.steps = [ { k: 'wait', t: 'Waited until you pressed Wake', d: 'no model requests', du: '09:15' }, { k: 'resume', t: 'Resumed early by you', d: 'Helix told Astra the old 02:00 deadline', du: '09:15' }, { k: 'term', t: '`helix-test sleep-cycle --count --since yesterday`', d: 'still 1 run', du: '0.9s' } ];
  conv.push({ type: 'reply', done: false, b: [ { t: 'p', s: 'Nothing changed since last night: still one run recorded {{ev:7}}. I set the 02:00 timer again.' } ] }, waitEntry('09:15'));
  if (INS[S.chat] && !INS[S.chat].ev.includes(7)) INS[S.chat].ev.unshift(7);
  refresh(); toBottom();
}
function stopItem(id, sig) { const it = findItem(id); if (!it || it.state !== 'run' || it.sig && it.sig === sig || S.chat !== 'cold') return;
  const t = W.now() + (it.kind === 'cmd' && W.live.frozen == null ? sig === 'INT' ? 1.2 : .4 : 0); if (it.kind === 'cmd') W.live.sig[id] = sig; W.live.stopped[id] = t; if (it.kind === 'agent') W.cmds.filter(c => c.owner === id && c.start < t && t < c.end).forEach(c => { W.live.stopped[c.id] = t; }); say(it.kind === 'cmd' ? `${sig === 'INT' ? 'Interrupt' : 'Terminate'} sent to ${it.title}` : `${it.title} stopped`); refresh(); }
const say = s => { $('#live').textContent = s; };

// ---------- snapshot loop ----------
function refresh() {
  const near = nearEnd(), back = keepFocus();
  renderTree(); renderToolbar(); if (S.view === 'chat') renderThread(); renderShelf(); sendState(); renderIns();
  if (near && S.view === 'chat' && S.chat) toBottom();
  back();
}
// a patch can move or replace the focused row: put focus back on the same action
function keepFocus() {
  const f = document.activeElement; if (!f || f === document.body) return () => {};
  const a = [...f.attributes].find(x => /^data-(open|stop|ans|act|chat|copy|ev)$/.test(x.name)), box = f.closest('#insBody,#insFoot,#shelf,#thread,#tree,.side');
  return () => { if (document.activeElement === f) return; if (f.isConnected && f.offsetParent) return f.focus({ preventScroll: true }); if (!a || !box) return; ($(`[${a.name}="${CSS.escape(a.value)}"]`, box) || (a.name === 'data-stop' && $(`[data-open="${CSS.escape(a.value)}"]`, box)) || (box.id === 'shelf' ? input : box.id === 'insFoot' ? $('#dHead button') : null))?.focus({ preventScroll: true }); };
}
let sig = '';
function tick() {
  const r = W.root(), t = W.now(), s = r.state + r.label + r.finished + r.asking + W.steps().length + r.its.map(i => i.id + i.state + i.label + i.log.length + i.out.length).join();
  if (s !== sig) { const was = sig; sig = s; if (was) { if (r.finished && r.state === 'done' && (S.chat !== 'cold' || S.view !== 'chat')) chatRec('cold').unread = true; refresh(); } }
  $$('[data-since]').forEach(e => { const v = fmt(Math.max(0, Math.round(t - +e.dataset.since))); if (e.textContent !== v) e.textContent = v; });
  if (S.runs[S.chat]) { const v = fmt(Math.round((Date.now() - S.runs[S.chat].t0) / 1000)); $$('.tel').forEach(e => { e.textContent = v; }); }
}
setInterval(tick, 250);

function renderToolbar() {
  const st = S.chat && S.view === 'chat' ? chatState(S.chat) : { state: 'done', agents: [] }, n = (st.agents?.length || 0) + (st.cmds?.length || 0), b = $('#insBtn');
  morph(b, `${n ? `${glyph('run')}<span class="num">${n}</span>` : ''}${icon('panel')}`);
  b.classList.toggle('live', !!n); b.setAttribute('aria-pressed', S.ins); b.setAttribute('aria-label', `${S.ins ? 'Hide' : 'Show'} activity${n ? `, ${n} running` : ''}`);
}

// ---------- composer ----------
const ownsRun = () => typedRun(S.chat) || (S.chat === 'cold' && coldLive());
function autosize() { input.style.height = 'auto'; input.style.height = Math.min(180, input.scrollHeight) + 'px'; sendState(); }
function sendState() {
  const b = $('#send'), txt = !!input.value.trim(), queue = S.chat === 'cold' && coldLive(), own = ownsRun() && !(queue && txt), timer = S.chat && chatState(S.chat).timer;
  b.classList.toggle('stop', own); b.disabled = own ? false : !txt;
  b.setAttribute('aria-label', own ? 'Stop run' : queue ? 'Queue into this run' : timer ? 'Wake and send' : 'Send');
  input.placeholder = queue ? 'Add to this run…' : timer ? 'Write to wake Astra…' : 'Describe a task…';
}
input.addEventListener('input', autosize);
input.addEventListener('keydown', e => { if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) { e.preventDefault(); send(); } });
$('#composer').addEventListener('submit', e => { e.preventDefault(); $('#send').classList.contains('stop') ? stop() : send(); });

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
  $('#optPersist small').textContent = m.persist ? 'Up to 24 hours' : 'Not available for this model';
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
  menu.innerHTML = models.map((m, i) => `<button type="button" class="mi2" role="menuitemradio" aria-checked="${i === S.model}" data-m="${i}"><span class="ck">${i === S.model ? icon("check","s12") : ''}</span><span>${m.n}<small>${m.d}</small></span></button>`).join('');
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
$('#svcBtn').addEventListener('click', e => { e.stopPropagation(); if (openPop === $('#svcPop')) return hidePop(); showPop($('#svcPop'), e.currentTarget, e.detail === 0); });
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

// ---------- activity panel ----------
function mapModel(id) {
  if (id === 'cold') { const r = W.root(), T = r.t, step = [60, 120, 300, 600, 1800, 3600, 7200, 21600, 86400].find(s => T / s <= 5) || 604800; const ticks = [[0, '14:04']]; for (let t = step; t < T - 40; t += step) ticks.push([t, t < 3600 ? `${t / 60}m` : `${+(t / 3600).toFixed(1)}h`]); ticks.push([T, r.finished ? fmt(Math.round(T)) : 'now']);
    return { now: T, live: !r.finished, rootState: r.state === 'ask' ? 'wait' : r.state, segs: r.segs, ticks, items: r.its.map(i => i.state === 'fail' ? { ...i, hue: 'bad' } : i), label: 'Map of this run: Astra on top, agents and commands below' }; }
  const p = W.past[id]; if (!p) return null;
  return { now: p.now, end: p.end, live: false, rootState: waitingIn(id) ? 'wait' : typedRun(id) ? 'run' : p.state === 'wait' ? 'wait' : p.state, segs: p.segs, ticks: p.ticks, items: p.its, label: 'Map of this run' };
}
let braid = null, raf = null;
function drive() { cancelAnimationFrame(raf); let last = 0; const loop = ts => { if (!braid || !S.ins || document.hidden || !$('#map')) return; if (ts - last > 30) { last = ts; if (!braid.draw(ts)) return; } if (!reduce) raf = requestAnimationFrame(loop); }; raf = requestAnimationFrame(loop); }
document.addEventListener('visibilitychange', () => { if (!document.hidden) drive(); });
if (reduce) setInterval(() => braid?.draw(0), 1000);

const stopWord = i => i.sig === 'INT' ? 'Interrupted by you' : i.sig ? 'Terminated by you' : 'Stopped by you';
function wkRow(i, waits) {
  const run = i.state === 'run', awaited = waits.some(w => w.id === i.id);
  const sub = run ? `<small class="lit">${esc(plain(i.label))}</small>` : `<small>${esc(i.state === 'stop' ? stopWord(i) : i.kind === 'cmd' ? (i.state === 'fail' ? `Exit ${i.exit}: ` : '') + plain(i.out[i.out.length - 1] || 'No output') : plain(i.result))}</small>`;
  return `<div class="wk${run ? '' : ' past'}" data-key="w-${i.id}" data-flip data-w="${i.id}" style="--h:var(--${i.hue})"><button type="button" class="wkm" data-open="${i.id}">${glyph(i.state, i.hue, { label: 1 })}<span class="wx"><b>${esc(i.title)}</b>${sub}</span><span class="wt2"><span class="num" ${run ? `data-since="${i.start}"` : ''}>${fmt(i.secs)}</span>${run && awaited ? '<em>Astra waits</em>' : ''}</span></button>${run ? `<button type="button" class="ib sm wks" data-stop="${i.id}" data-sig="INT" aria-label="${i.kind === 'agent' ? 'Stop' : 'Interrupt'} ${esc(i.title)}" data-tip="${i.kind === 'agent' ? 'Stop agent and its commands' : 'Interrupt'}">${icon('stop', 's14')}</button>` : ''}</div>`;
}
function insRun(id) {
  const d = INS[id], st = chatState(id), its = itemsIn(id), r = st.root, waits = r ? r.waits : [];
  const run = its.filter(i => i.state === 'run'), past = its.filter(i => i.state !== 'run').sort((a, b) => b.end - a.end);
  const conv = S.convs[id] || [], first = conv.find(m => m.type === 'user');
  const goals = d ? d.goals : first ? [ { v: 1, at: 'Today', t: first.s } ] : [];
  const has = !!mapModel(id), agents = run.filter(i => i.kind === 'agent'), cmds = run.filter(i => i.kind === 'cmd');
  const sec = (k, h, rows, n) => rows.length ? `<section class="isec" data-key="${k}"><h3>${h}${n ? `<span class="num">${rows.length}</span>` : ''}</h3><div class="wks0">${rows.map(i => wkRow(i, waits)).join('')}</div></section>` : '';
  const el = id === 'cold' ? `<dd class="num" ${st.finished ? '' : 'data-since="0"'}>${fmt(Math.round(W.now()))}</dd>` : `<dd class="num">${esc(d?.elapsed || (conv.find(m => m.secs) ? fmt(conv.find(m => m.secs).secs) : ''))}</dd>`;
  return `${has ? '<div class="map" id="map" data-key="map" data-skip></div>' : ''}
    ${st.timer ? `<section class="isec hero" data-key="timer"><div><b class="num">02:00</b><small>Astra resumes on this timer. ${WAIT_NOTE}.</small></div><button type="button" class="btn" data-act="wake">Wake</button></section>` : ''}
    ${sec('ag', 'Agents', agents, 1)}${sec('cm', 'Commands', cmds, 1)}
    ${!run.length && !st.timer && !its.length ? '<div class="ins-empty" data-key="none"><b>No agents or commands</b><p>When Astra splits work or starts something long, it shows up here and keeps going without the window.</p></div>' : ''}
    ${sec('past', 'Finished', past, 1)}
    <section class="isec" data-key="goal"><h3>Goal</h3>${goals.map((g, i) => `<div class="gl" data-key="g${i}">${icon('goal')}<div><p>${esc(g.t)}</p><small>${i ? 'Added while it ran' : 'Your request'}, ${esc(g.at)}</small></div></div>`).join('')}</section>
    <section class="isec" data-key="kv"><h3>Run</h3><dl class="kv"><div><dt>Mode</dt><dd>${esc(d?.mode || 'Local continuation')}</dd></div><div><dt>Elapsed</dt>${el}</div><div><dt>Model requests</dt><dd class="num">${d?.req || 3}</dd></div><div><dt>Decisions</dt><dd class="num">${d?.dec[0] || 4} of 2,048</dd></div></dl></section>`;
}
const logRow = (l, live) => l.k === 'say' ? `<p class="lg-say">${inl(l.s)}</p>` : `<div class="lg${l.bad ? ' bad' : ''}">${icon(ICON[l.k] || 'term')}<span class="tx${live ? ' on' : ''}">${inl(l.s)}</span><small class="num">${esc(l.d || '')}</small></div>`;
function detail(i) {
  const run = i.state === 'run', r = S.chat === 'cold' ? W.root() : null, waits = r && r.waits.some(w => w.id === i.id), owner = i.owner && i.owner !== 'root' ? findItem(i.owner) : null;
  const what = { run: 'Working', done: i.kind === 'cmd' ? 'Exit 0' : 'Returned', fail: `Exit ${i.exit}`, stop: stopWord(i) }[i.state];
  const head = `<div class="dt0" data-key="h" style="--h:var(--${i.hue})">${glyph(i.state, i.hue, { lg: 1 })}<h2>${esc(i.title)}</h2><p><b>${what}</b> <span class="num" ${run ? `data-since="${i.start}"` : ''}>${fmt(i.secs)}</span>${waits ? '<em>Astra waits for this</em>' : ''}</p></div>`;
  if (i.kind === 'cmd') return `${head}<section class="isec" data-key="c"><h3>Command${owner ? ` from “${esc(owner.title)}”` : ''}<button type="button" class="ib sm" data-copy="${esc(i.cmd)}" aria-label="Copy command">${icon('copy', 's14')}</button></h3><pre class="cmdl">${esc(i.cmd)}</pre></section><section class="isec" data-key="o"><h3>Output</h3><pre class="out" id="out">${i.out.map((l, n) => `<span data-key="o${n}">${esc(l)}\n</span>`).join('')}${run ? '<span class="caret" data-key="crt"></span>' : ''}</pre></section>`;
  const mine = itemsIn(S.chat).filter(c => c.owner === i.id);
  return `${head}<section class="isec" data-key="t"><h3>Task from Astra</h3><p class="task0">${inl(i.task)}</p></section>
    ${!run && i.state === 'done' ? `<section class="isec" data-key="r"><h3>Returned to Astra</h3><p class="res" style="--h:var(--${i.hue})">${inl(i.result)}</p></section>` : ''}
    <section class="isec" data-key="l"><h3>Transcript</h3><div class="lgs">${i.log.map((l, n) => `<div data-key="l${n}">${logRow(l, run && n === i.log.length - 1)}</div>`).join('')}</div></section>
    ${mine.length ? `<section class="isec" data-key="m"><h3>Its commands</h3><div class="wks0">${mine.map(c => wkRow(c, [])).join('')}</div></section>` : ''}`;
}
function footHTML(i) {
  const left = i.kind === 'agent' ? `<span>${icon('strand', 's14')}Same model and tools as Astra</span>` : `<span>${icon('term', 's14')}Started by ${i.owner && i.owner !== 'root' ? `“${esc(findItem(i.owner)?.title || 'an agent')}”` : 'Astra'}</span>`;
  return `${left}${i.state === 'run' ? `${i.kind === 'cmd' ? `<button type="button" class="btn" data-stop="${i.id}" data-sig="INT" data-tip="Asks it to finish (SIGINT)">Interrupt</button>` : ''}<button type="button" class="btn warn" data-stop="${i.id}" data-sig="TERM"${i.kind === 'cmd' ? ' data-tip="Ends it now (SIGTERM)"' : ''}>${i.kind === 'agent' ? 'Stop Agent' : 'Terminate'}</button>` : ''}`;
}
function insMem(d) {
  const m = d?.mem;
  if (!m) return `<div class="ins-empty"><b>No working notes</b><p>Astra didn’t need memory for this task. Short tasks usually run on the plain conversation.</p></div>`;
  const comp = m.comp.map((c, i) => [...c, i]).filter(c => c[1]), tot = comp.reduce((a, c) => a + c[1], 0);
  return `<section class="isec" data-key="n"><div class="ush"><b>Next request</b><span class="num">${tot.toFixed(1)}k <small>of ${m.win}k</small></span></div>
    <div class="comp" role="img" aria-label="Context composition">${comp.map(c => `<i class="c${c[2]}" style="flex:${c[1]}"></i>`).join('')}<i class="cfree" style="flex:${m.win - tot}"></i></div>
    <ul class="legend">${comp.map(c => `<li><i class="lsw c${c[2]}"></i><span>${c[0]}</span><span class="num">${c[1]}k</span></li>`).join('')}<li class="hid">${icon('fold', 's12')}<span>Hidden by Astra, not sent</span><span class="num">${m.hidden}k</span></li></ul></section>
  <section class="isec" data-key="a"><h3>Astra’s notes<span>Version ${m.ver}, ${m.at}</span></h3><div class="note">${m.note.map(([h, items]) => `<h4>${h}</h4><ul>${items.map(x => `<li>${inl(x)}</li>`).join('')}</ul>`).join('')}</div></section>
  <section class="isec" data-key="e"><h3>Changes by Astra</h3>${m.edits.map(e => `<div class="edr">${icon(e.i)}<span class="edt"><b>${esc(e.op)}</b><small>${esc(e.d)}</small></span><span class="rev num">${e.rev ? e.rev + ', ' : ''}${e.at}</span></div>`).join('')}<p class="ihint">Astra hides and restores these itself. Helix keeps every version.</p></section>
  <section class="isec arch" data-key="r">${icon('archive')}<span class="edt"><b>Archive</b><small>${m.archive[0].toLocaleString('en')} records, ${m.archive[1]}. Astra searches this chat and conversations in helix.</small></span></section>`;
}
function insEv(d) {
  if (!d || !d.ev.length) return `<div class="ins-empty"><b>No recorded evidence</b><p>Claims in replies link here with the time and file version they were observed on.</p></div>`;
  return ['current', 'stale', 'open', 'past'].map(st => { const items = d.ev.filter(n => EV[n].state === st); if (!items.length) return '';
    return `<section class="isec" data-key="${st}"><h3>${evLabel[st]}<span class="num">${items.length}</span></h3>${items.map(n => { const e = EV[n]; return `<div class="evi s-${e.state}" data-evi="${n}">${e.state === 'current' ? icon('evidence') : e.state === 'open' ? icon('wait') : icon('clock')}<div><b>${esc(e.claim)}</b><p>${inl(e.obs)}</p>${e.at ? `<small>${e.at}, ${esc(e.on)}</small><small>${inl(e.src)}</small>` : ''}${e.why ? `<small class="why">${inl(e.why)}</small>` : ''}</div></div>`; }).join('')}</section>`; }).join('');
}
const tabsIdx = ['run', 'mem', 'ev'];
let shown = '';
function renderIns() {
  $('#win').classList.toggle('insp', S.ins); renderToolbar();
  if (!S.ins) { shown = ''; braid = null; cancelAnimationFrame(raf); return; }
  const body = $('#insBody'), it = S.item && S.view === 'chat' && S.chat ? findItem(S.item) : null; if (!it) S.item = null;
  $('#insTabs').hidden = !!it; $('#dHead').hidden = !it; $('#insTabs').style.setProperty('--at', tabsIdx.indexOf(S.tab));
  $$('#insTabs [data-tab]').forEach(b => { const on = b.dataset.tab === S.tab; b.setAttribute('aria-selected', on); b.tabIndex = on ? 0 : -1; });
  body.setAttribute('aria-labelledby', 'tab-' + S.tab);
  const foot = $('#insFoot'); foot.hidden = !it; if (it) morph(foot, footHTML(it));
  const key = it ? 'd-' + it.id : S.view + S.chat + S.tab, out = $('#out'), follow = !out || out.scrollHeight - out.scrollTop - out.clientHeight < 30;
  const html = S.view !== 'chat' || !S.chat ? '<div class="ins-empty"><b>No chat open</b><p>Open a chat to see its agents, commands, memory and evidence.</p></div>' : it ? detail(it) : S.tab === 'mem' ? insMem(INS[S.chat]) : S.tab === 'ev' ? insEv(INS[S.chat]) : insRun(S.chat);
  if (key !== shown) {
    const dir = it && !shown.startsWith('d-') ? 1 : !it && shown.startsWith('d-') ? -1 : 0, was = patched; patched = false;
    body.innerHTML = ''; morph(body, html); patched = was; body.scrollTop = 0;
    if (shown && !reduce) body.animate([{ opacity: 0, transform: `translateX(${dir * 18}px)` }, { opacity: 1, transform: 'none' }], { duration: dir ? 280 : 160, easing: 'cubic-bezier(.16,1,.3,1)' });
    shown = key; braid = null;
  } else morph(body, html);
  const o2 = $('#out'); if (o2 && follow) o2.scrollTop = o2.scrollHeight;
  if ($('#map') && !braid) { braid = new Braid($('#map'), () => mapModel(S.chat), openItem); braid.onFocus = id => $$('.wk', body).forEach(w => w.classList.toggle('hot', w.dataset.w === id)); }
  if (braid) { braid.draw(0); drive(); }
  edges();
}
const edges = () => [$('#insBody'), $('.tree')].forEach(el => { el.classList.toggle('more-up', el.scrollTop > 2); el.classList.toggle('more-down', el.scrollHeight - el.scrollTop - el.clientHeight > 2); });
[$('#insBody'), $('.tree')].forEach(el => { el.addEventListener('scroll', edges, { passive: true }); new ResizeObserver(edges).observe(el); });
function openItem(id) { if (!findItem(id)) return; S.item = id; S.tab = 'run'; S.ins = true; renderIns(); }
function closeItem() { const id = S.item; S.item = null; renderIns(); $(`.wk [data-open="${id}"]`)?.focus({ preventScroll: true }); }
function stepItem(d) { const l = itemsIn(S.chat); const i = l.findIndex(x => x.id === S.item); if (i < 0) return; openItem(l[(i + d + l.length) % l.length].id); }
function openIns(tab, ev) {
  S.ins = true; S.item = null; if (tab) S.tab = tab; renderIns();
  if (ev) { const el = $(`[data-evi="${ev}"]`); if (el) { el.scrollIntoView({ block: 'nearest' }); el.classList.remove('flash'); void el.offsetWidth; el.classList.add('flash'); } }
}
$('#insTabs').addEventListener('click', e => { const t = e.target.closest('[data-tab]'); if (t) { S.tab = t.dataset.tab; renderIns(); } });
$('#insTabs').addEventListener('keydown', e => { if (!['ArrowLeft', 'ArrowRight'].includes(e.key)) return; e.preventDefault(); S.tab = tabsIdx[(tabsIdx.indexOf(S.tab) + (e.key === 'ArrowRight' ? 1 : 2)) % 3]; renderIns(); $(`#insTabs [data-tab="${S.tab}"]`).focus(); });
$('#insBody').addEventListener('pointerover', e => { const w = e.target.closest('.wk'); braid?.focus(w ? w.dataset.w : null); });
$('#insBody').addEventListener('pointerleave', () => braid?.focus(null));
$('#insBody').addEventListener('keydown', e => { if (!['ArrowDown', 'ArrowUp'].includes(e.key)) return; const l = $$('.wkm', e.currentTarget), i = l.indexOf(document.activeElement); if (i < 0) return; e.preventDefault(); l[Math.max(0, Math.min(l.length - 1, i + (e.key === 'ArrowDown' ? 1 : -1)))].focus(); });

// ---------- quick open ----------
let qItems = [], qIdx = 0;
function qData() {
  return [
    { g: 'Commands', t: 'New chat', k: '⌘N', f: newChat, i: 'compose' },
    { g: 'Commands', t: 'Schedules', k: '⌘2', f: () => go('sched'), i: 'clock' },
    { g: 'Commands', t: 'Show activity', k: '⌥⌘I', f: () => openIns('run'), i: 'strand' },
    { g: 'Commands', t: 'Model and effort', k: '⇧⌘E', f: () => { go('chat'); $('#modelBtn').click(); }, i: 'edit' },
    ...W.items().map(i => ({ g: 'Agents and commands', t: i.title, sub: { run: 'Working', done: 'Done', fail: 'Failed', stop: 'Stopped' }[i.state], f: () => { openChat('cold'); openItem(i.id); }, gl: glyph(i.state, i.hue) })),
    ...allChats().map(c => ({ g: 'Chats', t: c.t, sub: c.p, f: () => openChat(c.id), i: 'chat' }))
  ];
}
function renderQ() {
  const q = $('#qq').value.trim().toLowerCase();
  qItems = qData().filter(x => !q || x.t.toLowerCase().includes(q)); qIdx = Math.min(qIdx, Math.max(0, qItems.length - 1));
  let g = '';
  $('#ql').innerHTML = qItems.map((x, i) => (x.g !== g ? `<div class="qg">${g = x.g}</div>` : '') + `<button class="qi${i === qIdx ? ' on' : ''}" data-q="${i}" id="q-${i}" tabindex="-1" role="option" aria-selected="${i === qIdx}">${x.gl || icon(x.i)}<span>${esc(x.t)}</span>${x.sub ? `<small>${esc(x.sub)}</small>` : ''}${x.k ? `<kbd>${x.k}</kbd>` : ''}</button>`).join('') || '<div class="qg">No matches</div>';
  $('#qq').setAttribute('aria-activedescendant', qItems.length ? `q-${qIdx}` : '');
}
let qFrom = null;
function quick(open = $('#qo').hidden) { $('#qo').hidden = !open; if (open) { qFrom = document.activeElement; hidePop(false); $('#qq').value = ''; qIdx = 0; renderQ(); $('#qq').focus(); } else (qFrom && qFrom.isConnected && qFrom !== document.body ? qFrom : input).focus(); }
$('#qq').addEventListener('input', () => { qIdx = 0; renderQ(); });
$('#qq').addEventListener('keydown', e => {
  if ((e.key === 'ArrowDown' || e.key === 'ArrowUp') && qItems.length) { e.preventDefault(); qIdx = (qIdx + (e.key === 'ArrowDown' ? 1 : -1) + qItems.length) % qItems.length; renderQ(); $('.qi.on')?.scrollIntoView({ block: 'nearest' }); }
  if (e.key === 'Tab') e.preventDefault(); // the field is the only stop in this dialog
  if (e.key === 'Enter') { e.preventDefault(); const x = qItems[qIdx]; quick(false); x?.f(); }
});
$('#ql').addEventListener('click', e => { const b = e.target.closest('[data-q]'); if (!b) return; const x = qItems[+b.dataset.q]; quick(false); x.f(); });
$('#qo').addEventListener('pointerdown', e => { if (e.target.id === 'qo') quick(false); });

// ---------- schedules ----------
function renderSched() {
  $('#vSched').innerHTML = `<div class="sched"><h2>Schedules</h2><p>The service runs these with the window closed. A missed run catches up once.</p>
  <div class="tasks">${tasks.map((t, i) => `<div class="task${t.on ? '' : ' off'}">${icon(t.i)}<div><b>${esc(t.name)}</b><small>${esc(t.cad)}${t.wake ? ', asks the Mac to wake' : ''}</small></div><span class="nx num">${esc(t.next)}</span><input type="checkbox" class="sw" data-task="${i}" ${t.on ? 'checked' : ''} aria-label="${esc(t.name)}"></div>`).join('')}</div></div>`;
}
$('#vSched').addEventListener('change', e => { const i = e.target.dataset.task; if (i == null) return; const t = tasks[+i]; t.on = e.target.checked; if (t.on) t.next = t.was; else { t.was = t.next; t.next = 'Paused'; } const row = e.target.closest('.task'); row.classList.toggle('off', !t.on); $('.nx', row).textContent = t.next; renderSvc(); });

// ---------- navigation ----------
function show() {
  if (openPop) hidePop(false);
  $('#vChat').hidden = S.view !== 'chat'; $('#vSched').hidden = S.view !== 'sched';
  if (S.view === 'sched') renderSched();
  renderCrumb(); refresh();
}
const slot = () => S.chat || 'new';
function park() { S.drafts[slot()] = input.value; S.tops[slot()] = nearEnd() ? null : scroll.scrollTop; }
function unpark() { input.value = S.drafts[slot()] || ''; autosize(); const y = S.tops[slot()]; y == null ? toBottom() : scroll.scrollTop = y; }
function openChat(id) { if (S.view === 'chat') park(); if (S.chat !== id) S.item = null; S.chat = id; S.view = 'chat'; const c = chatRec(id); if (c) c.unread = false; $('#win').classList.remove('peek'); show(); unpark(); input.focus(); }
function newChat() { if (S.view === 'chat') park(); S.chat = null; S.item = null; S.view = 'chat'; show(); unpark(); input.focus(); }
function go(v) { if (v === S.view) return; if (v === 'chat' && S.chat) return openChat(S.chat); if (S.view === 'chat') park(); S.view = v; show(); if (v === 'chat') input.focus(); }
const narrow = () => matchMedia('(max-width:760px)').matches;
function toggleSide() { $('#win').classList.toggle(narrow() ? 'peek' : 'noside'); setTimeout(onResize, 380); }
function onResize() { if (S.view === 'chat') $$('.run.open .steps', thread).forEach(drawRail); braid?.draw(0); }
addEventListener('resize', onResize);

document.addEventListener('keydown', e => { if (e.target.id !== 'ownAns' || e.key !== 'Enter' || e.isComposing) return; e.preventDefault(); const v = e.target.value.trim(); if (v) answer(v); });
matchMedia('(prefers-reduced-motion: reduce)').addEventListener('change', () => location.reload());
document.addEventListener('click', e => {
  const q = s => e.target.closest(s), ev = q('[data-ev]');
  if (ev) return openIns('ev', ev.dataset.ev);
  const st = q('[data-stop]'); if (st) return stopItem(st.dataset.stop, st.dataset.sig);
  const op = q('[data-open]'); if (op) return openItem(op.dataset.open);
  const an = q('[data-ans]'); if (an) return answer(an.dataset.ans === 'skip' ? 'skip' : +an.dataset.ans);
  const cp = q('[data-copy]'); if (cp) { const done = ok => { cp.innerHTML = icon(ok ? 'check' : 'x', 's14'); say(ok ? 'Copied' : 'Could not copy'); }; (navigator.clipboard?.writeText(cp.dataset.copy) || Promise.reject()).then(() => done(true), () => done(false)); setTimeout(() => { if (cp.isConnected) cp.innerHTML = icon('copy', 's14'); }, 1200); return; }
  const t = q('[data-chat]:not(.thread),[data-act],[data-proj],[data-sec]'); if (!t) return;
  const d = t.dataset;
  if (d.chat) return openChat(d.chat);
  if (d.proj) { const p = projects.find(x => x.id === d.proj); p.open = !p.open; return renderTree(); }
  if (d.sec === 'proj') { S.projOpen = S.projOpen === false; return renderTree(); }
  if (d.sec === 'chats') { S.chatsOpen = S.chatsOpen === false; return renderTree(); }
  switch (d.act) {
    case 'new': return newChat();
    case 'find': return quick(true);
    case 'schedules': return go('sched');
    case 'side': return toggleSide();
    case 'ins': S.ins = !S.ins; renderIns(); setTimeout(onResize, 380); return;
    case 'back': return closeItem();
    case 'prev': return stepItem(-1);
    case 'next': return stepItem(1);
    case 'wake': return wake();
    case 'askfold': S.ask = !S.ask; return renderShelf();
    case 'memory': hidePop(false); return openIns('mem');
    case 'run': { const r = S.convs[S.chat][+t.closest('.run').dataset.run]; r.open = !r.open; renderThread(); return; }
    case 'theme': { const r = document.documentElement, dark = matchMedia('(prefers-color-scheme: dark)').matches; const cur = r.dataset.theme || (dark ? 'dark' : 'light'); r.dataset.theme = cur === 'dark' ? 'light' : 'dark'; try { localStorage.setItem('hx-theme', r.dataset.theme); } catch {} return; }
  }
});
document.addEventListener('keydown', e => {
  const mod = e.metaKey || e.ctrlKey, k = e.key.toLowerCase();
  if (!$('#qo').hidden) { if (e.key === 'Escape') { e.preventDefault(); quick(false); } return; }
  if (e.key === 'Escape' && openPop) { e.preventDefault(); if (!menu.hidden) { closeMenu(); return $('#msel').focus(); } return hidePop(); }
  if (mod && k === 'k') { e.preventDefault(); return quick(true); }
  if (mod && k === 'n') { e.preventDefault(); return newChat(); }
  if (mod && k === 'b' && !e.shiftKey) { e.preventDefault(); return toggleSide(); }
  if (mod && e.altKey && e.code === 'KeyI') { e.preventDefault(); S.ins = !S.ins; renderIns(); return setTimeout(onResize, 380); }
  if (mod && k === '1') { e.preventDefault(); return go('chat'); }
  if (mod && k === '2') { e.preventDefault(); return go('sched'); }
  if (mod && e.shiftKey && k === 'e') { e.preventDefault(); go('chat'); return $('#modelBtn').click(); }
  if (S.item && e.altKey && (e.key === 'ArrowUp' || e.key === 'ArrowDown')) { e.preventDefault(); return stepItem(e.key === 'ArrowUp' ? -1 : 1); }
  if (e.key === 'Escape' && S.item && S.ins) { e.preventDefault(); return closeItem(); }
  if (e.key === 'Escape' && S.ask && S.view === 'chat' && S.chat && chatState(S.chat).root?.asking) { e.preventDefault(); S.ask = false; return renderShelf(); }
  if (mod && e.key === '.' && ownsRun() && S.view === 'chat') { e.preventDefault(); return stop(); }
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
  grip.addEventListener('dblclick', () => { setW(264); try { localStorage.removeItem('hx-sidew'); } catch {} });
  grip.addEventListener('keydown', e => { if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') { e.preventDefault(); setW($('.side').getBoundingClientRect().width + (e.key === 'ArrowRight' ? 16 : -16)); } });
}
try { const t = localStorage.getItem('hx-theme'); if (t) document.documentElement.dataset.theme = t; } catch {}
const qs = new URLSearchParams(location.search); if (qs.get('theme')) document.documentElement.dataset.theme = qs.get('theme');
if (qs.get('t')) W.live.frozen = +qs.get('t'); if (qs.get('answer')) { W.live.answer = W.QUESTION.options[+qs.get('answer')]; W.live.answerAt = 240; }
show(); toBottom();
requestAnimationFrame(() => { renderEffort(); toBottom(); requestAnimationFrame(() => requestAnimationFrame(() => { document.getAnimations().forEach(x => { if (x.effect.getTiming().iterations !== Infinity) x.finish(); }); document.body.classList.add('ready'); })); });
}
