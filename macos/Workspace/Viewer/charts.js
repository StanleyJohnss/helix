'use strict'
// Charts from Office files, redrawn as SVG from their cached values.

/// The numbers behind a chart, for quoting it.
V.chartText = chart => {
  const series = chart.series ?? []
  const rows = (chart.labels ?? []).map((label, i) => [label, ...series.map(item => item.values[i] ?? '')].join('\t'))
  return [`Chart: ${chart.title ?? chart.type ?? ''}`, ['', ...series.map(item => item.name)].join('\t'), ...rows].join('\n').slice(0, 20000)
}

V.chart = (chart, { paper } = {}) => {
  const { el } = V
  const W = 480, H = 288
  const ink = paper ? '#3c4043' : 'var(--output)', line = paper ? '#dadce0' : 'var(--line)'
  const hues = paper ? ['#1f6fd6', '#00846a', '#b97800', '#6552dc', '#bf3a82', '#527d12'] : ['var(--azure)', 'var(--mint)', 'var(--amber)', 'var(--iris)', 'var(--rose)', 'var(--moss)']
  const hue = i => hues[i % hues.length]
  const series = chart.series ?? [], labels = chart.labels ?? []
  const text = (x, y, words, attrs) => el('text', { x, y, fill: ink, 'font-size': 11, ...attrs }, String(words))
  const short = value => Math.abs(value) >= 1e4 ? Intl.NumberFormat(undefined, { notation: 'compact', maximumFractionDigits: 1 }).format(value)
    : value.toLocaleString(undefined, { maximumFractionDigits: 2 })
  const cut = (words, size) => { words = String(words ?? ''); return words.length > size ? words.slice(0, size - 1) + '…' : words }
  const top = chart.title ? 34 : 12, foot = series.length > 1 || chart.type === 'pie' ? 26 : 6
  const parts = []
  if (chart.title) parts.push(text(W / 2, 20, cut(chart.title, 60), { 'text-anchor': 'middle', 'font-size': 13, 'font-weight': 600 }))
  const names = chart.type === 'pie' ? labels : series.map(item => item.name)
  if (foot > 10) {
    let x = 14
    names.slice(0, 8).forEach((name, i) => {
      const words = cut(name || `Series ${i + 1}`, 16)
      if (x > W - 40) return
      parts.push(el('rect', { x, y: H - 17, width: 9, height: 9, rx: 2, fill: hue(i) }), text(x + 13, H - 9, words))
      x += 28 + words.length * 6.2
    })
  }

  const values = series.flatMap(item => item.values).filter(Number.isFinite)
  if (!values.length) parts.push(text(W / 2, H / 2, 'No values', { 'text-anchor': 'middle' }))
  else if (chart.type === 'pie') {
    const slices = series[0].values.map(value => Math.max(0, value ?? 0)), total = slices.reduce((sum, value) => sum + value, 0) || 1
    const [cx, cy, r] = [W / 2, (top + H - foot) / 2, (H - foot - top) / 2 - 6]
    let angle = -Math.PI / 2
    slices.forEach((value, i) => {
      const next = angle + value / total * Math.PI * 2
      if (value / total > 0.9999) parts.push(el('circle', { cx, cy, r, fill: hue(i) }))
      else if (value) {
        const point = a => `${cx + r * Math.cos(a)} ${cy + r * Math.sin(a)}`
        parts.push(el('path', { d: `M${cx} ${cy}L${point(angle)}A${r} ${r} 0 ${next - angle > Math.PI ? 1 : 0} 1 ${point(next)}Z`, fill: hue(i), stroke: paper ? '#fff' : 'var(--surface)', 'stroke-width': 1.5 },
          el('title', {}, `${labels[i] ?? ''}: ${short(value)} (${Math.round(value / total * 100)}%)`)))
        if (value / total > 0.06) {
          const middle = (angle + next) / 2
          parts.push(text(cx + r * 0.68 * Math.cos(middle), cy + r * 0.68 * Math.sin(middle) + 4, `${Math.round(value / total * 100)}%`, { 'text-anchor': 'middle', fill: paper ? '#fff' : 'var(--canvas)', 'font-weight': 600 }))
        }
      }
      angle = next
    })
  } else {
    const low = Math.min(0, ...values), high = Math.max(0, ...values)
    const raw = (high - low || 1) / 4, power = 10 ** Math.floor(Math.log10(raw))
    const step = [1, 2, 2.5, 5, 10].find(n => n * power >= raw) * power
    const from = Math.floor(low / step) * step, to = Math.ceil(high / step) * step || step
    const flat = chart.type === 'bar'
    const left = flat ? Math.min(130, 16 + Math.max(...labels.map(label => Math.min(18, String(label ?? '').length))) * 6.2) : 14 + Math.max(short(from).length, short(to).length) * 6.4
    const box = { x: left, y: top, w: W - left - 14, h: H - top - foot - 18 }
    const scale = value => flat ? box.x + (value - from) / (to - from) * box.w : box.y + box.h - (value - from) / (to - from) * box.h
    for (let value = from; value <= to + step / 2; value += step) {
      const at = scale(value), zero = Math.abs(value) < step / 1e6
      parts.push(flat ? el('line', { x1: at, x2: at, y1: box.y, y2: box.y + box.h, stroke: zero ? ink : line, 'stroke-width': zero ? 0.8 : 1 })
        : el('line', { x1: box.x, x2: box.x + box.w, y1: at, y2: at, stroke: zero ? ink : line, 'stroke-width': zero ? 0.8 : 1 }))
      parts.push(flat ? text(at, box.y + box.h + 14, short(zero ? 0 : value), { 'text-anchor': 'middle' }) : text(box.x - 6, at + 4, short(zero ? 0 : value), { 'text-anchor': 'end' }))
    }
    const count = Math.max(labels.length, ...series.map(item => item.values.length))
    const band = (flat ? box.h : box.w) / count
    const every = flat ? Math.ceil(13 / band) : Math.ceil(Math.max(...labels.map(label => Math.min(12, String(label ?? '').length)), 1) * 6.6 / band)
    for (let i = 0; i < count; i += Math.max(1, every)) {
      const middle = (flat ? box.y : box.x) + band * (i + 0.5)
      parts.push(flat ? text(box.x - 6, middle + 4, cut(labels[i], 18), { 'text-anchor': 'end' }) : text(middle, box.y + box.h + 14, cut(labels[i], 12), { 'text-anchor': 'middle' }))
    }
    series.forEach((item, s) => {
      const tip = (i, value) => el('title', {}, `${item.name ? item.name + ', ' : ''}${labels[i] ?? i + 1}: ${short(value)}`)
      if (chart.type === 'bar' || chart.type === 'column') {
        const size = band * 0.72 / series.length
        item.values.forEach((value, i) => {
          if (!Number.isFinite(value)) return
          const start = (flat ? box.y : box.x) + band * i + band * 0.14 + size * s, [a, b] = [scale(0), scale(value)]
          const long = Math.max(Math.abs(b - a), 0.5), thick = Math.max(size - 1, 1)
          parts.push(el('rect', flat ? { x: Math.min(a, b), y: start, width: long, height: thick, rx: Math.min(2, thick / 3), fill: hue(s) }
            : { x: start, y: Math.min(a, b), width: thick, height: long, rx: Math.min(2, thick / 3), fill: hue(s) }, tip(i, value)))
        })
      } else {
        const points = item.values.map((value, i) => Number.isFinite(value) ? [box.x + band * (i + 0.5), scale(value), i, value] : null)
        let path = '', open = false
        for (const point of points) {
          if (point) path += `${open ? 'L' : 'M'}${point[0]} ${point[1]}`
          open = !!point
        }
        const solid = points.filter(Boolean)
        if (chart.type === 'area' && solid.length) parts.push(el('path', { d: `M${solid[0][0]} ${scale(0)}${solid.map(p => `L${p[0]} ${p[1]}`).join('')}L${solid.at(-1)[0]} ${scale(0)}Z`, fill: hue(s), opacity: 0.18 }))
        if (chart.type !== 'scatter') parts.push(el('path', { d: path, fill: 'none', stroke: hue(s), 'stroke-width': 2, 'stroke-linejoin': 'round', 'stroke-linecap': 'round' }))
        if (chart.type === 'scatter' || count <= 40) for (const [x, y, i, value] of solid) parts.push(el('circle', { cx: x, cy: y, r: 2.8, fill: hue(s) }, tip(i, value)))
      }
    })
  }
  return el('svg', { class: 'chart', viewBox: `0 0 ${W} ${H}`, role: 'img', 'aria-label': chart.title ? `Chart: ${chart.title}` : 'Chart' }, parts)
}
