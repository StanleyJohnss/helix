'use strict'
// PowerPoint. Slides keep their own colors in every theme.

V.views.slides = {
  reveal: V.reveal,

  open(model) {
    const { el } = V
    this.model = model
    this.picked = null
    V.stage.append(this.deck = el('div', { class: 'deck' }, model.slides.map(slide =>
      el('section', { class: 'slide' + (slide.hidden ? ' off' : ''), 'data-slide': slide.n, 'aria-label': `Slide ${slide.n}` },
        el('div', { class: 'number', 'data-skip': true }, String(slide.n), slide.hidden && el('span', {}, 'Hidden')),
        el('div', {
          class: 'canvas', style: {
            aspectRatio: `${model.w} / ${model.h}`, backgroundColor: slide.fill ?? '#ffffff',
            backgroundImage: slide.src ? `url("${V.media(slide.src)}")` : undefined
          }
        }, slide.shapes.map(shape => this.shape(shape, slide))),
        slide.notes && el('details', { class: 'speaker' }, el('summary', { 'data-skip': true }, 'Notes'), el('p', {}, slide.notes))))))
    if (!model.slides.length) this.deck.append(el('p', { class: 'empty' }, 'This presentation has no slides.'))
    this.resize()
    this.deck.addEventListener('dblclick', event => this.start(event))
    this.deck.addEventListener('keydown', event => {
      if (event.key !== 'Enter' || event.metaKey || event.isComposing || !event.target.matches('.words')) return
      event.preventDefault()
      this.start(event)
    })
    this.deck.addEventListener('click', event => this.pick(event))
  },

  shape(shape, slide) {
    const { el } = V, { w, h } = this.model
    const percent = (value, whole) => `${value / whole * 100}%`
    const flat = shape.type === 'text' && /^(line|straightConnector1|bentConnector\d|curvedConnector\d)$/.test(shape.geom ?? '')
    const outline = V.geometry[shape.geom]
    const drawn = outline || flat || shape.geom === 'ellipse'
    const node = el('div', {
      class: `shape ${shape.type}` + (shape.inherited ? ' inherited' : ''), 'data-shape': shape.id, title: undefined,
      style: {
        left: percent(shape.x, w), top: percent(shape.y, h), width: percent(shape.w, w), height: percent(shape.h, h),
        transform: shape.rot ? `rotate(${shape.rot}deg)` : undefined,
        backgroundColor: drawn ? undefined : shape.fill,
        border: !drawn && shape.line ? `calc(${Math.max(shape.line.w, 0.25)} * var(--pt)) solid ${shape.line.color}` : undefined,
        borderRadius: shape.geom === 'roundRect' ? `calc(${Math.min(shape.w, shape.h) * 0.1667} * var(--pt))` : undefined,
        justifyContent: { ctr: 'center', b: 'flex-end' }[shape.valign]
      }
    })
    if (drawn) node.append(this.outline(shape, outline, flat))
    if (shape.type === 'image' && shape.src) node.append(this.picture(shape))
    else if (shape.type === 'chart' && shape.chart) node.append(V.chart(shape.chart, { paper: true }))
    else if (shape.type === 'table') {
      const total = shape.widths?.reduce((sum, width) => sum + width, 0)
      node.append(el('table', {},
        total && el('colgroup', {}, shape.widths.map(width => el('col', { style: { width: `${width / total * 100}%` } }))),
        el('tbody', {}, (shape.rows ?? []).map(row => el('tr', {}, row.map(cell =>
        el('td', { colspan: cell.colspan, rowspan: cell.rowspan, style: { backgroundColor: cell.fill } },
          (cell.blocks ?? cell.paragraphs ?? []).map(part => this.paragraph(part)))))))))
    } else if (shape.type === 'other' && !shape.fill && !shape.line) node.append(el('span', { class: 'unknown', 'data-skip': true }, shape.name || 'Object'))
    if (shape.paragraphs?.length) node.append(el('div', { class: 'words', tabindex: V.options.editable && !shape.inherited ? '0' : undefined }, shape.paragraphs.map(part => this.paragraph(part))))
    return node
  },

  /// Crop sides are fractions of the source picture: scale it up and clip.
  picture(shape) {
    const { el } = V, { l = 0, t = 0, r = 0, b = 0 } = shape.crop ?? {}
    const image = el('img', { src: V.media(shape.src), alt: shape.name ?? '', draggable: 'false' })
    const w = 1 - l - r, h = 1 - t - b
    if (!shape.crop || w <= 0 || h <= 0) return image
    Object.assign(image.style, { position: 'absolute', maxWidth: 'none', width: `${100 / w}%`, height: `${100 / h}%`, left: `${-l / w * 100}%`, top: `${-t / h * 100}%` })
    return el('div', { class: 'crop' }, image)
  },

  outline(shape, points, flat) {
    const { el } = V
    const paint = {
      fill: flat ? 'none' : shape.fill ?? 'none', stroke: shape.line?.color ?? 'none',
      'stroke-width': shape.line ? Math.max(shape.line.w, 0.5) : 0
    }
    const [w, h] = [Math.max(shape.w, 0.01), Math.max(shape.h, 0.01)]
    return el('svg', { class: 'outline', viewBox: `0 0 ${w} ${h}`, 'aria-hidden': 'true' },
      flat ? el('line', { x1: 0, y1: 0, x2: w, y2: h, ...paint })
        : points ? el('polygon', { points: points.map(([x, y]) => `${x * w},${y * h}`).join(' '), ...paint })
          : el('ellipse', { cx: w / 2, cy: h / 2, rx: w / 2, ry: h / 2, ...paint }))
  },

  paragraph(part) {
    const { el } = V
    return el('p', {
      style: { textAlign: part.align, paddingLeft: part.level || part.marker ? `${(part.level ?? 0) * 1.3 + (part.marker ? 1.1 : 0)}em` : undefined,
        fontSize: part.runs?.[0]?.size ? `calc(${part.runs[0].size} * var(--pt))` : undefined }
    }, part.marker && el('span', { class: 'marker', 'aria-hidden': 'true', 'data-skip': true }, part.marker),
    part.runs?.length ? V.runs(part.runs, { paper: false }) : el('br'))
  },

  resize() {
    if (!this.deck) return
    const width = V.scale ? this.model.w * V.PT * V.scale : Math.min(1100, V.stage.clientWidth - (V.stage.clientWidth < 520 ? 24 : 64))
    this.deck.style.width = `${width}px`
    this.deck.style.setProperty('--pt', `${width / this.model.w}px`)
  },

  start(event) {
    const shape = event.target.closest('.shape'), slide = event.target.closest('.slide')
    const words = shape?.querySelector('.words')
    if (!words || shape.classList.contains('inherited')) return
    const text = [...words.querySelectorAll('p')].map(line =>
      [...line.childNodes].filter(node => !node.dataset || !('skip' in node.dataset)).map(node => node.textContent).join('')).join('\n')
    const size = words.querySelector('p')?.style.fontSize
    words.style.fontSize = size
    V.edit(words, { at: `slide=${slide.dataset.slide}&shape=${shape.dataset.shape}`, text, multiline: true })
  },

  /// A click takes the whole object, the way text selection takes words.
  pick(event) {
    if (V.editor || !getSelection().isCollapsed) return
    this.picked?.classList.remove('picked')
    this.picked = null
    const shape = event.target.closest('.shape:not(.inherited)')
    if (!shape) return V.select(null)
    shape.classList.add('picked')
    this.picked = shape
    this.cleared()
  },

  cleared() {
    const shape = this.picked
    if (!shape?.isConnected || V.editor) return V.select(null)
    const slide = shape.closest('.slide')
    V.select({
      at: `slide=${slide.dataset.slide}&shape=${shape.dataset.shape}`,
      text: (shape.innerText || shape.querySelector('img')?.alt || 'Object').trim().slice(0, 20000), rect: V.rect(shape.getBoundingClientRect())
    })
  },

  blocks() { return this.deck.querySelectorAll('.words p, .shape td, .speaker p') },

  locate(place) {
    if (!place.slide) return []
    const slide = this.deck.querySelector(`[data-slide="${place.slide[0]}"]`)
    if (!slide) return []
    const shape = place.shape && slide.querySelector(`.shape:not(.inherited)[data-shape="${CSS.escape(place.shape)}"]`)
    return [shape || slide.querySelector('.canvas')]
  },

  edge(nodes) { return nodes[0]?.closest('.canvas')?.getBoundingClientRect().right - 32 },

  place(range) {
    const element = node => node.nodeType === 1 ? node : node.parentElement
    const [a, b] = [element(range.startContainer), element(range.endContainer)]
    const slide = a.closest('.slide')
    if (!slide) return null
    const shape = a.closest('.shape')
    return `slide=${slide.dataset.slide}` + (shape && shape === b.closest('.shape') ? `&shape=${shape.dataset.shape}` : '')
  },

  position() {
    const middle = V.stage.getBoundingClientRect().top + V.stage.clientHeight * 0.4
    let current = null
    for (const slide of this.deck.querySelectorAll('.slide')) {
      if (current && slide.getBoundingClientRect().top > middle) break
      current = slide
    }
    if (!current) return { at: '', label: 'No slides' }
    return { at: `slide=${current.dataset.slide}`, label: `Slide ${current.dataset.slide} of ${this.model.slides.length}` }
  }
}

/// Common preset outlines as fractions of the box. Others draw as a rectangle.
V.geometry = {
  triangle: [[0.5, 0], [1, 1], [0, 1]],
  rtTriangle: [[0, 0], [1, 1], [0, 1]],
  diamond: [[0.5, 0], [1, 0.5], [0.5, 1], [0, 0.5]],
  parallelogram: [[0.25, 0], [1, 0], [0.75, 1], [0, 1]],
  trapezoid: [[0.25, 0], [0.75, 0], [1, 1], [0, 1]],
  hexagon: [[0.25, 0], [0.75, 0], [1, 0.5], [0.75, 1], [0.25, 1], [0, 0.5]],
  pentagon: [[0.5, 0], [1, 0.38], [0.81, 1], [0.19, 1], [0, 0.38]],
  homePlate: [[0, 0], [0.75, 0], [1, 0.5], [0.75, 1], [0, 1]],
  chevron: [[0, 0], [0.75, 0], [1, 0.5], [0.75, 1], [0, 1], [0.25, 0.5]],
  rightArrow: [[0, 0.25], [0.6, 0.25], [0.6, 0], [1, 0.5], [0.6, 1], [0.6, 0.75], [0, 0.75]],
  leftArrow: [[1, 0.25], [0.4, 0.25], [0.4, 0], [0, 0.5], [0.4, 1], [0.4, 0.75], [1, 0.75]],
  upArrow: [[0.25, 1], [0.25, 0.4], [0, 0.4], [0.5, 0], [1, 0.4], [0.75, 0.4], [0.75, 1]],
  downArrow: [[0.25, 0], [0.25, 0.6], [0, 0.6], [0.5, 1], [1, 0.6], [0.75, 0.6], [0.75, 0]],
  star5: Array.from({ length: 10 }, (_, i) => {
    const angle = i * Math.PI / 5 - Math.PI / 2, reach = i % 2 ? 0.19 : 0.5
    return [0.5 + reach * Math.cos(angle), 0.5 + reach * Math.sin(angle)]
  }),
  plus: [[0.33, 0], [0.67, 0], [0.67, 0.33], [1, 0.33], [1, 0.67], [0.67, 0.67], [0.67, 1], [0.33, 1], [0.33, 0.67], [0, 0.67], [0, 0.33], [0.33, 0.33]]
}
