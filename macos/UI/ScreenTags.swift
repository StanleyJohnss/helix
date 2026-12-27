import Foundation

/// Keep the editable string plain. Only references to an attached image are tags.
enum HelixScreenTags {
    static let pattern = try! NSRegularExpression(pattern: #"\[Screen ([1-9][0-9]*)\]"#)

    static func matches(in text: String, count: Int) -> [(range: NSRange, number: Int)] {
        guard count > 0, text.contains("[Screen ") else { return [] }
        let source = text as NSString
        return pattern.matches(in: text, range: NSRange(location: 0, length: source.length)).compactMap { match in
            guard let number = Int(source.substring(with: match.range(at: 1))), number <= count else { return nil }
            return (match.range, number)
        }
    }

    static func remap(_ text: String, count: Int, to newNumber: (Int) -> Int?) -> String {
        let result = NSMutableString(string: text)
        for (range, number) in matches(in: text, count: count).reversed() {
            let next = newNumber(number)
            if next != number { result.replaceCharacters(in: range, with: next.map { "[Screen \($0)]" } ?? "") }
        }
        return result as String
    }

    static func removing(_ removed: Int, from text: String, count: Int) -> String {
        remap(text, count: count) { number in
            if number == removed { return nil }
            return number > removed ? number - 1 : number
        }
    }

    /// Reuse existing image numbers when a queued follow-up returns to a draft.
    static func retracted(_ text: String, paths: [String], screens: [String?]) -> String {
        let positions = paths.compactMap { path in screens.firstIndex(of: path) }
        return remap(text, count: positions.count) { positions[$0 - 1] + 1 }
    }
}
