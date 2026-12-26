import SwiftUI

/// LaTeX in replies. Inline formulas become text that wraps and copies with
/// the paragraph. Display formulas get real fractions, roots and matrices.
indirect enum MarkdownMath: Equatable {
    case text(String, italic: Bool)
    case row([MarkdownMath])
    case fraction(MarkdownMath, MarkdownMath, bar: Bool)
    case root(MarkdownMath, index: MarkdownMath?)
    case script(MarkdownMath, up: MarkdownMath?, down: MarkdownMath?, limits: Bool)
    case fence(String, MarkdownMath, String)
    case matrix([[MarkdownMath]], leading: Bool)
    case accent(MarkdownMath, String)

    /// A formula found in the source. The placeholder keeps its length, so
    /// source positions of citations stay right.
    struct Span: Equatable {
        let source: String
        let display: Bool
    }

    static let mark: Unicode.Scalar = "\u{F0000}"
    static let fill: Unicode.Scalar = "\u{F0001}"

    // MARK: Finding formulas

    /// Backslashes and underscores have a meaning in Markdown too, so take
    /// formulas out before parsing. Code keeps its literal text.
    static func extract(_ source: String, streaming: Bool) -> (text: String, spans: [Span]) {
        guard source.contains("$") || source.contains("\\(") || source.contains("\\[") else { return (source, []) }
        let input = Array(source.unicodeScalars)
        var output = input
        var spans: [Span] = []
        var i = 0
        var lineStart = true

        func has(_ text: StaticString, at index: Int) -> Bool {
            let count = text.utf8CodeUnitCount
            guard index + count <= input.count else { return false }
            return text.withUTF8Buffer { bytes in (0..<count).allSatisfy { input[index + $0].value == UInt32(bytes[$0]) } }
        }
        // Where the last search for each closer gave up. A later one that starts
        // before that point cannot succeed, and repeating it is quadratic.
        var gaveUp: [String: Int] = [:]
        func close(_ mark: StaticString, from start: Int, lines: Bool) -> Int? {
            if let end = gaveUp[mark.description], start <= end { return nil }
            var j = start
            while j < input.count {
                if has(mark, at: j) { return j }
                if input[j] == "`" || (!lines && input[j] == "\n" && j + 1 < input.count && input[j + 1] == "\n") { break }
                j += input[j] == "\\" && !has(mark, at: j) ? 2 : 1
            }
            gaveUp[mark.description] = j
            return nil
        }
        func take(_ start: Int, _ body: Range<Int>, _ end: Int, display: Bool) {
            var text = String.UnicodeScalarView()
            text.append(contentsOf: input[body])
            spans.append(Span(source: String(text), display: display))
            output[start] = mark
            for j in start + 1..<end { output[j] = fill }
            i = end
        }

        while i < input.count {
            let c = input[i]
            if lineStart {
                var j = i
                while j < input.count, input[j] == " " { j += 1 }
                if has("```", at: j) || has("~~~", at: j) {
                    // Skip to the closing fence of at least the same length.
                    let tick = input[j]
                    var count = 0
                    while j < input.count, input[j] == tick { count += 1; j += 1 }
                    while j < input.count {
                        while j < input.count, input[j] != "\n" { j += 1 }
                        j += 1
                        var k = j
                        while k < input.count, input[k] == " " { k += 1 }
                        var closing = 0
                        while k < input.count, input[k] == tick { closing += 1; k += 1 }
                        if closing >= count { j = k; break }
                    }
                    i = min(j, input.count)
                    lineStart = false
                    continue
                }
            }
            lineStart = c == "\n"
            if c == "`" {
                var count = 0
                while i < input.count, input[i] == "`" { count += 1; i += 1 }
                var j = i, run = 0
                while j < input.count {
                    if input[j] == "`" { run += 1 } else { if run == count { break }; run = 0 }
                    j += 1
                }
                if run == count { i = j }
                continue
            }
            if has("\\(", at: i), let end = close("\\)", from: i + 2, lines: false) {
                take(i, i + 2..<end, end + 2, display: false)
            } else if has("\\[", at: i), let end = close("\\]", from: i + 2, lines: true) ?? (streaming ? input.count : nil) {
                take(i, i + 2..<end, min(end + 2, input.count), display: true)
            } else if has("$$", at: i), let end = close("$$", from: i + 2, lines: true) ?? (streaming ? input.count : nil), end > i + 2 {
                take(i, i + 2..<end, min(end + 2, input.count), display: true)
            } else if c == "$", !has("$$", at: i), let end = close("$", from: i + 1, lines: false), formula(input, i, end) {
                take(i, i + 1..<end, end + 1, display: false)
            } else {
                i += c == "\\" ? 2 : 1
            }
        }
        guard !spans.isEmpty else { return (source, []) }
        var text = String.UnicodeScalarView()
        text.append(contentsOf: output)
        return (String(text), spans)
    }

    /// Puts formulas back in the order they were taken. Returns the source of a
    /// display formula that stands alone in its paragraph.
    static func insert(_ spans: [Span], next: inout Int, in text: inout AttributedString) -> String? {
        let marks = [Character(mark), Character(fill)]
        var alone: String?
        // One pass: a long paragraph can hold hundreds of formulas.
        var result = AttributedString()
        var cursor = text.startIndex
        var replaced = false
        // A citation mark can stand inside a placeholder and leave a part of
        // it behind, which is dropped.
        func keep(_ end: AttributedString.Index) {
            var from = cursor
            while replaced, let rest = text[from..<end].characters.firstIndex(of: marks[1]) {
                result.append(AttributedString(text[from..<rest]))
                from = text.characters.index(after: rest)
            }
            result.append(AttributedString(text[from..<end]))
        }
        while next < spans.count, let start = text[cursor...].characters.firstIndex(of: marks[0]) {
            var end = text.characters.index(after: start)
            while end < text.endIndex, text.characters[end] == marks[1] { end = text.characters.index(after: end) }
            let span = spans[next]
            next += 1
            keep(start)
            if span.display, result.characters.isEmpty, text.characters[end...].allSatisfy(\.isWhitespace) { alone = span.source }
            var formula = parse(span.source).inline()
            if let link = text[start..<end].runs.first?.link { formula.link = link }
            result.append(formula)
            cursor = end
            replaced = true
        }
        if replaced {
            keep(text.endIndex)
            text = result
        }
        return alone
    }

    /// Dollar signs are usually money. Accept only text that reads as math.
    private static func formula(_ input: [Unicode.Scalar], _ start: Int, _ end: Int) -> Bool {
        let body = input[(start + 1)..<end]
        guard let first = body.first, let last = body.last, body.count <= 400, !body.contains("\n"),
              !first.properties.isWhitespace, !last.properties.isWhitespace,
              end + 1 >= input.count || !("0"..."9").contains(input[end + 1]) else { return false }
        if body.contains(where: { "\\^_={}<>".unicodeScalars.contains($0) }) { return true }
        // A lone variable such as $x$ or $n + 1$, never "$5 and $6".
        return first.properties.isAlphabetic && body.count <= 12 && !body.contains { $0.value > 127 } &&
            body.split(whereSeparator: { !$0.properties.isAlphabetic }).allSatisfy { $0.count <= 2 }
    }

    // MARK: Parsing

    static func parse(_ source: String) -> MarkdownMath {
        var parser = Parser(Array(source))
        let result = parser.row(until: nil)
        return parser.tooComplex ? .text(source.trimmingCharacters(in: .whitespacesAndNewlines), italic: false) : result
    }

    private struct Parser {
        let input: [Character]
        var i = 0
        var depth = 0
        var atoms = 0
        /// Such a formula is shown as its source. Laying it out would stall the window.
        var tooComplex = false

        init(_ input: [Character]) { self.input = Array(input.prefix(20_000)) }

        mutating func giveUp() { tooComplex = true; i = input.count }

        mutating func space() { while i < input.count, input[i].isWhitespace { i += 1 } }

        mutating func command() -> String {
            var name = ""
            while i < input.count, input[i].isASCII, input[i].isLetter { name.append(input[i]); i += 1 }
            if name.isEmpty, i < input.count { name = String(input[i]); i += 1 }
            else if i < input.count, input[i] == "*" { i += 1 }
            return name
        }

        /// `\right` must not match `\rightarrow`.
        func peek(_ text: String) -> Bool {
            guard input[i...].starts(with: text) else { return false }
            let next = i + text.count
            return text.count < 3 || next >= input.count || !(input[next].isASCII && input[next].isLetter)
        }

        /// Text of `{…}` as it is, for \text and environment names.
        mutating func literal() -> String {
            space()
            guard i < input.count, input[i] == "{" else { return "" }
            i += 1
            var text = "", level = 1
            while i < input.count {
                if input[i] == "{" { level += 1 }
                if input[i] == "}" { level -= 1; if level == 0 { i += 1; break } }
                if input[i] == "\\", i + 1 < input.count, "%$&#_{} ".contains(input[i + 1]) { i += 1 }
                text.append(input[i])
                i += 1
            }
            return text
        }

        mutating func argument() -> MarkdownMath {
            depth += 1
            defer { depth -= 1 }
            if depth > 24 { giveUp() }
            space()
            guard i < input.count else { return .row([]) }
            if input[i] == "{" { i += 1; return row(until: "}") }
            if "^_&}".contains(input[i]) { return .row([]) }
            return atom() ?? .row([])
        }

        /// Stops at the closing mark and consumes it.
        mutating func row(until end: String?) -> MarkdownMath {
            depth += 1
            defer { depth -= 1 }
            if depth > 24 { giveUp() }
            var items: [MarkdownMath] = []
            var scripts = 0
            while true {
                space()
                guard i < input.count else { break }
                if let end, peek(end) { i += end.count; break }
                if end != nil, peek("\\end") || peek("\\right") || input[i] == "&" || peek("\\\\") { break }
                if input[i] == "^" || input[i] == "_" {
                    let up = input[i] == "^"
                    i += 1
                    scripts += 1
                    if scripts > 8 { giveUp() }
                    let script = argument()
                    let base = items.popLast() ?? .row([])
                    if case .script(let inner, let a, let b, let limits) = base, (up ? a : b) == nil {
                        items.append(.script(inner, up: up ? script : a, down: up ? b : script, limits: limits))
                    } else {
                        items.append(.script(base, up: up ? script : nil, down: up ? nil : script, limits: base.limits))
                    }
                    continue
                }
                if input[i] == "'" {
                    var primes = ""
                    while i < input.count, input[i] == "'" { primes += "′"; i += 1 }
                    items.append(.text(primes, italic: false))
                    continue
                }
                if peek("\\\\") || input[i] == "&" { i += input[i] == "&" ? 1 : 2; items.append(.text("  ", italic: false)); continue }
                scripts = 0
                // A sign before a value has no space after it.
                if items.isEmpty, input[i] == "-" { i += 1; items.append(.text("−", italic: false)); continue }
                if let item = atom() { items.append(item) }
            }
            return items.count == 1 ? items[0] : .row(items)
        }

        mutating func atom() -> MarkdownMath? {
            space()
            guard i < input.count else { return nil }
            atoms += 1
            if atoms > 4_000 { giveUp(); return nil }
            let c = input[i]
            if c == "{" { i += 1; return row(until: "}") }
            if c == "}" { i += 1; return nil }
            if c == "~" { i += 1; return .text(" ", italic: false) }
            guard c == "\\" else {
                i += 1
                if c.isNumber || c == "." {
                    var number = String(c)
                    while i < input.count, input[i].isNumber || (input[i] == "." && i + 1 < input.count && input[i + 1].isNumber) { number.append(input[i]); i += 1 }
                    return .text(number, italic: false)
                }
                if c.isLetter { return .text(String(c), italic: c.isASCII) }
                return .text(MarkdownMath.spaced(c), italic: false)
            }
            i += 1
            let name = command()
            switch name {
            case "frac", "dfrac", "tfrac", "cfrac": let top = argument(); return .fraction(top, argument(), bar: true)
            case "binom": let top = argument(); return .fence("(", .fraction(top, argument(), bar: false), ")")
            case "sqrt":
                space()
                var index: MarkdownMath?
                if i < input.count, input[i] == "[" { i += 1; index = row(until: "]") }
                return .root(argument(), index: index)
            case "text", "mathrm", "textrm", "operatorname", "mathsf", "texttt", "mathtt", "textsf", "mbox": return .text(literal(), italic: false)
            case "textbf", "mathbf", "boldsymbol", "bm", "textit", "mathit", "displaystyle", "mathcal", "mathscr", "mathfrak":
                if name == "displaystyle" { return .row([]) }
                return argument()
            case "mathbb":
                let letters: [Character: String] = ["R": "ℝ", "N": "ℕ", "Z": "ℤ", "Q": "ℚ", "C": "ℂ", "P": "ℙ", "E": "𝔼", "H": "ℍ", "F": "𝔽", "1": "𝟙"]
                return .text(literal().map { letters[$0] ?? String($0) }.joined(), italic: false)
            case "hat", "widehat": return .accent(argument(), "\u{302}")
            case "bar", "overline": return .accent(argument(), "\u{304}")
            case "vec", "overrightarrow": return .accent(argument(), "\u{20D7}")
            case "dot": return .accent(argument(), "\u{307}")
            case "ddot": return .accent(argument(), "\u{308}")
            case "tilde", "widetilde": return .accent(argument(), "\u{303}")
            case "underline", "boxed", "underbrace", "overbrace", "cancel", "phantom": return argument()
            case "overset", "stackrel": let up = argument(); return .script(argument(), up: up, down: nil, limits: true)
            case "underset": let down = argument(); return .script(argument(), up: nil, down: down, limits: true)
            case "left":
                let open = delimiter()
                let body = row(until: "\\right")
                return .fence(open, body, delimiter())
            case "right", "middle": return .text(delimiter(), italic: false)
            case "big", "Big", "bigg", "Bigg", "bigl", "bigr", "Bigl", "Bigr", "biggl", "biggr", "Biggl", "Biggr", "limits", "nolimits", "nonumber", "notag", "quad", "qquad":
                return name.hasSuffix("quad") ? .text(name == "quad" ? "  " : "    ", italic: false) : nil
            case "label", "tag", "color", "hspace", "vspace": let value = literal(); return name == "tag" ? .text("  (\(value))", italic: false) : nil
            case "begin": return environment(literal())
            case "end": _ = literal(); return nil
            case ",", ":", ";", " ": return .text("\u{2009}", italic: false)
            case "!": return nil
            case "{", "}", "%", "$", "&", "#", "_": return .text(name, italic: false)
            case "|": return .text("‖", italic: false)
            default:
                if let symbol = MarkdownMath.symbols[name] { return .text(symbol, italic: false) }
                if MarkdownMath.functions.contains(name) { return .text(name + "\u{2009}", italic: false) }
                return .text("\\" + name, italic: false)
            }
        }

        mutating func delimiter() -> String {
            space()
            guard i < input.count else { return "" }
            let c = input[i]
            i += 1
            guard c == "\\" else { return c == "." ? "" : String(c) }
            let name = command()
            return ["{": "{", "}": "}", "|": "‖", "langle": "⟨", "rangle": "⟩", "lfloor": "⌊", "rfloor": "⌋",
                    "lceil": "⌈", "rceil": "⌉", "vert": "|", "lvert": "|", "rvert": "|", "Vert": "‖", "lVert": "‖", "rVert": "‖"][name] ?? name
        }

        mutating func environment(_ name: String) -> MarkdownMath {
            if name.hasPrefix("array") || name.hasPrefix("alignedat") { _ = literal() }
            var rows: [[MarkdownMath]] = [[]]
            while i < input.count {
                let before = i
                rows[rows.count - 1].append(row(until: "\u{0}"))
                if i < input.count, input[i] == "&" { i += 1; continue }
                if peek("\\\\") {
                    i += 2
                    if i < input.count, input[i] == "[" { while i < input.count, input[i] != "]" { i += 1 }; i = min(i + 1, input.count) }
                    rows.append([])
                    continue
                }
                if peek("\\end") { i += 4; _ = literal(); break }
                if peek("\\right") { break }
                if i == before { i += 1 }
            }
            if rows.last?.allSatisfy({ $0 == .row([]) }) == true { rows.removeLast() }
            let aligned = name.hasPrefix("align") || name.hasPrefix("split") || name.hasPrefix("gather") || name.hasPrefix("eq")
            let body = MarkdownMath.matrix(rows, leading: aligned || name.hasPrefix("cases"))
            switch name {
            case "pmatrix": return .fence("(", body, ")")
            case "bmatrix": return .fence("[", body, "]")
            case "Bmatrix": return .fence("{", body, "}")
            case "vmatrix": return .fence("|", body, "|")
            case "Vmatrix": return .fence("‖", body, "‖")
            case "cases": return .fence("{", body, "")
            default: return body
            }
        }
    }

    fileprivate var limits: Bool {
        switch self {
        case .text(let text, _): ["∑", "∏", "⋃", "⋂", "∐", "lim", "max", "min", "sup", "inf", "argmax", "argmin", "limsup", "liminf"]
                .contains(text.trimmingCharacters(in: .whitespaces.union(CharacterSet(charactersIn: "\u{2009}"))))
        case .script(_, _, _, let limits): limits
        default: false
        }
    }

    private static func spaced(_ c: Character) -> String {
        switch c {
        case "=", "<", ">", "+", "≤", "≥", "≈", "≠": "\u{2009}\(c)\u{2009}"
        case "-": "\u{2009}−\u{2009}"
        case "*": "∗"
        case ",": ",\u{2009}"
        default: String(c)
        }
    }

    private static let functions: Set<String> = ["sin", "cos", "tan", "cot", "sec", "csc", "arcsin", "arccos", "arctan", "sinh", "cosh", "tanh", "log", "ln", "lg",
        "exp", "lim", "max", "min", "sup", "inf", "det", "dim", "ker", "deg", "gcd", "arg", "argmax", "argmin", "limsup", "liminf", "Pr", "mod", "hom"]

    private static let symbols: [String: String] = {
        var table: [String: String] = [
            "alpha": "α", "beta": "β", "gamma": "γ", "delta": "δ", "epsilon": "ϵ", "varepsilon": "ε", "zeta": "ζ", "eta": "η", "theta": "θ",
            "vartheta": "ϑ", "iota": "ι", "kappa": "κ", "lambda": "λ", "mu": "μ", "nu": "ν", "xi": "ξ", "pi": "π", "rho": "ρ", "sigma": "σ",
            "tau": "τ", "upsilon": "υ", "phi": "ϕ", "varphi": "φ", "chi": "χ", "psi": "ψ", "omega": "ω", "Gamma": "Γ", "Delta": "Δ",
            "Theta": "Θ", "Lambda": "Λ", "Xi": "Ξ", "Pi": "Π", "Sigma": "Σ", "Phi": "Φ", "Psi": "Ψ", "Omega": "Ω",
            "infty": "∞", "partial": "∂", "nabla": "∇", "sum": "∑", "prod": "∏", "coprod": "∐", "int": "∫", "iint": "∬", "iiint": "∭", "oint": "∮",
            "bigcup": "⋃", "bigcap": "⋂", "cdots": "⋯", "ldots": "…", "dots": "…", "vdots": "⋮", "ddots": "⋱", "forall": "∀", "exists": "∃",
            "nexists": "∄", "emptyset": "∅", "varnothing": "∅", "neg": "¬", "lnot": "¬", "prime": "′", "degree": "°", "angle": "∠", "hbar": "ℏ", "ell": "ℓ",
            "Re": "ℜ", "Im": "ℑ", "aleph": "ℵ", "top": "⊤", "bot": "⊥", "langle": "⟨", "rangle": "⟩", "lfloor": "⌊", "rfloor": "⌋",
            "lceil": "⌈", "rceil": "⌉", "lvert": "|", "rvert": "|", "vert": "|", "Vert": "‖", "lVert": "‖", "rVert": "‖", "star": "⋆", "ast": "∗", "circ": "∘", "bullet": "•", "colon": ":", "checkmark": "✓"
        ]
        let relations = ["times": "×", "cdot": "·", "div": "÷", "pm": "±", "mp": "∓", "leq": "≤", "le": "≤", "geq": "≥", "ge": "≥", "neq": "≠", "ne": "≠",
            "approx": "≈", "equiv": "≡", "sim": "∼", "simeq": "≃", "cong": "≅", "propto": "∝", "ll": "≪", "gg": "≫", "in": "∈", "notin": "∉",
            "ni": "∋", "subset": "⊂", "subseteq": "⊆", "supset": "⊃", "supseteq": "⊇", "cup": "∪", "cap": "∩", "setminus": "∖", "wedge": "∧",
            "land": "∧", "vee": "∨", "lor": "∨", "oplus": "⊕", "otimes": "⊗", "perp": "⊥", "parallel": "∥", "mid": "∣", "to": "→", "rightarrow": "→",
            "leftarrow": "←", "leftrightarrow": "↔", "Rightarrow": "⇒", "Leftarrow": "⇐", "Leftrightarrow": "⇔", "implies": "⟹", "iff": "⟺",
            "mapsto": "↦", "longrightarrow": "⟶", "uparrow": "↑", "downarrow": "↓", "models": "⊨", "vdash": "⊢", "therefore": "∴", "because": "∵", "coloneqq": "≔", "triangleq": "≜"]
        for (name, symbol) in relations { table[name] = "\u{2009}\(symbol)\u{2009}" }
        return table
    }()

    // MARK: Inline text

    /// Unicode has raised and lowered digits. Other scripts use a small font.
    func inline() -> AttributedString {
        switch self {
        case .text(let text, let italic):
            var result = AttributedString(text)
            if italic { result.inlinePresentationIntent = .emphasized }
            return result
        case .row(let items): return items.reduce(into: AttributedString()) { $0.append($1.inline()) }
        case .fraction(let top, let bottom, _):
            var result = top.grouped()
            result.append(AttributedString("/"))
            result.append(bottom.grouped())
            return result
        case .root(let body, let index):
            var result = AttributedString()
            if let index { result.append(Self.raised(index, up: true)) }
            result.append(AttributedString("√"))
            result.append(body.grouped())
            return result
        case .script(let base, let up, let down, _):
            var result = base.inline()
            if let down { result.append(Self.raised(down, up: false)) }
            if let up { result.append(Self.raised(up, up: true)) }
            return result
        case .fence(let open, let body, let close):
            return AttributedString(open) + body.inline() + AttributedString(close)
        case .matrix(let rows, _):
            var result = AttributedString()
            for (index, row) in rows.enumerated() {
                if index > 0 { result.append(AttributedString("; ")) }
                for (column, cell) in row.enumerated() {
                    if column > 0 { result.append(AttributedString("  ")) }
                    result.append(cell.inline())
                }
            }
            return result
        case .accent(let body, let mark):
            var result = body.inline()
            result.append(AttributedString(mark))
            return result
        }
    }

    private func grouped() -> AttributedString {
        switch self {
        case .text, .fence, .accent: return inline()
        case .script(let base, _, _, _): if case .text = base { return inline() }
        case .row(let items) where items.count == 0: return inline()
        case .row(let items) where items.allSatisfy({ if case .text(let text, _) = $0 { return text.allSatisfy { $0.isLetter || $0.isNumber } }; return false }):
            return inline()
        default: break
        }
        return AttributedString("(") + inline() + AttributedString(")")
    }

    private static func raised(_ node: MarkdownMath, up: Bool) -> AttributedString {
        let content = node.inline()
        let plain = String(content.characters).filter { $0 != "\u{2009}" }
        let digits: [Character: Character] = up
            ? ["0": "⁰", "1": "¹", "2": "²", "3": "³", "4": "⁴", "5": "⁵", "6": "⁶", "7": "⁷", "8": "⁸", "9": "⁹", "+": "⁺", "−": "⁻", "(": "⁽", ")": "⁾", "n": "ⁿ", "i": "ⁱ", "′": "′", "∗": "*"]
            : ["0": "₀", "1": "₁", "2": "₂", "3": "₃", "4": "₄", "5": "₅", "6": "₆", "7": "₇", "8": "₈", "9": "₉", "+": "₊", "−": "₋", "(": "₍", ")": "₎"]
        let mapped = plain.compactMap { digits[$0] }
        if mapped.count == plain.count { return AttributedString(String(mapped)) }
        var result = AttributedString(plain)
        result.font = .system(size: 10.5)
        result.baselineOffset = up ? 5 : -3
        return result
    }
}

// MARK: Display

/// One formula on its own line. A wide one scrolls sideways.
struct MarkdownFormula: View {
    let source: String
    let commentary: Bool
    @Environment(\.helixType) private var type

    var body: some View {
        let node = MarkdownMath.parse(source)
        let formula = FormulaLayout.make(node, size: type.size + 3)
            .view(ink: commentary ? .helixOutput : .helixConversation)
            .padding(.vertical, 6)
        ViewThatFits(in: .horizontal) {
            formula.fixedSize().frame(maxWidth: .infinity)
            ScrollView(.horizontal) { formula.fixedSize().padding(.bottom, 8) }.fixedSize(horizontal: false, vertical: true)
        }
        .textSelection(.disabled)
        .contentShape(Rectangle())
        .contextMenu { Button("Copy LaTeX") { HelixFormat.copy(source.trimmingCharacters(in: .whitespacesAndNewlines)) } }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Formula: " + String(node.inline().characters))
    }
}

/// A formula is a single drawing. Each term contributes its width, the room
/// above and below its baseline, and a few glyphs or rules. A streamed equation
/// no longer builds and measures a nested SwiftUI view for each symbol.
private struct FormulaLayout {
    private enum Mark {
        case glyph(Text)
        case rule(Path, CGFloat)
    }

    private var width, height, baseline: CGFloat
    private var marks: [(CGPoint, Mark)] = []

    private init(_ width: CGFloat, _ height: CGFloat, _ baseline: CGFloat) {
        (self.width, self.height, self.baseline) = (width, height, baseline)
    }

    private mutating func add(_ part: Self, _ x: CGFloat, _ y: CGFloat) {
        for (point, mark) in part.marks { marks.append((CGPoint(x: point.x + x, y: point.y + y), mark)) }
    }

    private mutating func line(_ y: CGFloat, inset: CGFloat = 0) {
        var rule = Path()
        rule.move(to: CGPoint(x: inset, y: y))
        rule.addLine(to: CGPoint(x: width - inset, y: y))
        marks.append((.zero, .rule(rule, 1)))
    }

    func view(ink: Color) -> some View {
        Canvas { context, _ in
            // Leave room for italic overhangs and the tip of a radical.
            context.translateBy(x: 2, y: 2)
            for (point, mark) in marks {
                switch mark {
                case .glyph(let text):
                    context.draw(text.foregroundColor(ink), at: point, anchor: .topLeading)
                case .rule(let path, let weight):
                    var pen = context
                    pen.translateBy(x: point.x, y: point.y)
                    pen.stroke(path, with: .color(ink), lineWidth: weight)
                }
            }
        }
        .frame(width: width + 4, height: height + 4)
        .padding(-2)
        .alignmentGuide(.firstTextBaseline) { _ in baseline }
    }

    private static func glyph(_ text: String, italic: Bool, size: CGFloat) -> Self {
        let large = ["∑", "∏", "∫", "∬", "∭", "∮", "⋃", "⋂"].contains(text)
        let points = large ? size * 1.5 : size
        let regular = NSFont.systemFont(ofSize: points, weight: large ? .light : .regular)
        let face = regular.fontDescriptor.withDesign(.serif).flatMap { NSFont(descriptor: $0, size: points) } ?? regular
        let font = italic ? NSFontManager.shared.convert(face, toHaveTrait: .italicFontMask) : face
        let bounds = (text as NSString).boundingRect(with: CGSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude),
                                                    options: [.usesLineFragmentOrigin, .usesFontLeading], attributes: [.font: font])
        var result = Self(ceil(bounds.width * 2) / 2, ceil(bounds.height), ceil(font.ascender))
        result.marks = [(.zero, .glyph(Text(verbatim: text).font(Font(font))))]
        return result
    }

    /// Place the terms on one baseline. Superscripts and subscripts share a column.
    private static func row(_ terms: [Self], spacing: CGFloat, stacked: Bool = false) -> Self {
        let above = terms.map(\.baseline).max() ?? 0
        let below = terms.map { $0.height - $0.baseline }.max() ?? 0
        var result = Self(0, above + below, above)
        for term in terms {
            let x = stacked ? 0 : result.width + (result.width > 0 ? spacing : 0)
            result.add(term, x, above - term.baseline)
            result.width = max(result.width, x + term.width)
        }
        return result
    }

    static func make(_ node: MarkdownMath, size: CGFloat) -> Self {
        let small = max(9, (size * 0.72).rounded())
        switch node {
        case .text(let text, let italic):
            return glyph(text, italic: italic, size: size)
        case .row(let items):
            return row(items.map { make($0, size: size) }, spacing: 0.5)
        case .fraction(let top, let bottom, let bar):
            let a = make(top, size: size * 0.92), b = make(bottom, size: size * 0.92)
            let width = max(a.width, b.width) + 4, height = a.height + b.height + (bar ? 7 : 5)
            var result = Self(width, height, height / 2 + size * 0.27)
            result.add(a, (width - a.width) / 2, 0)
            if bar { result.line(a.height + 3.5, inset: 2) }
            result.add(b, (width - b.width) / 2, height - b.height)
            return result
        case .root(let body, let index):
            let value = make(body, size: size), lead = size * 0.75
            var root = Self(value.width + lead + 2, value.height + 4, value.baseline + 4)
            root.add(value, lead, 4)
            let path = RootShape(lead: size * 0.7).path(in: CGRect(x: 0, y: 0, width: root.width, height: root.height))
            root.marks.append((.zero, .rule(path, 1.1)))
            guard let index else { return root }
            var power = make(index, size: small * 0.9)
            power.baseline += size * 0.45
            return row([power, root], spacing: -5)
        case .script(let base, let up, let down, let limits):
            let value = make(base, size: size)
            var top = up.map { make($0, size: small) }, bottom = down.map { make($0, size: small) }
            if limits {
                let width = max(value.width, top?.width ?? 0, bottom?.width ?? 0) + 4
                let y = top.map { $0.height + 1 } ?? 0
                let height = y + value.height + (bottom.map { 1 + $0.height } ?? 0)
                var result = Self(width, height, y + value.baseline)
                result.add(value, (width - value.width) / 2, y)
                if let top { result.add(top, (width - top.width) / 2, 0) }
                if let bottom { result.add(bottom, (width - bottom.width) / 2, height - bottom.height) }
                return result
            }
            top?.baseline += size * 0.42
            bottom?.baseline -= size * 0.24
            let column = row([top, bottom].compactMap { $0 }, spacing: 0, stacked: true)
            return row([value, column], spacing: 1)
        case .fence(let open, let body, let close):
            let value = make(body, size: size), edge = size * 0.42
            let before = open.isEmpty ? 0 : edge + 2, after = close.isEmpty ? 0 : edge + 2
            var result = Self(before + value.width + after, value.height, value.baseline)
            result.add(value, before, 0)
            for (mark, x) in [(open, 0), (close, result.width - edge)] where !mark.isEmpty {
                let path = FenceShape(mark: mark).path(in: CGRect(x: 0, y: 0, width: edge, height: value.height))
                result.marks.append((CGPoint(x: x, y: 0), .rule(path, 1.15)))
            }
            return result
        case .matrix(let rows, let leading):
            let cells = rows.map { $0.map { make($0, size: size) } }
            var widths = Array(repeating: CGFloat.zero, count: cells.map(\.count).max() ?? 0)
            for row in cells { for (i, cell) in row.enumerated() { widths[i] = max(widths[i], cell.width) } }
            let spacing: CGFloat = leading ? 4 : 14
            var result = Self(widths.reduce(0, +) + CGFloat(max(0, widths.count - 1)) * spacing, 0, 0)
            for row in cells {
                let base = row.map(\.baseline).max() ?? 0
                var x: CGFloat = 0
                if result.height > 0 { result.height += 7 }
                for (i, cell) in row.enumerated() {
                    result.add(cell, x + (leading ? 0 : (widths[i] - cell.width) / 2), result.height + base - cell.baseline)
                    x += widths[i] + spacing
                }
                result.height += base + (row.map { $0.height - $0.baseline }.max() ?? 0)
            }
            result.baseline = result.height / 2 + size * 0.27
            return result
        case .accent(let body, let mark):
            if case .text(let text, let italic) = body { return glyph(text + mark, italic: italic, size: size) }
            let value = make(body, size: size)
            var result = Self(value.width, value.height + 3, value.baseline + 3)
            result.add(value, 0, 3)
            result.line(0.5)
            return result
        }
    }
}

private struct RootShape: Shape {
    let lead: CGFloat

    func path(in rect: CGRect) -> Path {
        Path { path in
            path.move(to: CGPoint(x: 1, y: rect.maxY - rect.height * 0.42))
            path.addLine(to: CGPoint(x: lead * 0.28, y: rect.maxY - rect.height * 0.48))
            path.addLine(to: CGPoint(x: lead * 0.55, y: rect.maxY - 1))
            path.addLine(to: CGPoint(x: lead, y: 1))
            path.addLine(to: CGPoint(x: rect.maxX, y: 1))
        }
    }
}

private struct FenceShape: Shape {
    let mark: String

    func path(in rect: CGRect) -> Path {
        let flip = [")", "]", "}", "⟩", "⌋", "⌉"].contains(mark)
        let (w, h) = (rect.width, rect.height)
        func p(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: (flip ? 1 - x : x) * w, y: y * h) }
        return Path { path in
            switch mark {
            case "(", ")":
                path.move(to: p(0.85, 0))
                path.addQuadCurve(to: p(0.85, 1), control: p(-0.25, 0.5))
            case "[", "]", "⌊", "⌋", "⌈", "⌉":
                path.move(to: p(0.85, 0))
                if mark == "⌊" || mark == "⌋" { path.move(to: p(0.3, 0)) } else { path.addLine(to: p(0.3, 0)) }
                path.addLine(to: p(0.3, 1))
                if mark != "⌈", mark != "⌉" { path.addLine(to: p(0.85, 1)) }
            case "{", "}":
                path.move(to: p(0.9, 0))
                path.addCurve(to: p(0.1, 0.5), control1: p(0.2, 0), control2: p(0.8, 0.46))
                path.addCurve(to: p(0.9, 1), control1: p(0.8, 0.54), control2: p(0.2, 1))
            case "⟨", "⟩", "<", ">":
                path.move(to: p(0.8, 0))
                path.addLine(to: p(0.2, 0.5))
                path.addLine(to: p(0.8, 1))
            case "‖":
                for x in [0.3, 0.7] { path.move(to: p(x, 0)); path.addLine(to: p(x, 1)) }
            default:
                path.move(to: p(0.5, 0))
                path.addLine(to: p(0.5, 1))
            }
        }
    }
}
