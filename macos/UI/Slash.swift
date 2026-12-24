import AppKit
import Foundation

/// The `/query` being typed: a slash that opens a line, up to the caret.
struct HelixSlashQuery: Equatable {
    let range: NSRange
    let query: String

    /// `caret` is a UTF-16 offset, as in `NSTextView.selectedRange`.
    static func at(text: String, caret: Int) -> HelixSlashQuery? {
        let source = text as NSString
        guard caret > 0, caret <= source.length else { return nil }
        let slash = source.range(of: "/", options: [.backwards, .literal], range: NSRange(location: 0, length: caret))
        guard slash.location != NSNotFound else { return nil }
        if slash.location > 0 {
            guard let before = UnicodeScalar(source.character(at: slash.location - 1)),
                  CharacterSet.newlines.contains(before) else { return nil }
        }
        let query = source.substring(with: NSRange(location: NSMaxRange(slash), length: caret - NSMaxRange(slash)))
        guard query.rangeOfCharacter(from: .whitespacesAndNewlines) == nil else { return nil }
        return HelixSlashQuery(range: NSRange(location: slash.location, length: caret - slash.location), query: query)
    }
}

struct HelixSlashEntry: Identifiable, Equatable {
    /// Declared in list order.
    enum Kind: Int { case command, prompt, skill }

    let kind: Kind
    let name: String
    let title: String
    let detail: String
    var id: String { "\(kind):\(name)" }

    static func matches(_ entries: [HelixSlashEntry], query: String) -> [HelixSlashEntry] {
        entries.enumerated()
            .compactMap { index, entry -> (key: (Int, Int, Int), entry: HelixSlashEntry)? in
                let ranks = [entry.name, entry.title].compactMap { rank($0, query) }
                guard let best = query.isEmpty ? 0 : ranks.min() else { return nil }
                return ((entry.kind.rawValue, best, index), entry)
            }
            .sorted { $0.key < $1.key }
            .map(\.entry)
    }

    /// 0 for a prefix, 1 for the start of a word, 2 for anywhere else.
    private static func rank(_ text: String, _ query: String) -> Int? {
        let options: String.CompareOptions = [.caseInsensitive, .diacriticInsensitive]
        var from = text.startIndex
        var found: Int?
        while let range = text.range(of: query, options: options, range: from..<text.endIndex) {
            if range.lowerBound == text.startIndex { return 0 }
            let previous = text[text.index(before: range.lowerBound)]
            if !previous.isLetter && !previous.isNumber { return 1 }
            found = 2
            from = text.index(after: range.lowerBound)
        }
        return found
    }
}

enum HelixSlashAction: Equatable {
    case moved
    case choose(Int)
    case dismiss
}

struct HelixSlashState {
    /// The open list's query; nil while the list is closed.
    private(set) var query: HelixSlashQuery?
    private(set) var selected = 0
    /// Where the slash closed with Esc is, while it is still there.
    private(set) var dismissed: NSRange?
    private var text = ""

    /// Call on every change of the text or the caret.
    mutating func update(text: String, caret: Int, marked: Bool) {
        guard !marked else { return }
        if let range = dismissed { dismissed = Self.follow(range, from: self.text, to: text) }
        self.text = text
        var next = HelixSlashQuery.at(text: text, caret: caret)
        if next?.range.location == dismissed?.location { next = nil }
        if next?.query != query?.query || next?.range.location != query?.range.location { selected = 0 }
        query = next
    }

    /// Moves a slash through one edit; nil once the edit removed it.
    private static func follow(_ slash: NSRange, from old: String, to new: String) -> NSRange? {
        let before = Array(old.utf16), after = Array(new.utf16)
        if before == after { return slash }
        let shared = min(before.count, after.count)
        var prefix = 0
        while prefix < shared && before[prefix] == after[prefix] { prefix += 1 }
        if slash.location < prefix { return slash }
        var suffix = 0
        while suffix < shared - prefix && before[before.count - 1 - suffix] == after[after.count - 1 - suffix] { suffix += 1 }
        guard before.count - slash.location <= suffix else { return nil }
        return NSRange(location: slash.location + after.count - before.count, length: slash.length)
    }

    /// nil leaves the key to the text view. `count` is the number of rows shown.
    mutating func handle(_ selector: Selector, marked: Bool, count: Int) -> HelixSlashAction? {
        guard !marked, let query, count > 0 else { return nil }
        selected = min(selected, count - 1)
        switch selector {
        case #selector(NSResponder.moveUp(_:)):
            selected = (selected + count - 1) % count
            return .moved
        case #selector(NSResponder.moveDown(_:)):
            selected = (selected + 1) % count
            return .moved
        case #selector(NSResponder.insertNewline(_:)), #selector(NSResponder.insertTab(_:)):
            return .choose(selected)
        case #selector(NSResponder.cancelOperation(_:)):
            dismissed = NSRange(location: query.range.location, length: 1)
            self.query = nil
            selected = 0
            return .dismiss
        default:
            return nil
        }
    }
}

enum HelixPromptText {
    private static let placeholder = try! NSRegularExpression(pattern: #"\{\{[ \t]*([\p{L}\p{N}_-]+)[ \t]*\}\}"#)

    private static func placeholders(in body: String) -> [(range: NSRange, name: String)] {
        let source = body as NSString
        return placeholder.matches(in: body, range: NSRange(location: 0, length: source.length))
            .map { ($0.range, source.substring(with: $0.range(at: 1))) }
    }

    /// Distinct `{{name}}` placeholders, in order of first use.
    static func arguments(in body: String) -> [String] {
        var seen = Set<String>()
        return placeholders(in: body).map(\.name).filter { seen.insert($0).inserted }
    }

    static func fill(_ body: String, _ values: [String: String]) -> String {
        let result = NSMutableString(string: body)
        // Back to front, so earlier ranges hold and inserted text is never read again.
        for match in placeholders(in: body).reversed() {
            if let value = values[match.name] { result.replaceCharacters(in: match.range, with: value) }
        }
        return result as String
    }

    static func replacing(_ query: HelixSlashQuery, in text: String, with insert: String) -> (text: String, caret: Int) {
        ((text as NSString).replacingCharacters(in: query.range, with: insert), query.range.location + insert.utf16.count)
    }

    static func validName(_ name: String) -> Bool {
        name.range(of: #"\A[\p{L}\p{N}][\p{L}\p{N}_-]{0,63}\z"#, options: .regularExpression) != nil
    }
}
