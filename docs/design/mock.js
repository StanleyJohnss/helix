// Shared engine for the three Helix design-direction mockups.
// Each page sets window.HX = { logo, word, secondary: 'schedules'|'settings', schedStrip, placeholder }
// and its own CSS; this file builds the window, fake data and interactions.
{
const C = window.HX || {};
const $ = (s, r = document) => r.querySelector(s);
const $$ = (s, r = document) => [...r.querySelectorAll(s)];
const esc = s => String(s).replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const inl = s => esc(s).replace(/`([^`]+)`/g, '<code>$1</code>').replace(/\*\*([^*]+)\*\*/g, '<b>$1</b>');
const reduce = matchMedia('(prefers-reduced-motion: reduce)').matches;

const P = {
  compose: '<path d="M8 3H4.5A1.5 1.5 0 0 0 3 4.5v7A1.5 1.5 0 0 0 4.5 13h7a1.5 1.5 0 0 0 1.5-1.5V8"/><path d="M11.5 2.5l2 2L8 10H6V8z"/>',
  clock: '<circle cx="8" cy="8" r="5.5"/><path d="M8 5v3l2 1.5"/>',
  gear: '<path d="M2.5 5h11M2.5 11h11"/><circle cx="6" cy="5" r="1.6" class="f"/><circle cx="10.5" cy="11" r="1.6" class="f"/>',
  search: '<circle cx="7" cy="7" r="4"/><path d="M10 10l3 3"/>',
  chevd: '<path d="M4.5 6.5L8 10l3.5-3.5"/>',
  folder: '<path d="M2.5 4.5a1 1 0 0 1 1-1h3l1.5 1.5h4.5a1 1 0 0 1 1 1v5.5a1 1 0 0 1-1 1h-9a1 1 0 0 1-1-1z"/>',
  side: '<rect x="2.5" y="3" width="11" height="10" rx="1.5"/><path d="M6.5 3v10"/>',
  up: '<path d="M8 13V3.5M4 7.5l4-4 4 4"/>',
  stop: '<rect x="4.5" y="4.5" width="7" height="7" rx="1.2" fill="currentColor" stroke="none"/>',
  check: '<path d="M3.5 8.5l3 3 6-7"/>',
  term: '<path d="M3 4.5l3 3-3 3M8 11.5h5"/>',
  file: '<path d="M4 2.5h5l3 3v8H4z"/><path d="M9 2.5v3h3"/>',
  edit: '<path d="M3 13.5h10M4.5 10.5l6-6 2 2-6 6h-2z"/>',
  globe: '<circle cx="8" cy="8" r="5.5"/><path d="M2.5 8h11M8 2.5c2.2 2.2 2.2 8.8 0 11M8 2.5c-2.2 2.2-2.2 8.8 0 11"/>',
  plus: '<path d="M8 3v10M3 8h10"/>',
  play: '<path d="M5 3.5v9l7-4.5z" fill="currentColor" stroke="none"/>',
  ret: '<path d="M12.5 3.5v4a2 2 0 0 1-2 2h-7M6 6.5l-3 3 3 3"/>'
};
const ic = n => `<svg class="i" viewBox="0 0 16 16" aria-hidden="true">${P[n]}</svg>`;

// ---------- data ----------
const projects = [
  { id: 'helix', name: 'helix', chats: [
    { id: 'wake', t: 'Fix double wake after sleep', time: '4m' },
    { id: 'tz', t: 'Planner time zones', time: '2h' },
    { id: 'notes', t: 'Release notes for 0.9', time: 'Fri' } ] },
  { id: 'site', name: 'helix-site', chats: [ { id: 'og', t: 'Social preview card', time: 'Thu' } ] },
  { id: 'research', name: 'research', chats: [ { id: 'ipc', t: 'Compare Rust IPC crates', time: 'Dec 12' } ] }
];
const loose = [ { id: 'trip', t: 'Lisbon trip checklist', time: 'Dec 9' } ];
const allChats = () => [...projects.flatMap(p => p.chats.map(c => ({ ...c, p: p.name }))), ...loose.map(c => ({ ...c, p: '' }))];

const wakeRun = {
  type: 'run', title: 'Worked for 2m 14s', meta: '3 commands · 1 file changed', open: false,
  steps: [
    { k: 'read', t: 'Read 3 files', d: 'wake.rs · planner/due.rs · tests/wake.rs', dur: '0.2s' },
    { k: 'cmd', t: 'rg -n "fire_due" service/src', dur: '0.1s',
      out: 'service/src/wake.rs:88:    let due = planner.fire_due(now)?;\nservice/src/wake.rs:131:        planner.fire_due(resume_at)?;\nservice/src/planner/due.rs:42:pub fn fire_due(&mut self, at: Instant) -> Result<Vec<RunId>> {' },
    { k: 'cmd', t: 'cargo test -p helix-service wake::', ok: false, code: 101, dur: '6.4s',
      out: 'running 14 tests\ntest wake::resume_fires_once ... FAILED\n\n---- wake::resume_fires_once stdout ----\nassertion `left == right` failed\n  left: 2\n right: 1\n\ntest result: FAILED. 13 passed; 1 failed; finished in 6.38s' },
    { k: 'edit', t: 'Edit service/src/planner/due.rs', d: '+9 −3', dur: '',
      diff: '@@ -42,9 +42,15 @@ pub fn fire_due\n     for (task, slot) in self.due_slots(at) {\n-        if self.last_fired == Some(slot) { continue; }\n-        runs.push(self.start(task, slot)?);\n-        self.last_fired = Some(slot);\n+        let fresh = self.last_fired.get(&task)\n+            .map_or(true, |t| *t < slot);\n+        if !fresh { continue; }\n+        self.last_fired.insert(task, slot);\n+        runs.push(self.start(task, slot)?);\n     }' },
    { k: 'cmd', t: 'cargo test -p helix-service wake::', dur: '5.9s',
      out: 'running 14 tests\ntest wake::resume_fires_once ... ok\ntest wake::skips_paused_tasks ... ok\n…\ntest result: ok. 14 passed; 0 failed; finished in 5.91s' }
  ]
};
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
  tz: ['Schedules created in Lisbon show the wrong hour after I fly to Kyiv. Which zone do we store?', 'Each task stores the zone it was created in (`Europe/Lisbon`) and fires on that wall clock. The planner shows times in that zone with a label, so nothing moved: only the display looked shifted. I added the zone name next to every time in the list.'],
  notes: ['Draft release notes for 0.9 from the merged PRs.', 'Drafted in `docs/progress.md`: 11 user-facing changes in four groups (chat, schedules, browser, settings). I left out three internal refactors. Two PR titles were unclear, so I marked them for you to check.'],
  og: ['Make the social preview card match the new mark.', 'Rebuilt `social-preview.png` at 1280×640 from the SVG mark and the wordmark. The file is 84 KB. Preview it in the artifacts pane before you commit.'],
  ipc: ['Compare Rust IPC options for a UI process talking to a per-user service on macOS.', 'For one Mac and one user, a Unix domain socket with length-prefixed frames is the simplest robust choice. XPC gives launchd integration and code-signing checks but ties you to Apple APIs. gRPC adds weight you do not need locally.'],
  trip: ['Make a packing list for four days in Lisbon in late December.', 'Ten items, sorted by bag. Rain jacket and comfortable shoes first: it is about 15 °C with rain on two of the four days.']
};

const models = [
  { n: 'GPT-6.3 Astra', s: 'Astra', d: 'Default for long agent runs' },
  { n: 'GPT-6.3 Astra Mini', s: 'Astra Mini', d: 'Faster, for light tasks' },
  { n: 'GPT-6.2', s: 'GPT-6.2', d: 'Previous generation' }
];
const efforts = ['Low', 'Med', 'High', 'Max'];
const effortsLong = ['Low', 'Medium', 'High', 'Max'];
const BOLT = '<svg viewBox="0 0 16 16"><path d="M9.2 1.5 3.6 9h3.9l-.7 5.5L12.4 7H8.5z" fill="currentColor"/></svg>';
const RESET = '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M3 8a5 5 0 1 0 1.6-3.7"/><path d="M3 2.5v3h3"/></svg>';
const INF = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"><path d="M12 12c-2-2.7-3.6-4-5.3-4a4 4 0 0 0 0 8c1.7 0 3.3-1.3 5.3-4Zm0 0c2 2.7 3.6 4 5.3 4a4 4 0 0 0 0-8c-1.7 0-3.3 1.3-5.3 4Z"/></svg>';
const CHEV = '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="m6 4 4 4-4 4"/></svg>';
const CHEVL = '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="m10 4-4 4 4 4"/></svg>';
const CHECK = '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="m3.5 8.5 3 3 6-7"/></svg>';
const steps = ['Low', 'Medium', 'High', 'Extra High'];
const stepHint = ['Fastest replies. Fine for edits and quick questions', 'Balanced speed and depth', 'Thinks longer on multi-step work', 'Most reasoning before acting'];

const tasks = [
  { id: 'triage', name: 'Morning inbox triage', cad: 'Weekdays · 08:30', next: 'Tomorrow 08:30', on: true, hist: ['ok', 'ok', 'ok', 'skip', 'ok', 'ok', 'ok'], model: 'Astra · Medium', folder: '~/Notes/mail', wake: false,
    prompt: 'Read new mail in the work inbox. Sort it into reply today, this week and FYI, and draft replies for the first group. Never send.' },
  { id: 'sleep', name: 'Real sleep test', cad: 'Once · Today 02:00', next: 'Tonight 02:00', on: true, hist: [], model: 'Astra · High', folder: '~/Code/helix', wake: true,
    prompt: 'Put the Mac to sleep across a due slot with pmset, wake it, and check that the scheduled task fired exactly once. Report in the original chat.' },
  { id: 'deps', name: 'Dependency audit', cad: 'Weekly · Mon 10:00', next: 'Mon 28 10:00', on: true, hist: ['ok', 'fail', 'ok', 'ok'], model: 'Astra Mini · Low', folder: '~/Code/helix', wake: false,
    prompt: 'Run cargo audit and cargo outdated on helix. Write a short note with anything that needs action and link the advisories.' },
  { id: 'memory', name: 'Tidy working memory', cad: 'Daily · 23:00', next: 'Paused', on: false, hist: ['ok', 'ok', 'ok', 'ok'], model: 'Astra Mini · Low', folder: '~/Code/helix', wake: false,
    prompt: 'Merge duplicate notes in memory.md and remove facts older than 30 days that no chat used.' }
];

// ---------- state ----------
const S = {
  chat: 'wake', view: 'chat', model: 0, effort: 2, persist: false, side: true,
  running: false, runChat: null, timers: [], t0: 0, task: 'triage',
  convs: { wake: [ { type: 'user', s: 'After the Mac wakes from sleep, the wake helper sometimes fires the same scheduled task twice. Find the cause and fix it, with a test that fails before the fix.' }, wakeRun, { type: 'reply', b: wakeReply, done: false } ] }
};
for (const [k, [q, a]] of Object.entries(shortConv)) S.convs[k] = [ { type: 'user', s: q }, { type: 'run', title: 'Worked for 41s', meta: '2 commands', open: false, steps: [ { k: 'read', t: 'Read 2 files', d: 'context gathered', dur: '0.1s' }, { k: 'cmd', t: 'rg -n "zone" service/src', dur: '0.1s', out: 'service/src/planner/zone.rs:12: pub struct Zone(Tz);' } ] }, { type: 'reply', b: [ { t: 'p', s: a } ], done: true } ];

const secName = C.secondary === 'settings' ? 'Settings' : 'Schedules';

// ---------- shell ----------
document.body.insertAdjacentHTML('afterbegin', `
<div class="app" id="app">
  <aside class="side" id="side" aria-label="Sidebar">
    <div class="brand"><span class="mark">${C.logo || ''}</span><span class="wm">${C.word || 'Helix'}</span>
      <button class="ib" data-act="side" title="Hide sidebar (⌘\\)" aria-label="Hide sidebar">${ic('side')}</button></div>
    <nav class="nav">
      <button class="nv" data-act="new" title="New chat  ⌥N">${ic('compose')}<span>New chat</span>${C.navKeys === false ? '' : '<kbd>⌥N</kbd>'}</button>
      <button class="nv" data-act="palette" title="Go to  ⌘K">${ic('search')}<span>Go to…</span>${C.navKeys === false ? '' : '<kbd>⌘K</kbd>'}</button>
      <button class="nv" data-act="second" id="nvSecond" title="${secName}  ⌘2">${ic(C.secondary === 'settings' ? 'gear' : 'clock')}<span>${secName}</span>${C.secondary === 'settings' ? '' : '<span class="badge">4</span>'}${C.navKeys === false ? '' : '<kbd>⌘2</kbd>'}</button>
    </nav>
    <div class="tree" id="tree"></div>
    ${C.resize ? '<div class="grip" id="grip" role="separator" aria-orientation="vertical" aria-label="Resize sidebar" tabindex="0" title="Drag to resize, double-click to reset"></div>' : ''}
    <div class="foot"><span class="av">VK</span><span class="who">Vlad<small>ChatGPT Pro</small></span></div>
  </aside>
  <main class="main">
    <header class="bar">
      <button class="ib showside" data-act="side" title="Show sidebar (⌘\\)" aria-label="Show sidebar">${ic('side')}</button>
      <div class="crumb" id="crumb"></div><div class="status" id="status" aria-live="polite"></div>
      ${C.accents ? `<div class="accsw" role="radiogroup" aria-label="Accent (review only)">${C.accents.map(a => `<button role="radio" data-accent="${a.id}" title="Accent: ${a.name}" aria-label="${a.name}"><i></i></button>`).join('')}</div>` : ''}
      ${C.hint === false ? '' : `<button class="hint" data-act="palette" aria-label="Go to">${C.hintText ? `<span>${C.hintText}</span>` : ''}<kbd>⌘K</kbd></button>`}
    </header>
    <section class="view vchat" id="vchat">
      <div class="scroller" id="scroller"><div class="thread" id="thread"></div></div>
      <div class="cwrap">
      ${C.usage ? `<div class="usage" id="usage" aria-label="Usage">
        <div class="ug u5" title="ChatGPT Pro limit for this 5-hour window. The tick shows how much of the window has passed."><div class="uh"><span class="ul">5h</span><b class="uv">12%</b><span class="ur"><span class="rs">↻</span>3h 40m</span></div><span class="ub"><i style="--v:12%"></i><s style="--p:27%"></s></span></div>
        <div class="ug uw" title="Weekly limit. The tick shows how much of the week has passed."><div class="uh"><span class="ul">Week</span><b class="uv">31%</b><span class="ur"><span class="rs">↻</span>Mon</span></div><span class="ub"><i style="--v:31%"></i><s style="--p:52%"></s></span></div>
        <div class="ug uc" title="Context in this chat: 73k of 192k. Helix compacts working notes at 160k (the tick)."><div class="uh"><span class="ul">Context</span><b class="uv">73k</b><span class="ur">of 192k</span></div><span class="ub"><i id="uCtxBar" style="--v:38%"></i><s style="--p:83%"></s></span></div>
        <div class="ug uk" title="Share of input served from the prompt cache in this chat"><div class="uh"><span class="ul">Cache</span><b class="uv">94%</b><span class="ur">hit</span></div><span class="ub"><i style="--v:94%"></i></span></div>
        <div class="ust" id="ust" aria-live="polite"><b id="ustT"><i></i><span>Idle</span></b><span id="ustS">412k tokens today</span></div>
      </div>` : ''}
      <form class="composer" id="composer" autocomplete="off">
        <textarea id="input" rows="1" placeholder="${esc(C.placeholder || 'Ask Helix to do something…')}" aria-label="Message"></textarea>
        <div class="crow">
          <button type="button" class="chip" data-act="project">${ic('folder')}<span>helix</span></button>
          ${C.effortInMenu || C.picker ? '' : `<div class="eff" id="eff" role="radiogroup" aria-label="Reasoning effort">${efforts.map((e, i) => `<button type="button" role="radio" data-eff="${i}">${e}</button>`).join('')}<span class="eth" aria-hidden="true"></span></div>`}
          <span class="grow"></span>
          ${C.meter ? `<span class="meter" tabindex="0" aria-label="Context 38% used"><span class="mt"><i style="--v:38%"></i></span><span class="mv">38%</span><span class="tip">Context · 73k of 192k tokens</span></span>` : ''}
          ${C.usagePop ? `<span class="ux" id="ux"><button type="button" class="uxb" id="uxb" aria-label="Context 38% used. Show usage" aria-expanded="false"><svg viewBox="0 0 20 20" aria-hidden="true"><circle cx="10" cy="10" r="7" class="r0"/><circle cx="10" cy="10" r="7" class="r1" pathLength="100" stroke-dasharray="38 100"/></svg><span>38%</span></button>
            <div class="uxp" id="uxp" role="dialog" aria-label="Usage">
              <div class="uxs"><div class="uxh"><span>This chat</span><span class="uxm">GPT-6.3 Astra</span></div>
                <div class="uxr"><div class="uxl"><span>Context</span><b>73k <small>of 192k</small></b></div><div class="uxbar c"><i style="--v:38%"></i><s style="--p:83%" title="Compacts at 160k"></s></div><p>Helix compacts working notes at 160k</p></div>
                <div class="uxg"><div><small>Cache hit</small><b>94%</b></div><div><small>Input</small><b>1.2M</b></div><div><small>Output</small><b>38k</b></div></div>
              </div>
              <div class="uxs"><div class="uxh"><span>ChatGPT Pro</span><span class="uxm">Plan limits</span></div>
                <div class="uxr"><div class="uxl"><span>5-hour window</span><b>12%</b></div><div class="uxbar a"><i style="--v:12%"></i><s style="--p:27%"></s></div><p>Resets in 3h 40m · on pace</p></div>
                <div class="uxr"><div class="uxl"><span>This week</span><b>31%</b></div><div class="uxbar b"><i style="--v:31%"></i><s style="--p:52%"></s></div><p>Resets Monday · below pace</p></div>
              </div>
              <button type="button" class="uxf" data-act="usage">Usage and activity<kbd>⌥⌘U</kbd></button>
            </div></span>` : ''}
          <span class="ring"${C.meter || C.usage || C.usagePop ? ' hidden' : ''} tabindex="0" aria-label="Context 38% used"><svg viewBox="0 0 20 20"><circle cx="10" cy="10" r="7.5" class="r0"/><circle cx="10" cy="10" r="7.5" class="r1" pathLength="100" stroke-dasharray="38 100"/></svg><span class="tip">Context 38% · 73k of 192k tokens</span></span>
          <button type="button" class="chip mdl" data-act="model" id="modelBtn" aria-haspopup="${C.effortInMenu || C.picker ? 'dialog' : 'listbox'}">${C.picker ? '<span class="mbolt" aria-hidden="true">' + BOLT + '</span>' : ''}<span id="modelName"></span>${C.picker ? '<span class="mef" id="modelEff"></span>' : ''}${C.effortInMenu ? '<span class="mef" id="modelEff"></span>' : ''}${ic('chevd')}</button>
          <button type="submit" class="send" id="send" aria-label="Send">${ic('up')}</button>
        </div>
        <div class="pop${C.effortInMenu ? ' menu' : ''}${C.picker ? ' ep' : ''}" id="modelPop" inert role="${C.effortInMenu ? 'menu' : 'listbox'}" aria-label="Model"></div>
      </form>
      ${C.keys === false ? '' : `<div class="keys"><span><kbd>↵</kbd> send</span><span><kbd>⇧↵</kbd> new line</span><span><kbd>⌘E</kbd> log</span><span><kbd>esc</kbd> stop</span></div>`}
      </div>
    </section>
    <section class="view vsecond" id="vsecond" hidden></section>
  </main>
</div>
<div class="pal" id="pal" hidden><div class="pbox" role="dialog" aria-modal="true" aria-label="Go to">
  <div class="pin">${ic('search')}<input id="pq" role="combobox" aria-controls="plist" aria-expanded="true" autocomplete="off" placeholder="Jump to a chat or run a command" aria-label="Search"></div>
  <div class="plist" id="plist" role="listbox"></div>
  <div class="pfoot"><span><kbd>↑↓</kbd> move</span><span><kbd>↵</kbd> open</span><span><kbd>esc</kbd> close</span></div>
</div></div>`);

const thread = $('#thread'), scroller = $('#scroller'), input = $('#input');

// ---------- sidebar ----------
function rowHTML(c) {
  const live = S.running && S.runChat === c.id;
  return `<button class="chat${c.id === S.chat && S.view === 'chat' ? ' on' : ''}" data-chat="${c.id}"><span class="ct">${esc(c.t)}</span>${live ? '<span class="spin"></span>' : `<span class="tm">${esc(c.time)}</span>`}</button>`;
}
function renderTree() {
  $('#tree').innerHTML = `<div class="gh">Projects</div>${projects.map(p => `<div class="proj"><div class="ph">${ic('folder')}<span>${esc(p.name)}</span></div>${p.chats.map(rowHTML).join('')}</div>`).join('')}<div class="gh">Chats</div>${loose.map(rowHTML).join('')}`;
  $('#nvSecond').classList.toggle('on', S.view === 'second');
}

// ---------- thread ----------
function stepHTML(s, i) {
  const has = s.out || s.diff;
  const icon = { cmd: 'term', read: 'file', edit: 'edit', web: 'globe' }[s.k];
  const right = s.state === 'run' ? '<span class="spin"></span>' : s.ok === false ? `<span class="exit">exit ${s.code}</span>` : esc(s.dur || '');
  const disclosure = has ? `data-act="step" aria-expanded="${!!s.open}"` : 'disabled';
  const body = s.diff ? s.diff.split('\n').map(l => `<span class="${l[0] === '+' ? 'da' : l[0] === '-' ? 'dr' : l[0] === '@' ? 'dh2' : ''}">${esc(l)}</span>`).join('\n') : esc(s.out || '');
  return `<li class="step k-${s.k}${s.ok === false ? ' bad' : ''}${s.open ? ' open' : ''}" data-i="${i}">
    <button class="sh" ${disclosure}>${ic(icon)}<span class="sl">${s.k === 'cmd' ? `<code>${esc(s.t)}</code>` : esc(s.t)}${s.d ? ` <span class="sd">${esc(s.d)}</span>` : ''}</span><span class="sx">${right}</span>${has ? `<span class="cv">${ic('chevd')}</span>` : '<span class="cv"></span>'}</button>
    ${has ? `<div class="sb"><div class="si"><pre>${body}</pre></div></div>` : ''}</li>`;
}
function runHTML(r, i) {
  const t = r.live ? `Working · ${clock()}` : r.stopped ? 'Stopped by you' : esc(r.title).replace(/(\d[\dms ]*)$/, '<span class="num">$1</span>');
  return `<div class="run${r.open ? ' open' : ''}${r.live ? ' live' : ''}" data-run="${i}">
    <button class="rh" data-act="run" aria-expanded="${!!r.open}"><span class="ri${r.stopped ? ' stopped' : ''}">${r.live ? '<span class="spin"></span>' : ic(r.stopped ? 'stop' : 'check')}</span><span class="rt">${t}</span><span class="rm">${esc(r.meta || '')}</span><span class="cv">${ic('chevd')}</span></button>
    <div class="rb"><div class="rin"><ol class="steps">${r.steps.map(stepHTML).join('')}</ol></div></div></div>`;
}
function blocksHTML(b) {
  let h = '', inList = false;
  for (const x of b) {
    if (x.t === 'li' && !inList) { h += '<ul>'; inList = true; }
    if (x.t !== 'li' && inList) { h += '</ul>'; inList = false; }
    h += x.t === 'code' ? `<pre class="code"><code>${esc(x.s)}</code></pre>` : `<${x.t}>${inl(x.s)}</${x.t}>`;
  }
  return h + (inList ? '</ul>' : '');
}
function homeHTML() {
  const sug = [
    ['Fix the failing planner test and explain the cause', 'helix'],
    ['Every weekday at 08:30, triage my inbox and draft replies', 'Schedule'],
    ['Compare three Mac backup tools and pick one', 'Research']
  ];
  return `<div class="home"><div class="hmark">${C.logo || ''}</div><h1>${esc(C.homeTitle || 'What are we working on?')}</h1>
    <div class="sugs">${sug.map(([t, k], i) => `<button class="sug" data-sug="${esc(t)}"><span>${esc(t)}</span><small>${k}</small><kbd>⌥${i + 1}</kbd></button>`).join('')}</div></div>`;
}
function renderThread() {
  if (!S.chat) { thread.innerHTML = homeHTML(); thread.classList.add('empty'); return; }
  thread.classList.remove('empty');
  const conv = S.convs[S.chat] || [];
  thread.innerHTML = conv.map((m, i) => m.type === 'user' ? `<div class="msg user"><div class="bub">${inl(m.s)}</div><span class="um">${m.at || '10:42'}</span></div>`
    : m.type === 'run' ? runHTML(m, i)
    : `<div class="msg agent" data-reply="${i}"><div class="md">${m.done ? blocksHTML(m.b) : ''}</div></div>`).join('');
  conv.forEach((m, i) => { if (m.type === 'reply' && !m.done) stream(m, $(`[data-reply="${i}"] .md`)); });
}
function crumb() {
  if (S.view === 'second') return `<b>${secName}</b>`;
  if (!S.chat) return '<b>New chat</b>';
  const c = allChats().find(x => x.id === S.chat);
  return `${c.p ? `<span>${esc(c.p)}</span><i>/</i>` : ''}<b>${esc(c.t)}</b>`;
}
const nearBottom = () => scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < 80;
const toBottom = () => { scroller.scrollTop = scroller.scrollHeight; };

// streaming: ~420 chars/s, rendered per animation frame
function stream(m, el) {
  if (!el) return;
  const total = m.b.reduce((n, x) => n + x.s.length, 0);
  let shown = 0, last = performance.now();
  const chat = S.chat;
  const tick = now => {
    if (S.chat !== chat || !el.isConnected) return;
    shown = reduce ? total : Math.min(total, shown + Math.max(1, Math.round((now - last) * 0.42)));
    last = now;
    let left = shown; const part = [];
    for (const x of m.b) { if (left <= 0) break; part.push({ ...x, s: x.s.slice(0, left) }); left -= x.s.length; }
    const stick = nearBottom();
    el.innerHTML = blocksHTML(part) + (shown < total ? '<span class="caret"></span>' : '');
    if (stick) toBottom();
    if (shown < total) requestAnimationFrame(tick); else m.done = true;
  };
  requestAnimationFrame(tick);
}

// ---------- simulated agent run ----------
const clock = () => { const s = Math.floor((Date.now() - S.t0) / 1000); return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`; };
function status() {
  $('#status').innerHTML = S.running ? `<span class="spin"></span><span>Running · <span id="clk">${clock()}</span></span><kbd>esc</kbd>` : '';
  $('#send').innerHTML = S.running ? ic('stop') : ic('up');
  $('#send').setAttribute('aria-label', S.running ? 'Stop' : 'Send');
  $('#composer').classList.toggle('busy', S.running);
  sendState();
}
function sendState() { $('#send').disabled = !S.running && !input.value.trim(); }
setInterval(() => {
  if (!S.running) return;
  const k = $('#clk'); if (k) k.textContent = clock();
  const r = $('.run.live .rt'); if (r) r.textContent = `Working · ${clock()}`;
}, 250);

function send(text) {
  if (S.running) return;
  if (!S.chat) {
    const id = 'c' + Date.now();
    loose.unshift({ id, t: text.length > 34 ? text.slice(0, 32).trim() + '…' : text, time: 'now' });
    S.chat = id; S.convs[id] = [];
  }
  const conv = S.convs[S.chat];
  const run = { type: 'run', live: true, open: true, steps: [], meta: '' };
  const d = new Date();
  conv.push({ type: 'user', s: text, at: `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}` }, run);
  S.running = true; S.runChat = S.chat; S.t0 = Date.now();
  show();
  toBottom();
  const plan = [
    { k: 'read', t: 'Read 2 files', d: 'README.md · docs/product.md', dur: '0.1s' },
    { k: 'cmd', t: 'rg -n "TODO" macos/UI', dur: '0.2s', out: 'macos/UI/Composer.swift:211: // TODO: keep draft per chat\nmacos/UI/Sidebar.swift:64: // TODO: drag to reorder projects' },
    { k: 'web', t: 'Searched the web', d: '“macOS scheduled wake pmset”', dur: '1.1s' }
  ];
  const at = (ms, f) => S.timers.push(setTimeout(f, ms));
  plan.forEach((s, i) => {
    at(450 + i * 750, () => { run.steps.forEach(x => x.state = ''); run.steps.push({ ...s, state: 'run' }); redrawRun(conv.indexOf(run)); });
  });
  at(450 + plan.length * 750, () => {
    run.steps.forEach(x => x.state = '');
    const secs = Math.max(1, Math.round((Date.now() - S.t0) / 1000));
    Object.assign(run, { live: false, open: false, title: `Worked for ${secs}s`, meta: '2 commands · 1 search' });
    const short = text.length > 60 ? text.slice(0, 58) + '…' : text;
    conv.push({ type: 'reply', done: false, b: [
      { t: 'p', s: `This is a design mockup, so nothing ran. In the app, Helix would work on “${short}” here, show each command in the log above while it runs, and stream the answer into this spot.` },
      { t: 'p', s: 'Open the log with `⌘E`, or jump anywhere with `⌘K`.' } ] });
    S.running = false; S.timers = [];
    show();
  });
}
function stop() {
  if (!S.running) return;
  S.timers.forEach(clearTimeout); S.timers = [];
  const conv = S.convs[S.runChat]; const run = conv.findLast(m => m.type === 'run');
  run.steps.forEach(x => x.state = '');
  Object.assign(run, { live: false, stopped: true, meta: '' });
  S.running = false; show();
}
function redrawRun(i) {
  if (S.chat !== S.runChat || S.view !== 'chat') return;
  const el = $(`[data-run="${i}"]`); if (!el) return;
  const stick = nearBottom();
  el.outerHTML = runHTML(S.convs[S.chat][i], i);
  if (stick) toBottom();
}

// ---------- model + effort ----------
function checkRadio(button, checked) {
  button.tabIndex = checked ? 0 : -1;
  button.setAttribute('aria-checked', checked);
}
function renderModel() {
  $('#modelName').textContent = models[S.model].s;
  if (C.picker) return epRender();
  if (C.effortInMenu) {
    $('#modelEff').textContent = effortsLong[S.effort];
    const effHint = ['Quick answers, light reasoning', 'Balanced for most tasks', 'Deeper reasoning for hard problems', 'Longest reasoning, slowest'];
    $('#modelPop').innerHTML = `${models.map((m, i) => `<button type="button" role="menuitemradio" class="opt mo" data-model="${i}" aria-checked="${i === S.model}"><span class="ol"><b>${m.n}</b><small>${m.d}</small></span><span class="ck">${i === S.model ? ic('check') : ''}</span></button>`).join('')}<div class="msep"></div><div class="effr" style="--i:${S.effort}"><div class="effh"><span>Effort</span><b>${effortsLong[S.effort]}</b></div><div class="sld" role="slider" aria-label="Effort" aria-valuemin="0" aria-valuemax="3" aria-valuenow="${S.effort}" aria-valuetext="${effortsLong[S.effort]}"><span class="trk"><i></i></span>${effortsLong.map((e, i) => `<button type="button" class="stop${i <= S.effort ? ' f' : ''}${i === S.effort ? ' on' : ''}" data-eff="${i}" aria-label="${e}" tabindex="-1"><i></i></button>`).join('')}</div><div class="effl">${effortsLong.map((e, i) => `<span${i === S.effort ? ' class="on"' : ''}>${e}</span>`).join('')}</div><p class="effd">${effHint[S.effort]}</p></div>`;
    return;
  }
  $('#modelPop').innerHTML = models.map((m, i) => `<button type="button" role="option" class="opt${i === S.model ? ' sel' : ''}" data-model="${i}" aria-selected="${i === S.model}"><span><b>${m.n}</b><small>${m.d}</small></span><kbd>${i + 1}</kbd>${i === S.model ? ic('check') : ''}</button>`).join('');
  $('#eff').style.setProperty('--i', S.effort);
  $$('#eff [data-eff]').forEach(b => checkRadio(b, +b.dataset.eff === S.effort));
}
let popIdx = 0;
function pop(open, restore = true) {
  const p = $('#modelPop');
  open = open ?? !p.classList.contains('on');
  p.inert = !open;
  p.classList.toggle('on', open);
  $('#modelBtn').setAttribute('aria-expanded', open);
  if (C.picker) { p.classList.remove('picking'); if (open) { renderModel(); requestAnimationFrame(() => $('#trk').focus()); } else persistSky(false); }
  else if (open) { popIdx = S.model; focusOpt(); } else if (restore) input.focus();
}
const focusOpt = () => $$('#modelPop .opt')[popIdx]?.focus();

// ---------- palette ----------
let palItems = [], palIdx = 0;
function palData() {
  return [
    { g: 'Actions', t: 'New chat', k: '⌥N', f: newChat },
    { g: 'Actions', t: `Open ${secName}`, k: '⌘2', f: () => go('second') },
    { g: 'Actions', t: 'Toggle sidebar', k: '⌘\\', f: toggleSide },
    { g: 'Actions', t: 'Expand or collapse the log', k: '⌘E', f: toggleLogs },
    { g: 'Actions', t: 'Switch model', k: '⌘M', f: () => { go('chat'); pop(true); } },
    ...(C.accents || []).map(a => ({ g: 'Review', t: `Accent: ${a.name}`, f: () => setAccent(a.id) })),
    ...allChats().map(c => ({ g: 'Chats', t: c.t, sub: c.p, f: () => openChat(c.id) }))
  ];
}
function renderPal() {
  const q = $('#pq').value.trim().toLowerCase();
  palItems = palData().filter(x => !q || (x.t + ' ' + (x.sub || '')).toLowerCase().includes(q));
  palIdx = Math.min(palIdx, Math.max(0, palItems.length - 1));
  let g = '';
  $('#plist').innerHTML = palItems.length ? palItems.map((x, i) => (x.g !== g ? `<div class="pg">${(g = x.g)}</div>` : '') +
    `<button class="pi${i === palIdx ? ' on' : ''}" id="choice-${i}" aria-selected="${i === palIdx}" tabindex="-1" data-pi="${i}" role="option"><span>${esc(x.t)}</span>${x.sub ? `<small>${esc(x.sub)}</small>` : ''}${x.k ? `<kbd>${x.k}</kbd>` : ''}</button>`).join('') : '<div class="pnone">Nothing found</div>';
  $('#plist').scrollTop = 0;
  if (palItems.length) $('#pq').setAttribute('aria-activedescendant', 'choice-' + palIdx);
  else $('#pq').removeAttribute('aria-activedescendant');
}
// Keep the search field focused while moving through results.
function selectChoice(i) {
  const prev = $('.pi.on');
  prev?.classList.remove('on');
  prev?.setAttribute('aria-selected', 'false');
  palIdx = i;
  const next = $('#choice-' + i);
  next.classList.add('on');
  next.setAttribute('aria-selected', 'true');
  $('#pq').setAttribute('aria-activedescendant', next.id);
}
$('#plist').addEventListener('pointermove', e => {
  const row = e.target.closest('.pi');
  if (row && +row.dataset.pi !== palIdx) selectChoice(+row.dataset.pi);
});
let previousFocus;
function palette(open) {
  const p = $('#pal');
  open = open ?? p.hidden;
  if (open) {
    if (!$('#modelPop').inert) pop(false);
    previousFocus = document.activeElement;
  }
  $('#app').inert = open;
  p.hidden = !open;
  if (!open) previousFocus?.focus();
  if (open) { $('#pq').value = ''; palIdx = 0; renderPal(); $('#pq').focus(); }
}
function palMove(d) { if (!palItems.length) return; selectChoice((palIdx + d + palItems.length) % palItems.length); $('.pi.on')?.scrollIntoView({ block: 'nearest' }); }
function palRun(i) { const x = palItems[i]; if (!x) return; palette(false); x.f(); }

// ---------- navigation ----------
const narrow = matchMedia('(max-width:720px)');
function show() {
  pop(false, false);
  if (narrow.matches && !S.side) toggleSide();
  renderTree();
  $('#crumb').innerHTML = crumb();
  $('#vchat').hidden = S.view !== 'chat';
  $('#vsecond').hidden = S.view !== 'second';
  if (S.view === 'chat') renderThread(); else renderSecond();
  status();
}
function openChat(id) { S.chat = id; S.view = 'chat'; show(); toBottom(); input.focus(); }
function newChat() { S.chat = null; S.view = 'chat'; show(); input.focus(); }
function go(v) { S.view = v; show(); if (v === 'chat') input.focus(); }
function toggleSide() { S.side = !S.side; $('#app').classList.toggle('noside', !S.side); }
function toggleLogs() {
  if (S.view !== 'chat' || !S.chat) return;
  const conv = S.convs[S.chat]; const runs = conv.filter(m => m.type === 'run');
  const last = runs[runs.length - 1]; if (!last) return;
  last.open = !last.open;
  const el = $(`[data-run="${conv.indexOf(last)}"]`);
  el.classList.toggle('open', last.open); el.querySelector('.rh').setAttribute('aria-expanded', last.open);
}

// ---------- secondary: schedules ----------
const dot = h => `<i class="d ${h}" title="${{ ok: 'Succeeded', fail: 'Failed', skip: 'Skipped' }[h]}"></i>`;
function weekStrip() {
  const days = ['Mon 21', 'Tue 22', 'Wed 23', 'Thu 24', 'Fri 25', 'Sat 26', 'Sun 27'];
  const ev = d => [
    ...(d === 0 ? [['02:00', 'Real sleep test', 'sleep']] : []),
    ...(d < 5 ? [['08:30', 'Inbox triage', 'triage']] : []),
    ...(d === 0 ? [['10:00', 'Dependency audit', 'deps']] : []),
    ['23:00', 'Tidy memory', 'memory']
  ];
  return `<div class="week">${days.map((d, i) => `<div class="day${i === 0 ? ' today' : ''}"><div class="dh">${d}</div>${ev(i).map(([t, n, id]) => `<button class="ev${tasks.find(x => x.id === id).on ? '' : ' off'}${S.task === id ? ' on' : ''}" data-task="${id}"><b>${t}</b><span>${n}</span></button>`).join('')}</div>`).join('')}</div>`;
}
function detailHTML(t) {
  return `<div class="dt"><div class="dth"><h2>${esc(t.name)}</h2><span class="state ${t.run ? 'run' : t.on ? 'on' : 'off'}">${t.run ? `<span class="spin"></span>Running` : t.on ? 'Scheduled' : 'Paused'}</span></div>
    <p class="prompt">${esc(t.prompt)}</p>
    <dl class="meta"><dt>Schedule</dt><dd>${esc(t.cad)}</dd><dt>Next run</dt><dd>${esc(t.next)}</dd><dt>Model</dt><dd>${esc(t.model)}</dd><dt>Folder</dt><dd><code>${esc(t.folder)}</code></dd><dt>Wake this Mac</dt><dd>${t.wake ? 'Yes' : 'No'}</dd></dl>
    <div class="acts"><button class="btn pri" data-act="runnow"${t.run ? ' disabled' : ''}>${ic('play')}Run now</button><button class="btn" data-act="pause">${t.on ? 'Pause' : 'Resume'}</button></div>
    <div class="histl"><div class="gh">Run history</div>${t.hist.length ? t.hist.slice().reverse().slice(0, 5).map((h, i) => `<div class="hr">${dot(h)}<span>${['Today 08:30', 'Fri 08:30', 'Thu 08:30', 'Wed 08:30', 'Tue 08:30'][i]}</span><small>${{ ok: 'Succeeded · 1m 12s', fail: 'Failed · exit 1', skip: 'Skipped · Mac asleep' }[h]}</small></div>`).join('') : '<p class="muted">No runs yet.</p>'}</div></div>`;
}
function toggleTask(x) {
  if (x.on) x.resumeAt = x.next;
  x.on = !x.on;
  x.next = x.on ? (x.resumeAt || 'Today 23:00') : 'Paused';
  renderSchedules();
}
function renderSchedules() {
  const active = document.activeElement;
  const row = active.closest('[data-task]');
  const restore = row ? `[data-task="${row.dataset.task}"] ${active.matches('.tg') ? '.tg' : '.tn'}`
    : active.closest('.acts') ? `.acts [data-act="${active.dataset.act}"]` : null;
  const t = tasks.find(x => x.id === S.task);
  $('#vsecond').innerHTML = `<div class="sec sched">
    <div class="sech"><div><h1>Schedules</h1><p>Each run starts a new chat and uses your ChatGPT plan.</p></div><button class="btn pri" data-act="newtask">${ic('plus')}New task</button></div>
    ${C.schedStrip ? weekStrip() : ''}
    <div class="sbody"><ul class="tasks" role="list">${tasks.map(x => `<li class="task${x.id === S.task ? ' on' : ''}${x.on ? '' : ' paused'}" data-task="${x.id}">
      <button class="tg${x.on ? ' y' : ''}" data-act="toggle" role="switch" aria-checked="${x.on}" aria-label="Enable ${esc(x.name)}"></button>
      <button class="tn" data-act="selectTask" aria-pressed="${x.id === S.task}"><b>${esc(x.name)}</b><span>${esc(x.cad)}</span></button>
      <div class="hist">${x.hist.slice(-7).map(dot).join('')}</div>
      <div class="nx">${x.run ? '<span class="spin"></span>' : esc(x.next)}</div></li>`).join('')}</ul>
    <div class="detail">${detailHTML(t)}</div></div></div>`;
  if (restore) $(restore)?.focus({ preventScroll: true });
}

// ---------- secondary: settings ----------
const sw = (id, on, label, sub) => `<div class="srow"><div><b>${label}</b>${sub ? `<small>${sub}</small>` : ''}</div><button class="tg${on ? ' y' : ''}" data-act="sw" id="${id}" role="switch" aria-checked="${on}" aria-label="${label}"></button></div>`;
const seg = (id, opts, cur) => `<div class="seg" id="${id}" style="--n:${opts.length};--i:${cur}">${opts.map((o, i) => `<button data-seg="${i}" aria-pressed="${i === cur}">${o}</button>`).join('')}<span class="sth"></span></div>`;
let setTheme = 0, setDensity = 0, setSize = 14;
function renderSettings() {
  const secs = ['Account', 'Instructions', 'Background', 'Appearance', 'Access'];
  $('#vsecond').innerHTML = `<div class="sec sett"><nav class="snav">${secs.map((s, i) => `<button data-sec="${s}" class="${i ? '' : 'on'}">${s}</button>`).join('')}</nav><div class="spage" id="spage">
    <section id="s-Account"><h2>Account</h2>
      <div class="card"><div class="srow"><div><b>ChatGPT</b><small>Signed in · Pro plan</small></div><button class="btn">Manage usage</button></div>
      <div class="lim"><div><span>5-hour window</span><span>62% left · resets in 2h 10m</span></div><i style="--v:62%"></i></div>
      <div class="lim"><div><span>Weekly</span><span>81% left · resets Mon</span></div><i style="--v:81%"></i></div></div></section>
    <section id="s-Instructions"><h2>Instructions</h2><p class="muted">Helix follows these in every chat and scheduled task.</p>
      <textarea class="ta" rows="4" id="instr" placeholder="For example, always ask before deleting files or emails.">Reply in Russian unless I write in English. Ask before deleting files, sending email or pushing to a remote.</textarea></section>
    <section id="s-Background"><h2>Background</h2><div class="card">
      ${sw('login', true, 'Start at macOS login', 'Keeps schedules running after a restart.')}
      ${sw('wake', true, 'Wake this Mac for scheduled tasks', 'Uses the wake helper. Asks once for permission.')}
      ${sw('closed', false, 'Keep running when the window is closed')}</div></section>
    <section id="s-Appearance"><h2>Appearance</h2><div class="card">
      <div class="srow"><div><b>Theme</b></div>${seg('theme', ['System', 'Light', 'Dark'], setTheme)}</div>
      <div class="srow"><div><b>Density</b></div>${seg('density', ['Comfortable', 'Compact'], setDensity)}</div>
      <div class="srow"><div><b>Text size</b><small id="fsv">${setSize} pt</small></div><input type="range" id="fs" min="12" max="17" step="1" value="${setSize}" aria-label="Text size"></div></div></section>
    <section id="s-Access"><h2>Access</h2><div class="card">
      ${[['Mac controls', 'Allowed'], ['Chrome', 'Not connected'], ['Gmail', 'Read and draft']].map(([a, b]) => `<div class="srow"><div><b>${a}</b><small>${b}</small></div><button class="btn">${b === 'Not connected' ? 'Connect' : 'Change'}</button></div>`).join('')}</div></section>
  </div></div>`;
  const page = $('#spage');
  page.onscroll = () => {
    let cur = secs[0];
    for (const s of secs) if ($(`#s-${s}`).offsetTop - page.offsetTop - 40 <= page.scrollTop) cur = s;
    $$('.snav button').forEach(b => b.classList.toggle('on', b.dataset.sec === cur));
  };
}
const renderSecond = () => C.secondary === 'settings' ? renderSettings() : renderSchedules();

// ---------- events ----------
document.addEventListener('click', e => {
  const t = e.target.closest('.accsw [data-accent],[data-act],[data-chat],[data-model],[data-eff],[data-pi],[data-sug],[data-task],[data-sec],[data-seg]');
  if (!e.target.closest('#modelPop,#modelBtn')) pop(false, false);
  if (narrow.matches && !S.side && e.target.closest('.main') && t?.dataset.act !== 'side') toggleSide();
  if (e.target.id === 'pal') return palette(false);
  if (!t) return;
  const d = t.dataset;
  if (d.chat) return openChat(d.chat);
  if (t.dataset.accent) return setAccent(t.dataset.accent);
  if (d.model) { S.model = +d.model; renderModel(); return pop(false); }
  if (d.eff) { S.effort = +d.eff; renderModel(); if (C.effortInMenu) focusOpt(); return; }
  if (d.pi) return palRun(+d.pi);
  if (d.sug) { input.value = d.sug; autosize(); sendState(); return input.focus(); }
  if (d.sec) return $(`#s-${d.sec}`).scrollIntoView({ block: 'start' });
  if (d.seg) {
    const g = t.parentElement, i = +d.seg; g.style.setProperty('--i', i);
    $$('button', g).forEach(b => b.setAttribute('aria-pressed', +b.dataset.seg === i));
    if (g.id === 'theme') { setTheme = i; i ? document.documentElement.dataset.theme = ['', 'light', 'dark'][i] : delete document.documentElement.dataset.theme; }
    if (g.id === 'density') { setDensity = i; document.documentElement.classList.toggle('compact', i === 1); }
    return;
  }
  if (d.task && !d.act) { S.task = d.task; return renderSchedules(); }
  switch (d.act) {
    case 'new': return newChat();
    case 'palette': return palette(true);
    case 'second': return go('second');
    case 'side': return toggleSide();
    case 'model': return pop();
    case 'project': return palette(true);
    case 'run': {
      const el = t.closest('.run'), r = S.convs[S.chat][+el.dataset.run];
      r.open = !r.open; el.classList.toggle('open', r.open); t.setAttribute('aria-expanded', r.open); return;
    }
    case 'step': {
      const li = t.closest('.step'), r = S.convs[S.chat][+t.closest('.run').dataset.run], s = r.steps[+li.dataset.i];
      s.open = !s.open; li.classList.toggle('open', s.open); t.setAttribute('aria-expanded', s.open); return;
    }
    case 'selectTask': S.task = t.closest('[data-task]').dataset.task; return renderSchedules();
    case 'toggle': { const x = tasks.find(y => y.id === t.closest('[data-task]').dataset.task); return toggleTask(x); }
    case 'pause': { const x = tasks.find(y => y.id === S.task); return toggleTask(x); }
    case 'runnow': {
      const x = tasks.find(y => y.id === S.task); x.run = true; renderSchedules();
      setTimeout(() => { x.run = false; x.hist.push('ok'); if (S.view === 'second') renderSchedules(); }, 2600); return;
    }
    case 'newtask': { input.value = 'Every weekday at 08:30, '; go('chat'); S.chat = null; show(); input.focus(); autosize(); sendState(); return; }
    case 'sw': { const on = !t.classList.contains('y'); t.classList.toggle('y', on); t.setAttribute('aria-checked', on); return; }
  }
});
document.addEventListener('input', e => {
  if (e.target === input) { autosize(); sendState(); }
  if (e.target.id === 'pq') { palIdx = 0; renderPal(); }
  if (e.target.id === 'fs') { setSize = +e.target.value; $('#fsv').textContent = setSize + ' pt'; document.documentElement.style.setProperty('--fs', setSize + 'px'); }
});
function autosize() { input.style.height = 'auto'; input.style.height = Math.min(input.scrollHeight, 220) + 'px'; }
$('#composer').addEventListener('submit', e => {
  e.preventDefault();
  if (S.running) return stop();
  const v = input.value.trim(); if (!v) return;
  input.value = ''; autosize(); send(v);
});
input.addEventListener('keydown', e => {
  if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) { e.preventDefault(); $('#composer').requestSubmit(); }
});
document.addEventListener('keydown', e => {
  const mod = e.metaKey || e.ctrlKey, k = e.key.toLowerCase();
  const palOpen = !$('#pal').hidden, popOpen = $('#modelPop').classList.contains('on');
  if (e.isComposing) return;
  if (palOpen) {
    if (e.key === 'Tab') { e.preventDefault(); return $('#pq').focus(); }
    if (mod && k === 'k') { e.preventDefault(); return palette(false); }
    if (e.key === 'ArrowDown') { e.preventDefault(); return palMove(1); }
    if (e.key === 'ArrowUp') { e.preventDefault(); return palMove(-1); }
    if (e.key === 'Enter') { e.preventDefault(); return palRun(palIdx); }
    if (e.key === 'Escape') { e.preventDefault(); return palette(false); }
    return;
  }
  const group = e.target.closest('[role="radiogroup"]');
  if (group && ['ArrowLeft','ArrowRight','ArrowUp','ArrowDown'].includes(e.key)) {
    e.preventDefault();
    const radios = [...group.querySelectorAll('button')];
    const delta = ['ArrowLeft','ArrowUp'].includes(e.key) ? -1 : 1;
    const radio = radios[(radios.indexOf(e.target) + delta + radios.length) % radios.length];
    radio.click();
    return radio.focus();
  }
  if (popOpen && C.picker) { if (e.key === 'Escape' || e.key === 'Tab') { e.preventDefault(); if ($('#modelPop').classList.contains('picking')) { $('#modelPop').classList.remove('picking'); return $('#trk').focus(); } return pop(false); } }
  else if (popOpen) {
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') { e.preventDefault(); const n = $$('#modelPop .opt').length; popIdx = (popIdx + (e.key === 'ArrowDown' ? 1 : -1) + n) % n; return focusOpt(); }
    if (e.key === 'Tab') { e.preventDefault(); return pop(false); }
    if (!mod && /^[1-3]$/.test(e.key)) { e.preventDefault(); S.model = +e.key - 1; renderModel(); return pop(false); }
    if (e.key === 'Escape') { e.preventDefault(); return pop(false); }
  }
  if (mod && k === 'k') { e.preventDefault(); return palette(); }
  if ((mod || e.altKey) && (k === 'n' || e.code === 'KeyN')) { e.preventDefault(); return newChat(); }
  if (mod && k === '1') { e.preventDefault(); return go('chat'); }
  if (mod && k === '2') { e.preventDefault(); return go('second'); }
  if (mod && e.key === '\\') { e.preventDefault(); return toggleSide(); }
  if (mod && k === 'e') { e.preventDefault(); return toggleLogs(); }
  if (mod && k === 'm') { e.preventDefault(); go('chat'); return pop(true); }
  if (e.altKey && /^Digit[1-3]$/.test(e.code) && !S.chat) { e.preventDefault(); $$('.sug')[+e.code.slice(5) - 1]?.click(); return; }
  if (e.key === 'Escape' && narrow.matches && !S.side) return toggleSide();
  if (e.key === 'Escape' && S.running) { e.preventDefault(); return stop(); }
  if (mod && e.key === '.') { e.preventDefault(); return stop(); }
  if (e.key === '/' && document.activeElement === document.body) { e.preventDefault(); go('chat'); input.focus(); }
});

// review-only accent switcher, remembered per viewer
function setAccent(id) {
  document.documentElement.dataset.accent = id;
  $$('.accsw [data-accent]').forEach(b => checkRadio(b, b.dataset.accent === id));
  try { localStorage.setItem('helix-accent', id); } catch {}
}
if (C.accents) { let a = C.accents[0].id; try { a = localStorage.getItem('helix-accent') || a; } catch {} setAccent(C.accents.some(x => x.id === a) ? a : C.accents[0].id); }
// ---------- effort picker (modelled on macos/UI/EffortPicker.swift) ----------
const W = 222, H = 36, X0 = H / 2, SPAN = W - H, XS = i => X0 + SPAN * i / (steps.length - 1);
let ep = null, sky = null;
function epBuild() {
  const p = $('#modelPop');
  p.innerHTML = `<canvas class="sky" aria-hidden="true"></canvas>
  <div class="epv epe">
    <div class="eph">
      <button type="button" class="epb" data-ep="fast" title="Lowest effort for quick replies" aria-label="Lowest effort">${BOLT}</button>
      <b class="epl" id="epl" aria-live="polite"></b>
      <button type="button" class="epb" data-ep="reset" title="Reset to model default" aria-label="Reset to model default">${RESET}</button>
    </div>
    <button type="button" class="epm" data-ep="models"><span id="epmn"></span>${CHEV}</button>
    <div class="epr">
      <div class="trk" id="trk" role="slider" tabindex="0" aria-label="Effort" aria-valuemin="0" aria-valuemax="${steps.length - 1}">
        <span class="tf"><span class="tc"></span></span>
        ${steps.map((_, i) => `<i class="td" style="left:${XS(i) - 2.25}px"></i>`).join('')}
        <span class="kn"></span>
      </div>
      <button type="button" class="inf" data-ep="persist" aria-label="Persistent" title="Persistent: keeps working for up to 24 hours">${INF}</button>
    </div>
    <p class="eps" id="eps"></p>
  </div>
  <div class="epv epms">
    <button type="button" class="epback" data-ep="back">${CHEVL}<span>Select model</span></button>
    <div class="epml">${models.map((m, i) => `<button type="button" class="epo" data-epm="${i}"><span><b>${m.n}</b><small>${m.d}</small></span><span class="ck"></span></button>`).join('')}</div>
  </div>`;
  ep = { x: XS(S.effort), stretch: 0, drag: false };
  const trk = $('#trk');
  trk.addEventListener('pointerdown', e => {
    e.preventDefault(); trk.setPointerCapture(e.pointerId); trk.focus();
    const r = trk.getBoundingClientRect(), base = S.persist ? X0 + SPAN : XS(S.effort);
    const off = e.clientX - r.left - base, grab = Math.abs(off) < X0 ? off : 0;
    ep.drag = true; p.classList.add('dragging');
    let lastV = S.persist ? 'p' : S.effort;
    const at = ev => {
      const raw = ev.clientX - r.left - grab, end = X0 + SPAN;
      if (raw > end) {
        const pull = raw - end, entered = pull >= (lastV === 'p' ? 10 : 22);
        ep.x = end + 14 * pull / (pull + 18); ep.stretch = Math.min(1, pull / 22);
        return entered ? 'p' : steps.length - 1;
      }
      ep.stretch = 0; ep.x = Math.max(X0, Math.min(end, raw));
      return Math.round((ep.x - X0) / SPAN * (steps.length - 1));
    };
    const apply = v => { if (v !== lastV) { lastV = v; tick(); } if (v === 'p') S.persist = true; else { S.persist = false; S.effort = v; } epPaint(); };
    apply(at(e));
    const move = ev => apply(at(ev));
    trk.addEventListener('pointermove', move);
    trk.addEventListener('pointerup', () => { trk.removeEventListener('pointermove', move); ep.drag = false; p.classList.remove('dragging'); ep.stretch = 0; ep.x = S.persist ? X0 + SPAN : XS(S.effort); renderModel(); }, { once: true });
  });
  trk.addEventListener('keydown', e => {
    if (!['ArrowLeft','ArrowRight','Home','End'].includes(e.key)) return;
    e.preventDefault(); e.stopPropagation();
    if (e.key === 'Home') { S.persist = false; S.effort = 0; }
    else if (e.key === 'End') { S.persist = false; S.effort = steps.length - 1; }
    else if (e.key === 'ArrowRight') { if (S.effort === steps.length - 1 && !S.persist) S.persist = true; else if (!S.persist) S.effort++; }
    else { if (S.persist) S.persist = false; else S.effort = Math.max(0, S.effort - 1); }
    tick(); renderModel();
  });
  p.addEventListener('click', e => {
    const b = e.target.closest('[data-ep],[data-epm]'); if (!b) return;
    e.stopPropagation();
    const a = b.dataset.ep;
    if (b.dataset.epm) { S.model = +b.dataset.epm; p.classList.remove('picking'); renderModel(); return $('#trk').focus(); }
    if (a === 'fast') { S.persist = false; S.effort = 0; tick(); }
    if (a === 'reset') { S.persist = false; S.effort = 1; }
    if (a === 'persist') { S.persist = !S.persist; tick(); }
    if (a === 'models') { p.classList.add('picking'); return $(`[data-epm="${S.model}"]`).focus(); }
    if (a === 'back') { p.classList.remove('picking'); return $('#trk').focus(); }
    renderModel();
  });
}
const tick = () => { const p = $('#modelPop'); p.classList.remove('tk'); void p.offsetWidth; p.classList.add('tk'); };
function epPaint() {
  const p = $('#modelPop'), x = ep.drag ? ep.x : (S.persist ? X0 + SPAN : XS(S.effort));
  p.style.setProperty('--kx', `${x - X0}px`);
  p.style.setProperty('--fw', `${Math.max(H, Math.min(W + 10, x + X0))}px`);
  p.style.setProperty('--st', ep.stretch);
  p.classList.toggle('persist', !!S.persist);
  $$('.td', p).forEach((d, i) => { d.classList.toggle('f', XS(i) < x - 1); d.classList.toggle('hid', Math.abs(XS(i) - x) < 13); });
  $('#epl').textContent = S.persist ? 'Persistent' : steps[S.effort];
  $('#eps').textContent = S.persist ? 'Keeps working on the task for up to 24 hours, across restarts' : stepHint[S.effort];
  const trk = $('#trk'); trk.setAttribute('aria-valuenow', S.persist ? steps.length : S.effort); trk.setAttribute('aria-valuetext', $('#epl').textContent);
  persistSky(!!S.persist && p.classList.contains('on'));
}
function epRender() {
  if (!ep) epBuild();
  $('#epmn').textContent = models[S.model].n;
  $$('[data-epm]').forEach(b => { const on = +b.dataset.epm === S.model; b.classList.toggle('sel', on); $('.ck', b).innerHTML = on ? CHECK : ''; });
  $('#modelEff').textContent = S.persist ? 'Persistent' : steps[S.effort];
  $('#modelBtn').classList.toggle('persist', !!S.persist);
  $('#modelBtn').classList.toggle('fast', !S.persist && S.effort === 0);
  epPaint();
}
// night sky behind Persistent, drawn only while visible
function persistSky(on) {
  const cv = $('#modelPop .sky'); if (!cv) return;
  if (!on) { if (sky) cancelAnimationFrame(sky); sky = null; return; }
  if (sky) return;
  const dpr = devicePixelRatio || 1, w = cv.clientWidth, h = cv.clientHeight; cv.width = w * dpr; cv.height = h * dpr;
  const g = cv.getContext('2d'); g.scale(dpr, dpr);
  const stars = Array.from({ length: 120 }, (_, i) => ({ x: ((i * 71 + i * i * 31) % 293) / 293 * w, y: ((i * 97 + i * i * 53) % 211) / 211 * h, r: i % 13 === 0 ? 1.15 : i % 4 === 0 ? .8 : .5, s: 1.1 + .24 * (i % 7), o: i * 3, c: i % 9 === 0 ? '196,224,255' : i % 11 === 0 ? '230,200,255' : '255,255,255' }));
  const sparks = [[.14, .2, 1], [.78, .1, .9], [.58, .52, .85], [.88, .36, 1.05]];
  const draw = t => {
    t = reduce ? 0 : t / 1000; g.clearRect(0, 0, w, h);
    for (const s of stars) { g.fillStyle = `rgba(${s.c},${.42 + .48 * (.5 + .5 * Math.sin(t * s.s + s.o))})`; g.beginPath(); g.arc(s.x, s.y, s.r, 0, 7); g.fill(); }
    for (const [fx, fy, k] of sparks) {
      const x = fx * w, y = fy * h, a = 4.2 * k, m = 3.1 * k; g.fillStyle = `rgba(255,255,255,${.56 + Math.sin(t * 1.6 + x) * .34})`;
      g.beginPath(); g.moveTo(x, y - a); g.quadraticCurveTo(x, y, x + m, y); g.quadraticCurveTo(x, y, x, y + a); g.quadraticCurveTo(x, y, x - m, y); g.quadraticCurveTo(x, y, x, y - a); g.fill();
    }
    sky = reduce ? 1 : requestAnimationFrame(draw);
  };
  sky = requestAnimationFrame(draw);
}
if (C.usagePop) {
  const ux = $('#ux'), b = $('#uxb');
  const set = o => { ux.classList.toggle('on', o); b.setAttribute('aria-expanded', o); };
  b.addEventListener('click', e => { e.stopPropagation(); set(!ux.classList.contains('on')); });
  document.addEventListener('click', e => { if (!e.target.closest('#ux')) set(false); });
  document.addEventListener('keydown', e => { if (e.key === 'Escape' && ux.classList.contains('on')) set(false); });
}

if (C.resize) {
  const app = $('#app'), grip = $('#grip'), MIN = 200, MAX = 420, DEF = 256;
  const setW = w => { w = Math.round(Math.max(MIN, Math.min(MAX, w))); app.style.setProperty('--sidew', w + 'px'); return w; };
  const save = w => { try { localStorage.setItem('helix-sidew', w); } catch {} };
  try { const w = +localStorage.getItem('helix-sidew'); if (w) setW(w); } catch {}
  grip.addEventListener('pointerdown', e => {
    e.preventDefault(); grip.setPointerCapture(e.pointerId); app.classList.add('resizing');
    const x0 = e.clientX, w0 = $('#side').getBoundingClientRect().width; let w = w0;
    const move = ev => { w = setW(w0 + ev.clientX - x0); };
    grip.addEventListener('pointermove', move);
    grip.addEventListener('pointerup', () => { grip.removeEventListener('pointermove', move); app.classList.remove('resizing'); save(w); }, { once: true });
  });
  grip.addEventListener('dblclick', () => save(setW(DEF)));
  grip.addEventListener('keydown', e => { if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') { e.preventDefault(); save(setW($('#side').getBoundingClientRect().width + (e.key === 'ArrowRight' ? 16 : -16))); } });
}
if (C.usage) {
  const phase = () => { const conv = S.convs[S.runChat] || []; const run = conv.findLast(m => m.type === 'run'); const st = run?.steps?.findLast(x => x.state === 'run'); return st ? (st.k === 'cmd' ? 'Running a command' : st.k === 'edit' ? 'Editing' : st.k === 'read' ? 'Reading' : st.k === 'web' ? 'Searching the web' : 'Working') : 'Thinking'; };
  setInterval(() => {
    const live = S.running, sec = Math.round((Date.now() - S.t0) / 1000);
    $('#usage').classList.toggle('live', live);
    $('#ustT span').textContent = live ? `${phase()} · ${sec}s` : 'Idle';
    $('#ustS').textContent = live ? `${models[S.model].s} · ${effortsLong[S.effort]}` : '412k tokens today';
  }, 250);
}
renderModel();
show();
toBottom();
}
