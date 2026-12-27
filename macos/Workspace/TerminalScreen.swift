import Darwin
import Foundation

/// A streaming ANSI screen. Rows above the viewport are the tab's scrollback.
/// Keep terminal state independent of AppKit so a hidden tab keeps running.
final class HelixTerminalScreen {
    struct Style: Hashable {
        /// -1 means the theme default, 0...255 are indexed, the rest are RGB + 256.
        var foreground = -1
        var background = -1
        var bold = false, dim = false, italic = false, underline = false, inverse = false, strike = false
    }
    struct Cell {
        var text = " "
        var style = Style()
    }
    private enum Input { case text, escape, charset, control, title, terminator }

    private(set) var lines: [[Cell]] = [[]]
    private(set) var rows = 1, columns = 1
    private(set) var row = 0, column = 0
    private(set) var cursorVisible = true
    private(set) var bracketedPaste = false
    private(set) var applicationKeys = false
    private var top: Int { lines.count - rows }
    private var margins = 0...0
    private var alternate: (lines: [[Cell]], row: Int, column: Int, style: Style, rows: Int)?
    private var saved = (y: 0, x: 0)
    private var style = Style()
    private var wraps = true
    private var input = Input.text
    private var parameters = ""
    private var pending = Data()
    private var dirty = 0, removed = 0

    init(rows: Int = 24, columns: Int = 80) {
        resize(rows: rows, columns: columns)
    }

    /// AppKit only rebuilds the portion that changed since its last render.
    func changes() -> (first: Int, removed: Int) {
        defer { dirty = row; removed = 0 }
        return (min(dirty, row), removed)
    }

    func resize(rows: Int, columns: Int) {
        let oldRows = self.rows
        self.rows = max(1, rows)
        self.columns = max(1, columns)
        margins = 0...(self.rows - 1)
        // A width-only resize must not discard rows below a moved cursor.
        if oldRows > self.rows {
            lines.removeLast(min(oldRows - self.rows, lines.count - row - 1))
        }
        while lines.count < self.rows { lines.append([]) }
        column = min(column, self.columns - 1)
        dirty = min(dirty, row)
    }

    /// Keep the current command line. Never inject keystrokes into a running program.
    func clear() {
        let current = lines[row]
        lines = Array(repeating: [], count: rows)
        lines[0] = current
        row = 0
        dirty = 0
    }

    /// Reads can split a scalar, escape sequence or an entire prompt anywhere.
    func receive(_ data: Data) -> String {
        let bytes = pending.isEmpty ? data : pending + data
        var end = bytes.endIndex
        if let index = bytes.suffix(4).lastIndex(where: { $0 & 0xC0 != 0x80 }) {
            let lead = bytes[index]
            let count = lead >= 0xF0 ? 4 : lead >= 0xE0 ? 3 : lead >= 0xC0 ? 2 : 1
            if end - index < count { end = index }
        }
        pending = Data(bytes[end...])
        var reply = ""
        for character in String(decoding: bytes[..<end], as: UTF8.self).unicodeScalars {
            switch input {
            case .title: // OSC, DCS and related strings end in BEL or ESC backslash.
                if character == "\u{7}" { input = .text }
                if character == "\u{1B}" { input = .terminator }
            case .terminator: input = character == "\\" ? .text : .title
            case .charset: input = .text
            case .escape:
                input = .text
                switch character {
                case "[": input = .control; parameters = ""
                case "]", "P", "^", "_": input = .title
                case "(", ")", "*", "+": input = .charset
                case "7": saved = (row - top, column)
                case "8": move(saved.y, saved.x)
                case "D": lineFeed()
                case "E": column = 0; lineFeed()
                case "M": reverseFeed()
                case "c": reset()
                default: break
                }
            case .control:
                if (0x40...0x7E).contains(character.value) {
                    input = .text
                    control(character, reply: &reply)
                } else if character == "\u{1B}" {
                    input = .escape
                } else if parameters.utf8.count < 256 {
                    parameters.unicodeScalars.append(character)
                }
            case .text:
                switch character.value {
                case 8: column = max(0, column - 1)
                case 9: column = min(columns - 1, (column / 8 + 1) * 8)
                case 10...12: lineFeed()
                case 13: column = 0
                case 27: input = .escape
                case 0...31, 127: break
                default: write(character)
                }
            }
        }
        return reply
    }

    private func reset() {
        alternate = nil
        style = Style()
        wraps = true
        cursorVisible = true
        bracketedPaste = false
        applicationKeys = false
        lines = Array(repeating: [], count: rows)
        margins = 0...(rows - 1)
        row = 0
        column = 0
        dirty = 0
    }

    private func move(_ y: Int, _ x: Int) {
        row = top + min(rows - 1, max(0, y))
        column = min(columns - 1, max(0, x))
        dirty = min(dirty, row)
    }

    private func write(_ character: Unicode.Scalar) {
        let width = character.isASCII ? 1 : Int(wcwidth(wchar_t(character.value)))
        if width == 0 && column > 0 && column <= lines[row].count {
            let previous = column - 1
            let index = lines[row][previous].text.isEmpty ? max(0, previous - 1) : previous
            lines[row][index].text.unicodeScalars.append(character)
            return
        }
        let span = min(columns, max(1, width))
        if column + span > columns {
            if wraps { column = 0; lineFeed() }
            else { column = columns - span }
        }
        while lines[row].count < column + span { lines[row].append(Cell()) }
        lines[row][column] = Cell(text: String(character), style: style)
        if span == 2 { lines[row][column + 1] = Cell(text: "", style: style) }
        column += span
    }

    private func lineFeed() {
        let position = row - top
        if position != margins.upperBound {
            row = min(lines.count - 1, row + 1)
            return
        }
        if margins.count == rows && alternate == nil {
            lines.append([])
            row += 1
            // Trim in batches to avoid moving all the rows on every newline.
            if top > 10_000 {
                lines.removeFirst(1_000)
                row -= 1_000
                dirty = max(0, dirty - 1_000)
                removed += 1_000
            }
        } else {
            scroll(start: margins.lowerBound, count: 1, up: true)
        }
    }

    private func reverseFeed() {
        if row - top == margins.lowerBound { scroll(start: margins.lowerBound, count: 1, up: false) }
        else { move(row - top - 1, column) }
    }

    private func scroll(start: Int, count: Int, up: Bool) {
        guard margins.contains(start) else { return }
        let first = top + start, end = top + margins.upperBound + 1
        let n = min(end - first, count)
        let blank = Array(repeating: [Cell](), count: n)
        lines.removeSubrange(up ? first..<(first + n) : (end - n)..<end)
        lines.insert(contentsOf: blank, at: up ? end - n : first)
        dirty = min(dirty, first)
    }

    private func control(_ command: Unicode.Scalar, reply: inout String) {
        let privateMode = parameters.first == "?"
        let values = parameters.dropFirst(privateMode ? 1 : 0).split(separator: ";", omittingEmptySubsequences: false)
            .map { max(0, min(65_535, Int($0) ?? 0)) }
        let first = values.first ?? 0
        let count = max(1, first)
        let y = row - top
        switch command {
        case "A": move(y - count, column)
        case "B", "e": move(y + count, column)
        case "C", "a": move(y, column + count)
        case "D": move(y, column - count)
        case "E": move(y + count, 0)
        case "F": move(y - count, 0)
        case "G", "`": move(y, count - 1)
        case "d": move(count - 1, column)
        case "H", "f": move(count - 1, (values.dropFirst().first ?? 1) - 1)
        case "s": saved = (y, column)
        case "u": move(saved.y, saved.x)
        case "J": erase(first, display: true)
        case "K": erase(first, display: false)
        case "P":
            let n = min(count, lines[row].count - column)
            if n > 0 { lines[row].removeSubrange(column..<(column + n)) }
        case "@":
            if column < lines[row].count {
                lines[row].insert(contentsOf: repeatElement(Cell(), count: min(count, columns)), at: column)
                if lines[row].count > columns { lines[row].removeLast(lines[row].count - columns) }
            }
        case "X":
            let n = max(0, min(count, lines[row].count - column))
            for index in column..<(column + n) { lines[row][index] = Cell() }
        case "L", "M": scroll(start: y, count: count, up: command == "M")
        case "S", "T": scroll(start: margins.lowerBound, count: count, up: command == "S")
        case "r":
            let bottom = values.dropFirst().first ?? 0
            let last = bottom == 0 ? rows : bottom
            if count <= last && last <= rows { margins = (count - 1)...(last - 1); move(0, 0) }
        case "m": colors(values)
        case "h", "l":
            guard privateMode else { return }
            for value in values { mode(value, enabled: command == "h") }
        case "n":
            if first == 6 { reply += "\u{1B}[\(y + 1);\(min(columns, column + 1))R" }
            if first == 5 { reply += "\u{1B}[0n" }
        case "c": reply += "\u{1B}[?1;2c"
        default: break
        }
    }

    private func mode(_ value: Int, enabled: Bool) {
        switch value {
        case 1: applicationKeys = enabled
        case 7: wraps = enabled
        case 25: cursorVisible = enabled
        case 47, 1047, 1049:
            let height = rows
            if enabled && alternate == nil {
                alternate = (lines, row, column, style, rows)
                lines = Array(repeating: [], count: rows)
                row = 0
                column = 0
                style = Style()
            } else if !enabled, let previous = alternate {
                (lines, row, column, style, rows) = previous
                alternate = nil
            }
            resize(rows: height, columns: columns)
            dirty = 0
        case 2004: bracketedPaste = enabled
        default: break
        }
    }

    private func erase(_ part: Int, display: Bool) {
        if display && part == 3 {
            let history = top
            lines.removeFirst(history)
            row -= history
            dirty = 0
            return
        }
        if display && (part == 1 || part == 2) {
            for index in top..<row { lines[index] = [] }
            dirty = min(dirty, top)
        }
        if display && (part == 0 || part == 2) {
            for index in (row + 1)..<lines.count { lines[index] = [] }
        }
        switch part {
        case 0: if column < lines[row].count { lines[row].removeSubrange(column...) }
        case 1: for index in 0..<min(column + 1, lines[row].count) { lines[row][index] = Cell() }
        case 2: lines[row] = []
        default: break
        }
    }

    private func colors(_ values: [Int]) {
        var args = values.makeIterator()
        while let code = args.next() {
            switch code {
            case 0: style = Style()
            case 1: style.bold = true
            case 2: style.dim = true
            case 3, 23: style.italic = code == 3
            case 4, 24: style.underline = code == 4
            case 7, 27: style.inverse = code == 7
            case 9, 29: style.strike = code == 9
            case 22: style.bold = false; style.dim = false
            case 30...37: style.foreground = code - 30
            case 40...47: style.background = code - 40
            case 90...97: style.foreground = code - 90 + 8
            case 100...107: style.background = code - 100 + 8
            case 39: style.foreground = -1
            case 49: style.background = -1
            case 38, 48:
                let value: Int
                switch args.next() {
                case 5:
                    guard let index = args.next() else { return }
                    value = min(255, index)
                case 2:
                    guard let r = args.next(), let g = args.next(), let b = args.next() else { return }
                    value = 256 + min(255, r) * 65_536 + min(255, g) * 256 + min(255, b)
                default: return
                }
                if code == 38 { style.foreground = value } else { style.background = value }
            default: break
            }
        }
    }
}
