'use strict'
// Data Studio is read-only. The service owns the index and the SQL connection.
// Each view keeps just a few windows of rows and the state needed after eviction.

{
  const { el, clamp, plural } = V
  const pageSize = 128
  const button = (label, title, click, attrs = {}) =>
    el('button', { title, 'aria-label': title, onclick: click, ...attrs }, label)
  const icon = path => el('svg', { viewBox: '0 0 16 16', width: 15, height: 15, 'aria-hidden': 'true',
    fill: 'none', stroke: 'currentColor', 'stroke-width': 1.4, 'stroke-linecap': 'round', 'stroke-linejoin': 'round' },
  el('path', { d: path }))
  const option = (value, label) => el('option', { value }, label)
  const text = value => value == null ? 'NULL' : String(value)
  const count = n => n.toLocaleString()
  const indexList = (a, b) => Array.from({ length: Math.max(0, b - a + 1) }, (_, i) => a + i)
  const delimited = kind => ['csv', 'tsv'].includes(kind)
  const sqlite = kind => ['sqlite', 'sqlite3', 'db'].includes(kind)

  class DataStudio {
    ownSelection = true
    next = 0
    pending = new Map()
    columns = []
    total = 0

    constructor(model, options, kept) {
      this.load = options.load
      this.format = model.format
      this.table = kept?.table
      this.header = kept?.header
      this.filters = kept?.filters ?? {}
      this.sort = kept?.sort ?? []
      this.sql = kept?.sql ?? ''
      this.restoring = kept
      const tools = el('div', { class: 'data-tools' },
        el('div', { class: 'data-filter' },
          this.scope = el('select', { 'aria-label': 'Filter by column', title: 'Filter by column',
            onchange: () => this.changeScope() }, option('*', 'All columns')),
          this.search = el('input', { type: 'search', placeholder: 'Filter rows', 'aria-label': 'Filter rows',
            title: 'Filter rows (⌘F)', autocomplete: 'off', spellcheck: 'false',
            oninput: event => { if (!event.isComposing) this.filter() },
            oncompositionend: () => this.filter(),
            onkeydown: event => {
              if (!event.isComposing && event.key === 'Enter') this.filter(true)
            } })),
        this.sqlToggle = button('SQL', 'SQL editor', () => this.showSQL(this.sqlBox.hidden)),
        this.profileToggle = button([icon('M2 13h12 M4 10V7 M8 10V3 M12 10V5'), el('span', {}, 'Profile')],
          'Column profile', () => this.showProfile(this.panel.hidden), { class: 'data-profile-toggle' }))
      this.search.value = this.filters['*'] ?? ''
      this.chips = el('div', { class: 'data-chips', hidden: true })
      this.sqlBox = el('div', { class: 'data-query', hidden: true },
        this.editor = el('textarea', { 'aria-label': 'Read-only SQL query', spellcheck: 'false', rows: 3,
          placeholder: 'SELECT …', onkeydown: event => {
            if (event.key === 'Enter' && event.metaKey && !event.isComposing) { event.preventDefault(); this.runSQL() }
          } }),
        el('div', { class: 'data-query-actions' },
          button('Run', 'Run query (⌘Return)', () => this.runSQL(), { class: 'data-primary' }),
          this.back = button('Table', 'Show the original table', () => { this.sql = ''; this.reset() })))
      this.editor.value = kept?.draft ?? this.sql
      this.panel = el('section', { class: 'data-profile', hidden: true, 'aria-label': 'Column profile' },
        el('div', { class: 'data-profile-title' },
          this.profileColumn = el('select', { 'aria-label': 'Column to profile', onchange: () => this.profile() }),
          this.fieldType = el('span'),
          button('×', 'Close profile', () => this.showProfile(false))),
        this.stats = el('div', { class: 'data-stats', 'aria-live': 'polite' }))
      this.banner = el('div', { class: 'data-banner', hidden: true, role: 'status' })
      this.grid = new DataGrid(this)
      this.busyLabel = el('span', { role: 'status' })
      this.progress = el('div', { class: 'data-progress', hidden: true }, this.busyLabel,
        button('Stop', 'Stop the current operation', () => this.stop()))
      const foot = el('div', { class: 'data-foot' },
        this.tables = el('select', { hidden: !sqlite(this.format), 'aria-label': 'Table or view',
          onchange: () => { this.setTable(this.tables.value); this.sql = ''; this.reset() } }),
        this.headers = el('select', { hidden: !delimited(this.format), 'aria-label': 'First row',
          title: 'Use the first row as column names', onchange: () => {
            this.header = { yes: true, no: false }[this.headers.value]
            this.reset()
          } }, option('auto', 'Auto'), option('yes', 'Header row'), option('no', 'No header')),
        this.status = el('span', { class: 'data-status' }),
        this.ask = button('Ask Astra', 'Ask Astra about this selection or result', () => this.askAstra(),
          { class: 'data-primary', disabled: true }))
      this.headers.value = this.header == null ? 'auto' : this.header ? 'yes' : 'no'
      V.stage.append(tools, this.chips, this.sqlBox, this.panel, this.banner, this.grid.node, this.progress, foot)
      this.showSQL(kept?.editor ?? !!this.sql, false)
      this.profileToggle.setAttribute('aria-pressed', !!kept?.profile)
      this.panel.hidden = !kept?.profile
      this.resize()
      this.reload({ preview: !kept })
    }

    // Editing the query does not run it. Keep both the draft and the result
    // definition, including while this page is parked to free a web process.
    keep() {
      return { table: this.table, header: this.header, filters: this.filters, sort: this.sort, sql: this.sql,
        editor: !this.sqlBox.hidden, draft: this.editor.value, scope: this.scope.value,
        profile: !this.panel.hidden, field: this.profileColumn.value, revision: this.revision,
        grid: this.grid.keep() }
    }

    close() {
      V.dataDraft = this.keep()
      this.cancelAll()
      this.grid.close()
    }

    // A style change is handled entirely by CSS. A new load still reads the file.
    keeps() { return false }
    themeChanged() { this.resize() }
    resize() { this.grid.resize(); V.report() }
    mark() {} // Comments and file addresses belong to the original editor.

    position() {
      const rows = this.partial ? 'Indexing…' : this.ready ? plural(this.total, 'row') : ''
      const label = rows && V.stage.clientWidth < 400 ? rows : ['Data Studio', rows].filter(Boolean).join(' · ')
      return { label, at: this.grid.address() }
    }

    show(place) {
      this.reveal = place
      if (this.ready) this.showPlace()
      return true
    }

    showPlace() {
      const place = this.reveal
      if (!place) return
      this.reveal = null
      if (place.sheet && sqlite(this.format) && place.sheet !== this.table) {
        if (![...this.tables.options].some(item => item.value === place.sheet)) {
          return this.note('This table is no longer in the database.', null, true)
        }
        this.setTable(place.sheet)
        this.sql = ''
        this.reveal = place
        return this.reset()
      }
      if (!place.area && !place.line) return
      // Source addresses cannot be applied to reordered rows.
      if (this.transformed()) {
        this.sql = ''
        this.reveal = place
        return this.reset()
      }
      const { r1, r2, c1, c2 } = place.area ?? { r1: place.line[0], r2: place.line[1], c1: 1, c2: 1 }
      // An address can include the source header itself. Treat that row as
      // data so copying or asking about B1 gets the actual text in B1.
      if (r1 === 1 && this.hasHeader && this.header !== false) {
        this.header = false
        this.headers.value = 'no'
        this.reveal = place
        return this.reset()
      }
      if (!this.total || !this.columns.length) return
      const base = this.hasHeader ? 2 : 1
      this.grid.select(r1 - base, c1 - 1)
      this.grid.select(r2 - base, c2 - 1, true)
      this.grid.reveal(r1 - base, c1 - 1)
    }

    transformed() { return !!(this.sql || this.sort.length || Object.keys(this.filters).length) }

    // MARK: Requests

    query() {
      const query = {}
      if (this.table && sqlite(this.format)) query.table = this.table
      if (this.header != null) query.header = this.header
      if (this.sql) query.sql = this.sql
      if (this.filters['*']) query.filter = this.filters['*']
      const filters = Object.entries(this.filters).filter(([key]) => key !== '*')
      if (filters.length) query.filters = filters.map(([column, value]) => ({ column: Number(column), value }))
      if (this.sort.length) query.sort = this.sort
      return query
    }

    request(slot, params, label, receive, extra = {}) {
      const id = ++this.next
      this.pending.set(slot, { id, label, receive, params, extra })
      this.indicate()
      V.post({ type: 'data', load: this.load, slot, id, query: { ...this.query(), ...params }, ...extra })
    }

    receive({ load, slot, id, value, error }) {
      const job = this.pending.get(slot)
      if (load !== this.load || job?.id !== id) return
      this.pending.delete(slot)
      this.indicate()
      if (error) {
        // A very wide table can overflow the IPC message before it fills a
        // normal window. Shrink the window, never the strings in its cells.
        if (error.includes('This data page is too large') && job.params.limit > 1) {
          const limit = Math.floor(job.params.limit / 2)
          if (slot === 'rows') this.grid.batch = limit
          this.request(slot, { ...job.params, limit, refresh: false }, job.label, job.receive, job.extra)
          return
        }
        if (slot === 'rows') {
          this.paused = true
          // A restored query may now refer to a dropped table or column. A
          // retry of the same request could never recover the table picker.
          if (this.restoring || error.includes('no longer in the database') || error.includes('no longer in the table')) {
            return this.note(error, () => {
              this.restoring = this.reveal = null
              this.setTable(null)
              this.sql = ''
              this.reset({ preview: true })
            }, true, 'Reset view')
          }
        }
        if (slot === 'profile') this.stats.replaceChildren()
        return this.note(error, slot === 'rows' ? () => this.reload() : null, true)
      }
      job.receive(value)
    }

    cancel(slot) {
      if (this.pending.delete(slot)) V.post({ type: 'dataCancel', slot, load: this.load })
      this.indicate()
    }

    cancelAll() {
      clearTimeout(this.debounce)
      for (const slot of this.pending.keys()) this.cancel(slot)
      clearTimeout(this.indicator)
    }

    stop() {
      const loading = this.pending.has('rows')
      if (loading) this.paused = true
      if (this.pending.has('profile')) this.stats.replaceChildren()
      this.cancelAll()
      this.note('Stopped.', loading ? () => this.reload() : null)
    }

    indicate() {
      this.ask.disabled = !this.ready || !this.total || !this.columns.length || this.pending.has('ask')
      const job = this.pending.get('ask') ?? this.pending.get('profile') ?? this.pending.get('copy') ?? this.pending.get('rows')
      if (!job) {
        clearTimeout(this.indicator)
        this.indicator = null
        this.progress.hidden = true
        return
      }
      this.busyLabel.textContent = job.label
      // Don't move controls or flash a progress message on every scroll.
      this.indicator ??= setTimeout(() => { this.progress.hidden = false }, 180)
    }

    note(message, retry, error = false, action = 'Retry') {
      this.banner.hidden = !message
      this.banner.classList.toggle('data-error', error)
      this.banner.replaceChildren(el('span', { title: message }, message ?? ''),
        ...(retry ? [button(action, action, retry)] : []), button('×', 'Dismiss message', () => this.note('')))
    }

    reset(flags) {
      this.filters = {}
      this.sort = []
      this.scope.value = '*'
      this.search.value = ''
      this.grid.widths = []
      this.grid.batch = pageSize
      this.reload(flags)
    }

    reload(flags = {}) {
      this.cancelAll()
      this.note('')
      this.ready = this.partial = this.paused = false
      this.total = 0
      this.revision = ''
      this.grid.clear()
      this.status.textContent = ''
      V.report()
      this.back.hidden = !this.sql
      this.sqlToggle.classList.toggle('data-applied', !!this.sql)
      this.chipsForFilters()
      if (!this.panel.hidden) this.stats.replaceChildren()
      this.read(0, true, flags)
    }

    read(offset, initial = false, flags = {}) {
      this.reading = offset
      this.request('rows', { offset, limit: this.grid.batch, ...flags }, this.sql ? 'Running query…' : 'Reading rows…', data => {
        if (!initial && data.revision !== this.revision) {
          this.restoring = this.keep()
          return this.reload()
        }
        if (initial) {
          this.partial = !!data.partial
          this.ready = !this.partial
          this.revision = data.revision
          this.setTable(data.table)
          if (sqlite(this.format)) {
            this.tables.replaceChildren(...data.tables.map(name => option(name, name)))
            this.tables.value = this.table
          }
          this.total = data.total
          this.columns = data.columns
          this.types = data.types ?? []
          this.hasHeader = data.header === true
          this.configure()
          const saved = this.restoring
          this.grid.configure(saved?.grid, saved?.revision === this.revision)
          if (data.warnings?.length) this.note(data.warnings.join(' '))
          if (this.partial) V.report(true)
        }
        this.grid.setRows(data)
        if (this.partial) return this.read(0, true)
        if (initial) {
          this.restoring = null
          if (this.reveal) this.showPlace()
          if (!this.panel.hidden) this.profile()
          this.selectionChanged()
          V.report(true)
        }
      })
    }

    configure() {
      this.profileToggle.disabled = !this.columns.length
      const scope = this.restoring?.scope ?? this.scope.value, field = this.restoring?.field ?? this.profileColumn.value
      this.scope.replaceChildren(option('*', 'All columns'), ...this.columns.map((name, i) => option(i, name)))
      this.scope.value = this.columns[scope] != null ? scope : '*'
      this.search.value = this.filters[this.scope.value] ?? ''
      this.profileColumn.replaceChildren(...this.columns.map((name, i) => option(i, name)))
      this.profileColumn.value = this.columns[field] != null ? field : '0'
      if (delimited(this.format) && this.header == null) this.headers.options[0].text = this.hasHeader ? 'Auto · header' : 'Auto · data'
      this.chipsForFilters()
    }

    // MARK: Filters, sorting and SQL

    focusFilter() {
      this.scope.value = '*'
      this.changeScope()
      this.search.select()
    }

    changeScope() {
      this.search.value = this.filters[this.scope.value] ?? ''
      this.chipsForFilters()
      this.search.focus()
    }

    filter(now = false) {
      const column = this.scope.value
      if (this.search.value) this.filters[column] = this.search.value
      else delete this.filters[column]
      this.chipsForFilters()
      this.ready = false
      this.cancelAll()
      this.indicate()
      if (now) this.reload()
      else this.debounce = setTimeout(() => this.reload(), 130)
    }

    chipsForFilters() {
      const chips = Object.entries(this.filters).filter(([key]) => key !== this.scope.value)
      this.chips.hidden = !chips.length
      this.chips.replaceChildren(...chips.map(([key, value]) => {
        const label = (key === '*' ? 'All' : this.columns[key]) + ' · ' + value
        return button([el('span', {}, label), '×'], 'Remove filter ' + label, () => {
          delete this.filters[key]
          this.reload()
        })
      }))
    }

    order(column, multi) {
      const current = this.sort.find(item => item.column === column)
      const other = multi ? this.sort.filter(item => item.column !== column) : []
      if (!current?.descending) {
        const rank = multi && current ? this.sort.indexOf(current) : other.length
        other.splice(rank, 0, { column, descending: !!current })
      }
      this.sort = other
      this.reload()
    }

    suggestedSQL() {
      const table = sqlite(this.format) ? this.table : 'data'
      return table ? 'SELECT * FROM "' + table.replaceAll('"', '""') + '"' : ''
    }

    setTable(table) {
      const generated = this.editor.value === this.suggestedSQL()
      this.table = table
      // Advance only the generated example. A draft can legitimately refer to
      // more than one table, or be half typed when its owner switches tables.
      if (generated || (!this.sqlBox.hidden && !this.editor.value)) this.editor.value = this.suggestedSQL()
    }

    showSQL(on, focus = true) {
      this.sqlBox.hidden = !on
      this.sqlToggle.setAttribute('aria-pressed', on)
      if (!on) return
      if (!this.editor.value) this.editor.value = this.suggestedSQL()
      if (focus) this.editor.focus()
    }

    runSQL() {
      const sql = this.editor.value.trim()
      if (!sql) return this.note('Enter a SELECT query.', null, true)
      this.sql = sql
      this.reset({ refresh: true })
    }

    // MARK: Profiles and selection

    showProfile(on) {
      this.panel.hidden = !on
      this.profileToggle.setAttribute('aria-pressed', on)
      if (!on) return this.cancel('profile')
      if (this.grid.selection) this.profileColumn.value = String(this.grid.selection.c1)
      this.profile()
    }

    profile() {
      if (!this.ready || !this.columns.length || this.panel.hidden) return
      const column = Number(this.profileColumn.value)
      this.fieldType.textContent = this.types[column] ?? ''
      this.stats.replaceChildren()
      this.request('profile', { offset: 0, limit: 1, profile: column }, 'Profiling column…', data => {
        if (data.revision !== this.revision) return this.reload()
        this.drawProfile(data.profile)
      })
    }

    drawProfile(profile) {
      if (!profile) return
      this.fieldType.textContent = profile.type
      const percent = this.total ? (100 * profile.nulls / this.total).toLocaleString(undefined, { maximumFractionDigits: 2 }) : '0'
      const metric = (label, value) => el('div', { title: label + ' · ' + value }, el('dt', {}, label), el('dd', {}, value))
      const bins = profile.bins ?? [], high = Math.max(1, ...bins)
      const histogram = bins.length ? el('svg', { class: 'data-histogram', viewBox: '0 0 ' + bins.length * 10 + ' 40',
        role: 'img', 'aria-label': 'Distribution from minimum to maximum. Counts ' + bins.join(', ') },
      bins.map((n, i) => {
        const height = n ? Math.max(1, Math.round(38 * n / high)) : 0
        return el('rect', { x: 10 * i, y: 39 - height, width: 8, height, rx: 1 }, el('title', {}, plural(n, 'row')))
      })) : null
      const top = (profile.top ?? []).slice(0, 3)
      this.stats.replaceChildren(el('div', { class: 'data-metrics' }, histogram,
        el('dl', {}, metric('Distinct', count(profile.distinct)), metric('Null', percent + '%'),
          profile.min != null && metric('Min', text(profile.min)),
          profile.median != null && metric('Median', text(profile.median)),
          profile.max != null && metric('Max', text(profile.max)))))
      if (top.length) this.stats.append(el('div', { class: 'data-top' }, 'Top',
        top.map(item => el('span', { title: text(item.value) }, text(item.value) + ' × ' + count(item.count)))))
    }

    selectionChanged() {
      const area = this.grid.selection
      if (area && !this.panel.hidden && this.profileColumn.value !== String(area.c1)) {
        this.profileColumn.value = String(area.c1)
        this.profile()
      }
      if (this.pending.has('ask')) this.cancel('ask')
      if (this.pending.has('copy')) this.cancel('copy')
      this.status.textContent = area ? plural((area.r2 - area.r1 + 1) * (area.c2 - area.c1 + 1), 'cell') + ' selected'
        : this.sql ? 'SQL result' : plural(this.columns.length, 'column')
      this.status.title = this.status.textContent
      this.indicate()
      V.report()
    }

    askAstra() {
      if (!this.ready || !this.total || !this.columns.length) return
      const selection = this.grid.selection ?? { r1: 0, r2: this.total - 1, c1: 0, c2: this.columns.length - 1 }
      const { r1, r2, c1, c2 } = selection
      this.request('ask', { offset: r1, limit: Math.min(5, r2 - r1 + 1), profiles: indexList(c1, Math.min(c1 + 2, c2)) },
        'Preparing selection…', () => {}, { selection, revision: this.revision })
    }
  }

  // The pane is sticky and as large as the viewport. Both axes are virtual:
  // only visible columns and a few rows beyond each edge have DOM nodes.
  class DataGrid {
    pages = new Map()
    batch = pageSize
    lines = new Map()
    widths = []
    lefts = []
    start = 0
    gutter = 48

    constructor(owner) {
      this.owner = owner
      this.node = el('div', { class: 'data-grid', tabindex: '0', role: 'grid',
        'aria-readonly': 'true', 'aria-multiselectable': 'true', 'aria-label': 'Data Studio',
        onscroll: () => this.paint(), onkeydown: event => this.key(event),
        onpointerdown: event => this.press(event), onpointermove: event => this.drag(event),
        onpointerup: () => this.release(), onpointercancel: () => this.release(),
        onlostpointercapture: () => this.release(), ondblclick: event => this.inspect(event),
        oncopy: event => this.copy(event) },
      this.sizer = el('div', { class: 'data-sizer', 'aria-hidden': 'true' }),
      this.pane = el('div', { class: 'data-pane' },
        this.head = el('div', { class: 'data-head', role: 'row', 'aria-rowindex': 1 }),
        this.body = el('div', { class: 'data-body', role: 'rowgroup' }),
        this.placeholder = el('div', { class: 'data-empty', hidden: true, role: 'status' })))
      this.observer = new ResizeObserver(() => this.resize())
      this.observer.observe(this.node)
    }

    close() {
      this.release()
      this.observer.disconnect()
      this.detail?.remove()
    }

    keep() {
      return { selection: this.selection, widths: this.widths, top: this.top(), left: this.node.scrollLeft }
    }

    clear() {
      this.pages.clear()
      this.lines.clear()
      this.selection = this.anchor = this.active = null
      this.body.replaceChildren()
      this.head.replaceChildren()
      this.placeholder.hidden = true
      this.detail?.remove()
      this.detail = null
      this.node.removeAttribute('aria-activedescendant')
      this.node.setAttribute('aria-busy', 'true')
      this.node.scrollTo(0, 0)
      this.sizer.style.height = '0px'
      this.sizer.style.width = '0px'
      this.range = null
    }

    configure(saved, same) {
      const { total, columns } = this.owner
      this.widths = saved?.widths ?? this.widths
      this.node.setAttribute('aria-rowcount', total + 1)
      this.node.setAttribute('aria-colcount', columns.length + 1)
      this.node.setAttribute('aria-busy', 'false')
      this.placeholder.hidden = total > 0
      this.placeholder.textContent = this.owner.transformed() ? 'No matching rows' : 'No rows in this table'
      this.measure()
      if (saved) {
        this.node.scrollLeft = saved.left
        this.node.scrollTop = saved.top * this.height / this.fold
        if (same && saved.selection && total && columns.length) {
          const { r1, c1, r2, c2 } = saved.selection
          this.select(r1, c1)
          this.select(r2, c2, true)
        }
      }
    }

    setRows(data) {
      this.pages.set(data.offset, data.rows)
      const windows = Math.ceil((this.node.clientHeight / this.height + 12) / this.batch)
      if (this.pages.size > Math.max(4, windows + 1)) this.pages.delete(this.pages.keys().next().value)
      this.paint()
    }

    row(r) { return this.pages.get(r - r % this.batch)?.[r % this.batch] }

    // Keep the scrollbar within WebKit's layout coordinate range, even when a
    // zoomed table would be taller. Row sizes and positions stay in logical pixels.
    resize() {
      const anchor = this.top()
      const scale = V.scale ?? 1
      this.font = Math.max(10, Math.round((V.theme.size ?? 14) * scale * 0.94))
      this.height = Math.round(this.font * 1.45 + 8)
      this.heading = this.height + 4
      this.node.style.setProperty('--data-size', this.font + 'px')
      this.node.style.setProperty('--data-row', this.height + 'px')
      this.node.style.setProperty('--data-head', this.heading + 'px')
      this.measure()
      this.node.scrollTop = anchor * this.height / this.fold
      this.paint()
    }

    measure() {
      const { total, columns, types } = this.owner
      this.gutter = Math.max(42, Math.ceil((String(this.rowNumber(total - 1)).length + 1) * this.font * 0.61) + 5)
      this.node.style.setProperty('--data-gutter', this.gutter + 'px')
      this.lefts = [0]
      for (let i = 0; i < columns.length; ++i) {
        const chars = Math.max(this.numeric(types[i]) ? 12 : 19, columns[i].length + 5)
        // Give a log message the remaining width of a sparse grid.
        const rest = i === columns.length - 1 && !this.numeric(types[i]) ? this.node.clientWidth - this.gutter - this.lefts[i] : 0
        const width = this.widths[i] ?? Math.max(rest, Math.round(Math.min(chars, 34) * this.font * 0.58))
        this.lefts.push(this.lefts[i] + width)
      }
      const height = total * this.height + this.heading
      const physical = Math.min(height, 16000000)
      const view = this.node.clientHeight
      this.fold = physical > view ? Math.max(1, (height - view) / (physical - view)) : 1
      this.sizer.style.height = physical + 'px'
      this.sizer.style.width = (this.gutter + this.lefts.at(-1)) + 'px'
      this.range = null
    }

    numeric(type) { return /^(number|i(nt|nteger)?(?:8|16|32|64)?|u(int)?(8|16|32|64)|real|float|double|decimal)$/i.test(type) }
    top() { return this.height ? Math.max(0, this.node.scrollTop) * this.fold / this.height : 0 }

    column(x) {
      let lo = 0, hi = this.owner.columns.length - 1
      while (lo < hi) {
        const mid = (lo + hi + 1) >> 1
        if (this.lefts[mid] > x) hi = mid - 1
        else lo = mid
      }
      return lo
    }

    paint() {
      if (!this.node.isConnected) return
      const { total, columns, ready, partial } = this.owner
      if (!(ready || partial) || !columns.length) return
      const { clientHeight: height, clientWidth: width, scrollLeft: left } = this.node
      if (!height || !width) return
      const first = this.column(left), last = this.column(left + width - this.gutter)
      const top = this.top(), bottom = Math.ceil(top + (height - this.heading) / this.height)
      const r1 = Math.max(0, Math.floor(top) - 5), r2 = Math.min(total - 1, bottom + 5)
      if (!this.range || first < this.range.first || last > this.range.last ||
          first > this.range.first + 3 || last < this.range.last - 3) {
        const c1 = Math.max(0, first - 1), c2 = Math.min(columns.length - 1, last + 1)
        this.range = { first: c1, last: c2, list: indexList(c1, c2) }
        this.node.style.setProperty('--data-tracks', this.range.list.map(c => (this.lefts[c + 1] - this.lefts[c]) + 'px').join(' '))
        this.drawHeader()
        this.lines.clear()
        this.body.replaceChildren()
      }
      this.node.style.setProperty('--data-left', (this.gutter + this.lefts[this.range.first] - left) + 'px')
      // One transform for a sub-row scroll. Keep the existing elements for rows
      // that stayed in view instead of repainting every cell on every trackpad tick.
      if (Math.abs(this.start - r1) > 500) {
        this.start = r1
        this.lines.clear()
        this.body.replaceChildren()
      }
      this.body.style.transform = 'translateY(' + ((this.start - top) * this.height) + 'px)'
      for (const [r, line] of this.lines) {
        if (r < r1 || r > r2) {
          line.node.remove()
          this.lines.delete(r)
        }
      }
      let missing, previous
      for (let r = r1; r <= r2; ++r) {
        const values = this.row(r), line = this.lines.get(r)
        if (!values && (missing == null || (missing < Math.floor(top) && r === Math.floor(top)))) missing = r
        if (line && line.values === values) { previous = line.node; continue }
        const node = this.drawRow(r, values)
        if (line) line.node.replaceWith(node)
        else this.body.insertBefore(node, previous ? previous.nextSibling : this.body.firstChild)
        previous = node
        this.lines.set(r, { node, values })
      }
      this.activeCell()
      if (ready && !this.owner.paused && missing != null) {
        const offset = missing - missing % this.batch
        if (!this.owner.pending.has('rows') || this.owner.reading !== offset) this.owner.read(offset)
      }
      V.report()
    }

    drawHeader() {
      const { columns, types, sort } = this.owner
      const heads = this.range.list.map(c => {
        const rank = sort.findIndex(item => item.column === c), desc = sort[rank]?.descending
        const order = rank < 0 ? 'none' : desc ? 'descending' : 'ascending'
        const arrow = rank < 0 ? icon('M4 6l4-4 4 4 M4 10l4 4 4-4') : (desc ? '↓' : '↑') + (sort.length > 1 ? rank + 1 : '')
        return el('div', { role: 'columnheader', 'aria-colindex': c + 2, 'aria-sort': order,
          'data-column': c, 'aria-selected': this.selectedColumn(c) ? 'true' : 'false' },
        el('button', { title: columns[c] + ' · ' + types[c] + ' · Select column', class: 'data-name',
          'aria-label': 'Select ' + columns[c], onclick: event => this.selectColumn(c, event.shiftKey) }, columns[c]),
        button(arrow, 'Sort by ' + columns[c] + '. Shift-click to sort by more than one column.',
          event => this.owner.order(c, event.shiftKey), { class: 'data-sort' }),
        el('div', { class: 'data-grip', role: 'separator', tabindex: '0', 'aria-orientation': 'vertical',
          'aria-label': 'Resize ' + columns[c], title: 'Drag to resize. Double-click to reset.',
          'data-resize': c, onkeydown: event => {
            if (!['ArrowLeft', 'ArrowRight'].includes(event.key)) return
            event.preventDefault()
            this.resizeColumn(c, this.lefts[c + 1] - this.lefts[c] + (event.key === 'ArrowLeft' ? -12 : 12))
            this.head.querySelector('[data-resize="' + c + '"]')?.focus()
          } }))
      })
      this.head.replaceChildren(el('div', { class: 'data-track', role: 'presentation' }, ...heads),
        button('#', 'Select all rows and columns', () => this.selectAll(), { class: 'data-corner', role: 'columnheader' }))
    }

    drawRow(r, values) {
      const cells = this.range.list.map(c => {
        const value = values?.[c]
        const classes = [value == null ? 'data-null' : '', this.numeric(this.owner.types[c]) ? 'data-number' : '']
        return el('div', { role: 'gridcell', id: 'd-' + r + '-' + c, 'aria-colindex': c + 2,
          'data-col': c, 'aria-selected': this.selected(r, c) ? 'true' : 'false',
          title: values ? text(value) : undefined, class: classes.join(' ') }, values ? text(value) : '')
      })
      return el('div', { class: 'data-row', role: 'row', 'data-row': r, 'aria-rowindex': r + 2,
        style: { top: ((r - this.start) * this.height) + 'px' } },
      el('div', { class: 'data-track', role: 'presentation' }, ...cells),
      el('div', { class: 'data-index', role: 'rowheader', 'aria-colindex': 1, 'data-index': r }, this.rowNumber(r)))
    }

    resizeColumn(c, width) {
      this.widths[c] = width == null ? null : Math.max(68, Math.round(width))
      this.measure()
      this.paint()
    }

    // MARK: Selection

    selected(r, c) {
      const a = this.selection
      return a && r >= a.r1 && r <= a.r2 && c >= a.c1 && c <= a.c2
    }

    selectedColumn(c) {
      return this.selection && c >= this.selection.c1 && c <= this.selection.c2
    }

    activeCell() {
      const id = this.active && 'd-' + this.active.r + '-' + this.active.c
      if (id && document.getElementById(id)) this.node.setAttribute('aria-activedescendant', id)
      else this.node.removeAttribute('aria-activedescendant')
    }

    markSelection() {
      for (const [r, { node }] of this.lines) {
        for (const cell of node.querySelectorAll('[data-col]')) {
          cell.setAttribute('aria-selected', !!this.selected(r, Number(cell.dataset.col)))
        }
      }
      for (const head of this.head.querySelectorAll('[data-column]')) {
        head.setAttribute('aria-selected', !!this.selectedColumn(Number(head.dataset.column)))
      }
      this.activeCell()
      this.owner.selectionChanged()
    }

    select(r, c, extend = false) {
      if (!this.owner.total || !this.owner.columns.length) return
      r = clamp(r, 0, this.owner.total - 1)
      c = clamp(c, 0, this.owner.columns.length - 1)
      if (!extend || !this.anchor) this.anchor = { r, c }
      const { r: ar, c: ac } = this.anchor
      this.active = { r, c }
      this.selection = { r1: Math.min(ar, r), c1: Math.min(ac, c), r2: Math.max(ar, r), c2: Math.max(ac, c) }
      this.markSelection()
    }

    selectColumn(c, extend) {
      this.anchor = { r: 0, c: extend ? this.anchor?.c ?? c : c }
      this.select(this.owner.total - 1, c, true)
      this.node.focus({ preventScroll: true })
    }

    selectAll() {
      this.anchor = { r: 0, c: 0 }
      this.select(this.owner.total - 1, this.owner.columns.length - 1, true)
      this.node.focus({ preventScroll: true })
    }

    rowNumber(r) {
      return r + (this.owner.hasHeader && !this.owner.transformed() ? 2 : 1)
    }

    address() {
      if (!this.owner.ready || !this.owner.total || this.owner.transformed()) return ''
      const r = this.selection?.r1 ?? Math.floor(this.top()), c = this.selection?.c1 ?? 0
      const row = this.rowNumber(r)
      if (!delimited(this.owner.format) && !sqlite(this.owner.format) && this.owner.format !== 'parquet') return 'line=' + row
      const sheet = sqlite(this.owner.format) ? V.escape(this.owner.table) + '!' : ''
      return 'cells=' + sheet + V.letters(c + 1) + row
    }

    reveal(row, column) {
      const n = this.node, r = clamp(row, 0, this.owner.total - 1), c = clamp(column, 0, this.owner.columns.length - 1)
      const top = this.top(), shown = (n.clientHeight - this.heading) / this.height
      if (r < top || r + 1 > top + shown) n.scrollTop = (r < top ? r : r + 1 - shown) * this.height / this.fold
      if (this.lefts[c] < n.scrollLeft) n.scrollLeft = this.lefts[c]
      else if (this.lefts[c + 1] > n.scrollLeft + n.clientWidth - this.gutter) {
        n.scrollLeft = this.lefts[c + 1] - n.clientWidth + this.gutter
      }
      this.paint()
    }

    press(event) {
      if (event.button !== 0 || !this.owner.ready) return
      const grip = event.target.closest('[data-resize]')
      const cell = event.target.closest('[data-col]'), index = event.target.closest('[data-index]')
      if (grip) {
        const c = Number(grip.dataset.resize)
        if (event.detail === 2) return this.resizeColumn(c)
        this.sizing = { c, x: event.clientX, width: this.lefts[c + 1] - this.lefts[c] }
      } else if (cell || index) {
        const r = Number(event.target.closest('[data-row]').dataset.row)
        if (index) {
          this.anchor = { r: event.shiftKey ? this.anchor?.r ?? r : r, c: 0 }
          this.select(r, this.owner.columns.length - 1, true)
        } else this.select(r, Number(cell.dataset.col), event.shiftKey)
        this.dragging = index ? 'rows' : 'cells'
      } else return
      event.preventDefault()
      this.node.focus({ preventScroll: true })
      if (this.node.hasPointerCapture(event.pointerId) || !event.isTrusted) return
      this.node.setPointerCapture(event.pointerId)
    }

    drag(event) {
      if (this.sizing) {
        const { c, x, width } = this.sizing
        this.resizeColumn(c, width + event.clientX - x)
        return
      }
      if (!this.dragging) return
      const box = this.node.getBoundingClientRect()
      const x = event.clientX - box.left - this.gutter, y = event.clientY - box.top - this.heading
      const w = this.node.clientWidth - this.gutter, h = this.node.clientHeight - this.heading
      const dx = x < 0 ? -18 : x > w ? 18 : 0, dy = y < 0 ? -1 : y > h ? 1 : 0
      cancelAnimationFrame(this.dragFrame)
      if (dx || dy) {
        const { scrollLeft, scrollTop } = this.node
        this.node.scrollBy(dx, dy * this.height / this.fold)
        if (scrollLeft !== this.node.scrollLeft || scrollTop !== this.node.scrollTop) {
          this.dragFrame = requestAnimationFrame(() => this.drag(event))
        }
      }
      const r = Math.floor(this.top() + clamp(y, 0, h) / this.height)
      const c = this.dragging === 'rows' ? this.owner.columns.length - 1 : this.column(this.node.scrollLeft + clamp(x, 0, w))
      if (this.active?.r !== r || this.active?.c !== c) this.select(r, c, true)
    }

    release() {
      cancelAnimationFrame(this.dragFrame)
      this.sizing = this.dragging = null
    }

    key(event) {
      if (event.target !== this.node || event.isComposing) return
      const { key, shiftKey, metaKey } = event
      let { r, c } = this.active ?? { r: Math.floor(this.top()), c: 0 }
      const rows = this.owner.total, cols = this.owner.columns.length
      if (!this.owner.ready || !rows || !cols) return
      const page = Math.max(1, Math.floor((this.node.clientHeight - this.heading) / this.height))
      if (metaKey && key.toLowerCase() === 'a') { event.preventDefault(); return this.selectAll() }
      switch (key) {
        case 'ArrowLeft': c = metaKey ? 0 : c - 1; break
        case 'ArrowRight': c = metaKey ? cols - 1 : c + 1; break
        case 'ArrowDown': r = metaKey ? rows - 1 : r + 1; break
        case 'ArrowUp': r = metaKey ? 0 : r - 1; break
        case 'PageUp': r -= page; break
        case 'PageDown': r += page; break
        case 'Home': r = 0; break
        case 'End': r = rows - 1; break
        case 'Enter': return this.inspect()
        case 'Escape':
          this.selection = this.anchor = this.active = null
          this.markSelection()
          return
        default: return
      }
      event.preventDefault()
      this.select(r, c, shiftKey)
      this.reveal(r, c)
    }

    inspect(event) {
      if (event && !event.target.closest('[data-col]')) return
      if (!this.active) return
      const { r, c } = this.active, values = this.row(r)
      if (!values) return
      this.detail?.remove()
      const field = el('textarea', { readonly: true, rows: 3, 'aria-label': this.owner.columns[c],
        onkeydown: e => { if (e.key === 'Escape') dismiss() } })
      field.value = text(values[c])
      const dismiss = () => { this.detail.remove(); this.node.focus() }
      this.detail = el('div', { class: 'data-detail' }, field, button('×', 'Close value', dismiss))
      this.node.after(this.detail)
      field.focus()
    }

    copy(event) {
      if (!this.selection || document.activeElement !== this.node || !this.owner.ready) return
      event.preventDefault()
      const { r1, r2, c1, c2 } = this.selection, output = []
      const escape = value => value == null ? '' : /[\t\r\n"]/.test(value) ? '"' + value.replaceAll('"', '""') + '"' : value
      const write = (offset, rows) => {
        for (const row of rows) output.push(row.slice(c1, c2 + 1).map(escape).join('\t'))
        const next = offset + rows.length
        if (next > r2) V.post({ type: 'copy', text: output.join('\n'), load: this.owner.load })
        else this.owner.request('copy', { offset: next, limit: Math.min(pageSize, r2 - next + 1) }, 'Copying rows…', data => {
          if (!data.rows.length || data.revision !== this.owner.revision) return this.owner.note('The data changed. Select the rows again.')
          write(next, data.rows)
        })
      }
      write(r1, [])
    }
  }

  V.views.data = {
    open(model, options, kept) {
      V.view = new DataStudio(model, options, kept ?? V.dataDraft)
      V.dataDraft = null
    }
  }
}
