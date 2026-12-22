// Helix design system: icons, the strand glyph and the braid. Shared by the app and system.html.
window.HX = (() => {
  const reduce = matchMedia('(prefers-reduced-motion: reduce)').matches;

  // ---------- icons: one 16 px grid, live area 2.5 to 13.5, stroke 1.4, corner radius 2 ----------
  const ICONS = {
    // window
    sidebar: '<rect x="2" y="3" width="12" height="10" rx="2.5"/><path class="bar" d="M6.25 3v10"/>',
    panel: '<rect x="2" y="3" width="12" height="10" rx="2.5"/><path class="bar" d="M9.75 3v10"/>',
    compose: '<path d="M8.25 3H5a2 2 0 0 0-2 2v6a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2V7.75"/><path d="M7 9l.35-1.75 4.7-4.7a1 1 0 0 1 1.4 1.4l-4.7 4.7Z"/>',
    search: '<circle cx="7" cy="7" r="4.25"/><path d="m10.25 10.25 3 3"/>',
    contrast: '<circle cx="8" cy="8" r="5.25"/><path class="f" d="M8 2.75a5.25 5.25 0 0 1 0 10.5Z"/>',
    plus: '<path d="M8 3.25v9.5M3.25 8h9.5"/>',
    x: '<path d="m4.25 4.25 7.5 7.5M11.75 4.25l-7.5 7.5"/>',
    chevr: '<path d="M6.25 4 10 8l-3.75 4"/>', chevl: '<path d="M9.75 4 6 8l3.75 4"/>', chevd: '<path d="M4 6.25 8 10l4-3.75"/>', chevu: '<path d="M4 9.75 8 6l4 3.75"/>',
    updown: '<path d="m5 6.25 3-3 3 3M5 9.75l3 3 3-3"/>',
    check: '<path d="m3.5 8.5 3 3 6-7"/>',
    copy: '<rect x="5.5" y="5.5" width="7.5" height="7.5" rx="2"/><path d="M10.5 3H5a2 2 0 0 0-2 2v5.5"/>',
    send: '<path d="M8 12.75v-9.5M4 7.25l4-4 4 4"/>',
    stop: '<rect class="f" x="4.25" y="4.25" width="7.5" height="7.5" rx="2"/>',
    reset: '<path d="M3.25 8a4.75 4.75 0 1 0 1.5-3.45"/><path d="M3.25 2.75v3h3"/>',
    // places
    folder: '<path d="M2.5 5a2 2 0 0 1 2-2h1.6a1.5 1.5 0 0 1 1.1.48l.7.77h3.6a2 2 0 0 1 2 2V11a2 2 0 0 1-2 2h-7a2 2 0 0 1-2-2Z"/>',
    chat: '<path d="M3 5a2 2 0 0 1 2-2h6a2 2 0 0 1 2 2v4a2 2 0 0 1-2 2H7.25L4.5 13.25V11A2 2 0 0 1 3 9Z"/>',
    clock: '<circle cx="8" cy="8" r="5.25"/><path d="M8 5v3l2 1.25"/>',
    globe: '<circle cx="8" cy="8" r="5.25"/><path d="M2.75 8h10.5M8 2.75c3 3.1 3 7.4 0 10.5-3-3.1-3-7.4 0-10.5Z"/>',
    inbox: '<path d="M3 9.25h2.6l.9 1.5h3l.9-1.5H13"/><path d="M3 9.25 4.4 4.4A2 2 0 0 1 6.3 3h3.4a2 2 0 0 1 1.9 1.4L13 9.25V11a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z"/>',
    // actions Astra takes
    file: '<path d="M4 5a2 2 0 0 1 2-2h2.75L12 6.25V11a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2Z"/><path d="M8.5 3v2.25a1.25 1.25 0 0 0 1.25 1.25H12"/>',
    term: '<path d="m3.25 4.75 3.25 3.25-3.25 3.25M8.75 11.25h4"/>',
    edit: '<path d="m3.25 12.75.55-2.45 6.6-6.6a1.35 1.35 0 0 1 1.9 1.9l-6.6 6.6Z"/><path d="m9.25 4.85 1.9 1.9"/>',
    // what only Helix has
    split: '<path d="M8 13V9.5C8 6.8 4 7 4 3.5M8 9.5C8 6.8 12 7 12 3.5"/><path d="M2.5 4.75 4 3.25l1.5 1.5M10.5 4.75l1.5-1.5 1.5 1.5"/>',
    merge: '<path d="M4 3v1.5c0 3 4 2.7 4 5.5v3M12 3v1.5c0 3-4 2.7-4 5.5"/><path d="M6.25 11.25 8 13l1.75-1.75"/>',
    strand: '<path d="M4.5 2.75c0 3.5 7 3.5 7 5.25s-7 1.75-7 5.25"/><path d="M11.5 2.75c0 3.5-7 3.5-7 5.25s7 1.75 7 5.25" opacity=".5"/>',
    goal: '<path d="M4 13.25V3.25c2.7-1.3 5 1.3 8 0v6c-3 1.3-5.3-1.3-8 0"/>',
    memory: '<path d="M8 2.75 13.25 5.5 8 8.25 2.75 5.5Z"/><path d="M2.75 8.25 8 11l5.25-2.75"/><path d="M4.75 11.75 8 13.5l3.25-1.75" opacity=".55"/>',
    fold: '<path d="M3 8h10"/><path d="M5.75 2.75 8 5l2.25-2.25M5.75 13.25 8 11l2.25 2.25"/>',
    evidence: '<path d="M3 5.5V5a2 2 0 0 1 2-2h.5M10.5 3h.5a2 2 0 0 1 2 2v.5M13 10.5v.5a2 2 0 0 1-2 2h-.5M5.5 13H5a2 2 0 0 1-2-2v-.5"/><path d="m5.75 8.25 1.6 1.6 3-3.6"/>',
    wait: '<path d="M2.5 8h6.25"/><circle cx="11.25" cy="8" r="2.25"/>',
    resume: '<path d="M2.5 11.75h11M8 9.25v-6M5.5 5.5 8 3l2.5 2.5"/>',
    moon: '<path d="M12.75 9.5A5.1 5.1 0 0 1 6.5 3.25a5.1 5.1 0 1 0 6.25 6.25Z"/>',
    ask: '<circle cx="8" cy="8" r="5.25"/><path d="M6.5 6.6a1.55 1.55 0 1 1 2.3 1.35c-.5.3-.8.6-.8 1.15"/><path d="M8 10.9v.01"/>',
    archive: '<rect x="2.5" y="3" width="11" height="3" rx="1"/><path d="M3.5 6v5a2 2 0 0 0 2 2h5a2 2 0 0 0 2-2V6M6.5 8.75h3"/>',
    power: '<path d="M8 2.75v4.5M4.9 4.6a4.75 4.75 0 1 0 6.2 0"/>',
    bolt: '<path class="f" d="M9.1 1.75 3.9 9h3.6l-.6 5.25L12.1 7H8.5Z"/>'
  };
  const icon = (n, c = '') => `<svg class="i ${c}" viewBox="0 0 16 16" aria-hidden="true">${ICONS[n] || ICONS.file}</svg>`;
  const inf = '<svg class="i" viewBox="0 0 20 12" aria-hidden="true"><path d="M10 6C8.4 3.9 7.1 2.75 5.6 2.75a3.25 3.25 0 0 0 0 6.5C7.1 9.25 8.4 8.1 10 6Zm0 0c1.6 2.1 2.9 3.25 4.4 3.25a3.25 3.25 0 0 0 0-6.5C12.9 2.75 11.6 3.9 10 6Z"/></svg>';
  // ---------- the mark: two strands trade sides, and the crossing is the bar of an H ----------
  // The back strand is masked around the front one, so the gap is a real gap on any ground.
  let marks = 0;
  const CUT = {
    big: { box: 64, w: 9.5, gap: 2.6, front: 'M19 12V23.5C19 34 45 30 45 40.5V52', back: 'M45 12V35M19 52V29', over: 'M19 23.5C19 34 45 30 45 40.5' },
    // 20 px and below: stems on whole pixels, wider gap
    small: { box: 18, w: 3, gap: 1, front: 'M4.5 3.5V6.5C4.5 10 13.5 8 13.5 11.5V14.5', back: 'M13.5 3.5V10M4.5 14.5V8', over: 'M4.5 6.5C4.5 10 13.5 8 13.5 11.5' }
  };
  function logo({ cut = 'big', front = 'var(--mint)', back = 'var(--ink)', size = 40, cls = 'logo' } = {}) {
    const c = CUT[cut], id = 'mk' + ++marks, b = c.box;
    return `<svg class="${cls}" width="${size}" height="${size}" viewBox="0 0 ${b} ${b}" fill="none" stroke-linecap="round" aria-hidden="true"><mask id="${id}" maskUnits="userSpaceOnUse" x="0" y="0" width="${b}" height="${b}"><path fill="#fff" d="M0 0h${b}v${b}H0z"/><path d="${c.over}" stroke="#000" stroke-width="${c.w + 2 * c.gap}"/></mask><g mask="url(#${id})"><path d="${c.back}" stroke="${back}" stroke-width="${c.w}"/></g><path d="${c.front}" stroke="${front}" stroke-width="${c.w}"/></svg>`;
  }
  // Dock icon on Apple's 1024 grid: an 824 tile, light from above, the back strand falls into shade at the crossing
  function appIcon(size = 128) {
    const c = CUT.big, id = 'ai' + ++marks;
    return `<svg xmlns="http://www.w3.org/2000/svg" width="${size}" height="${size}" viewBox="0 0 1024 1024" fill="none" stroke-linecap="round" role="img" aria-label="Helix"><defs><linearGradient id="${id}t" x1="0" y1="0" x2="0" y2="1"><stop stop-color="#2b2e35"/><stop offset="1" stop-color="#131417"/></linearGradient><linearGradient id="${id}f" gradientUnits="userSpaceOnUse" x1="0" y1="8" x2="0" y2="56"><stop stop-color="#7cf0d4"/><stop offset="1" stop-color="#35c9a6"/></linearGradient><linearGradient id="${id}b" gradientUnits="userSpaceOnUse" x1="0" y1="8" x2="0" y2="56"><stop stop-color="#fff"/><stop offset=".4" stop-color="#b9bdc7"/><stop offset=".6" stop-color="#b9bdc7"/><stop offset="1" stop-color="#eceef2"/></linearGradient><mask id="${id}m" maskUnits="userSpaceOnUse" x="0" y="0" width="64" height="64"><path fill="#fff" d="M0 0h64v64H0z"/><path d="${c.over}" stroke="#000" stroke-width="${c.w + 2 * c.gap}"/></mask></defs><rect x="100" y="100" width="824" height="824" rx="186" fill="url(#${id}t)"/><rect x="103" y="103" width="818" height="818" rx="183" stroke="#fff" stroke-opacity=".1" stroke-width="6"/><g transform="translate(160 160) scale(11)"><g mask="url(#${id}m)"><path d="${c.back}" stroke="url(#${id}b)" stroke-width="${c.w}"/></g><path d="${c.front}" stroke="url(#${id}f)" stroke-width="${c.w}"/></g></svg>`;
  }
  const mark = logo({ size: 56, cls: 'glyph' });
  function hydrate(root = document) { root.querySelectorAll('i[data-i]').forEach(e => { e.outerHTML = e.dataset.i === 'inf' ? inf : icon(e.dataset.i, e.className); }); }

  // ---------- strand glyph ----------
  const wave = (x0, x1, mid, a, len, ph) => { let d = ''; for (let x = x0; x <= x1; x += .75) d += (d ? 'L' : 'M') + x.toFixed(2) + ' ' + (mid + a * Math.sin(x / len * Math.PI * 2 + ph)).toFixed(2); return d; };
  const WA = wave(-13, 31, 6, 4, 12, 0), WB = wave(-13, 31, 6, 4, 12, Math.PI);
  const STATE = { run: 'Working', wait: 'Waiting', done: 'Done', fail: 'Failed', stop: 'Stopped', queue: 'Queued', ask: 'Needs an answer', sleep: 'Mac asleep' };
  function glyph(state, hue = 'mint', o = {}) {
    const m = hue === 'machine';
    return `<span class="hx${m ? ' m' : ''}${o.lg ? ' big' : ''}" data-s="${state}" style="--h:var(--${hue})"${o.label ? ` role="img" aria-label="${STATE[state]}"` : ' aria-hidden="true"'}><span class="tw"><svg viewBox="0 0 18 12"><g class="amp"><g class="flow"><path class="sb" d="${WB}"/><path d="${WA}"/></g></g></svg></span><svg class="mk" viewBox="0 0 18 12"><path class="tick" d="M2.5 6h13"/><g class="ring">${m ? '<path d="M1.5 6h9"/>' : ''}<circle cx="14" cy="6" r="2.4"/></g><path class="chk" pathLength="1" d="m4.75 6.4 2.9 2.9 5.6-6.4"/><path class="brk" d="M2 7.5h4.2l1.6-3.6M10 8.4l1.7-3.6H16"/><g class="sqr"><path d="M2 6h6.5"/><rect x="11" y="3.75" width="4.5" height="4.5" rx="1.2" fill="currentColor"/></g><path class="dts" d="M4 6v.01M9 6v.01M14 6v.01" stroke-width="2.2"/><g class="qst"><circle cx="9" cy="6" r="5.6" fill="currentColor" stroke="none"/><path d="M7.6 4.7a1.4 1.4 0 1 1 2.1 1.2c-.5.3-.7.5-.7 1M9 8.6v.01" stroke="var(--pane)" stroke-width="1.3"/></g><path class="mon" d="M12.9 7.4A4.6 4.6 0 0 1 7.3 1.8a4.6 4.6 0 1 0 5.6 5.6Z"/></svg></span>`;
  }

  // ---------- braid: root strand on top, each piece of work on its own lane ----------
  // model: { now, live, rootHue, segs:[{from,to,s}], items:[{id,kind,hue,start,end,state,parent}], ticks:[[t,label]] }
  const smooth = u => { u = Math.max(0, Math.min(1, u)); return u * u * (3 - 2 * u); };
  function layout(items) {
    const lanes = [];
    return [...items].sort((a, b) => a.start - b.start).map(it => {
      let l = lanes.findIndex(e => e <= it.start); if (l < 0) l = lanes.length;
      lanes[l] = it.end == null ? Infinity : it.end; return { ...it, lane: l };
    });
  }
  class Braid {
    constructor(host, get, onPick) {
      this.host = host; this.get = get; this.phase = 0; this.last = 0;
      host.addEventListener('click', e => { const g = e.target.closest('[data-ln]'); if (g && g.dataset.ln !== 'root') onPick?.(g.dataset.ln); });
      host.addEventListener('pointerover', e => { const g = e.target.closest('[data-ln]'); this.focus(g ? g.dataset.ln : null, true); });
      host.addEventListener('pointerleave', () => this.focus(null, true));
    }
    focus(id, own) { this.fid = id; const s = this.host.querySelector('.braid'); if (!s) return; s.classList.toggle('focus', !!id); s.querySelectorAll('.ln').forEach(g => g.classList.toggle('on', g.dataset.ln === id)); if (own) this.onFocus?.(id); }
    height(n, ticks) { return 24 + n * 17 + (ticks ? 20 : 4); }
    draw(ts = 0) {
      const m = this.get(); if (!m) { this.host.innerHTML = ''; this.sig = null; return false; }
      const W = this.host.clientWidth; if (!W) return !!m.live;
      const its = layout(m.items), n = its.reduce((a, i) => Math.max(a, i.lane + 1), 0), H = this.height(n, m.ticks);
      if (this.last && !reduce) this.phase += Math.min(.06, (ts - this.last) / 1000) * 4.2; this.last = ts;
      const sig = W + '|' + its.map(i => i.id + i.state).join() + m.rootState;
      const L = 3, R = 12, rootY = 12, X = t => L + t / m.now * (W - L - R), laneY = l => rootY + 20 + l * 17;
      if (this.sig !== sig) {
        this.sig = sig;
        const g = (id, hue, state, kind) => `<g class="ln${this.fid === id ? ' on' : ''}" data-ln="${id}" style="--h:var(--${hue})">${id === 'root' ? '' : '<path class="halo"/>'}${kind === 'cmd' ? '' : '<path class="s2"/>'}<path class="s1"/><path class="hit"/>${state === 'run' && kind !== 'cmd' ? '<circle class="png" r="3"/>' : ''}${kind === 'cmd' || state === 'stop' ? '<rect class="hd" width="5" height="5" rx="1.2"/>' : `<circle class="hd${state === 'wait' ? ' open' : ''}" r="${state === 'wait' ? 3 : 2.6}"/>`}</g>`;
        this.host.innerHTML = `<svg class="braid${this.fid ? ' focus' : ''}" viewBox="0 0 ${W} ${H}" height="${H}" role="img" aria-label="${m.label || 'Map of this run'}"><g class="axs"></g>${[...its].reverse().map(i => g(i.id, i.hue, i.state, i.kind)).join('')}${g('root', m.rootHue || 'mint', m.rootState)}<g class="naps"></g></svg>`;
      }
      const svg = this.host.firstElementChild, q = id => svg.querySelector(`[data-ln="${CSS.escape(id)}"]`);
      svg.querySelector('.axs').innerHTML = (m.ticks || []).map(([t, s], i, a) => { const x = X(t), end = i === a.length - 1; return `<line class="ax" x1="${x}" x2="${x}" y1="2" y2="${H - 18}"/><text x="${end ? W - 1 : Math.max(0, x)}" y="${H - 4}" text-anchor="${end ? 'end' : i ? 'middle' : 'start'}">${s}</text>`; }).join('');
      const center = it => x => { const o = it.parent && it.parent !== 'root' ? its.find(p => p.id === it.parent) : null, y0 = o ? laneY(o.lane) : rootY, y1 = laneY(it.lane), w = 9 + Math.abs(y1 - y0) * .16, xs = X(it.start), xe = it.end == null ? Infinity : X(it.end); let u = smooth((x - xs) / w); if (it.kind !== 'cmd' && it.state === 'done') u = Math.min(u, smooth((xe - x) / w)); return y0 + (y1 - y0) * u; };
      const run = (el, x0, x1, cy, amp, len, live) => {
        let a = '', b = '', c = ''; const ph = live ? -this.phase : 0, N = Math.max(2, Math.ceil((x1 - x0) / 1.25));
        for (let i = 0; i <= N; i++) { const x = x0 + (x1 - x0) * i / N, y = cy(x), k = amp(x), s = k * Math.sin((x - x1) / len * Math.PI * 2 + ph), z = i ? 'L' : 'M', px = x.toFixed(1); a += `${z}${px} ${(y + s).toFixed(1)}`; b += `${z}${px} ${(y - s).toFixed(1)}`; c += `${z}${px} ${y.toFixed(1)}`; }
        const set = (k, d) => { const p = el.querySelector(k); if (p) p.setAttribute('d', d); };
        set('.s1', a); set('.s2', b); set('.halo', c); set('.hit', c);
        const hd = el.querySelector('.hd'), pg = el.querySelector('.png'), ey = cy(x1);
        if (hd.tagName === 'rect') { hd.setAttribute('x', x1 - 2.5); hd.setAttribute('y', ey - 2.5); } else { hd.setAttribute('cx', x1); hd.setAttribute('cy', ey); }
        if (pg) { pg.setAttribute('cx', x1); pg.setAttribute('cy', ey); }
      };
      const xe = X(m.end ?? m.now);
      const edge = (x, s) => { const a = X(s.from), b = X(Math.min(s.to ?? m.now, m.now)), w = Math.min(9, (b - a) / 3 || 1), last = s.to == null || s.to >= (m.end ?? m.now); return Math.min(smooth((x - a) / w), last ? 1 : smooth((b - x) / w)); };
      run(q('root'), L, xe, () => rootY, x => { const s = m.segs.find(s => s.s === 'work' && x >= X(s.from) - .5 && x <= X(s.to ?? m.now) + .5); return s ? 4.6 * edge(x, s) : 0; }, 19, m.rootState === 'run');
      svg.querySelector('.naps').innerHTML = m.segs.filter(s => s.s === 'sleep').map(s => `<path class="nap" d="M${X(s.from)} ${rootY}H${X(s.to)}"/>`).join('');
      for (const it of its) { const x0 = X(it.start), x1 = Math.max(x0 + 2, X(it.end ?? m.now)), cy = center(it), w = 16; run(q(it.id), x0, x1, cy, it.kind === 'cmd' ? () => 0 : x => 3.1 * Math.min(smooth((x - x0 - 5) / w), it.end == null ? 1 : smooth((x1 - 5 - x) / w)), 14, it.state === 'run'); }
      return !!m.live;
    }
  }
  return { icon, inf, mark, logo, appIcon, glyph, hydrate, Braid, ICONS, STATE, reduce };
})();
