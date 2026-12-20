import Foundation
import SwiftUI

/// A small local lexer for common fenced snippets. Unknown languages and
/// tool output stay literal. Coloring never changes text or the copy payload.
enum MarkdownSyntax {
    private enum Ink {
        case comment, string, literal, keyword, name, added, removed

        func color(dark: Bool) -> Color {
            let rgb: Int
            switch self {
            case .comment: return .helixOutput
            case .string: rgb = dark ? 0xADDCA4 : 0x187143
            case .literal: rgb = dark ? 0xF7B786 : 0x924111
            case .keyword: rgb = dark ? 0xD6AFF6 : 0x7840A3
            case .name: rgb = dark ? 0x8CCAF8 : 0x135D9C
            case .added: rgb = dark ? 0x4EC9B0 : 0x187143
            case .removed: rgb = dark ? 0xFF5955 : 0xAA2B38
            }
            return Color(red: Double(rgb >> 16) / 255, green: Double((rgb >> 8) & 255) / 255,
                         blue: Double(rgb & 255) / 255)
        }
    }

    private struct Grammar {
        let regex: NSRegularExpression
        let inks: [Ink]

        init?(_ rules: [(Ink, String)]) {
            // Each rule has one capture. Strings and comments consume their
            // contents in one pass, even when a stream ends mid-token.
            let pattern = rules.map { "(\($0.1))" }.joined(separator: "|")
            guard let regex = try? NSRegularExpression(pattern: pattern, options: .anchorsMatchLines)
            else { return nil }
            self.regex = regex
            inks = rules.map(\.0)
        }
    }

    private static let grammars: [String: Grammar] = {
        var result: [String: Grammar] = [:]
        func add(_ languages: String, _ rules: [(Ink, String)]) {
            let grammar = Grammar(rules)
            for name in languages.split(separator: " ") { result[String(name)] = grammar }
        }
        let quote = #""(?:\\.|[^"\\\r\n])*+"?|'(?:\\.|[^'\\\r\n])*+'?"#
        let value = #"\b(?:0[xX][a-fA-F0-9_]+|[0-9][0-9_]*(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?|true|false|null|nil|None|True|False)\b"#
        let call = #"\b[a-zA-Z_]\w*(?=[ \t]*\()"#
        let block = #"(?s:/\*.*?(?:\*/|\z))"#
        let common = "if|else|for|in|while|break|continue|return|try|catch|as|import|from|async|await|class|yield|with"
        let keywords = "func|fn|function|let|var|const|mut|type|struct|enum|impl|pub|use|match|self|guard|case|switch|default|do|throw|throws|defer|export|new|this|public|private|static|final|void|interface|extends|package"
        add("swift js jsx javascript ts tsx typescript rs rust java c h cpp c++ c# csharp go kotlin kt", [
            (.comment, #"//.*|"# + block), (.string, quote), (.literal, value),
            (.keyword, "\\b(?:\(common)|\(keywords))\\b"), (.name, call)
        ])
        add("py python python3", [
            (.comment, "#.*"), (.string, quote), (.literal, value),
            (.keyword, "\\b(?:\(common)|def|elif|except|finally|and|or|not|is|lambda|pass|raise|assert)\\b"), (.name, call)
        ])
        add("sh shell bash zsh fish", [
            (.comment, #"(?:^|(?<=\s))#.*"#), (.string, quote),
            (.keyword, #"\b(?:do|done|for|in|if|then|else|fi|while|export|local|function)\b"#),
            (.literal, #"\$\w+|\$\{[^{}\r\n]*+\}"#), (.name, #"^[ \t]*[a-zA-Z_][\w.-]*"#)
        ])
        add("json jsonc yaml yml toml", [
            (.comment, #"(?:#|//).*"#), (.name, "(?:\(quote)|(?<![\\w.-])[\\w.-]++)(?=[ \\t]*[:=])"),
            (.string, quote), (.literal, value)
        ])
        add("sql", [
            (.comment, "--.*|" + block), (.string, quote), (.literal, value),
            (.keyword, #"(?i:\b(?:select|as|from|where|and|or|order|by|group|join|on|inner|left|right|limit|insert|into|values|update|set|create|table|delete|not|null)\b)"#),
            (.name, call)
        ])
        add("diff patch", [(.name, #"^@@.*"#), (.added, #"^\+.*"#), (.removed, #"^-.*"#)])
        return result
    }()

    static func highlight(_ source: String, language: String, dark: Bool) -> AttributedString {
        let name = language.prefix { !$0.isWhitespace && $0 != "," }.lowercased()
        guard let grammar = grammars[name] else { return AttributedString(source) }
        // Bound decorative work on long logs. Everything after the limit is
        // still selectable, scrollable and copied in full.
        var text = AttributedString(source)
        let limit = NSRange(location: 0, length: min(source.utf16.count, 16_384))
        var count = 0
        grammar.regex.enumerateMatches(in: source, range: limit) { match, _, stop in
            guard let match, let range = Range(match.range, in: text),
                  let index = grammar.inks.indices.first(where: { match.range(at: $0 + 1).location != NSNotFound })
            else { return }
            text[range].foregroundColor = grammar.inks[index].color(dark: dark)
            count += 1
            if count == 512 { stop.pointee = true }
        }
        return text
    }
}
