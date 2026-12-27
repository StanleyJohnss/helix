'use strict'
// Text, code and Markdown. Editing happens in a transparent text area above
// the colored lines, so typing, input methods and undo stay native.

V.views.text = {
  open(model, options, kept) {
    const { el } = V
    this.model = model
    this.text = model.text ?? ''
    this.saved = this.text
    this.editable = options.editable && !model.truncated && this.text.length < 1.5e6
    this.wraps = model.markdown || !model.language || /^(text|plain|plaintext|log)$/i.test(model.language)
    this.source = model.markdown ? options.source ?? kept?.source ?? !!V.parse(options.at).line : true
    if (model.markdown) {
      this.modes = el('div', { class: 'modes', role: 'radiogroup', 'aria-label': 'View', 'data-skip': true },
        ['Preview', 'Source'].map((name, i) => el('button', { role: 'radio', onclick: () => this.mode(i === 1) }, name)))
      V.stage.append(this.modes)
    }
    this.body = el('div', { class: 'text-body' })
    V.stage.append(this.body)
    this.build()
    if (kept?.source === this.source) V.stage.scrollTo({ top: kept.top, left: kept.left, behavior: 'instant' })
  },

  keep() { return { top: V.stage.scrollTop, left: V.stage.scrollLeft, source: this.source } },
  close() { this.commit() },
  keeps(model, options) { return model.text === this.saved && options.editable === V.options.editable },

  mode(source) {
    if (source === this.source) return
    this.commit()
    const line = this.position().at
    this.source = source
    V.clearFind()
    this.build()
    this.reveal(this.locate(V.parse(line)), true)
    V.mark()
    V.report(true)
  },

  build() {
    const { el } = V
    this.modes?.querySelectorAll('button').forEach((node, i) => node.setAttribute('aria-checked', (i === 1) === this.source))
    this.body.replaceChildren()
    this.field = null
    const cut = () => this.model.truncated && el('p', { class: 'empty', 'data-skip': true }, 'Only the beginning of this large file is shown.')
    if (cut()) this.body.append(cut())
    if (!this.source) {
      this.rendered = V.markdown(this.text)
      this.body.append(this.rendered)
      if (cut()) this.body.append(cut())
      return
    }
    this.lines = this.text.split('\n')
    this.sheet = el('div', { class: 'code-sheet' + (this.wraps ? ' wraps' : '') })
    this.body.style.setProperty('--digits', String(this.lines.length).length)
    this.color = V.highlighter(this.model.language)
    this.states = []
    this.sheet.append(...this.paint(0, this.lines))
    this.inner = el('div', { class: 'code' }, this.sheet)
    if (this.editable) {
      this.field = el('textarea', {
        spellcheck: this.wraps, autocapitalize: 'off', autocomplete: 'off', wrap: this.wraps ? 'soft' : 'off', 'aria-label': 'Document text',
        oninput: () => this.typed(), onblur: () => this.commit(), onkeydown: event => this.key(event)
      })
      this.field.value = this.text
      this.field.setSelectionRange(0, 0)
      this.inner.append(this.field)
    }
    this.body.append(this.inner)
    if (cut()) this.body.append(cut())
  },

  paint(from, lines) {
    let state = from ? this.states[from - 1] : ''
    return lines.map((line, i) => {
      const [nodes, next] = this.color && this.text.length < 6e5 ? this.color(line, state) : [[line], '']
      state = this.states[from + i] = next
      // WebKit scopes CSS counters to each content-visibility row.
      const node = V.el('div', { class: 'row', 'data-line': from + i + 1 }, nodes)
      if (!line) node.append('\u200b')
      return node
    })
  },

  typed() {
    const value = this.field.value, lines = value.split('\n')
    let start = 0, end = 0
    const old = this.lines
    while (start < lines.length && start < old.length && lines[start] === old[start]) start++
    while (end < lines.length - start && end < old.length - start && lines[lines.length - 1 - end] === old[old.length - 1 - end]) end++
    const rows = this.sheet.children, before = this.states[old.length - end - 1]
    for (let i = old.length - end - 1; i >= start; i--) rows[i].remove()
    const tail = this.states.slice(old.length - end)
    this.states.length = start
    const fresh = this.paint(start, lines.slice(start, lines.length - end))
    const next = rows[start]
    for (const node of fresh) this.sheet.insertBefore(node, next ?? null)
    this.states.push(...tail)
    this.lines = lines
    this.text = value
    // An opened comment or string changes the color of the lines after it.
    if (end && this.color && this.states[lines.length - end - 1] !== before) {
      const again = this.paint(lines.length - end, lines.slice(lines.length - end))
      for (let i = lines.length - end; i < lines.length; i++) rows[i].replaceWith(again[i - lines.length + end])
    } else if (lines.length !== old.length) {
      for (let i = lines.length - end; i < lines.length; i++) rows[i].dataset.line = i + 1
    }
    this.body.style.setProperty('--digits', String(lines.length).length)
    V.clearFind()
    V.select(null)
    clearTimeout(this.saving)
    this.saving = setTimeout(() => this.commit(), 1200)
  },

  /// Sends the changed lines alone, addressed in the file as it was saved.
  commit() {
    clearTimeout(this.saving)
    if (this.text === this.saved) return
    const old = this.saved.split('\n'), lines = this.text.split('\n')
    let start = 0, end = 0
    while (start < lines.length && start < old.length && lines[start] === old[start]) start++
    while (end < lines.length - start && end < old.length - start && lines[lines.length - 1 - end] === old[old.length - 1 - end]) end++
    const gone = [start + 1, old.length - end], fresh = lines.slice(start, lines.length - end)
    // The service drops one trailing newline from new text, so ours gets a spare.
    const block = part => { const text = part.join('\n'); return text.endsWith('\n') ? text + '\n' : text }
    let change
    if (!this.saved) change = { at: 'line=1', text: block(lines) }
    else if (!end) change = this.tail(Math.min(start, old.length - 1, lines.length - 1))
    else if (gone[1] < gone[0]) {
      change = start ? { at: `line=${start}`, insert: 'after', text: block(fresh) } : { at: 'line=1', insert: 'before', text: block(fresh) }
    } else {
      const at = `line=${gone[0]}` + (gone[1] > gone[0] ? `-${gone[1]}` : '')
      change = fresh.length ? { at, text: block(fresh) } : { at, delete: true }
    }
    this.saved = this.text
    V.post({ type: 'edit', changes: [change] })
  },

  /// The end of the file, which line numbers can't say exactly: a final newline
  /// starts no line. Replaces the shortest ending found only once.
  tail(line) {
    const saved = this.saved
    let at = saved.split('\n', line).reduce((sum, part) => sum + part.length + 1, 0), tries = 0
    while (at && (at >= saved.length || saved.indexOf(saved.slice(at)) !== at)) {
      at = ++tries > 40 || at < 2 ? 0 : saved.lastIndexOf('\n', at - 2) + 1
    }
    return { find: saved.slice(at), replace: this.text.slice(at) }
  },

  key(event) {
    event.stopPropagation()
    if (event.isComposing) return
    if (event.key === 'Escape') this.field.blur()
    if (event.key === 's' && event.metaKey) { event.preventDefault(); this.commit() }
    if (event.key === 'Tab' && !event.metaKey && !event.altKey && !event.ctrlKey) {
      event.preventDefault()
      const indent = /^\t/m.test(this.text) ? '\t' : /^ {4}/m.test(this.text) && !/^ {2}\S/m.test(this.text) ? '    ' : '  '
      if (!event.shiftKey) document.execCommand('insertText', false, indent)
    }
  },

  /// Put the insertion point on the linked line, or the first visible line
  /// when editing from a preview. Focusing alone must never replace text.
  focusSource() {
    if (!this.editable) return
    this.mode(true)
    const match = V.found?.ranges[V.found.index]?.startContainer.parentElement?.closest('.row')
    const target = this.sheet.querySelector('.row.here') ?? match
    const row = target ? Array.prototype.indexOf.call(this.sheet.children, target) + 1 : V.parse(this.position().at).line[0]
    let start = 0
    for (let i = 0; i < row - 1; i++) start += this.lines[i].length + 1
    this.field.focus({ preventScroll: true })
    this.field.setSelectionRange(start, start)
    this.reveal([this.row(row)])
  },

  // MARK: Places

  row(index) { return this.sheet?.children[index - 1] },

  blocks() { return this.source ? this.sheet.children : this.rendered.querySelectorAll('[data-line]:not(:has([data-line]))') },

  locate(place) {
    if (!place.line) return []
    const [a, b] = place.line
    if (this.source) {
      const nodes = []
      // An out-of-range line can exceed Number.MAX_SAFE_INTEGER, where i++ no longer advances.
      for (let i = a; i <= Math.min(b, this.lines.length); i++) if (this.row(i)) nodes.push(this.row(i))
      return nodes
    }
    // The innermost blocks that touch these lines.
    const nodes = [...this.blocks()].filter(node => {
      const [from, to = from] = node.dataset.line.split('-').map(Number)
      return from <= b && to >= a
    })
    return nodes
  },

  reveal: V.reveal,

  place(range) {
    const find = node => (node.nodeType === 1 ? node : node.parentElement)?.closest('[data-line]')
    const first = find(range.startContainer), last = find(range.endContainer) ?? first
    if (!first) return null
    const a = Number(first.dataset.line.split('-')[0]), b = Number(last.dataset.line.split('-').at(-1))
    return this.lineRange(a, Math.max(a, b))
  },
  lineRange: (a, b) => `line=${a}` + (b > a ? `-${b}` : ''),

  /// Selecting in the text area has no page selection to measure.
  cleared() {
    const field = this.field
    if (!field || document.activeElement !== field || field.selectionStart === field.selectionEnd) return V.select(null)
    const { selectionStart: from, selectionEnd: to, value } = field
    const line = offset => { let count = 1; for (let i = value.indexOf('\n'); i >= 0 && i < offset; i = value.indexOf('\n', i + 1)) count++; return count }
    const a = line(from), b = Math.max(a, line(to > from && value[to - 1] === '\n' ? to - 1 : to))
    const box = V.bounds([this.row(a), this.row(b)].filter(Boolean))
    if (!box) return V.select(null)
    const text = value.slice(from, to).slice(0, 20000)
    if (!text.trim()) return V.select(null)
    V.select({ at: this.lineRange(a, b), text, rect: V.rect({ ...box, left: box.left + 48, width: Math.min(box.width - 48, 320) }) })
  },

  position() {
    const top = V.stage.getBoundingClientRect().top + 8
    const total = this.lines?.length ?? this.text.split('\n').length
    let line = 1
    if (this.source) {
      // Rows can wrap, so search by position instead of dividing by a height.
      const rows = this.sheet.children
      let low = 0, high = rows.length - 1
      while (low < high) {
        const middle = (low + high) >> 1
        if (rows[middle].getBoundingClientRect().bottom > top) high = middle
        else low = middle + 1
      }
      line = low + 1
    } else {
      const node = [...this.blocks()].find(item => item.getBoundingClientRect().bottom > top)
      line = Number(node?.dataset.line.split('-')[0] ?? 1)
    }
    return { at: `line=${line}`, label: `Line ${line.toLocaleString()} of ${total.toLocaleString()}`, canEditSource: this.editable }
  }
}

// MARK: Colors for code

/// A line lexer. The state is the closing mark of a comment or string that is
/// still open at the end of the line.
V.highlighter = language => {
  const name = String(language ?? '').toLowerCase()
  const words = list => new Set(list.split(' '))
  const base = 'if else for while do break continue return switch case default try catch finally throw new class extends import export from as in of const let var function async await yield static public private protected void this super typeof instanceof delete null true false undefined'
  const families = {
    c: [/^(js|jsx|javascript|mjs|ts|tsx|typescript|java|c|h|cpp|cc|hpp|cs|csharp|kotlin|kt|scala|dart|php|objectivec|objective-c|m|mm)$/, words(base + ' int float double bool boolean string char long short unsigned struct enum interface implements abstract final package using namespace template type readonly val fun when object override public'), '//', ['/*', '*/']],
    rust: [/^(rust|rs|go|swift|zig)$/, words('fn let mut pub use mod struct enum impl trait for in while loop if else match return self Self super crate where as ref move async await dyn const static type unsafe break continue true false func var class extension protocol import package go defer chan select range map interface guard switch case default do try catch throw throws init deinit nil some any private public internal fileprivate final override lazy weak inout is'), '//', ['/*', '*/']],
    python: [/^(python|py|pyi)$/, words('def class return if elif else for while in not and or is None True False import from as with try except finally raise pass break continue lambda yield global nonlocal assert async await del match case self'), '#', null],
    shell: [/^(sh|bash|zsh|shell|fish|dockerfile|makefile|make|ruby|rb|perl|pl|r|elixir|ex)$/, words('if then else elif fi for in do done while case esac function return local export set unset source echo exit def end class module require include unless begin rescue ensure yield nil true false self FROM RUN COPY CMD ENTRYPOINT ENV WORKDIR ARG EXPOSE'), '#', null],
    data: [/^(json|jsonc|yaml|yml|toml|ini|conf|properties|env)$/, words('true false null yes no on off'), '#', null],
    sql: [/^(sql|sqlite|postgresql|mysql)$/i, words('select from where and or not null is in join left right inner outer on group by order having limit offset insert into values update set delete create table index view drop alter add primary key references unique default as distinct union all case when then else end with exists between like asc desc'), '--', ['/*', '*/']],
    css: [/^(css|scss|less)$/, words('important media supports keyframes import from to var calc'), null, ['/*', '*/']],
    markup: [/^(html|htm|xml|svg|vue|svelte|plist|xhtml)$/, new Set(), null, ['<!--', '-->']],
    markdown: [/^(markdown|md|mdx)$/, new Set(), null, null],
    diff: [/^(diff|patch)$/, new Set(), null, null]
  }
  const kind = Object.keys(families).find(key => families[key][0].test(name))
  if (!kind) return null
  const [, keywords, comment, block] = families[kind]
  const ink = (type, text) => V.el('span', { class: 'k-' + type }, text)
  const insensitive = kind === 'sql'
  return (line, state) => {
    if (line.length > 4000) return [[line], state]
    if (kind === 'diff') {
      const type = line.startsWith('@@') ? 'name' : line.startsWith('+') ? 'plus' : line.startsWith('-') ? 'minus' : null
      return [[type ? ink(type, line) : line], '']
    }
    if (kind === 'markdown') {
      const fence = /^\s*(```|~~~)/.exec(line)
      if (state) return [[ink('string', line)], fence?.[1] === state ? '' : state]
      if (fence) return [[ink('string', line)], fence[1]]
      if (/^#{1,6}\s/.test(line)) return [[ink('heading', line)], '']
      return [line.split(/(`[^`]+`|\*\*[^*]+\*\*|\[[^\]]*\]\([^)]*\)|^\s*(?:[-*+]|\d+\.)\s|^\s*>+)/).filter(Boolean).map(part =>
        part.startsWith('`') ? ink('string', part) : part.startsWith('**') ? ink('heading', part) : /^\[/.test(part) ? ink('name', part) : /^\s*([-*+]|\d+\.|>+)\s?$/.test(part) ? ink('keyword', part) : part), '']
    }
    const nodes = []
    let i = 0, plain = ''
    const flush = () => { if (plain) nodes.push(plain); plain = '' }
    const push = (type, text) => { flush(); nodes.push(ink(type, text)); i += text.length }
    if (state) {
      const end = line.indexOf(state)
      const type = state === '*/' || state === '-->' ? 'comment' : 'string'
      if (end < 0) return [[ink(type, line)], state]
      push(type, line.slice(0, end + state.length))
      state = ''
    }
    while (i < line.length) {
      const rest = line.slice(i), c = line[i]
      if (block && rest.startsWith(block[0])) {
        const end = rest.indexOf(block[1], block[0].length)
        if (end < 0) { push('comment', rest); return [nodes, block[1]] }
        push('comment', rest.slice(0, end + block[1].length))
        continue
      }
      if (comment && rest.startsWith(comment) && (comment !== '#' || !i || /\s/.test(line[i - 1]))) { push('comment', rest); break }
      if (kind === 'python' && /^("""|''')/.test(rest)) {
        const mark = rest.slice(0, 3), end = rest.indexOf(mark, 3)
        if (end < 0) { push('string', rest); return [nodes, mark] }
        push('string', rest.slice(0, end + 3))
        continue
      }
      if (kind === 'markup') {
        const tag = /^<\/?[a-zA-Z!?][\w:.-]*|^\/?>|^\b[\w:@.-]+(?==["'])|^"[^"]*"|^&\w+;/.exec(rest)
        if (tag) { push(/^[<>/]/.test(tag[0]) ? 'keyword' : tag[0][0] === '"' ? 'string' : 'name', tag[0]); continue }
        plain += c
        i++
        continue
      }
      if (c === '`' && kind === 'c') {
        const end = /^`(?:\\.|[^`\\])*`/.exec(rest)
        if (!end) { push('string', rest); return [nodes, '`'] }
        push('string', end[0])
        continue
      }
      const string = /^"(?:\\.|[^"\\])*"?/.exec(rest) ?? (kind !== 'rust' || /^'(?:\\.|[^'\\])'/.test(rest) ? /^'(?:\\.|[^'\\])*'?/.exec(rest) : null)
      if (string) {
        const key = kind === 'data' && /^\s*:/.test(rest.slice(string[0].length))
        push(key ? 'name' : 'string', string[0])
        continue
      }
      const number = /^(?:0[xXbo][\da-fA-F_]+|\d[\d_]*(?:\.\d+)?(?:[eE][+-]?\d+)?)\w*/.exec(rest)
      if (number) { push(kind === 'css' || /^\d/.test(number[0]) ? 'literal' : 'name', number[0]); continue }
      const word = /^[A-Za-z_$@][\w$-]*/.exec(kind === 'css' || kind === 'data' ? rest : rest.replace(/^([A-Za-z_$@][\w$]*)-/, '$1 '))
      if (word) {
        const text = word[0]
        if (keywords.has(insensitive ? text.toLowerCase() : text)) push('keyword', text)
        else if (/^\s*\(/.test(rest.slice(text.length)) || (/^(data|css)$/.test(kind) && /^\s*[:=]/.test(rest.slice(text.length)))) push('name', text)
        else { plain += text; i += text.length }
        continue
      }
      plain += c
      i++
    }
    flush()
    return [nodes, '']
  }
}

// MARK: Markdown

/// The Markdown people and models write, with source lines on each block.
/// Raw HTML stays visible as text.
V.markdown = source => {
  const { el } = V
  const lines = source.replace(/\r\n?/g, '\n').split('\n')
  const definitions = {}
  for (const line of lines) {
    const match = /^ {0,3}\[([^\]^][^\]]*)\]:\s+<?(\S+?)>?(?:\s|$)/.exec(line)
    if (match) definitions[match[1].toLowerCase()] = match[2]
  }

  const inline = text => {
    const nodes = []
    // Spans are bounded: an unclosed mark must not scan the rest of the file.
    const pattern = /\\([\\`*_{}[\]()#+\-.!|~<>$])|(`{1,10})([\s\S]{0,1000}?[^`])\2(?!`)|!\[([^\]]{0,500})\]\(([^()\s]{0,2000}(?:\([^()]{0,500}\))?[^()\s]{0,2000})(?:\s{1,20}"[^"]{0,500}")?\)|\[((?:\\.|\[[^\]]{0,500}\]|[^[\]\\]){0,1000})\](?:\(<?([^()\s>]{0,2000}(?:\([^()]{0,500}\))?[^()\s>]{0,2000})>?(?:\s{1,20}"[^"]{0,500}")?\)|\[([^\]]{0,500})\])?|<(https?:\/\/[^\s<>]{1,2000})>|(\*\*|__)(?=\S)([\s\S]{0,1000}?\S)\10|(\*|_)(?=\S)([\s\S]{0,1000}?\S)\12(?!\w)|~~(?=\S)([\s\S]{0,1000}?\S)~~|(https?:\/\/[^\s<>()]*[^\s<>().,;:!?'"»])|(<br\s{0,20}\/?>| {2,100}\n|\\\n)/g
    let from = 0
    for (let match; (match = pattern.exec(text));) {
      const [all, escaped, , code, alt, image, label, url, reference, auto, , strong, mark, emphasis, strike, bare, hard] = match
      // An underscore inside a word is part of the word.
      if (mark === '_' && /\w/.test(text[match.index - 1] ?? '')) { pattern.lastIndex = match.index + 1; continue }
      let node = null
      if (escaped !== undefined) node = escaped
      else if (code !== undefined) node = el('code', {}, code.replace(/^ (.*[^ ].*) $/s, '$1').replace(/\n/g, ' '))
      else if (image !== undefined) node = el('span', { class: 'missing', title: image }, alt || image)
      else if (label !== undefined) {
        const target = url ?? definitions[(reference || label).toLowerCase()]
        if (target === undefined) { pattern.lastIndex = match.index + 1; continue }
        node = el('a', { href: target, title: target }, inline(label))
      } else if (auto || bare) node = el('a', { href: auto ?? bare }, auto ?? bare)
      else if (strong !== undefined) node = el('strong', {}, inline(strong))
      else if (emphasis !== undefined) node = el('em', {}, inline(emphasis))
      else if (strike !== undefined) node = el('del', {}, inline(strike))
      else if (hard) node = el('br')
      if (match.index > from) nodes.push(text.slice(from, match.index))
      nodes.push(node)
      from = match.index + all.length
    }
    if (from < text.length) nodes.push(text.slice(from))
    return nodes
  }

  const list = /^(\s*)([-*+]|\d{1,9}[.)])(\s+|$)(.*)$/
  const cells = line => line.trim().replace(/^\||\|$/g, '').split(/(?<!\\)\|/).map(cell => cell.trim().replaceAll('\\|', '|'))

  /// `items` are [line number, text], so nested blocks keep real numbers.
  const blocks = (items, depth) => {
    const out = []
    const at = (a, b = a) => ({ 'data-line': items[a][0] + (items[b][0] > items[a][0] ? '-' + items[b][0] : '') })
    for (let i = 0; i < items.length;) {
      const line = items[i][1], start = i
      if (!line.trim()) { i++; continue }
      const fence = /^\s*(`{3,}|~{3,})\s*([^`]*)$/.exec(line)
      if (fence) {
        const margin = /^\s*/.exec(line)[0].length, body = []
        for (i++; i < items.length && !new RegExp(`^\\s*${fence[1][0]}{${fence[1].length},}\\s*$`).test(items[i][1]); i++) body.push([items[i][0], items[i][1].slice(Math.min(margin, /^\s*/.exec(items[i][1])[0].length))])
        i = Math.min(items.length, i + 1)
        const color = V.highlighter(fence[2].trim().split(/\s/)[0])
        let state = ''
        out.push(el('pre', { ...at(start, i - 1), class: 'fence' }, body.map(([number, text]) => {
          const [nodes, next] = color ? color(text, state) : [[text], '']
          state = next
          return el('div', { 'data-line': number, class: 'row' }, nodes.length && text ? nodes : '\u200b')
        })))
        continue
      }
      const heading = /^ {0,3}(#{1,6})\s+(.*)$/.exec(line)
      if (heading) {
        // A closing run of # is decoration. Trimmed by hand: a pattern would backtrack.
        const words = heading[2].trimEnd()
        let end = words.length
        while (words[end - 1] === '#') end--
        out.push(el('h' + heading[1].length, at(i), inline(words.slice(0, end).trimEnd())))
        i++
        continue
      }
      if (/^ {0,3}([-*_])(\s*\1){2,}\s*$/.test(line)) { out.push(el('hr', at(i))); i++; continue }
      if (/^ {0,3}\[[^\]^][^\]]*\]:\s/.test(line)) { i++; continue }
      if (/^ {0,3}>/.test(line) && depth < 12) {
        const inner = []
        while (i < items.length && (/^ {0,3}>/.test(items[i][1]) || (items[i][1].trim() && inner.at(-1)?.[1].trim() && !list.test(items[i][1])))) {
          inner.push([items[i][0], items[i][1].replace(/^ {0,3}> ?/, '')])
          i++
        }
        const note = /^\[!(note|tip|important|warning|caution)\]\s*$/i.exec(inner[0][1].trim())
        const kind = note?.[1].toLowerCase()
        out.push(el('blockquote', { ...at(start, i - 1), class: kind && 'note ' + kind },
          kind && el('p', { class: 'note-title', 'data-skip': true }, kind[0].toUpperCase() + kind.slice(1)), blocks(kind ? inner.slice(1) : inner, depth + 1)))
        continue
      }
      const next = items[i + 1]?.[1]
      if (line.includes('|') && next && /^\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$/.test(next) && cells(next).length === cells(line).length) {
        const align = cells(next).map(cell => /^:-+:$/.test(cell) ? 'center' : /-:$/.test(cell) ? 'right' : undefined)
        const row = (index, tag) => el('tr', at(index), align.map((side, c) => el(tag, { style: { textAlign: side } }, inline(cells(items[index][1])[c] ?? ''))))
        const head = row(i, 'th'), body = []
        for (i += 2; i < items.length && items[i][1].includes('|') && items[i][1].trim(); i++) body.push(row(i, 'td'))
        out.push(el('div', { class: 'table' }, el('table', at(start, i - 1), el('thead', {}, head), el('tbody', {}, body))))
        continue
      }
      const item = list.exec(line)
      if (item && depth < 12) {
        const ordered = /\d/.test(item[2]), margin = item[1].length, entries = []
        let loose = false, ahead = 0
        while (i < items.length) {
          const match = list.exec(items[i][1])
          if (!match || match[1].length > margin + 1 || match[1].length < margin || /\d/.test(match[2]) !== ordered) break
          const first = i, indent = match[1].length + match[2].length + Math.min(match[3].length || 1, 4)
          const inner = [[items[i][0], match[4]]]
          for (i++; i < items.length; i++) {
            const text = items[i][1], space = /^\s*/.exec(text)[0].length
            if (!text.trim()) {
              // The next line with words, found once for a whole run of blank ones.
              if (ahead <= i) for (ahead = i + 1; ahead < items.length && !items[ahead][1].trim();) ahead++
              const after = items[ahead]
              if (!after || /^\s*/.exec(after[1])[0].length < Math.min(indent, margin + 2)) break
              loose = true
              inner.push([items[i][0], ''])
            } else if (space >= Math.min(indent, margin + 2)) inner.push([items[i][0], text.slice(Math.min(space, indent))])
            else if (!list.test(text) && inner.at(-1)[1].trim() && !/^\s*(#{1,6}\s|>|```|~~~)/.test(text)) inner.push([items[i][0], text.trim()])
            else break
          }
          const task = /^\[([ xX])\]\s+(.*)$/.exec(inner[0][1])
          if (task) inner[0][1] = task[2]
          const content = blocks(inner, depth + 1)
          entries.push(el('li', { ...at(first, Math.max(first, i - 1)), class: task && 'task' }, task && el('span', { class: 'check' + (task[1] === ' ' ? '' : ' done'), role: 'img', 'aria-label': task[1] === ' ' ? 'Not done' : 'Done', 'data-skip': true }), content))
          let gap = i
          while (gap < items.length && !items[gap][1].trim()) gap++
          const more = gap > i && gap < items.length && list.exec(items[gap][1])
          if (more && more[1].length === margin && /\d/.test(more[2]) === ordered) { loose = true; i = gap }
        }
        out.push(el(ordered ? 'ol' : 'ul', { ...at(start, Math.max(start, i - 1)), start: ordered && parseInt(item[2]) !== 1 ? parseInt(item[2]) : undefined, class: loose ? 'loose' : undefined }, entries))
        continue
      }
      for (i++; i < items.length; i++) {
        const text = items[i][1]
        if (!text.trim() || /^ {0,3}(#{1,6}\s|>|`{3,}|~{3,})/.test(text) || /^\s*([-*+]|1[.)])\s/.test(text) || /^ {0,3}(=+|-+)\s*$/.test(text)) break
      }
      const under = items[i] && /^ {0,3}(=+|-+)\s*$/.exec(items[i][1])
      const words = items.slice(start, i).map(part => part[1].trimStart()).join('\n')
      if (under) { out.push(el(under[1][0] === '=' ? 'h1' : 'h2', at(start, i), inline(words))); i++ }
      else out.push(el('p', at(start, i - 1), inline(words)))
    }
    return out
  }

  let items = lines.map((text, i) => [i + 1, text])
  const parts = []
  if (/^---\s*$/.test(lines[0]) && lines.indexOf('---', 1) > 0) {
    const end = lines.indexOf('---', 1)
    parts.push(el('pre', { class: 'fence front', 'data-line': `1-${end + 1}` }, lines.slice(1, end).join('\n')))
    items = items.slice(end + 1)
  }
  parts.push(...blocks(items, 0))
  if (!parts.length) parts.push(el('p', { class: 'empty', 'data-skip': true }, 'This document is empty.'))
  return el('article', { class: 'markdown' }, parts)
}
