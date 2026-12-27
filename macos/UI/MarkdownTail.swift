import Foundation

/// Preview the unfinished end of the last block. Foundation identifies the
/// block first. Only change the suffix, so earlier source positions stay valid.
struct MarkdownTail {
    private let prefix: Substring
    private var closing = ""

    static func preview(_ source: String, parsed: AttributedString, options: AttributedString.MarkdownParsingOptions)
        -> (String, AttributedString)? {
        guard let edit = pending(source, parsed: parsed) else { return nil }
        let text = String(edit.prefix) + edit.closing
        guard let ready = try? AttributedString(markdown: text, options: options) else { return nil }
        // An ambiguous closer can itself become visible. Check for extra
        // punctuation only on a possible collision (e.g. a label ending in ")").
        if let last = ready.characters.last, edit.closing.contains(last) {
            for mark in Set(edit.closing) {
                if ready.characters.count(where: { $0 == mark }) > parsed.characters.count(where: { $0 == mark }) { return nil }
            }
        }
        return (text, ready)
    }

    private static func pending(_ source: String, parsed: AttributedString) -> Self? {
        guard let (intent, range) = parsed.runs[\.presentationIntent].last,
              let kind = intent?.components.first?.kind else { return nil }
        let line = lastLine(source[...])
        let block = parsed[range]
        if case .codeBlock = kind {
            // A partial closing fence would otherwise add a line to the code.
            guard let tick = line.last, tick == "`" || tick == "~",
                  let position = block.runs.first?.markdownSourcePosition,
                  position.startColumn <= 4 || (intent?.components.count ?? 0) > 1,
                  let code = MarkdownLines(source).range(position) else { return nil }
            let opening = source[code].prefix { $0 == tick }.count
            guard opening >= 3, line.reversed().prefix(while: { $0 == tick }).count < opening else { return nil }
            // Foundation has stripped the surrounding list or quote markers.
            let tail = block.characters.dropLast().reversed().prefix { !$0.isNewline }
            let indent = tail.drop(while: { $0 == tick })
            guard tail.first == tick, indent.count < 4, indent.allSatisfy({ $0 == " " }) else { return nil }
            return Self(prefix: source[..<line.startIndex])
        }
        switch kind {
        case .paragraph, .header:
            if let cut = tableStart(line, source: source, block: block, kind: kind) {
                return Self(prefix: source[..<cut])
            }
        case .tableCell:
            // Only the last cell can still be receiving text.
            let cell = line.lastIndex(of: "|").map { line[line.index(after: $0)...] } ?? line
            return inline(source, text: cell, block: block)
        default: return nil
        }
        // Spans can cross the soft breaks within this paragraph.
        var text = line.isEmpty ? lastLine(source.dropLast()) : line
        for run in block.runs where run.inlinePresentationIntent?.contains(.softBreak) == true {
            // Substring.dropLast() counts the entire prefix on every line.
            guard text.startIndex > source.startIndex else { break }
            let previous = lastLine(source[..<source.index(before: text.startIndex)])
            guard !previous.isEmpty else { break }
            text = source[previous.startIndex..<text.endIndex]
        }
        return inline(source, text: text, block: block)
    }

    /// A possible header is ordinary prose until enough of the next line
    /// arrives. The first dashes can even turn it into a Setext heading.
    private static func tableStart(_ line: Substring, source: String, block: AttributedSubstring, kind: PresentationIntent.Kind) -> String.Index? {
        let head = line.drop(while: { $0.isWhitespace || $0 == ">" })
        if line.startIndex > source.startIndex, head.allSatisfy({ "|:- \t".contains($0) }) {
            let previous = lastLine(source[..<line.startIndex].dropLast())
            let title = previous.drop(while: { $0.isWhitespace || $0 == ">" })
            // Without a leading pipe the title was already visible. Keep
            // that line in place until Foundation recognizes the table.
            if title.first != "|", !head.isEmpty, title.contains("|") { return line.startIndex }
            if title.first == "|" {
                // A lone pipe below an existing table starts a new paragraph.
                if case .header = kind { return previous.startIndex }
                if head.isEmpty || block.runs.contains(where: { $0.inlinePresentationIntent?.contains(.softBreak) == true }) {
                    return previous.startIndex
                }
            }
        }
        return head.first == "|" ? line.startIndex : nil
    }

    private static func lastLine(_ text: Substring) -> Substring {
        guard let newline = text.lastIndex(where: \.isNewline) else { return text }
        return text[text.index(after: newline)...]
    }

    private enum Destination {
        case closed(String.Index), pending, invalid
    }

    /// The opening parenthesis follows a label. Skip escaped punctuation and
    /// balanced parentheses inside URLs, then allow a quoted Markdown title.
    private static func destination(_ text: Substring) -> Destination {
        var index = text.index(after: text.startIndex), depth = 1
        var title: Character?
        while index < text.endIndex {
            let c = text[index]
            text.formIndex(after: &index)
            if c == "\\" {
                if index < text.endIndex { text.formIndex(after: &index) }
            } else if let quote = title {
                if c == quote { title = nil }
            } else if c == "(" {
                depth += 1
            } else if c == ")" {
                depth -= 1
                if depth == 0 { return .closed(index) }
            } else if c.isWhitespace {
                // An invalid link must not swallow an ordinary sentence.
                while index < text.endIndex, text[index].isWhitespace { text.formIndex(after: &index) }
                guard index < text.endIndex else { return .pending }
                let next = text[index]
                if next == ")" { continue }
                guard next == "\"" || next == "'" || next == "(" else { return .invalid }
                title = next == "(" ? ")" : next
                text.formIndex(after: &index)
            }
        }
        return .pending
    }

    private static func inline(_ source: String, text: Substring, block: AttributedSubstring) -> Self? {
        var index = text.startIndex, end = text.endIndex
        var closers: [String] = []
        var ticks = 0
        var label: (start: String.Index, level: Int, preview: Bool)?
        while index < end {
            let start = index, c = text[start]
            text.formIndex(after: &index)
            if c == "\\", ticks == 0 {
                if index < end { text.formIndex(after: &index) }
                else if !closers.isEmpty { end = start }
                continue
            }
            if c == "`" {
                while index < end, text[index] == c { text.formIndex(after: &index) }
                let count = text[start..<index].count
                if ticks == 0 {
                    // An opening fence with no body has no run of its own,
                    // including inside a list or quote. Leave the language alone.
                    guard count < 3 else { return nil }
                    if index == end { end = start; break }
                    ticks = count
                } else if count == ticks {
                    ticks = 0
                } else if index == end, count < ticks {
                    ticks -= count
                }
                continue
            }
            guard ticks == 0, c == "[" || c == "]" || c == "*" || c == "_" || c == "~" else { continue }
            let left = start == text.startIndex ? nil : text[text.index(before: start)]
            let boundary = left.map { $0.isWhitespace || ($0.isPunctuation && $0 != "/") } ?? true
            if c == "[" {
                guard label == nil else { return nil }
                // Keep calls like a[0], callouts and numbered references
                // literal unless followed by an actual destination.
                let plain = index < end && (text[index] == "!" || text[index] == "^" || text[index].isWhitespace || text[index].isNumber)
                label = (start, closers.count, boundary && !plain)
                closers.append("]()")
                continue
            }
            if c == "]", let open = label {
                label = nil
                closers.removeSubrange(open.level...)
                if index == end {
                    // A shortcut reference such as [ref] may already have a destination.
                    if let run = block.runs.last, run.link != nil || run.imageURL != nil { continue }
                    let name = text[open.start..<index]
                    if open.preview, name != "[x]", name != "[X]" { closers.append("()") }
                } else if text[index] == "(" {
                    switch destination(text[index...]) {
                    case .closed(let after): index = after
                    case .invalid: return nil
                    case .pending:
                        // Display the label without making a partial URL clickable.
                        end = index
                        closers.append("()")
                    }
                }
                continue
            }
            guard c == "*" || c == "_" || c == "~" else { continue }
            while index < end, text[index] == c { text.formIndex(after: &index) }
            let count = text[start..<index].count
            guard count <= 3 else { continue }
            if closers.last?.first == c, left?.isWhitespace == false {
                // One run can close nested emphasis, or only half a bold span.
                var remaining = count
                while remaining > 0, let last = closers.last, last.first == c {
                    closers.removeLast()
                    if last.count > remaining {
                        // Only an unfinished final run can be half a closer.
                        guard index == end else { return nil }
                        closers.append(String(last.dropFirst(remaining)))
                    }
                    remaining -= last.count
                }
            } else if boundary {
                // Closing empty emphasis around a pending code opener can
                // create a thematic break instead of waiting for the first word.
                if text[index...].allSatisfy({ $0 == "`" }) { end = start; break }
                if !text[index].isWhitespace, c != "~" || count == 2 {
                    let marker = String(text[start..<index])
                    // Repeated unmatched openers are ambiguous, including long
                    // hostile runs. Never grow the closing stack with input size.
                    guard !closers[(label?.level ?? 0)...].contains(marker) else { return nil }
                    closers.append(marker)
                }
            }
        }
        if let label, !label.preview { closers.remove(at: label.level) }
        if ticks > 0 { closers.append(String(repeating: "`", count: ticks)) }
        guard !closers.isEmpty || end < text.endIndex else { return nil }
        if ticks == 0 {
            while end > text.startIndex, text[text.index(before: end)].isWhitespace { text.formIndex(before: &end) }
        }
        return Self(prefix: source[..<end], closing: closers.reversed().joined())
    }
}
