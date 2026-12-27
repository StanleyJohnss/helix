'use strict'
// The shared part of the document page: places, selection, find, marks and
// the message contract with Swift. Each format registers a view in V.views.
// Document content reaches the page only as text nodes and attributes.

const V = {
  views: {},
  view: null,
  model: null,
  options: {},
  theme: { dark: false },
  scale: null,
  comments: [],
  differences: [],
  stage: document.getElementById('stage'),
  PT: 4 / 3,

  post(message) {
    if (message.type === 'edit') {
      // The version on screen, which the change was made to.
      message.version = V.version
      message.load = V.options.load
      // Saving it brings a newer load than any that is waiting.
      V.later = null
    }
    // Rows that arrive after a newer load belong to the older sheet.
    if (message.type === 'cells') message.load = V.options.load
    const handler = window.webkit?.messageHandlers?.workspace
    if (handler) handler.postMessage(message)
    else window.dispatchEvent(new CustomEvent('workspace', { detail: message }))
  },

  el(tag, attrs, ...children) {
    const svg = V.SVG.has(tag)
    const node = svg ? document.createElementNS('http://www.w3.org/2000/svg', tag) : document.createElement(tag)
    for (const [key, value] of Object.entries(attrs ?? {})) {
      if (value === undefined || value === null || value === false) continue
      if (key === 'class') node.setAttribute('class', value)
      else if (key === 'style') {
        for (const [name, part] of Object.entries(value)) {
          if (part === undefined || part === null) continue
          if (name.startsWith('--')) node.style.setProperty(name, part)
          else node.style[name] = part
        }
      } else if (key.startsWith('on')) node.addEventListener(key.slice(2), value)
      else node.setAttribute(key, value === true ? '' : value)
    }
    node.append(...children.flat(Infinity).filter(child => child !== null && child !== undefined && child !== false))
    return node
  },
  SVG: new Set(['svg', 'g', 'path', 'rect', 'circle', 'line', 'polyline', 'polygon', 'text', 'title', 'ellipse']),

  /// WebKit keeps pictures by address, so new contents need a new one.
  media: name => `helix-media://document/${encodeURIComponent(name)}?${V.options.pictures ?? 0}`,
  clamp: (value, low, high) => Math.min(high, Math.max(low, value)),
  plural: (count, word) => `${count.toLocaleString()} ${word}${count === 1 ? '' : 's'}`,

  /// `p=12&text=…` as an object. `cells` splits into a sheet and two corners.
  /// Links arrive decoded: quoted text comes last and a sheet's name may hold `&`.
  parse(at) {
    const place = {}
    const [, rest, quote] = /^#?(.*?)(?:(?:^|&|(?<=^#))text=(.*))?$/s.exec(String(at ?? ''))
    let last = null
    for (const part of rest.split('&')) {
      const [, key, value] = /^(page|rect|p|cells?|slide|shape|line|header|footer|note)=(.*)$/s.exec(part) ?? []
      if (key) place[last = key] = value
      else if (last) place[last] += '&' + part
    }
    if (quote !== undefined) place.text = quote
    for (const key in place) {
      try { place[key] = decodeURIComponent(place[key]) } catch { /* Plain text with a percent sign. */ }
    }
    const range = value => {
      const ends = value.split('-').map(Number)
      const [a, b] = [ends[0], ends[1] ?? ends[0]]
      return a > 0 && b > 0 ? [Math.min(a, b), Math.max(a, b)] : null
    }
    for (const key of ['p', 'line', 'slide', 'page']) if (place[key]) place[key] = range(place[key])
    for (const key of ['header', 'footer', 'note']) if (place[key]) place[key] = Number(place[key])
    if (place.cell) place.cell = place.cell.split(',').map(Number)
    if (place.rect) {
      const [x, y, w, h] = place.rect.split(',').map(Number)
      place.rect = [x, y, w, h].every(Number.isFinite) ? { x, y, w, h } : undefined
    }
    if (place.cells) {
      const split = place.cells.lastIndexOf('!')
      const name = split < 0 ? '' : place.cells.slice(0, split)
      const quoted = /^'(.*)'$/s.exec(name)
      place.sheet = quoted ? quoted[1].replaceAll("''", "'") : name
      const [a, b] = place.cells.slice(split + 1).split(':').map(V.corner)
      if (a) {
        const end = b ?? a
        place.area = { r1: Math.min(a.r, end.r), c1: Math.min(a.c, end.c), r2: Math.max(a.r, end.r), c2: Math.max(a.c, end.c) }
      }
    }
    return place
  },
  corner(name) {
    const match = /^\$?([a-z]{1,3})\$?(\d+)$/i.exec(name.trim())
    if (!match) return null
    let column = 0
    for (const letter of match[1].toUpperCase()) column = column * 26 + letter.charCodeAt(0) - 64
    return { r: Number(match[2]), c: column }
  },
  letters(column) {
    let name = ''
    for (; column > 0; column = Math.floor((column - 1) / 26)) name = String.fromCharCode(65 + (column - 1) % 26) + name
    return name
  },
  escape: text => encodeURIComponent(text).replace(/[()']/g, c => '%' + c.charCodeAt(0).toString(16).toUpperCase()),

  // MARK: Color

  /// Office colors assume white paper. On a dark page keep the hue and mirror
  /// the lightness, so black text turns light and a pale fill turns deep.
  color(value, role) {
    if (!value || !/^#[0-9a-f]{6}$/i.test(value)) return undefined
    if (!V.theme.dark) return value
    const [r, g, b] = [1, 3, 5].map(i => parseInt(value.slice(i, i + 2), 16) / 255)
    const high = Math.max(r, g, b), low = Math.min(r, g, b), span = high - low
    const light = (high + low) / 2
    let hue = 0
    if (span) hue = high === r ? ((g - b) / span + 6) % 6 : high === g ? (b - r) / span + 2 : (r - g) / span + 4
    const full = span ? span / (1 - Math.abs(2 * light - 1)) : 0
    const next = role === 'fill' ? 0.13 + (1 - light) * 0.34 : V.clamp(1 - light * 0.8, 0.62, 0.95)
    return `hsl(${Math.round(hue * 60)} ${Math.round(full * (role === 'fill' ? 45 : 85))}% ${Math.round(next * 100)}%)`
  },

  // MARK: Runs shared by Word and PowerPoint

  runs(runs, { paper = true, unit = 'var(--pt)' } = {}) {
    return (runs ?? []).map(run => {
      if (run.img) {
        const width = run.img.w ? `calc(${run.img.w} * ${unit})` : undefined
        return V.el('img', {
          src: V.media(run.img.src), alt: run.img.alt ?? '', draggable: 'false', 'data-mark': run.mark,
          style: { width, aspectRatio: run.img.w && run.img.h ? `${run.img.w} / ${run.img.h}` : undefined }
        })
      }
      const style = {
        fontWeight: run.b ? 650 : undefined,
        fontStyle: run.i ? 'italic' : undefined,
        textDecoration: [run.u && 'underline', run.s && 'line-through'].filter(Boolean).join(' ') || undefined,
        color: paper ? V.color(run.color) : run.color,
        backgroundColor: paper ? V.color(run.hl, 'fill') : run.hl,
        fontSize: run.size ? `calc(${run.size} * ${unit})` : undefined,
        fontFamily: run.code ? 'var(--mono)' : run.font ? `"${run.font.replace(/["\\]/g, '')}", var(--font)` : undefined
      }
      const text = run.t ?? ''
      const tag = run.link ? 'a' : run.sup ? 'sup' : run.sub ? 'sub' : 'span'
      return V.el(tag, { style, href: run.link, class: run.code ? 'code' : undefined, title: run.link, 'data-mark': run.mark }, text)
    })
  },

  // MARK: Lifecycle

  // Most document pages will never need a data grid. Load its local assets once,
  // only on demand, and leave a newer document alone if it got here first.
  prepareData(model, options) {
    V.commit()
    V.view?.close?.()
    V.view = V.model = null
    V.options = options
    V.stage.replaceChildren(V.el('div', { class: 'empty' }, 'Opening Data Studio…'))
    const asset = (tag, attrs) => new Promise((resolve, reject) => {
      document.head.append(V.el(tag, { ...attrs, onload: resolve, onerror: reject }))
    })
    V.dataAssets ??= Promise.all([asset('link', { rel: 'stylesheet', href: 'data.css' }), asset('script', { src: 'data.js' })])
    V.dataAssets.then(() => {
      V.dataReady = true
      if (V.options === options) V.load(model, options)
    }, () => {
      V.dataAssets = null
      if (V.options === options) V.stage.replaceChildren(V.el('div', { class: 'empty' }, 'Couldn’t load Data Studio. Try Reload.'))
    })
  },

  load(model, options = {}) {
    if (model.kind === 'data' && !V.dataReady) return V.prepareData(model, options)
    const again = V.model && V.model.kind === model.kind && V.view
    if (again && !options.at) {
      // The user's own save coming back: the page already shows it.
      if (!options.reset && V.view.keeps?.(model, options)) return V.adopt(model, options)
      // An open editor is not pulled from under the keys.
      if (V.editor || V.view.busy?.()) { V.later = [model, options]; return }
    }
    V.commit()
    V.later = null
    const focus = again ? V.focused() : null
    // What an evicted page of this tab showed.
    const saved = options.saved
    if (options.scale) V.scale = options.scale === 1 ? null : options.scale
    const kept = saved ? saved.view ?? null
      : again && !options.at ? V.view.keep?.() ?? { top: V.stage.scrollTop, left: V.stage.scrollLeft } : null
    V.editor?.cancel()
    V.view?.close?.()
    V.model = model
    V.options = options
    V.version = options.version
    if (options.theme) V.theme = options.theme
    V.paint()
    V.clearFind()
    V.stage.replaceChildren()
    V.stage.className = ''
    V.stage.removeAttribute('style')
    V.marks = null
    V.selected = null
    const kind = { xlsx: 'sheet', csv: 'sheet', data: 'data', docx: 'word', pptx: 'slides', text: 'text', image: 'image' }[model.kind]
    V.view = V.views[kind]
    if (!V.view) throw new Error('Unknown document kind')
    V.stage.dataset.kind = kind
    V.view.open(model, options, kept)
    V.comments = options.comments ?? (again ? V.comments : [])
    if (!again) V.differences = []
    V.mark()
    if (saved) V.restore(saved, options.at)
    if (options.at) V.show(options.at)
    else if (kept && !V.view.keep) V.stage.scrollTo({ top: kept.top, left: kept.left, behavior: 'instant' })
    focus?.()
    V.report(true)
    V.editingChanged()
  },

  /// Takes a newer model of what is already on screen, without redrawing it.
  adopt(model, options) {
    V.later = null
    V.model = model
    V.options = options
    V.version = options.version
    V.comments = options.comments ?? V.comments
    V.differences = []
    // A retained tab may first see a changed theme in the save receipt.
    if (options.theme && Object.keys(options.theme).some(key => options.theme[key] !== V.theme[key])) {
      V.setTheme(options.theme)
    } else V.mark()
    V.report(true)
  },

  commit() {
    V.editor?.commit()
    V.view?.commit?.()
  },

  // MARK: Eviction

  /// Saves typed words and describes what is on screen, for a later page of
  /// the same tab. Null while something here can't be described.
  snapshot() {
    V.commit()
    if (V.editor || V.view?.editing || V.view?.waiters?.length) return null
    if (!V.view) return {}
    const path = node => {
      const steps = []
      for (let at = node; at !== V.stage; at = at.parentNode) steps.unshift(Array.prototype.indexOf.call(at.parentNode.childNodes, at))
      return steps
    }
    const found = V.view.found ?? V.found
    const out = {
      view: V.view.keep?.(), top: V.stage.scrollTop, left: V.stage.scrollLeft, selected: !!V.selected,
      found: found && { query: found.query, index: found.index }
    }
    // The first thing at the top edge: heights above it may be estimates.
    const stage = V.stage.getBoundingClientRect()
    const first = document.elementFromPoint(stage.left + stage.width / 2, stage.top + 8)
    if (first && first !== V.stage && V.stage.contains(first) && !first.closest('.grid')) {
      out.anchor = { path: path(first), offset: first.getBoundingClientRect().top - stage.top }
    }
    const range = getSelection()
    if (range.rangeCount && !range.isCollapsed && V.stage.contains(range.anchorNode) && V.stage.contains(range.focusNode)) {
      out.range = [path(range.anchorNode), range.anchorOffset, path(range.focusNode), range.focusOffset]
    }
    const field = V.view.field
    if (field && field === document.activeElement) out.field = [field.selectionStart, field.selectionEnd]
    if (V.view.picked?.isConnected) out.picked = path(V.view.picked)
    if (V.view.area) out.area = V.view.area
    return out
  },

  /// `asked` is a place to show instead of the saved scroll.
  restore(saved, asked) {
    const at = steps => steps.reduce((node, i) => node?.childNodes[i], V.stage)
    let moved = !!asked
    const stop = () => { moved = true }
    for (const name of ['wheel', 'pointerdown', 'keydown']) document.addEventListener(name, stop, { once: true, capture: true })
    // Again once pictures have their size, unless the reader has moved on.
    const scroll = () => {
      if (moved) return
      V.stage.scrollTo({ top: saved.top, left: saved.left, behavior: 'instant' })
      const node = saved.anchor && at(saved.anchor.path)
      if (node?.getBoundingClientRect) {
        V.stage.scrollTop += node.getBoundingClientRect().top - V.stage.getBoundingClientRect().top - saved.anchor.offset
      }
    }
    const area = () => {
      if (!saved.area) return
      V.view.area = saved.area
      V.view.draw()
      if (saved.selected) V.view.cleared()
    }
    if (saved.found && V.view.refind) V.view.refind(saved.found.query, saved.found.index)
    else if (saved.found?.query) {
      const ranges = V.matches(saved.found.query)
      V.found = { query: saved.found.query, ranges, index: Math.min(saved.found.index, ranges.length - 1) }
      if (ranges.length) {
        CSS.highlights.set('found', new Highlight(...ranges))
        if (V.found.index >= 0) CSS.highlights.set('current', Object.assign(new Highlight(ranges[V.found.index]), { priority: 1 }))
      }
    }
    if (saved.field && V.view.field) {
      V.view.field.focus({ preventScroll: true })
      V.view.field.setSelectionRange(...saved.field)
      if (saved.selected) V.view.cleared?.()
    }
    if (saved.range) {
      const [a, from, b, to] = saved.range
      const start = at(a), end = at(b)
      if (start && end) {
        try { getSelection().setBaseAndExtent(start, from, end, to) } catch { /* The words have changed. */ }
      }
    }
    const picked = saved.picked && at(saved.picked)
    if (picked) {
      V.view.picked = picked
      picked.classList.add('picked')
      if (saved.selected) V.view.cleared()
    }
    scroll()
    area()
    for (const image of V.stage.querySelectorAll('img')) {
      if (!image.complete) image.addEventListener('load', () => { scroll(); area() }, { once: true })
    }
    setTimeout(scroll, 60)
    // A sheet names its cell again, also when the bar had been closed.
    if (!saved.selected) V.select(null)
  },

  /// Runs a load that waited for an editor to close.
  resume() {
    if (!V.later || V.editor || V.view.busy?.()) return
    const [model, options] = V.later
    V.later = null
    V.load(model, options)
  },

  /// Where the keyboard is, as a way to put it back after a redraw.
  focused() {
    const node = document.activeElement
    if (!node || node === V.stage || !V.stage.contains(node)) return null
    const path = []
    for (let at = node; at !== V.stage; at = at.parentElement) path.unshift([...at.parentElement.children].indexOf(at))
    const { tagName, selectionStart: from, selectionEnd: to } = node
    return () => {
      const next = path.reduce((at, i) => at?.children[i], V.stage)
      if (next?.tagName !== tagName) return
      next.focus({ preventScroll: true })
      if (typeof from === 'number') next.setSelectionRange(Math.min(from, next.value.length), Math.min(to, next.value.length))
    }
  },

  /// Tells the app whether ⌘Z has typing to take back.
  editingChanged() {
    const node = document.activeElement
    const on = !!node && (node.isContentEditable || node.matches('textarea, input') && !node.readOnly)
    if (on === !!V.typing) return
    V.typing = on
    V.post({ type: 'editing', on })
  },

  paint() {
    const root = document.documentElement, theme = V.theme
    root.style.colorScheme = theme.dark ? 'dark' : 'light'
    root.classList.toggle('dark', !!theme.dark)
    root.classList.toggle('still', !!theme.reduceMotion)
    root.classList.toggle('contrast', !!theme.contrast)
    for (const [key, value] of Object.entries(theme)) {
      if (typeof value === 'string') root.style.setProperty('--' + key, value)
    }
    if (theme.size) root.style.setProperty('--size', theme.size + 'px')
    if (!V.view) V.options.theme = theme
    else if (V.view.load === V.options.load) V.view.themeChanged?.()
  },

  setTheme(theme) {
    const dark = V.theme.dark
    V.theme = theme
    V.options.theme = theme
    // A redraw waiting on an active editor must keep the latest appearance.
    if (V.later) V.later[1].theme = theme
    V.paint()
    // Office colors are resolved while drawing. Retained text can reflow
    // without resizing the stage, so reposition its marks after changing CSS.
    if (V.view && !V.later && dark !== theme.dark && !V.view.keeps) {
      V.load(V.model, { ...V.options, at: undefined, comments: V.comments })
    } else V.mark()
  },

  zoom(scale) {
    V.scale = scale || null
    const place = V.view?.keep ? null : V.top()
    V.view?.resize?.()
    if (place) V.view.reveal(V.view.locate(V.parse(place)), true)
    V.mark()
  },

  // MARK: Places

  top: () => V.view?.position?.()?.at,

  show(at) {
    if (!V.view) { V.options.at = at; return true }
    const place = V.parse(at)
    if (V.view.show) return V.view.show(place)
    const nodes = V.view.locate(place)
    let range = place.text ? V.quote(place.text, nodes, place) : null
    if (!nodes.length && !range) return false
    const target = range ? [range] : nodes
    V.view.reveal(target)
    V.flash(target)
    return true
  },

  /// Words can wrap over runs and lines, so compare without whitespace.
  /// Words that moved away from their place are looked for around it.
  quote(text, nodes, place) {
    const wanted = text.replace(/\s+/g, '').toLowerCase()
    if (!wanted) return null
    // Without its block, the place is before the next one or after the last.
    let near = nodes[0], past = false
    if (!near) {
      const [selector, key, at] = place.p ? ['.body > [data-i]', 'i', place.p[0]]
        : place.line ? ['[data-line]', 'line', place.line[0]] : place.slide ? ['[data-slide]', 'slide', place.slide[0]] : []
      let all = selector ? [...V.stage.querySelectorAll(selector)] : []
      // Rows of source text carry no number: a missing one is past the end.
      if (place.line && V.view.source) all = [...V.view.blocks()].slice(-1)
      near = all.find(node => parseInt(node.dataset[key]) >= at)
      if (!near && all.length) [near, past] = [all.at(-1), true]
    }
    const follows = node => {
      const position = near.compareDocumentPosition(node)
      return position & Node.DOCUMENT_POSITION_FOLLOWING && !(past && position & Node.DOCUMENT_POSITION_CONTAINED_BY)
    }
    const search = roots => {
      const map = [], parts = []
      let start = null
      for (const root of roots) {
        const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT)
        for (let node; (node = walker.nextNode());) {
          if (node.parentElement.closest('[data-skip]')) continue
          if (start === null && near && follows(node)) start = parts.length
          for (let i = 0; i < node.length; i++) {
            const c = node.data[i]
            if (/\s/.test(c)) continue
            // Some letters change length in lower case.
            parts.push(c.toLowerCase().slice(0, 1))
            map.push([node, i])
          }
        }
      }
      if (past) start ??= parts.length
      const all = parts.join(''), before = start ? all.lastIndexOf(wanted, start - 1) : -1
      let found = all.indexOf(wanted, start ?? 0)
      if (found < 0 || (before >= 0 && (past || start - before - wanted.length < found - start))) found = before
      if (found < 0) return null
      const range = document.createRange()
      range.setStart(...map[found])
      const [node, offset] = map[found + wanted.length - 1]
      range.setEnd(node, offset + 1)
      return range
    }
    return (nodes.length ? search(nodes) : null) ?? search([V.stage])
  },

  flash(targets) {
    V.stage.querySelectorAll('.here').forEach(node => node.classList.remove('here'))
    const ranges = targets.filter(target => target instanceof Range)
    CSS.highlights.delete('place')
    if (ranges.length) CSS.highlights.set('place', new Highlight(...ranges))
    for (const node of targets) if (node instanceof Element) node.classList.add('here')
    clearTimeout(V.fading)
    V.fading = setTimeout(() => {
      CSS.highlights.delete('place')
      V.stage.querySelectorAll('.here').forEach(node => node.classList.remove('here'))
    }, 6000)
  },

  /// Scroll only when the place is not comfortably visible.
  reveal(targets, exact) {
    const box = V.bounds(targets)
    if (!box) return
    const view = V.stage.getBoundingClientRect()
    if (!exact && box.top > view.top + 24 && box.bottom < view.bottom - 48) return
    const lift = exact ? 0 : Math.max(24, Math.min(view.height * 0.28, (view.height - box.height) / 2))
    V.stage.scrollTo({
      top: V.stage.scrollTop + box.top - view.top - lift,
      left: V.stage.scrollLeft + Math.min(0, box.left - view.left - 24),
      behavior: exact || V.theme.reduceMotion ? 'instant' : 'smooth'
    })
  },

  bounds(targets) {
    let box = null
    for (const target of targets) {
      let r = target.getBoundingClientRect()
      // WebKit gives no box inside a row it has not painted, so take the row.
      if (!r.width && !r.height && target instanceof Range) r = target.startContainer.parentElement?.closest('.row')?.getBoundingClientRect() ?? r
      if (!r.width && !r.height) continue
      box = box ? { left: Math.min(box.left, r.left), top: Math.min(box.top, r.top), right: Math.max(box.right, r.right), bottom: Math.max(box.bottom, r.bottom) }
        : { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
    }
    if (box) { box.width = box.right - box.left; box.height = box.bottom - box.top }
    return box
  },

  rect(box) {
    return { x: Math.round(box.left), y: Math.round(box.top), w: Math.round(box.width), h: Math.round(box.height) }
  },

  // MARK: Selection

  select(selection) {
    if (!selection) {
      if (V.selected) V.post({ type: 'selection', at: null })
      V.selected = null
      return
    }
    const key = JSON.stringify(selection)
    if (V.selected === key) return
    V.selected = key
    V.post({ type: 'selection', ...selection })
  },

  textSelection() {
    const selection = getSelection()
    if (!selection.rangeCount || selection.isCollapsed) return null
    const range = selection.getRangeAt(0)
    if (!V.stage.contains(range.commonAncestorContainer)) return null
    const text = selection.toString().trim()
    const at = text && V.view.place?.(range)
    if (!at) return null
    return { at, text: text.slice(0, 20000), rect: V.rect(V.bounds([range]) ?? range.getBoundingClientRect()) }
  },

  // MARK: Position

  report(now) {
    clearTimeout(V.reporting)
    V.reporting = setTimeout(() => {
      const position = V.view?.position?.()
      const key = JSON.stringify(position)
      if (!position || key === V.reported) return
      V.reported = key
      V.post({ type: 'position', ...position })
    }, now ? 0 : 120)
  },

  // MARK: Find

  find(query, step = 0) {
    if (V.view.find) return V.view.find(query, step)
    if (query !== V.found?.query || !V.found.ranges.every(range => range.startContainer.isConnected)) {
      V.found = { query, ranges: V.matches(query), index: -1 }
      step = step || 1
    }
    const found = V.found
    CSS.highlights.delete('found')
    CSS.highlights.delete('current')
    if (!found.ranges.length) return { count: 0, index: 0 }
    if (found.index < 0) {
      const top = V.stage.getBoundingClientRect().top
      const next = found.ranges.findIndex(range => V.bounds([range])?.bottom > top)
      found.index = next < 0 ? 0 : next
    } else found.index = (found.index + step + found.ranges.length) % found.ranges.length
    CSS.highlights.set('found', new Highlight(...found.ranges))
    CSS.highlights.set('current', Object.assign(new Highlight(found.ranges[found.index]), { priority: 1 }))
    V.view.reveal([found.ranges[found.index]])
    return { count: found.ranges.length, index: found.index + 1 }
  },

  matches(query) {
    const wanted = query.toLowerCase(), ranges = []
    if (!wanted) return ranges
    // One block at a time: a match can span runs but not paragraphs.
    for (const block of V.view.blocks()) {
      const nodes = [], walker = document.createTreeWalker(block, NodeFilter.SHOW_TEXT)
      let text = ''
      for (let node; (node = walker.nextNode());) {
        if (node.parentElement.closest('[data-skip]')) continue
        nodes.push([text.length, node])
        text += node.data
      }
      const lower = text.toLowerCase()
      if (lower.length !== text.length) continue
      const point = offset => {
        let low = 0, high = nodes.length - 1
        while (low < high) {
          const middle = (low + high + 1) >> 1
          if (nodes[middle][0] <= offset) low = middle
          else high = middle - 1
        }
        return [nodes[low][1], offset - nodes[low][0]]
      }
      for (let from = lower.indexOf(wanted); from >= 0; from = lower.indexOf(wanted, from + wanted.length)) {
        const range = document.createRange()
        range.setStart(...point(from))
        const [node, offset] = point(from + wanted.length - 1)
        range.setEnd(node, offset + 1)
        ranges.push(range)
        if (ranges.length === 5000) return ranges
      }
    }
    return ranges
  },

  clearFind() {
    V.found = null
    CSS.highlights.delete('found')
    CSS.highlights.delete('current')
  },

  // MARK: Comments and changes

  /// Marks live in one layer above the document, so they never move its text.
  mark() {
    if (V.view?.mark) return V.view.mark()
    V.marks?.remove()
    CSS.highlights.delete('comment')
    if (!V.view || !(V.comments.length || V.differences.length)) return
    const layer = V.marks = V.el('div', { id: 'marks', 'data-skip': true })
    const base = V.stage.getBoundingClientRect()
    const left = V.stage.scrollLeft - base.left, top = V.stage.scrollTop - base.top
    const quotes = [], taken = []
    V.differences.forEach((change, index) => {
      const nodes = V.view.locate(V.parse(change.at))
      const box = V.bounds(nodes)
      if (!box) return
      layer.append(V.el('button', {
        class: `change ${change.change}`, title: V.changeLabel(change), 'aria-label': V.changeLabel(change),
        style: { left: `${box.left + left - 10}px`, top: `${box.top + top}px`, height: `${Math.max(box.height, 4)}px` },
        onclick: () => V.post({ type: 'change', index })
      }))
    })
    for (const comment of V.comments) {
      if (comment.state === 'resolved') continue
      const place = V.parse(comment.at), nodes = V.view.locate(place)
      const range = comment.quote ? V.quote(comment.quote, nodes, place) : null
      if (range) quotes.push(range)
      const box = V.bounds(range ? [range] : nodes)
      if (!box) continue
      const edge = V.view.edge?.(nodes) ?? box.right
      let y = box.top + top
      while (taken.some(other => Math.abs(other - y) < 24)) y += 24
      taken.push(y)
      layer.append(V.pin(comment, { left: `${Math.min(edge + left + 6, V.stage.scrollWidth - 28)}px`, top: `${y}px` }))
    }
    if (quotes.length) CSS.highlights.set('comment', new Highlight(...quotes))
    V.stage.append(layer)
  },

  pin(comment, style) {
    return V.el('button', {
      class: `pin ${comment.state ?? 'draft'}`, style, title: comment.text, 'data-skip': true,
      'aria-label': `Comment: ${comment.text}`,
      onclick: event => {
        event.stopPropagation()
        V.post({ type: 'comment', id: comment.id, rect: V.rect(event.currentTarget.getBoundingClientRect()) })
      }
    }, comment.count > 1 ? String(comment.count) : '')
  },

  changeLabel: change => change.label || { changed: 'Changed', added: 'Added', removed: 'Removed' }[change.change],

  // MARK: Editing

  /// Edits one block of text in place. Return applies it, Escape restores it.
  /// `text` names each of the `objects` by its mark, and they stay whole.
  edit(node, { at, text, multiline, done, objects = [] }) {
    if (!V.options.editable || V.editor) return
    const before = [...node.childNodes]
    node.replaceChildren(text)
    node.contentEditable = 'plaintext-only'
    node.spellcheck = true
    node.classList.add('editing')
    node.focus()
    const opened = node.innerText
    if (objects.length) {
      let rest = text
      const parts = objects.flatMap(([object, at]) => {
        const start = at - (text.length - rest.length), words = rest.slice(0, start)
        rest = rest.slice(start + object.dataset.mark.length)
        const copy = object.cloneNode(true)
        copy.contentEditable = 'false'
        return [words, copy]
      })
      node.replaceChildren(...parts, rest)
    }
    getSelection().selectAllChildren(node)
    getSelection().collapseToEnd()
    V.select(null)
    const finish = apply => {
      if (V.editor !== editor) return
      V.editor = null
      node.removeEventListener('blur', commit)
      node.removeEventListener('keydown', key)
      for (const object of node.querySelectorAll('[data-mark]')) object.replaceWith(object.dataset.mark)
      // Read while spaces are still kept as typed.
      const typed = node.innerText
      // An empty last line needs a break of its own, unless the text ended in one.
      const value = typed === opened ? text : text.endsWith('\n') ? typed : typed.replace(/\n$/, '')
      node.contentEditable = 'false'
      node.removeAttribute('contenteditable')
      node.classList.remove('editing')
      V.editingChanged()
      queueMicrotask(V.resume)
      if (!apply || value === text) return node.replaceChildren(...before)
      done?.(value)
      V.post({ type: 'edit', changes: [{ at, text: value }] })
    }
    const commit = () => finish(true)
    const key = event => {
      event.stopPropagation()
      if (event.isComposing) return
      if (event.key === 'Escape') { event.preventDefault(); finish(false) }
      if (event.key === 'Enter' && (event.metaKey || !(multiline || event.shiftKey))) { event.preventDefault(); finish(true) }
    }
    const editor = V.editor = { cancel: () => finish(false), commit }
    node.addEventListener('blur', commit)
    node.addEventListener('keydown', key)
  }
}

window.workspace = {
  load: (model, options) => V.load(model, options),
  show(at, source) {
    if (source && V.model?.markdown) V.view.mode(true)
    return V.show(at)
  },
  focusSource: () => V.view?.focusSource?.(),
  theme: theme => V.setTheme(theme),
  comments: list => { V.comments = list ?? []; V.mark() },
  changes: list => { V.differences = list ?? []; V.mark() },
  find: (query, step) => V.find(query, step),
  zoom: scale => V.zoom(scale),
  cells: (sheet, payload) => V.view?.cells?.(sheet, payload),
  data: response => V.view?.receive?.(response),
  focusDataFilter: () => V.view?.focusFilter?.(),
  commit: () => V.commit(),
  snapshot: () => V.snapshot()
}

document.addEventListener('focusin', () => V.editingChanged())
document.addEventListener('focusout', () => setTimeout(V.editingChanged))

document.addEventListener('selectionchange', () => {
  clearTimeout(V.selecting)
  V.selecting = setTimeout(() => {
    // Wait for the end of a drag so the bar does not chase the pointer.
    if (V.pressed || V.editor || V.view?.ownSelection) return
    const next = V.textSelection()
    if (next) V.select(next)
    else V.view?.cleared ? V.view.cleared() : V.select(null)
  }, 90)
})
document.addEventListener('pointerdown', () => { V.pressed = true }, true)
document.addEventListener('pointerup', () => {
  V.pressed = false
  document.dispatchEvent(new Event('selectionchange'))
}, true)
document.addEventListener('pointercancel', () => { V.pressed = false }, true)

document.addEventListener('click', event => {
  const link = event.target.closest?.('a[href]')
  if (!link) return
  event.preventDefault()
  if (!V.editor && getSelection().isCollapsed) V.post({ type: 'link', url: link.getAttribute('href') })
})
for (const name of ['dragover', 'drop']) document.addEventListener(name, event => event.preventDefault())
document.addEventListener('contextmenu', event => {
  if (V.editor || event.target.closest?.('textarea, input')) return
  event.preventDefault()
  if (V.selected) V.post({ type: 'menu', ...JSON.parse(V.selected) })
})
V.stage.addEventListener('scroll', () => {
  V.report()
  if (V.selected && !V.view.ownSelection) {
    const next = V.textSelection()
    if (next) V.select(next)
  }
}, { passive: true })
new ResizeObserver(() => {
  if (!V.view) return
  V.view.resize?.()
  V.mark()
}).observe(V.stage)
