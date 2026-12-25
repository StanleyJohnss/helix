'use strict'
// Word. The page keeps its real width and margins while they fit. In a narrow
// panel the text reflows at a readable size instead of shrinking.

V.views.word = {
  reveal: V.reveal,

  open(model) {
    const { el } = V
    this.model = model
    const block = (item, top) => this.block(item, top)
    this.page = el('article', { class: 'paper' },
      model.header?.length && el('header', {}, model.header.map(item => this.aside(item))),
      el('section', { class: 'body' }, model.blocks.map(item => block(item, true))),
      model.notes?.length && el('section', { class: 'notes' },
        model.notes.map(note => el('p', { 'data-note': note.n }, el('sup', {}, String(note.n)), ' ', V.runs(note.runs)))),
      model.footer?.length && el('footer', {}, model.footer.map(item => this.aside(item))))
    if (!model.blocks.length) this.page.append(el('p', { class: 'empty', 'data-skip': true }, 'This document is empty.'))
    V.stage.append(this.page)
    this.items = new Map([...this.page.querySelectorAll('.body > [data-i]')].map(node => [Number(node.dataset.i), node]))
    this.resize()
    this.picked = null
    this.page.addEventListener('click', event => this.pick(event))
    this.page.addEventListener('dblclick', event => this.start(event))
    this.page.addEventListener('keydown', event => {
      if (event.key !== 'Enter' || event.metaKey || event.isComposing || !event.target.matches('.line')) return
      event.preventDefault()
      this.start(event)
    })
  },

  /// A block of the header or footer, numbered apart from the body's.
  aside(item) {
    const node = this.block(item)
    node.dataset.b = item.i
    return node
  },

  /// `header=1&p=2`, `footer=1&p=1` or `note=3` for text outside the body.
  outside(node) {
    const element = node?.nodeType === 1 ? node : node?.parentElement
    const note = element?.closest('.notes [data-note]')
    if (note) return `note=${note.dataset.note}`
    const block = element?.closest('header > [data-b], footer > [data-b]')
    if (!block) return null
    const part = block.parentElement.localName
    const cell = this.cell(element)
    return `${part}=${this.model[part + 'Part']}&p=${block.dataset.b}` + (cell ? `&cell=${cell.dataset.cell}` : '')
  },

  block(item, top) {
    const { el } = V, unit = value => value === undefined ? undefined : `calc(${value} * var(--pt))`
    const place = top ? { 'data-i': item.i } : {}
    if (item.type === 'break') return el('div', { ...place, class: 'page-break', 'data-skip': true }, el('span', {}, 'Page break'))
    if (item.type === 'table') {
      const total = item.widths?.reduce((sum, width) => sum + width, 0)
      return el('div', { ...place, class: 'table' },
        el('table', { style: { width: total ? `min(100%, ${unit(total).slice(5, -1)})` : undefined } },
          total && el('colgroup', {}, item.widths.map(width => el('col', { style: { width: `${width / total * 100}%` } }))),
          el('tbody', {}, item.rows.map((row, r) => el('tr', {}, row.map((cell, c) =>
            el('td', {
              colspan: cell.colspan, rowspan: cell.rowspan, // Merged cells before this one leave gaps in the count of columns.
              'data-cell': `${r + 1},${cell.col ?? c + 1}`,
              style: { backgroundColor: V.color(cell.fill, 'fill') }
            }, cell.blocks.map(child => this.block(child)))))))))
    }
    const tag = item.type === 'h' ? 'h' + V.clamp(item.level ?? 1, 1, 6) : 'p'
    return el(tag, {
      ...place, class: item.type === 'li' ? 'li' : undefined, 'data-marker': item.marker,
      style: {
        textAlign: item.align, marginTop: unit(item.before), marginBottom: unit(item.after),
        marginLeft: item.type === 'li' ? `calc(${(item.level ?? 0) + 1} * 1.7em)` : unit(item.indent),
        backgroundColor: V.color(item.fill, 'fill')
      }
    }, item.type === 'li' && el('span', { class: 'marker', 'aria-hidden': 'true', 'data-skip': true }, item.marker ?? '•'),
    el('span', { class: 'line', tabindex: V.options.editable ? '0' : undefined }, item.runs?.length ? V.runs(item.runs) : el('br')))
  },

  resize() {
    if (!this.page) return
    const page = { w: 612, left: 72, right: 72, top: 72, bottom: 72, ...this.model.page }
    const room = V.stage.clientWidth
    const natural = page.w * V.PT
    const flow = !V.scale && room < natural * 0.72
    const scale = V.scale ?? Math.min(1, Math.max(0.72, (room - 48) / natural))
    this.page.classList.toggle('flow', flow)
    this.page.style.setProperty('--pt', `${V.PT * scale}px`)
    this.page.style.width = flow ? '' : `${natural * scale}px`
    this.page.style.padding = flow ? '' : ['top', 'right', 'bottom', 'left'].map(side => `${Math.max(24, page[side] * V.PT * scale)}px`).join(' ')
  },

  start(event) {
    if (!V.options.editable || event.target.closest('a')) return
    const line = event.target.closest('.line')
    const top = event.target.closest('.body > [data-i]')
    if (!line || !top) return
    const cell = this.cell(event.target)
    if (cell && cell.querySelectorAll('.line').length !== 1) return
    const at = `p=${top.dataset.i}` + (cell ? `&cell=${cell.dataset.cell}` : '')
    // Notes, pictures and equations with where each one's mark is in the text.
    const objects = []
    let text = ''
    for (const node of line.childNodes) {
      const mark = node.dataset?.mark
      if (mark) objects.push([node, text.length])
      text += mark ?? node.textContent
    }
    V.edit(line, { at, text, objects })
  },

  /// The cell of the block's own table. A table inside a cell has no addresses.
  cell(node) {
    const element = node.nodeType === 1 ? node : node.parentElement
    let cell = element?.closest('td')
    for (let outer; (outer = cell?.parentElement.closest('td'));) cell = outer
    return cell
  },

  /// A click takes a picture, the way it takes an object on a slide.
  pick(event) {
    if (V.editor || !getSelection().isCollapsed) return
    this.picked?.classList.remove('picked')
    this.picked = event.target.closest('.body img')
    this.picked?.classList.add('picked')
    this.cleared()
  },

  cleared() {
    const image = this.picked
    if (!image?.isConnected || V.editor) return V.select(null)
    const top = image.closest('.body > [data-i]'), cell = this.cell(image)
    V.select({
      at: `p=${top.dataset.i}` + (cell ? `&cell=${cell.dataset.cell}` : ''),
      text: image.alt ? `Picture: ${image.alt}` : 'Picture', rect: V.rect(image.getBoundingClientRect())
    })
  },

  blocks() { return this.page.querySelectorAll('.line, .notes p') },

  locate(place) {
    if (place.note) return [...this.page.querySelectorAll(`.notes [data-note="${place.note}"]`)]
    const part = place.header ? 'header' : place.footer ? 'footer' : null
    if (part) {
      // Only the header and footer the page shows can be pointed at.
      if (place[part] !== this.model[part + 'Part']) return []
      const blocks = [...this.page.querySelectorAll(`${part} > [data-b]`)]
      const block = blocks.filter(node => !place.p || Number(node.dataset.b) === place.p[0])
      const cell = place.cell && block[0]?.querySelector(`td[data-cell="${place.cell.join(',')}"]`)
      return cell ? [cell] : block
    }
    if (!place.p) return []
    const nodes = []
    for (let i = place.p[0]; i <= Math.min(place.p[1], place.p[0] + 500); i++) if (this.items.has(i)) nodes.push(this.items.get(i))
    if (place.cell && nodes[0]) {
      const cell = nodes[0].querySelector(`:scope > table > tbody > tr > td[data-cell="${place.cell.join(',')}"]`)
      if (cell) return [cell]
    }
    return nodes
  },

  edge() { return this.page.getBoundingClientRect().right - 30 },

  place(range) {
    const find = (node, end) => {
      const element = node.nodeType === 1 ? node.childNodes[end ? Math.max(0, range.endOffset - 1) : range.startOffset] ?? node : node
      return (element.nodeType === 1 ? element : element.parentElement)?.closest('.body > [data-i]')
    }
    const first = find(range.startContainer), last = find(range.endContainer, true) ?? first
    if (!first) return this.outside(range.startContainer)
    const [a, b] = [Number(first.dataset.i), Number(last.dataset.i)]
    if (a !== b) return `p=${Math.min(a, b)}-${Math.max(a, b)}`
    const one = this.cell(range.startContainer)
    return `p=${a}` + (one && one === this.cell(range.endContainer) ? `&cell=${one.dataset.cell}` : '')
  },

  position() {
    const top = V.stage.getBoundingClientRect().top + 40
    let current = null, heading = null
    for (const node of this.items.values()) {
      if (node.getBoundingClientRect().top > top && current) break
      current = node
      if (/^H[1-6]$/.test(node.tagName)) heading = node
    }
    if (!current) return { at: '', label: '' }
    const end = V.stage.scrollHeight - V.stage.clientHeight
    const part = end > 4 ? Math.round(V.stage.scrollTop / end * 100) + '%' : ''
    const title = heading?.querySelector('.line').textContent.trim().slice(0, 60)
    return { at: `p=${current.dataset.i}`, label: [title, part].filter(Boolean).join(' · ') }
  }
}
