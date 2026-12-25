'use strict'
// Excel and CSV. Only the visible cells exist in the page, so a sheet with a
// million rows scrolls like a small one. Rows arrive in windows on demand.

V.views.sheet = {
  ownSelection: true,
  HEAD: 22,
  /// The most rows fetched for one copy, and the most cells cleared by one key.
  COPY_ROWS: 20000,
  CLEAR_CELLS: 200000,

  open(model, options, kept) {
    const { el } = V
    this.model = model
    this.waiters = []
    this.leaving = false
    this.chart = null
    this.sheets = model.sheets.map(sheet => ({
      ...sheet, cells: { ...sheet.cells }, loaded: [sheet.window ?? [1, sheet.rows]], asked: new Set(),
      merged: this.merges(sheet.merges), custom: kept?.custom?.[sheet.name] ?? {},
      state: kept?.states?.[sheet.name] ?? { left: 0, top: 0, area: { r1: 1, c1: 1, r2: 1, c2: 1 }, from: { r: 1, c: 1 }, to: { r: 1, c: 1 } }
    }))
    const stage = V.stage
    stage.append(
      this.bar = el('div', { class: 'formula' },
        this.name = el('span', { class: 'name' }),
        this.said = el('span', { class: 'sr', 'aria-live': 'polite' }),
        this.input = el('input', {
          'aria-label': 'Cell contents', spellcheck: 'false', readonly: !options.editable,
          onfocus: () => this.fromBar(), onkeydown: event => this.barKey(event), onblur: () => this.barBlur()
        }),
        this.stale = el('span', { class: 'stale', hidden: true }, 'Recalculates in Excel')),
      this.grid = el('div', { class: 'grid', tabindex: '0', role: 'grid', 'aria-label': 'Sheet' },
        this.pane = el('div', { class: 'view' }), this.sizer = el('div', { class: 'sizer' })),
      this.foot = el('div', { class: 'foot' },
        this.tabs = el('div', { class: 'tabs', role: 'tablist' }), this.status = el('div', { class: 'status num' })))
    this.panes = ['main', 'top', 'side', 'corner'].map(name => el('div', { class: 'cells ' + name }))
    this.heads = el('div', { class: 'heads' })
    this.sides = el('div', { class: 'sides' })
    this.pane.append(...this.panes, this.heads, this.sides, el('div', { class: 'knob' }))
    this.heads.setAttribute('role', 'row')
    this.grid.addEventListener('scroll', () => this.draw(), { passive: true })
    this.pane.addEventListener('pointerdown', event => this.press(event))
    this.pane.addEventListener('dblclick', event => { if (!event.target.closest('.pin, .heads, .sides, .float')) this.type() })
    this.grid.addEventListener('keydown', event => this.key(event))
    this.tabs.append(...this.sheets.map((sheet, index) => sheet.hidden ? '' : el('button', {
      role: 'tab', 'data-index': index, onclick: () => { this.commit(); this.choose(index); this.grid.focus() }
    }, sheet.name)).filter(Boolean))
    if (this.tabs.children.length < 2 && model.kind === 'csv') this.tabs.classList.add('single')
    this.copy ??= event => this.clipboard(event)
    document.addEventListener('copy', this.copy)
    document.addEventListener('paste', this.copy)
    const first = this.sheets.findIndex(sheet => !sheet.hidden)
    const last = kept ? this.sheets.findIndex(sheet => sheet.name === kept.sheet && !sheet.hidden) : -1
    this.sheet = null
    this.choose(last >= 0 ? last : Math.max(0, first), !kept)
  },

  close() {
    document.removeEventListener('copy', this.copy)
    document.removeEventListener('paste', this.copy)
    this.editing = null
  },

  keep() {
    this.store()
    return {
      sheet: this.sheet?.name, custom: Object.fromEntries(this.sheets.map(sheet => [sheet.name, sheet.custom])),
      states: Object.fromEntries(this.sheets.map(sheet => [sheet.name, sheet.state]))
    }
  },

  store() {
    if (this.sheet) Object.assign(this.sheet.state, { left: this.grid.scrollLeft, top: this.grid.scrollTop })
  },

  merges(list) {
    return (list ?? []).map(name => V.parse('cells=' + name).area).filter(Boolean)
  },

  choose(index, quiet) {
    if (!this.sheets[index]) return
    this.store()
    this.chart = null
    this.sheet = this.sheets[index]
    for (const tab of this.tabs.children) {
      const on = Number(tab.dataset.index) === index
      tab.setAttribute('aria-selected', on)
      if (on) tab.scrollIntoView({ block: 'nearest', inline: 'nearest' })
    }
    this.resize()
    const { left, top } = this.sheet.state
    this.grid.scrollTo({ left, top, behavior: 'instant' })
    this.draw()
    this.selected(quiet)
  },

  // MARK: Measures

  resize() {
    if (!this.sheet) return
    const sheet = this.sheet, scale = (V.scale ?? 1) * V.PT
    this.unit = scale
    this.rowHeight = Math.max(18, 15.75 * scale)
    // Room to go on typing below and beside the data.
    this.rows = Math.min(1048576, Math.max(sheet.rows + 30, 40))
    this.columns = Math.min(16384, Math.max(sheet.cols + 6, 14))
    this.xs = new Float64Array(this.columns + 2)
    for (let c = 1; c <= this.columns; c++) {
      const width = sheet.custom[c] ?? (sheet.widths?.[c] ?? 54) * scale
      this.xs[c + 1] = this.xs[c] + width
    }
    // Only rows with their own height are stored: offsets come from the sum of
    // differences before a row.
    this.tall = Object.entries(sheet.heights ?? {}).map(([row, height]) => [Number(row), height * scale - this.rowHeight]).sort((a, b) => a[0] - b[0])
    let sum = 0
    for (const item of this.tall) { sum += item[1]; item.push(sum) }
    this.side = Math.max(36, String(this.rows).length * 8 + 14)
    this.frozen = { rows: sheet.freeze?.rows ?? 0, cols: sheet.freeze?.cols ?? 0 }
    // Frozen panes larger than the window would hide the rest of the sheet.
    if (this.y(this.frozen.rows + 1) > this.grid.clientHeight * 0.7) this.frozen.rows = 0
    if (this.xs[Math.min(this.frozen.cols + 1, this.columns + 1)] > this.grid.clientWidth * 0.7) this.frozen.cols = 0
    this.sizer.style.width = `${this.side + this.xs[this.columns + 1]}px`
    this.sizer.style.height = `${this.HEAD + this.y(this.rows + 1)}px`
    this.draw()
  },

  y(row) {
    let low = 0, high = this.tall.length
    while (low < high) {
      const middle = (low + high) >> 1
      if (this.tall[middle][0] < row) low = middle + 1
      else high = middle
    }
    return (row - 1) * this.rowHeight + (low ? this.tall[low - 1][2] : 0)
  },

  rowAt(y) {
    let low = 1, high = this.rows
    while (low < high) {
      const middle = (low + high + 1) >> 1
      if (this.y(middle) <= y) low = middle
      else high = middle - 1
    }
    return low
  },

  columnAt(x) {
    let low = 1, high = this.columns
    while (low < high) {
      const middle = (low + high + 1) >> 1
      if (this.xs[middle] <= x) low = middle
      else high = middle - 1
    }
    return low
  },

  box(area) {
    const [r2, c2] = [Math.min(area.r2, this.rows), Math.min(area.c2, this.columns)]
    const [x, y] = [this.xs[Math.min(area.c1, this.columns)], this.y(area.r1)]
    return { x, y, w: this.xs[c2 + 1] - x, h: this.y(r2 + 1) - y }
  },

  /// A rectangle in the window's coordinates, clipped to the visible part.
  screen(area) {
    const box = this.box(area), view = this.grid.getBoundingClientRect(), { rows, cols } = this.frozen
    const left = box.x - (area.c1 > cols ? this.grid.scrollLeft : 0) + this.side
    const top = box.y - (area.r1 > rows ? this.grid.scrollTop : 0) + this.HEAD
    const x = V.clamp(left, this.side, this.grid.clientWidth), y = V.clamp(top, this.HEAD, this.grid.clientHeight)
    return { x: Math.round(view.left + x), y: Math.round(view.top + y),
      w: Math.round(Math.max(0, Math.min(left + box.w, this.grid.clientWidth) - x)), h: Math.round(Math.max(0, Math.min(top + box.h, this.grid.clientHeight) - y)) }
  },

  merge(r, c) { return this.sheet.merged.find(m => r >= m.r1 && r <= m.r2 && c >= m.c1 && c <= m.c2) },
  /// The cell that holds a merged area's value.
  anchor({ r, c }) {
    const merge = this.merge(r, c)
    return merge ? { r: merge.r1, c: merge.c1 } : { r, c }
  },
  cell(r, c) { return this.sheet.cells[V.letters(c) + r] },

  // MARK: Drawing

  draw() {
    if (!this.sheet || this.waiting) return
    // WebKit sends no frames to a covered window, so a timer paints when they do not come.
    const paint = () => {
      cancelAnimationFrame(this.waiting.frame)
      clearTimeout(this.waiting.timer)
      this.waiting = null
      this.paint()
    }
    this.waiting = { frame: requestAnimationFrame(paint), timer: setTimeout(paint, 100) }
  },

  paint() {
    if (!this.sheet || !this.grid.isConnected) return
    const { el } = V, { side, HEAD, xs } = this
    const { clientWidth: width, clientHeight: height, scrollLeft: left, scrollTop: top } = this.grid
    if (!width || !height) return
    this.pane.style.width = `${width}px`
    this.pane.style.height = `${height}px`
    const fr = this.frozen.rows, fc = this.frozen.cols
    const fx = xs[fc + 1], fy = this.y(fr + 1)
    const rows = [Math.max(fr + 1, this.rowAt(top + fy)), Math.min(this.rows, this.rowAt(top + height - HEAD) + 1)]
    const cols = [Math.max(fc + 1, this.columnAt(left + fx)), Math.min(this.columns, this.columnAt(left + width - side) + 1)]
    this.need(rows[0], rows[1])
    const quads = [
      [this.panes[0], rows, cols, left, top, fx, fy, width, height],
      [this.panes[1], [1, fr], cols, left, 0, fx, 0, width, fy + HEAD],
      [this.panes[2], rows, [1, fc], 0, top, 0, fy, fx + side, height],
      [this.panes[3], [1, fr], [1, fc], 0, 0, 0, 0, fx + side, fy + HEAD]
    ]
    for (const [pane, r, c, dx, dy, px, py, right, bottom] of quads) {
      const shown = r[1] >= r[0] && c[1] >= c[0]
      pane.hidden = !shown
      if (!shown) continue
      Object.assign(pane.style, {
        left: `${side + px}px`, top: `${HEAD + py}px`, width: `${Math.max(0, right - side - px)}px`, height: `${Math.max(0, bottom - HEAD - py)}px`
      })
      pane.setAttribute('role', 'rowgroup')
      pane.replaceChildren(...this.fill(r, c, dx + px, dy + py))
    }
    this.panes[1].classList.toggle('edge', fr > 0)
    this.panes[2].classList.toggle('edge', fc > 0)
    this.panes[3].classList.toggle('edge', fr > 0 && fc > 0)

    const area = this.sheet.state.area
    const head = c => el('div', {
      class: 'head' + (c >= area.c1 && c <= area.c2 ? ' on' : ''), 'data-c': c, role: 'columnheader', 'aria-colindex': c,
      style: { left: `${xs[c] - (c > fc ? left : 0)}px`, width: `${xs[c + 1] - xs[c]}px` }
    }, V.letters(c), el('i', { 'data-grip': c }))
    const label = r => el('div', {
      class: 'side num' + (r >= area.r1 && r <= area.r2 ? ' on' : ''), 'data-r': r, role: 'rowheader',
      style: { top: `${this.y(r) - (r > fr ? top : 0)}px`, height: `${this.y(r + 1) - this.y(r)}px` }
    }, String(r))
    const span = (a, b, make) => Array.from({ length: Math.max(0, b - a + 1) }, (_, i) => make(a + i))
    // Frozen headers come last, so they cover the scrolled ones.
    this.heads.replaceChildren(...span(cols[0], cols[1], head), ...span(1, fc, head))
    this.sides.replaceChildren(...span(rows[0], rows[1], label), ...span(1, fr, label))
    this.heads.style.left = `${side}px`
    this.sides.style.width = `${side}px`
    this.sides.style.top = `${HEAD}px`
    this.pane.style.setProperty('--side', `${side}px`)
    this.grid.setAttribute('aria-rowcount', this.sheet.rows)
    this.grid.setAttribute('aria-colcount', this.sheet.cols)
    this.placeEditor()
    V.report()
    if (V.selected) this.emit()
  },

  fill([r1, r2], [c1, c2], dx, dy) {
    const { el } = V, { xs, sheet } = this, nodes = []
    const right = xs[c2 + 1] - dx, bottom = this.y(r2 + 1) - dy
    for (let r = r1; r <= r2; r++) nodes.push(el('div', { class: 'rule', style: { top: `${this.y(r + 1) - dy - 1}px`, width: `${right}px` } }))
    for (let c = c1; c <= c2; c++) nodes.push(el('div', { class: 'rule up', style: { left: `${xs[c + 1] - dx - 1}px`, height: `${bottom}px` } }))
    // A plain box around each row's cells: their own positions don't change.
    const lines = new Map()
    const line = r => {
      if (!lines.has(r)) lines.set(r, el('div', { role: 'row', 'aria-rowindex': r }))
      return lines.get(r)
    }
    const place = (r, c, merge) => {
      const cell = this.cell(r, c)
      const node = this.draws(cell, r, c, merge)
      if (!node) return
      const box = this.box(merge ?? { r1: r, c1: c, r2: r, c2: c })
      Object.assign(node.style, { left: `${box.x - dx}px`, top: `${box.y - dy}px`, height: `${box.h}px`, width: `${node.dataset.wide ? Math.max(box.w, Number(node.dataset.wide)) : box.w}px` })
      const { area } = this.sheet.state
      node.setAttribute('role', 'gridcell')
      node.setAttribute('aria-colindex', c)
      node.setAttribute('aria-selected', r >= area.r1 && r <= area.r2 && c >= area.c1 && c <= area.c2)
      line(r).append(node)
    }
    // Long text from a column left of the view still flows into it.
    const from = Math.max(this.frozen.cols && c1 > this.frozen.cols ? this.frozen.cols + 1 : 1, c1 - 8)
    for (let r = r1; r <= r2; r++) {
      for (let c = from; c <= c2; c++) if (!sheet.merged.length || !this.merge(r, c)) place(r, c)
    }
    for (const merge of sheet.merged) {
      if (merge.r2 >= r1 && merge.r1 <= r2 && merge.c2 >= c1 && merge.c1 <= c2) place(merge.r1, merge.c1, merge)
    }
    nodes.push(...[...lines].sort((a, b) => a[0] - b[0]).map(entry => entry[1]))
    if (r1 > this.frozen.rows && c1 > this.frozen.cols) {
      sheet.drawn ??= (sheet.charts ?? []).map(chart => [chart, el('div', { class: 'float' }, V.chart(chart))])
      for (const [chart, node] of sheet.drawn) {
        const anchor = chart.x === undefined && V.corner(String(chart.at ?? '').split(':')[0].split('!').pop())
        const x = anchor ? xs[Math.min(anchor.c, this.columns)] : (chart.x ?? 0) * this.unit
        const y = anchor ? this.y(anchor.r) : (chart.y ?? 0) * this.unit
        Object.assign(node.style, { left: `${x - dx}px`, top: `${y - dy}px`, width: `${(chart.w ?? 360) * this.unit}px`, height: `${(chart.h ?? 216) * this.unit}px` })
        nodes.push(node)
      }
    }
    for (const mark of this.markers ?? []) {
      const { r1: a, c1: b } = mark.area
      if (mark.sheet !== sheet || mark.area.r2 < r1 || a > r2 || mark.area.c2 < c1 || b > c2) continue
      const box = this.box(mark.area)
      nodes.push(mark.comment
        ? V.pin(mark.comment, { left: `${box.x + box.w - dx - 11}px`, top: `${box.y - dy - 9}px` })
        : el('button', {
          class: `cell-change ${mark.change.change}`, title: V.changeLabel(mark.change), 'aria-label': V.changeLabel(mark.change), tabindex: '-1',
          style: { left: `${box.x - dx}px`, top: `${box.y - dy}px`, width: `${box.w - 1}px`, height: `${box.h - 1}px` }
        }))
    }
    const area = sheet.state.area
    if (area.r2 >= r1 && area.r1 <= r2 && area.c2 >= c1 && area.c1 <= c2) {
      const box = this.box(area)
      nodes.push(el('div', { class: 'picked-cells' + (this.flashed ? ' here' : ''), style: { left: `${box.x - dx - 1}px`, top: `${box.y - dy - 1}px`, width: `${box.w + 1}px`, height: `${box.h + 1}px` } }))
      const from = sheet.state.from
      if (area.r1 !== area.r2 || area.c1 !== area.c2) {
        const one = this.box(this.merge(from.r, from.c) ?? { r1: from.r, c1: from.c, r2: from.r, c2: from.c })
        nodes.push(el('div', { class: 'first-cell', style: { left: `${one.x - dx - 1}px`, top: `${one.y - dy - 1}px`, width: `${one.w}px`, height: `${one.h}px` } }))
      }
    }
    return nodes
  },

  draws(cell, r, c, merge) {
    if (!cell) return merge ? V.el('div', { class: 'cell' }) : null
    const style = this.model.styles?.[cell.s] ?? {}
    const text = cell.text ?? (cell.v === null || cell.v === undefined ? '' : String(cell.v))
    const fill = V.color(style.fill, 'fill')
    if (!text && !fill && !style.border) return null
    const align = style.align ?? { n: 'right', d: 'right', b: 'center', e: 'center' }[cell.t] ?? 'left'
    const node = V.el('div', {
      class: ['cell', align, cell.t === 'e' && 'error', cell.stale && 'old', style.wrap && 'wrap', this.found?.current === `${r},${c}` && 'hit'].filter(Boolean).join(' '),
      title: cell.stale ? 'Recalculates when Excel opens this file' : undefined,
      style: {
        color: V.color(style.color), backgroundColor: fill, fontWeight: style.b ? 650 : undefined, fontStyle: style.i ? 'italic' : undefined,
        textDecoration: style.u ? 'underline' : undefined, fontSize: `${(style.size ?? 11) * this.unit}px`,
        alignItems: { top: 'flex-start', center: 'center' }[style.valign]
      }
    }, V.el('span', {}, text))
    this.border(node, style.border)
    if (text && !style.wrap && !merge) {
      const need = this.measure(text, style) + 12, own = this.xs[c + 1] - this.xs[c]
      if (need > own) {
        if (cell.t === 'n' || cell.t === 'd') { node.firstChild.textContent = '#'.repeat(Math.max(1, Math.floor((own - 10) / 8))); node.title = text }
        else if (align === 'left') {
          let end = c + 1, room = own
          while (end <= this.columns && room < need && !this.filled(r, end)) { room += this.xs[end + 1] - this.xs[end]; end++ }
          if (room > own) node.dataset.wide = Math.min(room, need)
        }
      }
    }
    return node
  },

  filled(r, c) {
    const cell = this.cell(r, c)
    return (cell && (cell.text ?? cell.v ?? '') !== '') || (this.sheet.merged.length && this.merge(r, c))
  },

  border(node, border) {
    if (!border) return
    const line = side => {
      const value = border === true ? 'thin' : typeof border === 'string' ? (border.includes(side[0]) ? 'thin' : null) : border[side]
      if (!value) return
      const color = (typeof value === 'object' && V.color(value.color)) || 'var(--muted)'
      const heavy = /medium|thick|double/.test(typeof value === 'object' ? value.style ?? '' : String(value))
      node.style['border' + side[0].toUpperCase() + side.slice(1)] = `${heavy ? 2 : 1}px solid ${color}`
    }
    for (const side of ['top', 'right', 'bottom', 'left']) line(side)
  },

  measure(text, style) {
    this.pen ??= document.createElement('canvas').getContext('2d')
    this.pen.font = `${style.b ? 650 : 400} ${(style.size ?? 11) * this.unit}px -apple-system, system-ui, sans-serif`
    return this.pen.measureText(text.slice(0, 400)).width
  },

  // MARK: Rows on demand

  need(from, to) {
    const sheet = this.sheet, last = Math.min(to, sheet.rows)
    for (let row = from; row <= last;) {
      const window = sheet.loaded.find(([a, b]) => row >= a && row <= b)
      if (window) { row = window[1] + 1; continue }
      const start = Math.floor((row - 1) / 400) * 400 + 1
      this.ask(sheet, start, Math.min(start + 399, sheet.rows))
      row = start + 400
    }
  },

  ask(sheet, from, to) {
    if (sheet.asked.has(from)) return
    sheet.asked.add(from)
    V.post({ type: 'cells', sheet: sheet.name, from, to })
  },

  cells(name, payload) {
    const sheet = this.sheets.find(item => item.name === name)
    if (!sheet || !payload || payload.load !== undefined && payload.load !== V.options.load) return
    if (payload.failed) {
      sheet.asked.delete(payload.failed)
      return this.arrived(sheet, payload.failed, false)
    }
    Object.assign(sheet.cells, payload.cells)
    if (payload.window) {
      sheet.loaded.push(payload.window)
      sheet.asked.delete(payload.window[0])
      this.arrived(sheet, payload.window[0], true)
    }
    if (this.found) {
      this.search()
      // The first match may arrive with a later window.
      if (this.found.index < 0 && this.found.hits.length) V.post({ type: 'found', ...this.find(this.found.query, 1) })
    }
    // The selected cell may be among the rows that just arrived.
    if (sheet === this.sheet) this.selected(true)
  },

  /// The first row from `from` to `to` that has not arrived, or 0.
  gap(sheet, from, to) {
    for (let row = from; row <= to;) {
      const window = sheet.loaded.find(([a, b]) => row >= a && row <= b)
      if (!window) return row
      row = window[1] + 1
    }
    return 0
  },

  /// Resolves once the rows are here, or with false when they can't be read.
  async load(sheet, from, to) {
    for (let row, last = 0; (row = this.gap(sheet, from, to)); last = row) {
      if (row === last) return false
      const read = await new Promise(done => {
        this.waiters.push({ sheet, row, done })
        V.post({ type: 'cells', sheet: sheet.name, from: row, to })
      })
      if (!read) return false
    }
    return this.sheets.includes(sheet)
  },

  arrived(sheet, row, read) {
    this.waiters = this.waiters.filter(wait => {
      if (wait.sheet !== sheet || wait.row !== row) return true
      wait.done(read)
      return false
    })
  },

  // MARK: Selection

  press(event) {
    if (event.button || event.target.closest('.pin, .cell-editor')) return
    const change = event.target.closest('.cell-change')
    if (change) {
      const index = V.differences.findIndex(item => V.changeLabel(item) === change.title)
      V.post({ type: 'change', index })
    }
    this.commit()
    this.leaving = false
    const float = event.target.closest('.float')
    const chart = float && this.sheet.drawn?.find(([, node]) => node === float)
    this.sheet.drawn?.forEach(([, node]) => node.classList.toggle('picked', node === float))
    this.chart = chart || null
    if (chart) {
      event.preventDefault()
      this.grid.focus({ preventScroll: true })
      return this.emit()
    }
    const grip = event.target.dataset?.grip
    if (grip) return this.widen(event, Number(grip))
    event.preventDefault()
    this.grid.focus({ preventScroll: true })
    const state = this.sheet.state
    const column = event.target.closest('.head')?.dataset.c, row = event.target.closest('.side')?.dataset.r
    const at = point => {
      const view = this.grid.getBoundingClientRect(), { rows, cols } = this.frozen
      const x = point.clientX - view.left - this.side, y = point.clientY - view.top - this.HEAD
      return {
        r: this.rowAt(Math.max(0, y < this.y(rows + 1) ? y : y + this.grid.scrollTop)),
        c: this.columnAt(Math.max(0, x < this.xs[cols + 1] ? x : x + this.grid.scrollLeft))
      }
    }
    const extend = point => {
      const next = at(point)
      state.to = column ? { r: this.sheet.rows || 1, c: next.c } : row ? { r: next.r, c: this.sheet.cols || 1 } : next
      this.span()
      this.draw()
    }
    if (!event.shiftKey) {
      const start = at(event)
      state.from = column ? { r: 1, c: Number(column) } : row ? { r: Number(row), c: 1 } : start
    }
    this.dragging = true
    extend(event)
    const move = next => {
      extend(next)
      const view = this.grid.getBoundingClientRect(), edge = 24
      this.grid.scrollBy({
        left: next.clientX > view.right - edge ? 24 : next.clientX < view.left + this.side + 6 ? -24 : 0,
        top: next.clientY > view.bottom - edge ? 24 : next.clientY < view.top + this.HEAD + 6 ? -24 : 0
      })
    }
    const end = () => {
      this.dragging = false
      this.pane.removeEventListener('pointermove', move)
      this.selected()
    }
    this.pane.setPointerCapture(event.pointerId)
    this.pane.addEventListener('pointermove', move)
    this.pane.addEventListener('pointerup', end, { once: true })
    this.pane.addEventListener('pointercancel', end, { once: true })
  },

  /// A view preference: the width in the file stays as it is.
  widen(event, column) {
    event.preventDefault()
    const start = event.clientX, own = this.xs[column + 1] - this.xs[column]
    const move = next => {
      this.sheet.custom[column] = Math.max(24, own + next.clientX - start)
      this.resize()
    }
    this.pane.setPointerCapture(event.pointerId)
    this.pane.addEventListener('pointermove', move)
    this.pane.addEventListener('pointerup', () => this.pane.removeEventListener('pointermove', move), { once: true })
  },

  /// Grow the area until it holds every merged cell it touches.
  span() {
    const { from, to } = this.sheet.state
    const area = { r1: Math.min(from.r, to.r), c1: Math.min(from.c, to.c), r2: Math.max(from.r, to.r), c2: Math.max(from.c, to.c) }
    for (let again = true; again;) {
      again = false
      for (const m of this.sheet.merged) {
        if (m.r1 > area.r2 || m.r2 < area.r1 || m.c1 > area.c2 || m.c2 < area.c1) continue
        const next = { r1: Math.min(area.r1, m.r1), c1: Math.min(area.c1, m.c1), r2: Math.max(area.r2, m.r2), c2: Math.max(area.c2, m.c2) }
        if (JSON.stringify(next) !== JSON.stringify(area)) { Object.assign(area, next); again = true }
      }
    }
    this.sheet.state.area = area
  },

  selected(quiet) {
    const { area, from } = this.sheet.state, first = this.anchor(from), cell = this.cell(first.r, first.c)
    this.name.textContent = this.range(area)
    const one = area.r1 === area.r2 && area.c1 === area.c2 || this.merge(from.r, from.c)
    this.said.textContent = this.range(area) + (one ? `, ${cell?.text ?? cell?.v ?? 'empty'}` : '')
    if (document.activeElement !== this.input) this.input.value = this.source(cell)
    this.stale.hidden = !cell?.stale
    this.sums(area)
    this.draw()
    if (quiet) return V.report(true)
    this.quiet = false
    this.emit()
    V.report(true)
  },

  /// A chart is named by the cells it covers, with its numbers as the words.
  chosen([chart, node]) {
    if (!node.isConnected) return V.select(null)
    const column = x => this.columnAt(x * this.unit), row = y => this.rowAt(y * this.unit)
    const cells = String(chart.at ?? '').split('!').pop() || this.range({
      c1: column(chart.x ?? 0), r1: row(chart.y ?? 0),
      c2: column((chart.x ?? 0) + (chart.w ?? 360)), r2: row((chart.y ?? 0) + (chart.h ?? 216))
    })
    V.select({ at: `cells=${V.escape(this.sheet.name)}!${cells}`, text: V.chartText(chart), rect: V.rect(node.getBoundingClientRect()) })
  },

  emit() {
    if (this.chart) return this.chosen(this.chart)
    const sheet = this.sheet, { area } = sheet.state
    const rect = this.screen(area)
    if (this.editing || !rect.w || !rect.h) return V.select(null)
    // The words sent to Astra are whole, so their rows come first.
    const last = Math.min(area.r2, sheet.rows, area.r1 + 1999)
    if (this.gap(sheet, area.r1, last)) {
      V.select(null)
      this.load(sheet, area.r1, last).then(read => { if (read && this.sheet === sheet && sheet.state.area === area) this.emit() })
      return
    }
    V.select({ at: this.address(area), text: this.table(area, 20000), rect })
  },

  range: area => V.letters(area.c1) + area.r1 + (area.r1 === area.r2 && area.c1 === area.c2 ? '' : ':' + V.letters(area.c2) + area.r2),
  address(area) { return `cells=${V.escape(this.sheet.name)}!${this.range(area)}` },

  /// `quoted` wraps a cell that holds a tab or a line break, as Excel copies it.
  table(area, limit, sheet = this.sheet, quoted = false) {
    const lines = []
    let size = 0
    for (let r = area.r1; r <= Math.min(area.r2, sheet.rows) && size < limit; r++) {
      const row = []
      for (let c = area.c1; c <= Math.min(area.c2, sheet.cols); c++) {
        const cell = sheet.cells[V.letters(c) + r]
        const text = String(cell?.text ?? cell?.v ?? '')
        row.push(quoted && /[\t\n\r]/.test(text) ? `"${text.replaceAll('"', '""')}"` : text)
      }
      lines.push(row.join('\t'))
      size += lines.at(-1).length + 1
    }
    return lines.join('\n').slice(0, limit)
  },

  sums(area) {
    let count = 0, numbers = 0, sum = 0, low = Infinity, high = -Infinity
    const whole = this.sheet.loaded.some(([a, b]) => a <= area.r1 && b >= Math.min(area.r2, this.sheet.rows))
    if (whole) {
      for (const [name, cell] of Object.entries(this.sheet.cells)) {
        const at = V.corner(name)
        if (at.r < area.r1 || at.r > area.r2 || at.c < area.c1 || at.c > area.c2 || (cell.text ?? cell.v ?? '') === '') continue
        count++
        if (cell.t !== 'n' || typeof cell.v !== 'number') continue
        numbers++
        sum += cell.v
        low = Math.min(low, cell.v)
        high = Math.max(high, cell.v)
      }
    }
    const show = value => value.toLocaleString(undefined, { maximumFractionDigits: 2 })
    this.status.textContent = count < 2 ? V.plural(this.sheet.rows, 'row')
      : numbers > 1 ? `Sum ${show(sum)}   Average ${show(sum / numbers)}   Min ${show(low)}   Max ${show(high)}   Count ${count.toLocaleString()}`
        : `Count ${count.toLocaleString()}`
  },

  move(r, c, extend) {
    this.chart = null
    this.sheet.drawn?.forEach(([, node]) => node.classList.remove('picked'))
    const state = this.sheet.state
    const next = { r: V.clamp(r, 1, this.rows), c: V.clamp(c, 1, this.columns) }
    state.to = next
    if (!extend) state.from = next
    this.span()
    this.visible(extend ? { r1: next.r, c1: next.c, r2: next.r, c2: next.c } : state.area)
    this.selected()
  },

  visible(area) {
    const box = this.box(area), { rows, cols } = this.frozen
    const width = this.grid.clientWidth - this.side, height = this.grid.clientHeight - this.HEAD
    let { scrollLeft: left, scrollTop: top } = this.grid
    if (area.c1 > cols) {
      const edge = this.xs[cols + 1]
      if (box.x - left < edge) left = box.x - edge
      else if (box.x + box.w - left > width) left = Math.min(box.x - edge, box.x + box.w - width)
    }
    if (area.r1 > rows) {
      const edge = this.y(rows + 1)
      if (box.y - top < edge) top = box.y - edge
      else if (box.y + box.h - top > height) top = Math.min(box.y - edge, box.y + box.h - height)
    }
    this.grid.scrollTo({ left, top, behavior: 'instant' })
  },

  key(event) {
    if (this.editing || event.isComposing) return
    const { from, to, area } = this.sheet.state, command = event.metaKey || event.ctrlKey
    const steps = { ArrowUp: [-1, 0], ArrowDown: [1, 0], ArrowLeft: [0, -1], ArrowRight: [0, 1] }
    const at = event.shiftKey ? to : from
    if (steps[event.key]) {
      const [dr, dc] = steps[event.key]
      event.preventDefault()
      if (command) { const edge = this.jump(at, dr, dc); return this.move(edge.r, edge.c, event.shiftKey) }
      const merge = !event.shiftKey && this.merge(at.r, at.c)
      const base = merge ? { r: dr > 0 ? merge.r2 : merge.r1, c: dc > 0 ? merge.c2 : merge.c1 } : at
      return this.move(base.r + dr, base.c + dc, event.shiftKey)
    }
    const page = Math.max(1, Math.floor((this.grid.clientHeight - this.HEAD) / this.rowHeight) - 1)
    const actions = {
      PageDown: () => this.move(at.r + page, at.c, event.shiftKey), PageUp: () => this.move(at.r - page, at.c, event.shiftKey),
      Home: () => this.move(command ? 1 : at.r, 1, event.shiftKey), End: () => this.move(this.sheet.rows, this.sheet.cols, event.shiftKey),
      Tab: () => this.move(from.r, from.c + (event.shiftKey ? -1 : 1)), Escape: () => {
        this.leaving = true
        this.chart = null
        this.sheet.drawn?.forEach(([, node]) => node.classList.remove('picked'))
        V.select(null)
      }
    }
    // After Escape, Tab goes on to the next control.
    if (event.key === 'Tab' && this.leaving) return
    if (event.key !== 'Shift') this.leaving = false
    if (actions[event.key] && !(event.key === 'Tab' && command)) { event.preventDefault(); return actions[event.key]() }
    if (command && event.key.toLowerCase() === 'a') {
      event.preventDefault()
      Object.assign(this.sheet.state, { from: { r: 1, c: 1 }, to: { r: this.sheet.rows || 1, c: this.sheet.cols || 1 } })
      this.span()
      return this.selected()
    }
    if (!V.options.editable || command || event.altKey && event.key.length !== 1) return
    if (event.key === 'Enter' || event.key === 'F2') { event.preventDefault(); return this.type() }
    if (event.key === 'Backspace' || event.key === 'Delete') { event.preventDefault(); return this.clear(area) }
    if (event.key.length === 1) { event.preventDefault(); this.type(event.key) }
  },

  /// ⌘ with an arrow goes to the edge of the block of data, as in Excel.
  jump(at, dr, dc) {
    const { rows, cols } = this.sheet, full = (r, c) => (this.cell(r, c)?.text ?? this.cell(r, c)?.v ?? '') !== ''
    const inside = (r, c) => r >= 1 && c >= 1 && r <= rows && c <= cols
    let { r, c } = at
    const block = full(r, c) && inside(r + dr, c + dc) && full(r + dr, c + dc)
    while (inside(r + dr, c + dc)) {
      if (block && !full(r + dr, c + dc)) return { r, c }
      r += dr
      c += dc
      if (!block && full(r, c)) return { r, c }
    }
    return { r: V.clamp(r, 1, Math.max(rows, 1)), c: V.clamp(c, 1, Math.max(cols, 1)) }
  },

  // MARK: Editing

  source(cell) {
    if (!cell) return ''
    if (this.model.kind === 'csv') return String(cell.text ?? cell.v ?? '')
    if (cell.f) return '=' + String(cell.f).replace(/^=/, '')
    if (cell.t === 'n' && typeof cell.v === 'number' && !/%\s*$/.test(cell.text ?? '')) return String(cell.v).replace('.', this.decimal)
    return cell.t === 'b' ? String(cell.v).toUpperCase() : String(cell.text ?? cell.v ?? '')
  },

  decimal: (1.1).toLocaleString().replace(/\d/g, '').charAt(0) || '.',

  /// What the user typed as a value, the way a spreadsheet reads it.
  value(text) {
    // A delimited file has no types: what was typed is what it holds.
    // A leading apostrophe is part of the file here. The service takes one off.
    if (this.model.kind === 'csv') return { value: text.startsWith("'") ? "'" + text : text || null }
    const plain = text.trim()
    if (!plain) return { value: null }
    if (plain.startsWith('=') && plain.length > 1) return { formula: plain }
    if (text.startsWith("'")) return { value: text.slice(1) }
    if (/^(true|false)$/i.test(plain)) return { value: plain.toLowerCase() === 'true' }
    const [group, point] = this.decimal === ',' ? ['.', ','] : [',', '.']
    let number = plain.replace(/[\s\u00a0\u202f]/g, '')
    if (new RegExp(`^[-+]?\\d{1,3}(\\${group}\\d{3})+(\\${point}\\d+)?%?$`).test(number)) number = number.replaceAll(group, '')
    number = number.replace(point, '.')
    // Codes and phone numbers keep their leading zeros as text, and a card
    // number all its digits. A fraction is rounded, as in Excel.
    if (/^[-+]?(\d+\.?\d*|\.\d+)(e[-+]?\d+)?%?$/i.test(number) && !/^[-+]?0\d/.test(number) && (/[.e]/i.test(number) || number.replace(/\D/g, '').length <= 15)) {
      return { value: number.endsWith('%') ? Number((parseFloat(number) / 100).toPrecision(15)) : Number(number) }
    }
    return { value: text }
  },

  type(start) {
    if (!V.options.editable || this.editing) return
    const cell = this.anchor(this.sheet.state.from)
    const text = this.source(this.cell(cell.r, cell.c))
    const field = V.el('textarea', { class: 'cell-editor', rows: 1, spellcheck: 'false', 'aria-label': `Edit ${V.letters(cell.c)}${cell.r}` })
    field.value = start ?? text
    this.editing = { field, cell, text, sheet: this.sheet }
    this.visible({ r1: cell.r, c1: cell.c, r2: cell.r, c2: cell.c })
    this.pane.append(field)
    this.placeEditor()
    field.focus({ preventScroll: true })
    field.setSelectionRange(field.value.length, field.value.length)
    V.select(null)
    field.addEventListener('input', () => { this.input.value = field.value; this.placeEditor() })
    field.addEventListener('blur', () => this.commit())
    field.addEventListener('keydown', event => {
      event.stopPropagation()
      if (event.isComposing) return
      if (event.key === 'Escape') { event.preventDefault(); this.stop(); this.selected() }
      else if (event.key === 'Enter' && !event.altKey) { event.preventDefault(); this.commit(); this.move(cell.r + (event.shiftKey ? -1 : 1), cell.c); this.grid.focus() }
      else if (event.key === 'Tab') { event.preventDefault(); this.commit(); this.move(cell.r, cell.c + (event.shiftKey ? -1 : 1)); this.grid.focus() }
    })
  },

  placeEditor() {
    if (!this.editing) return
    const { field, cell } = this.editing
    const box = this.screen(this.merge(cell.r, cell.c) ?? { r1: cell.r, c1: cell.c, r2: cell.r, c2: cell.c }), view = this.grid.getBoundingClientRect()
    const lines = field.value.split('\n')
    const need = Math.max(...lines.map(line => this.measure(line, {}))) + 18
    const room = this.grid.clientWidth - (box.x - view.left) - 4
    Object.assign(field.style, {
      left: `${box.x - view.left - 1}px`, top: `${box.y - view.top - 1}px`, width: `${Math.max(box.w + 1, Math.min(need, Math.max(room, 60)))}px`,
      height: `${Math.max(box.h + 1, lines.length * 20 + 4)}px`, fontSize: `${11 * this.unit}px`
    })
  },

  stop() {
    const editing = this.editing
    this.editing = null
    editing?.field.remove()
    this.grid.focus({ preventScroll: true })
    queueMicrotask(V.resume)
  },

  commit() {
    // The formula bar holds its own pending text.
    if (this.bars && this.input.value !== this.bars.text) {
      this.write(this.bars.sheet, this.bars.cell, this.input.value)
      this.bars.text = this.input.value
    }
    if (!this.editing) return
    const { field, cell, text, sheet } = this.editing, value = field.value
    this.stop()
    if (value !== text) this.write(sheet, cell, value)
  },

  write(sheet, cell, text) {
    const name = V.letters(cell.c) + cell.r, change = this.value(text), old = sheet.cells[name]
    // Shown at once. The saved file replaces it with the real result.
    sheet.cells[name] = { ...old, f: change.formula?.slice(1), v: change.value, text: change.formula ? '…' : this.model.kind === 'csv' ? text : text.trim(),
      t: typeof change.value === 'number' ? 'n' : typeof change.value === 'boolean' ? 'b' : 's' }
    sheet.rows = Math.max(sheet.rows, cell.r)
    sheet.cols = Math.max(sheet.cols, cell.c)
    this.draw()
    V.post({ type: 'edit', changes: [{ at: `cells=${V.escape(sheet.name)}!${name}`, ...change }] })
  },

  /// Empties every cell of the area, whether or not its row has been read.
  clear(area) {
    const sheet = this.sheet, r2 = Math.min(area.r2, sheet.rows), c2 = Math.min(area.c2, sheet.cols)
    if (r2 < area.r1 || c2 < area.c1) return
    const names = Object.keys(sheet.cells).filter(name => {
      const at = V.corner(name)
      return at.r >= area.r1 && at.r <= r2 && at.c >= area.c1 && at.c <= c2
    })
    if (!names.length && !this.gap(sheet, area.r1, r2)) return
    if (r2 === area.r1 && c2 === area.c1) return this.write(sheet, { r: area.r1, c: area.c1 }, '')
    const count = (r2 - area.r1 + 1) * (c2 - area.c1 + 1)
    if (count > this.CLEAR_CELLS) {
      return V.post({ type: 'notice', text: `That is ${count.toLocaleString()} cells. Clear at most ${this.CLEAR_CELLS.toLocaleString()} at a time.` })
    }
    for (const name of names) delete sheet.cells[name]
    this.draw()
    const values = Array.from({ length: r2 - area.r1 + 1 }, () => Array(c2 - area.c1 + 1).fill(null))
    V.post({ type: 'edit', changes: [{ at: this.address({ ...area, r2, c2 }), values }] })
  },

  /// Copies the whole selection, reading the rows that are not here yet.
  take(event) {
    const sheet = this.sheet, { area } = sheet.state
    const end = Math.min(area.r2, sheet.rows), last = Math.min(end, area.r1 + this.COPY_ROWS - 1)
    const text = () => {
      const one = area.r1 === area.r2 && area.c1 === area.c2
      const table = this.table({ ...area, r2: last }, 4e6, sheet, !one)
      if (last < end || table.length >= 4e6) {
        V.post({ type: 'notice', text: `Copied only the first ${table.split('\n').length.toLocaleString()} rows. Select fewer rows to copy the rest.` })
      }
      return table
    }
    if (!this.gap(sheet, area.r1, last)) return event.clipboardData.setData('text/plain', text())
    this.load(sheet, area.r1, last).then(read => V.post(read
      ? { type: 'copy', text: text() }
      : { type: 'notice', text: 'Nothing was copied: some rows couldn’t be read.' }))
  },

  clipboard(event) {
    if (this.editing || !this.grid.contains(document.activeElement)) return
    event.preventDefault()
    const { area } = this.sheet.state
    if (event.type === 'copy') return this.take(event)
    if (!V.options.editable) return
    const text = event.clipboardData.getData('text/plain').replace(/\r\n?/g, '\n').replace(/\n$/, '')
    if (!text) return
    const rows = this.pasted(text)
    if (rows.length === 1 && rows[0].length === 1) return this.write(this.sheet, { r: area.r1, c: area.c1 }, rows[0][0])
    const width = Math.max(...rows.map(row => row.length))
    const values = rows.map(row => Array.from({ length: width }, (_, i) => { const next = this.value(row[i] ?? ''); return next.formula ?? next.value }))
    const target = { r1: area.r1, c1: area.c1, r2: area.r1 + rows.length - 1, c2: area.c1 + width - 1 }
    V.post({ type: 'edit', changes: [{ at: this.address(target), values }] })
  },

  /// Rows of a copied table. A cell in quotes may hold tabs and line breaks. A
  /// mark that opens no whole cell is part of the words.
  pasted(text) {
    if (!/[\t\n]/.test(text)) return [[text]]
    const rows = [[]], stop = /[\t\n]|$/g
    // Where the cell that opens at `at` closes, if it does.
    const closing = at => {
      for (let end = at; (end = text.indexOf('"', end + 1)) > 0; end++) if (text[end + 1] !== '"') return end + 1
      return 0
    }
    for (let at = 0; ;) {
      const quoted = text[at] === '"' && closing(at)
      const whole = quoted && (quoted === text.length || /[\t\n]/.test(text[quoted]))
      stop.lastIndex = at
      const end = whole ? quoted : stop.exec(text).index
      const all = text.slice(at, end), inside = all.slice(1, -1)
      rows.at(-1).push(whole && /[\t\n]/.test(inside) ? inside.replaceAll('""', '"') : all)
      at = end
      if (at >= text.length) return rows
      if (text[at++] === '\n') rows.push([])
    }
  },

  fromBar() {
    if (!V.options.editable) return
    this.bars = { sheet: this.sheet, cell: this.anchor(this.sheet.state.from), text: this.input.value }
    V.select(null)
  },
  barKey(event) {
    event.stopPropagation()
    if (event.isComposing) return
    if (event.key === 'Escape') { this.input.value = this.bars?.text ?? ''; this.bars = null; this.grid.focus() }
    if (event.key === 'Enter') this.grid.focus()
  },
  barBlur() {
    const bar = this.bars
    this.bars = null
    if (bar && this.input.value !== bar.text) this.write(bar.sheet, bar.cell, this.input.value)
    queueMicrotask(V.resume)
  },

  busy() { return !!(this.editing || this.bars) },

  // MARK: Places, marks and find

  locate: () => [],

  show(place) {
    if (!place.area) return place.text ? this.find(place.text, 1).count > 0 : false
    const index = place.sheet ? this.sheets.findIndex(sheet => sheet.name.toLowerCase() === place.sheet.toLowerCase()) : this.sheets.indexOf(this.sheet)
    if (index < 0) return false
    // The bar would keep the old cell's words: what was typed there is saved first.
    if (document.activeElement === this.input) this.input.blur()
    this.chart = null
    if (this.sheets[index] !== this.sheet) this.choose(index, true)
    const { r1, c1, r2, c2 } = place.area
    Object.assign(this.sheet.state, { from: { r: r1, c: c1 }, to: { r: r2, c: c2 } })
    this.span()
    // Leave some context above the place.
    const box = this.box(this.sheet.state.area), seen = this.screen(this.sheet.state.area)
    if (!seen.w || !seen.h || seen.h < Math.min(box.h, 40)) {
      this.grid.scrollTo({ top: Math.max(0, box.y - this.y(this.frozen.rows + 1) - this.grid.clientHeight * 0.25), left: this.grid.scrollLeft, behavior: 'instant' })
    }
    this.visible(this.sheet.state.area)
    this.flashed = true
    clearTimeout(this.fading)
    this.fading = setTimeout(() => { this.flashed = false; this.draw() }, 6000)
    this.selected(true)
    return true
  },

  mark() {
    const make = (item, key) => {
      const place = V.parse(item.at)
      const sheet = place.sheet ? this.sheets.find(one => one.name === place.sheet) : this.sheets[0]
      return place.area && sheet ? { sheet, area: place.area, [key]: item } : null
    }
    this.markers = [
      ...V.differences.map(item => make(item, 'change')), ...V.comments.filter(item => item.state !== 'resolved').map(item => make(item, 'comment'))
    ].filter(Boolean)
    for (const tab of this.tabs.children) {
      const sheet = this.sheets[Number(tab.dataset.index)]
      tab.classList.toggle('marked', this.markers.some(mark => mark.sheet === sheet))
    }
    this.draw()
  },

  search() {
    const wanted = this.found.query.toLowerCase()
    const hits = []
    for (const sheet of this.sheets) {
      if (sheet.hidden) continue
      const own = []
      for (const [name, cell] of Object.entries(sheet.cells)) {
        if (String(cell.text ?? cell.v ?? '').toLowerCase().includes(wanted) || cell.f?.toLowerCase().includes(wanted)) own.push(V.corner(name))
      }
      own.sort((a, b) => a.r - b.r || a.c - b.c)
      hits.push(...own.map(cell => ({ sheet, cell })))
    }
    this.found.hits = hits
    V.post({ type: 'found', count: hits.length, index: Math.min(this.found.index + 1, hits.length) })
  },

  /// The rest of a long sheet joins the results as it arrives.
  reach() {
    for (const sheet of this.sheets) {
      for (let row = 1; row <= Math.min(sheet.rows, 40000); row += 400) {
        if (!sheet.loaded.some(([a, b]) => row >= a && row <= b)) this.ask(sheet, row, Math.min(row + 399, sheet.rows))
      }
    }
  },

  /// Words still being looked for when the page was evicted. Nothing moves.
  refind(query, index) {
    this.found = { query, hits: [], index }
    this.search()
    const hit = this.found.hits[index]
    if (hit) this.found.current = `${hit.cell.r},${hit.cell.c}`
    this.reach()
    this.draw()
  },

  find(query, step) {
    if (!query) { this.found = null; this.draw(); return { count: 0, index: 0 } }
    if (this.found?.query !== query) {
      this.found = { query, hits: [], index: -1 }
      this.search()
      step = step || 1
      this.reach()
    }
    const { hits } = this.found
    if (!hits.length) return { count: 0, index: 0 }
    this.found.index = (this.found.index + step + hits.length) % hits.length
    const { sheet, cell } = hits[this.found.index]
    this.found.current = `${cell.r},${cell.c}`
    if (sheet !== this.sheet) this.choose(this.sheets.indexOf(sheet), true)
    Object.assign(sheet.state, { from: cell, to: cell })
    this.span()
    this.visible(sheet.state.area)
    this.selected(true)
    return { count: hits.length, index: this.found.index + 1 }
  },

  position() {
    const { area } = this.sheet.state
    return { at: this.address(area), label: this.sheets.length > 1 ? `${this.sheet.name} · ${this.range(area)}` : this.range(area) }
  }
}
