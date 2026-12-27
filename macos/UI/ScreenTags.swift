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

    private static func replace(_ text: String, count: Int, with tag: (Int) -> String) -> String {
        let result = NSMutableString(string: text)
        for (range, number) in matches(in: text, count: count).reversed() {
            result.replaceCharacters(in: range, with: tag(number))
        }
        return result as String
    }

    static func removing(_ removed: Int, from text: String, count: Int) -> String {
        replace(text, count: count) { number in
            if number == removed { return "" }
            return "[Screen \(number > removed ? number - 1 : number)]"
        }
    }

    /// A missing image still occupies its old number. Never link its tag
    /// to an unrelated screenshot already in the draft.
    static func retracted(_ text: String, numbers: [Int?]) -> String {
        replace(text, count: numbers.count) { number in
            guard let current = numbers[number - 1] else { return "[Missing Screen \(number)]" }
            return "[Screen \(current)]"
        }
    }
}
