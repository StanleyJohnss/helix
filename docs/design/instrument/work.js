// Mock data for Activity. A run is a pure function of time, the same way the client
// renders a service snapshot: nothing here depends on what the window did before.
HX.work = (() => {
  const T0 = 228; // the live run is already 3m 48s old when the window opens
  const live = { opened: Date.now(), frozen: null, answer: null, answerAt: null, stopped: {}, sig: {}, stoppedAll: null, extra: [], pulses: [] };
  const PULSE = 3; // Wake or a message ends the current wait for one short look around
  const END_WORK = 284, WRAP = 5;
  const raw = () => live.frozen ?? T0 + (Date.now() - live.opened) / 1000;
  const doneAt = () => live.stoppedAll ?? (live.answerAt == null ? Infinity : Math.max(END_WORK, live.answerAt) + WRAP);
  const now = () => Math.min(raw(), doneAt());

  const agents = [
    { id: 'svc', kind: 'agent', hue: 'azure', title: 'Trace service launch', start: 38, end: 150, dec: 34,
      task: 'Find what the service does between launchd starting it and the first accepted connection. Measure on a cold cache. Fix nothing outside `service/src/store`.',
      result: 'The migration check opens and hashes every table on each launch. That costs **610 ms** and only matters after an update. I gated it on the schema version.',
      log: [ [38, 'file', 'Read `service/src/main.rs`', ''], [44, 'term', '`log show --predicate "process == \'helix-service\'"`', '1.8s'], [58, 'say', 'The socket opens late. Everything before it is storage.'], [71, 'term', '`cargo flamegraph --bin helix-service`', '22s'], [104, 'say', '`store::migrate` takes 610 ms of 702 ms and changes nothing on a current database.'], [121, 'edit', 'Edited `service/src/store/migrate.rs`', '+14 −31'], [139, 'term', '`cargo test -p helix-service store::`', '6.1s'] ] },
    { id: 'ui', kind: 'agent', hue: 'iris', title: 'Profile the first frame', start: 40, end: 270, dec: 71,
      task: 'Profile the window from process start to the first visible frame. Say what blocks it. Do not change the IPC protocol.',
      result: 'The first frame waited for the full history window. Drawing the last screen of messages first saves **330 ms**.',
      log: [ [40, 'file', 'Read `macos/UI/Window.swift`', ''], [60, 'term', '`xctrace record --template "App Launch"`', 'exit 1', 1], [66, 'say', 'The trace tool needs the full Xcode path. Running it again with that.'], [74, 'term', '`xcrun xctrace record --template "App Launch"`', '31s'], [118, 'file', 'Read `macos/UI/Session.swift`', ''], [160, 'say', 'The window asks for the whole history and draws only when it has all of it.'], [201, 'edit', 'Edited `macos/UI/Session.swift`', '+22 −9'], [224, 'term', '`swift build -c release`', '9.4s'], [236, 'term', '`xcrun xctrace record --template "App Launch"`', '12s'], [250, 'file', 'Reading the new trace', ''], [260, 'say', 'First frame at 118 ms, down from 448 ms.'] ] },
    { id: 'db', kind: 'agent', hue: 'rose', title: 'Audit the SQLite open path', start: 43, end: 243, dec: 48,
      task: 'List every statement that runs when the database opens. Mark the ones that can move to idle time without risking the journal.',
      result: 'A full WAL checkpoint ran on open and cost **240 ms**. It is safe to run it once the service is idle.',
      log: [ [43, 'file', 'Read `service/src/store/open.rs`', ''], [52, 'globe', 'Searched the web', 'sqlite wal_checkpoint on open'], [83, 'say', 'Eleven statements run on open. Nine are pragmas and cost nothing.'], [97, 'term', '`sqlite3 fixture.db ".timer on" ".read open.sql"`', '0.4s'], [131, 'say', '`wal_checkpoint(TRUNCATE)` is the slow one.'], [175, 'edit', 'Edited `service/src/store/wal.rs`', '+18 −4'], [208, 'term', '`cargo test -p helix-service store::wal`', '19s'], [229, 'term', '`scripts/recovery.py --kill-during-idle`', '11s'] ] }
  ];
  const cmds = [
    { id: 'xct', kind: 'cmd', hue: 'machine', owner: 'ui', title: 'xctrace record', cmd: 'xctrace record --template "App Launch"', start: 60, end: 64, exit: 1, out: [[61, 'xctrace: error: unable to find utility "xctrace"'], [62, 'not a developer tool or in PATH']] },
    { id: 'build', kind: 'cmd', hue: 'machine', owner: 'root', title: 'cargo build --release', cmd: 'cargo build --release', start: 170, end: 211, exit: 0, out: [[171, '   Compiling helix-store v0.9.0'], [184, '   Compiling helix-service v0.9.0'], [211, '    Finished `release` profile in 41.02s']] },
    { id: 'bench', kind: 'cmd', hue: 'machine', owner: 'root', title: 'helix-bench cold-start', cmd: 'helix-bench cold-start --runs 40 --drop-caches', start: 214, end: 257, exit: 0, out: [...Array.from({ length: 21 }, (_, i) => [215 + i * 2, `run ${String(i * 2 + 1).padStart(2)}/40   ${[804, 791, 812, 798, 786, 803, 795, 799, 808, 790, 797, 801, 794, 806, 788, 798, 802, 793, 800, 796, 798][i]} ms`]), [257, 'median 798 ms   p95 811 ms']] },
    { id: 'bench2', kind: 'cmd', hue: 'machine', owner: 'root', title: 'helix-bench cold-start', cmd: 'helix-bench cold-start --runs 40 --drop-caches', start: 272, end: 284, exit: 0, out: [...Array.from({ length: 11 }, (_, i) => [272.6 + i, `run ${String(i * 4 + 1).padStart(2)}/40   ${[237, 229, 234, 226, 232, 236, 231, 228, 233, 232, 230][i]} ms`]), [284, 'median 232 ms   p95 244 ms']] }
  ];
  const QUESTION = { at: 235, text: 'May the window appear before old messages have loaded?', why: 'Only the first-frame change depends on this.', rec: 'Yes, show the last screen first', options: ['Yes, show the last screen first', 'No, wait for the full history'] };

  // root strand: working, or waiting with no model requests
  function rootSegs(t) {
    const s = [[0, 96, 'work'], [96, 150, 'wait', 'agent'], [150, 235, 'work'], [235, 243, 'wait', 'any'], [243, 251, 'work'], [251, 257, 'wait', 'any'], [257, 262, 'work'], [262, 270, 'wait', 'agent'], [270, 273, 'work'], [273, END_WORK, 'wait', 'cmd']];
    if (live.answerAt == null) s.push([END_WORK, Infinity, 'wait', 'answer']);
    else { if (live.answerAt > END_WORK) s.push([END_WORK, live.answerAt, 'wait', 'answer']); s.push([Math.max(END_WORK, live.answerAt), doneAt(), 'work']); }
    for (const p of live.pulses) { const i = s.findIndex(x => x[2] === 'wait' && p >= x[0] && p < x[1]); if (i < 0) continue; const [a, b, k, f] = s[i], e = Math.min(b, p + PULSE); s.splice(i, 1, ...[[a, p, k, f], [p, e, 'work', 'pulse'], [e, b, k, f]].filter(x => x[1] > x[0])); }
    return s.filter(x => x[0] < t || x[0] === 0).map(([from, to, k, f]) => ({ from, to: to >= t ? null : to, s: k, for: f }));
  }
  const stateOf = (it, t) => { const st = live.stopped[it.id] ?? live.stoppedAll; if (st != null && st <= it.end && t >= st) return ['stop', st]; if (t >= it.end) return [it.exit ? 'fail' : 'done', it.end]; return ['run', null]; };
  function items(t = now()) {
    return [...agents, ...cmds].filter(i => i.start <= t && (live.stoppedAll == null || i.start < live.stoppedAll) && !(live.stopped[i.owner] <= i.start)).map(i => {
      const [state, end] = stateOf(i, t), e = end ?? t;
      const log = (i.log || []).filter(l => l[0] <= e).map(([at, k, s, d, bad]) => ({ at, k, s, d, bad }));
      const last = log[log.length - 1];
      const out = (i.out || []).filter(l => l[0] <= e).map(l => l[1]);
      return { ...i, state, end, log, out, parent: i.owner || 'root', sig: live.sig[i.id], label: state === 'run' && live.sig[i.id] ? (live.sig[i.id] === 'INT' ? 'Interrupting' : 'Terminating') : i.kind === 'cmd' ? out[out.length - 1]?.trim() || 'Starting' : last ? (last.k === 'say' ? 'Thinking' : last.s) : 'Starting', secs: Math.max(0, Math.round(e - i.start)) };
    });
  }
  function root(t = now()) {
    const finished = t >= doneAt(), segs = rootSegs(t), cur = segs[segs.length - 1], its = items(t);
    const liveA = its.filter(i => i.kind === 'agent' && i.state === 'run'), liveC = its.filter(i => i.kind === 'cmd' && i.state === 'run');
    let state = finished ? (live.stoppedAll != null ? 'stop' : 'done') : cur.s === 'work' ? 'run' : 'wait', label = '', waits = [];
    if (state === 'wait') {
      if (cur.for === 'answer' || !liveA.length && !liveC.length) { state = live.answerAt == null ? 'ask' : 'run'; label = state === 'ask' ? 'Waiting for your answer' : 'Working'; }
      else { waits = cur.for === 'cmd' ? liveC : cur.for === 'agent' ? liveA : [...liveA, ...liveC]; if (!waits.length) waits = [...liveA, ...liveC]; const a = waits.filter(i => i.kind === 'agent').length, c = waits.length - a; label = waits.length === 1 ? `Waiting for ${a ? '“' + waits[0].title + '”' : 'a command'}` : 'Waiting for ' + [a && `${a} agent${a > 1 ? 's' : ''}`, c && `${c} command${c > 1 ? 's' : ''}`].filter(Boolean).join(' and '); }
    } else if (state === 'run') label = cur.for === 'pulse' ? 'Checking progress' : t < 235 ? 'Editing Launch.swift' : t < 243 ? 'Asking you a question' : t < 251 ? 'Checking the WAL change' : t < 262 ? 'Reading the benchmark' : t < 273 ? 'Checking the first frame' : 'Writing the summary';
    return { state, label, waits, segs, t, finished, its, liveA, liveC, asking: t >= QUESTION.at && live.answerAt == null && !finished };
  }
  // thread events, oldest first
  function steps(t = now()) {
    const s = [
      [0, { k: 'goal', t: 'Goal saved', d: 'word for word, apart from Astra’s notes' }],
      [6, { k: 'term', t: '`helix-bench cold-start --runs 5`', d: 'median 1,412 ms', du: '21s' }],
      [31, { k: 'say', t: 'Three independent places can hide the time, so I’m splitting the work.' }],
      ...agents.map(a => [a.start, { k: 'open', id: a.id }]),
      [96, { k: 'wait', t: 'Waited for the agents', d: 'no model requests', du: '54s' }],
      [150, { k: 'close', id: 'svc' }],
      [152, { k: 'fold', t: 'Hid 2 traces from its own context', d: '−18.3k tokens, originals kept' }],
      [168, { k: 'edit', t: 'Edited `service/src/store/open.rs`', d: '+14 −31' }],
      [170, { k: 'job', id: 'build' }],
      [186, { k: 'goal', t: 'Goal updated by your message', msg: 'Don’t touch the IPC protocol.' }],
      [214, { k: 'job', id: 'bench' }],
      [220, { k: 'edit', t: 'Edited `macos/UI/Launch.swift`', d: '+22 −9' }],
      [235, { k: 'ask', t: 'Asked you about the first frame', d: 'the agents kept working' }],
      [243, { k: 'close', id: 'db' }],
      [270, { k: 'close', id: 'ui' }],
      [272, { k: 'job', id: 'bench2' }]
    ];
    if (live.answerAt != null) s.push([live.answerAt, { k: 'goal', t: 'Your answer', msg: live.skipped ? null : live.answer, d: live.skipped ? 'skipped, the early window stays off' : '', uid: 'ans' }]);
    const segs = rootSegs(t);
    live.extra.forEach((e, i) => { const read = e.s.msg && segs.some(g => g.s === 'work' && (g.to ?? t) >= e.at + 1); s.push([e.at, { ...e.s, uid: 'x' + i, ...(read ? { d: 'Astra has read it' } : {}) }]); });
    for (const [id, at] of Object.entries(live.stopped)) { const i = s.findIndex(x => (x[1].k === 'close') && x[1].id === id); if (i >= 0 && s[i][0] > at) s[i][0] = at; }
    const lim = live.stoppedAll ?? t, its = items(t);
    if (live.stoppedAll != null && t >= lim) { const cut = its.filter(i => i.state === 'stop' && live.stopped[i.id] == null), a = cut.filter(i => i.kind === 'agent').length, c = cut.length - a; s.push([lim, { k: 'halt', uid: 'halt', t: 'You stopped the run', d: [a && `${a} agent${a > 1 ? 's' : ''}`, c && `${c} command${c > 1 ? 's' : ''}`].filter(Boolean).join(' and ') + (a || c ? ' stopped with it, edits stay' : 'Edits stay in the project') }]); }
    return s.filter(x => x[0] <= lim && (!x[1].id || its.some(i => i.id === x[1].id && (x[1].k !== 'close' || i.end != null && live.stoppedAll !== i.end)))).sort((a, b) => a[0] - b[0]).map(([at, x]) => ({ ...x, at }));
  }
  // The reply claims only what finished: a stopped benchmark leaves no number behind.
  const reply = () => {
    const early = live.answer === QUESTION.options[0], measured = live.stopped.bench2 == null, left = early ? 232 : 562;
    const cut = agents.filter(a => live.stopped[a.id] != null).map(a => `“${a.title}”`);
    const rows = [['Migration check on every launch', 610, 'azure', 'svc'], ...(early ? [['First frame waited for full history', 330, 'iris', 'ui']] : []), ['WAL checkpoint on open', 240, 'rose', 'db'], ...(measured ? [['What is left', left, 'left']] : [])];
    return [
      { t: 'p', s: !measured ? 'The fixes are in, but there is no final number: you stopped the last benchmark. Expected savings from the traces:' : early ? 'Cold start is down from 1,412 ms to **232 ms** (median of 40 runs, caches dropped) {{ev:8}}. The time was hiding in three places:' : 'Cold start is down from 1,412 ms to **562 ms** {{ev:9}}. That misses the 400 ms goal, because the window still waits for the full history. Two places are fixed:' },
      { t: 'bars', rows },
      { t: 'p', s: early ? 'The window now draws the last screen of messages first and loads the rest behind it, as you chose. The IPC protocol is unchanged {{ev:10}}.'
        : `${live.skipped ? 'You skipped the question, so drawing' : 'Drawing'} the last screen first stays behind a setting that is off.${measured ? ' With it on, cold start is 232 ms {{ev:8}}.' : ''} The IPC protocol is unchanged {{ev:10}}.` },
      ...(cut.length ? [{ t: 'p', s: `You stopped ${cut.join(' and ')} before the result came back. The edits made until then are still in the project.` }] : []),
      { t: 'p', s: 'Not checked: a Mac with less than 16 GB of memory {{ev:11}}.' }
    ];
  };
  const evidence = () => [...(live.stopped.bench2 == null ? [8, ...(live.answer === QUESTION.options[0] ? [] : [9])] : []), 10, 12, 13, 11];

  // finished work in other chats
  const past = {
    wake: { now: 134, end: 134, state: 'done', segs: [{ from: 0, to: 58, s: 'work' }, { from: 58, to: 64, s: 'wait' }, { from: 64, to: 70, s: 'work' }, { from: 70, to: 118, s: 'wait' }, { from: 118, to: 134, s: 'work' }], ticks: [[0, '12:58'], [67, '12:59'], [134, '13:01']],
      its: [
        { id: 'pm', kind: 'agent', hue: 'azure', title: 'Check the pmset log', start: 66, end: 116, state: 'done', secs: 48, dec: 9, parent: 'root', task: 'Read the power log around 02:00 and say how many times the Mac woke.', result: 'One wake at 02:00:03, no duplicate. The double fire came from the service.', log: [{ at: 66, k: 'term', s: '`pmset -g log | rg "Wake from"`', d: '0.4s' }, { at: 90, k: 'say', s: 'One line between 01:55 and 02:05.' }] },
        { id: 'ct', kind: 'cmd', hue: 'machine', title: 'cargo test', cmd: 'cargo test -p helix-service', start: 57, end: 63, state: 'done', secs: 6, exit: 0, parent: 'root', out: ['running 14 tests', 'test wake::resume_fires_once ... ok', 'test result: ok. 14 passed; 0 failed'] } ] },
    // hours of sleep and waiting are drawn shorter than they were, the ticks carry the real time
    sleep: { now: 700, live: false, state: 'wait', segs: [{ from: 0, to: 110, s: 'work' }, { from: 110, to: 190, s: 'wait' }, { from: 190, to: 370, s: 'sleep' }, { from: 370, to: 500, s: 'work' }, { from: 500, to: null, s: 'wait' }], ticks: [[0, '21:47'], [370, '02:00'], [700, '09:15']], its: [] }
  };
  return { live, now, raw, T0, doneAt, agents, cmds, items, root, steps, reply, evidence, past, QUESTION };
})();
