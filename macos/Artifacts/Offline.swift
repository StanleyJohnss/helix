import CryptoKit
import Foundation

extension Artifact {
    func html(_ state: State) throws -> String {
        if case .html(let page) = content {
            return page.document(title: title, state: shareable(state))
        }
        // Native templates run only the fixed, hashed renderer. Their data
        // is base64-encoded JSON and assigned to text nodes or control values.
        let renderer = Self.offlineRenderer
        let hash = Data(SHA256.hash(data: Data(renderer.utf8))).base64EncodedString()
        let policy = "default-src 'none'; script-src 'sha256-\(hash)'; style-src 'unsafe-inline'; connect-src 'none'; base-uri 'none'; form-action 'none'"
        let data = manifestJSON.base64EncodedString()
        let selection = try JSONSerialization.data(withJSONObject: dictionary(shareable(state))).base64EncodedString()
        let inner = """
        <!doctype html><html lang="en"><head><meta charset="utf-8">
        <meta http-equiv="Content-Security-Policy" content="\(policy)">
        <meta name="viewport" content="width=device-width,initial-scale=1">
        <title>Helix preview</title>
        <style>
        :root{color-scheme:light dark;font:15px system-ui,sans-serif;--ink:#1663be;--rule:#c8d3df}
        @media(prefers-color-scheme:dark){:root{--ink:#84baff;--rule:#4f5d6a}}
        body{margin:0;background:Canvas;color:CanvasText}main{max-width:880px;margin:4vh auto;padding:24px;overflow-wrap:anywhere}
        h1{font-size:1.55em;margin:0}p{line-height:1.55}section,footer{display:flex;flex-wrap:wrap;gap:12px;margin:18px 0;align-items:center}
        button,input,select{max-width:100%;font:inherit;accent-color:var(--ink)}button,select,input:not([type="range"]){padding:6px 10px}
        label{display:flex;gap:7px;align-items:center;flex-wrap:wrap;max-width:100%}input[type=range]{width:200px}
        output{display:block;color:var(--ink);font-weight:600;margin:18px 0;font-variant-numeric:tabular-nums}
        svg{display:block;width:100%;min-height:168px;margin:auto}svg text{fill:currentColor;font-size:13px}
        svg [data-node]{cursor:pointer}button[aria-pressed=true]{color:var(--ink);font-weight:600}
        footer{border-top:1px solid var(--rule);padding-top:16px;font-size:.9em}small{opacity:.75}
        </style></head><body><main data-manifest="\(data)" data-selection="\(selection)"></main>
        <script>\(renderer)</script></body></html>
        """
        return """
        <!doctype html><html lang="en"><head><meta charset="utf-8">
        <meta http-equiv="Content-Security-Policy" content="\(policy); frame-src about:">
        <meta name="viewport" content="width=device-width,initial-scale=1">
        <title>\(artifactEscaped(title))</title>
        <style>html,body,iframe{margin:0;border:0;width:100%;height:100%;display:block}</style></head>
        <body><iframe sandbox="allow-scripts" referrerpolicy="no-referrer" title="Interactive Helix preview"
          srcdoc="\(artifactEscaped(inner))"></iframe></body></html>
        """
    }

    private static let offlineRenderer = #"""
    'use strict';
    const root = document.querySelector('main');
    const decode = raw => JSON.parse(new TextDecoder().decode(Uint8Array.from(atob(raw), c => c.charCodeAt(0))));
    const doc = decode(root.dataset.manifest), d = doc.data, s = decode(root.dataset.selection);
    function el(parent, name, text = '') {
      const item = document.createElement(name);
      item.textContent = text;
      parent.append(item);
      return item;
    }
    function vector(parent, name, props, text = '') {
      const item = document.createElementNS('http://www.w3.org/2000/svg', name);
      for (const [key, value] of Object.entries(props)) item.setAttribute(key, String(value));
      item.textContent = text;
      parent.append(item);
      return item;
    }
    function select(parent, title, choices, current, change) {
      const picker = el(el(parent, 'label', title), 'select');
      choices.forEach((choice, i) => { el(picker, 'option', choice).value = i; });
      picker.value = current;
      picker.onchange = () => change(Number(picker.value));
      return picker;
    }
    function range(parent, name, max, value, change) {
      const input = el(el(parent, 'label', name), 'input');
      Object.assign(input, {type:'range', min:0, max, step:1, value});
      input.oninput = () => change(Number(input.value));
      return input;
    }
    function button(parent, name, action) {
      const b = el(parent, 'button', name);
      b.type = 'button';
      b.onclick = action;
      return b;
    }
    const short = (text, n) => [...text].length > n ? [...text].slice(0, n - 1).join('') + '…' : text;
    const value = (n, unit) => unit ? n + ' ' + unit : String(n);
    const ink = 'var(--ink)', rule = 'var(--rule)';
    el(root, 'h1', doc.title);
    el(root, 'p', doc.description);
    const tools = el(root, 'section'), figure = el(root, 'div');
    const output = el(root, 'output'), detail = el(root, 'div'), footer = el(root, 'footer');
    function axes(labels, values, index, xAxis, yAxis, unit, choose) {
      figure.replaceChildren();
      const svg = vector(figure, 'svg', {viewBox:'0 0 760 320', role:'img', 'aria-label':doc.description});
      const lo = Math.min(...values), hi = Math.max(...values);
      const pad = hi === lo ? Math.max(1, Math.abs(hi) * 0.06) : (hi - lo) * 0.08;
      const offset = hi > lo && hi - lo < Math.max(Math.abs(hi), Math.abs(lo)) * 0.02 ? values[0] : 0;
      const min = lo - offset - pad, max = hi - offset + pad;
      const x = i => values.length === 1 ? 415 : 90 + i / (values.length - 1) * 650;
      const y = v => 254 - (v - offset - min) / (max - min) * 214;
      if (offset) yAxis = 'Δ from ' + offset + ' · ' + yAxis;
      vector(svg, 'text', {x:8, y:19}, short(yAxis + (unit ? ' (' + unit + ')' : ''), 70));
      for (let i = 0; i <= 4; ++i) {
        const v = min + (max - min) * i / 4;
        const py = 254 - i / 4 * 214;
        vector(svg, 'line', {x1:90, x2:740, y1:py, y2:py, stroke:rule});
        vector(svg, 'text', {x:80, y:py + 5, 'text-anchor':'end'}, Number(v.toPrecision(4)));
      }
      vector(svg, 'polyline', {points:values.map((v,i) => x(i)+','+y(v)).join(' '),
        stroke:ink, fill:'none', 'stroke-width':2.5, 'stroke-linejoin':'round'});
      vector(svg, 'circle', {cx:x(index), cy:y(values[index]), r:6, fill:ink});
      if (labels.length > 1) {
        vector(svg, 'text', {x:90, y:278}, short(labels[0], 27));
        vector(svg, 'text', {x:740, y:278, 'text-anchor':'end'}, short(labels.at(-1), 27));
      }
      vector(svg, 'text', {x:415, y:308, 'text-anchor':'middle'}, short(xAxis, 70));
      svg.onclick = e => {
        const p = new DOMPoint(e.clientX, e.clientY).matrixTransform(svg.getScreenCTM().inverse());
        choose(Math.max(0, Math.min(values.length - 1, Math.round((p.x - 90) / 650 * (values.length - 1)))));
      };
    }
    if (doc.type === 'chart') {
      const choose = i => { s.index = i; render(); };
      const series = select(tools, 'Series', d.series.map(x => x.name), s.series, i => {s.series = i; render()});
      const start = select(tools, 'From', d.labels, s.start, i => {s.start = i; s.end = Math.max(i, s.end); render()});
      const end = select(tools, 'To', d.labels, s.end, i => {s.end = i; s.start = Math.min(i, s.start); render()});
      const point = range(detail, 'Point', d.labels.length - 1, s.index, choose);
      function render() {
        s.index = Math.min(s.end, Math.max(s.start, s.index));
        start.value = s.start; end.value = s.end; series.value = s.series;
        point.min = s.start; point.max = s.end; point.value = s.index;
        const row = d.series[s.series];
        axes(d.labels.slice(s.start, s.end + 1), row.values.slice(s.start, s.end + 1),
             s.index - s.start, d.xAxis || 'Period', d.yAxis || 'Value', d.unit, i => choose(i + s.start));
        output.textContent = row.name + ' · ' + d.labels[s.index] + ' = ' + value(row.values[s.index], d.unit);
      }
      button(footer, 'Reset', () => {s.series = 0; s.start = 0; s.end = s.index = d.labels.length - 1; render()});
      render();
    } else if (doc.type === 'diagram') {
      const choose = i => {s.node = i; render()};
      const picker = select(tools, 'Node', d.nodes.map((n,i) => (i+1) + '. ' + n.label), s.node, choose);
      const nodes = d.nodes.map((n,i) => {
        const a = i * 2 * Math.PI / d.nodes.length - Math.PI / 2;
        return {id:n.id, x:380 + 308 * Math.cos(a), y:170 + 145 * Math.sin(a)};
      });
      function render() {
        picker.value = s.node;
        figure.replaceChildren(); detail.replaceChildren();
        const svg = vector(figure, 'svg', {viewBox:'0 0 760 340', role:'img', 'aria-label':doc.description});
        const node = d.nodes[s.node];
        const links = el(detail, 'section');
        for (const edge of d.edges) {
          const i = nodes.findIndex(n => n.id === edge.from), j = nodes.findIndex(n => n.id === edge.to);
          const a = nodes[i], b = nodes[j], active = i === s.node || j === s.node;
          const angle = Math.atan2(b.y-a.y, b.x-a.x);
          const x = b.x - 19 * Math.cos(angle), y = b.y - 19 * Math.sin(angle);
          const style = {stroke:active ? ink : rule, 'stroke-width':active ? 2 : 1};
          vector(svg, 'line', {...style, x1:a.x, y1:a.y, x2:x, y2:y});
          for (const t of [angle-0.5, angle+0.5]) {
            vector(svg, 'line', {...style, x1:x, y1:y, x2:x-9*Math.cos(t), y2:y-9*Math.sin(t)});
          }
          if (active) {
            const neighbor = i === s.node ? j : i;
            button(links, (i === s.node ? 'To ' : 'From ') + d.nodes[neighbor].label, () => choose(neighbor));
          }
        }
        nodes.forEach(({x,y},i) => {
          const g = vector(svg, 'g', {'data-node':i});
          vector(g, 'circle', {cx:x, cy:y, r:16, fill:'Canvas', stroke:i === s.node ? ink : rule, 'stroke-width':3});
          vector(g, 'text', {x:x, y:y+5, 'text-anchor':'middle'}, i + 1);
          vector(g, 'title', {}, d.nodes[i].label);
          g.onclick = () => choose(i);
        });
        output.textContent = node.label + ' · ' + node.detail;
      }
      button(footer, 'Reset', () => choose(0));
      render();
    } else if (doc.type === 'simulation') {
      let timer;
      const stop = () => {clearInterval(timer); timer = undefined; play.textContent = 'Play'};
      const choose = i => {s.index = i; render()};
      const ticks = Math.round((d.max-d.min)/d.step);
      const param = range(tools, d.parameter, ticks, s.tick, i => {s.tick = i; render()});
      const t = range(detail, d.xAxis || 'Step', d.steps, s.index, i => {stop(); choose(i)});
      const play = button(footer, 'Play', () => {
        if (timer !== undefined) {stop(); return}
        if (s.index === d.steps) choose(0);
        play.textContent = 'Pause';
        timer = setInterval(() => {choose(s.index + 1); if (s.index >= d.steps) stop()}, Math.max(40, 5000/d.steps));
      });
      function render() {
        param.value = s.tick; t.value = s.index;
        const p = d.min + d.step * s.tick, projectile = d.formula === 'projectile';
        const label = d.xAxis || (projectile ? 'Seconds' : 'Step');
        const unit = d.outputUnit ?? (projectile ? 'm' : '');
        const vals = Array.from({length:d.steps+1}, (_,i) => d.formula === 'compound' ? d.base * (1+p/100)**i :
          projectile ? Math.max(0, d.base+p*i-4.905*i*i) : d.base+p*i);
        const paramUnit = d.unit ?? (projectile ? 'm/s' : d.formula === 'compound' ? '%' : '');
        axes(vals.map((_,i) => String(i)), vals, s.index, label, d.yAxis || (projectile ? 'Height' : 'Value'),
             unit, i => {stop(); choose(i)});
        output.textContent = d.parameter + ' = ' + value(Number(p.toPrecision(8)),paramUnit) + ' · ' + label + ' ' + s.index + ' = ' + value(Number(vals[s.index].toPrecision(8)),unit);
      }
      button(footer, 'Reset', () => {stop(); s.tick = Math.round((d.initial-d.min)/d.step); choose(d.steps)});
      render();
    } else if (doc.type === 'mockup') {
      el(tools, 'small', 'Preview only. Use sample data. Nothing is sent.');
      const fields = d.fields.map(f => {
        const input = el(el(el(figure, 'section'), 'label', f.label), 'input');
        Object.assign(input, {value:f.value, maxLength:512, autocomplete:'off', spellcheck:false});
        return input;
      });
      const buttons = d.actions.map((a,i) => button(detail, a.label, () => {s.action = i; render()}));
      function render() {
        buttons.forEach((b,i) => b.setAttribute('aria-pressed', String(i === s.action)));
        output.textContent = d.actions[s.action]?.result ?? '';
      }
      button(footer, 'Reset', () => {fields.forEach((f,i) => f.value = d.fields[i].value); delete s.action; render()});
      render();
    }
    el(footer, 'small', 'Helix · Offline preview');
    """#
}
