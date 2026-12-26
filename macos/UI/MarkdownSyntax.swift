import Foundation
import SwiftUI

/// A small local lexer for common fenced snippets. Unknown languages and
/// tool output stay literal. Coloring never changes text or the copy payload.
enum MarkdownSyntax {
    private enum Ink {
        case comment, string, literal, keyword, name, removed

        var color: Color {
            let colors = HelixStyle.current.colors
            return switch self {
            case .comment: .helixOutput
            case .string: colors.syntaxString
            case .literal: colors.syntaxLiteral
            case .keyword: colors.syntaxKeyword
            case .name: colors.syntaxName
            case .removed: colors.syntaxRemoved
            }
        }
    }

    private struct Grammar {
        let regex: NSRegularExpression
        let inks: [Ink]

        init?(_ rules: [(Ink, String)]) {
            // Each rule has one capture. Strings and comments consume their
            // contents in one pass, even when a stream ends mid-token. A name
            // found by what follows it starts where its word starts, or a long
            // word is scanned again from every position.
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
        add("html xml svg vue svelte plist", [
            (.comment, #"(?s:<!--.*?(?:-->|\z))"#), (.keyword, #"</?[a-zA-Z!?][\w:.-]*|/?>"#), (.name, #"(?<![\w:@.-])[\w:@.-]+(?==["'])"#), (.string, quote)
        ])
        add("css scss less", [
            (.comment, block), (.string, quote), (.keyword, #"@[\w-]+|![\w-]+"#), (.name, #"(?<![\w-])[\w-]+(?=\s*:[^:])|--[\w-]+"#),
            (.literal, #"#[0-9a-fA-F]{3,8}(?![\w-])|\b[0-9.]+(?:%|[a-z]+)?\b"#)
        ])
        add("rb ruby", [
            (.comment, "#.*"), (.string, quote), (.literal, value + #"|:\w+"#),
            (.keyword, "\\b(?:\(common)|def|end|do|module|require|include|unless|begin|rescue|ensure|elsif|then|self|nil|puts|attr_\\w+)\\b"), (.name, call)
        ])
        add("php scala dart lua r perl zig elixir haskell proto graphql", [
            (.comment, #"//.*|#.*|--.*|"# + block), (.string, quote), (.literal, value + #"|\$\w+"#),
            (.keyword, "\\b(?:\(common)|\(keywords)|def|end|then|local|echo|object|trait|val|message|query|mutation|input)\\b"), (.name, call)
        ])
        add("dockerfile docker makefile make ini conf env properties", [
            (.comment, "#.*"), (.string, quote), (.keyword, #"^(?:FROM|RUN|CMD|COPY|ADD|ENV|ARG|WORKDIR|EXPOSE|ENTRYPOINT|USER|VOLUME|LABEL)\b|^\[.*\]"#),
            (.literal, #"\$[({]?\w+[)}]?"#), (.name, #"^[\w.%/-]+(?=\s*[:=])"#)
        ])
        add("diff patch", [(.name, #"^@@.*"#), (.string, #"^\+.*"#), (.removed, #"^-.*"#)])
        return result
    }()

    struct Mark: Equatable {
        let range: NSRange
        let color: Color
    }

    /// Decorative work on a long log is bounded.
    static let most = 512

    /// The colors from `start` on, which is where a line or a token begins.
    static func marks(_ source: String, language: String, from start: Int = 0, limit: Int = most) -> [Mark] {
        let name = language.prefix { !$0.isWhitespace && $0 != "," }.lowercased()
        let end = min(source.utf16.count, 16_384)
        guard limit > 0, start < end, let grammar = grammars[name] else { return [] }
        // A comment that goes on after the end closes there.
        let source = end < source.utf16.count ? (source as NSString).substring(to: end) : source
        var marks: [Mark] = []
        // Further down a rule may still look at what stands before.
        grammar.regex.enumerateMatches(in: source, options: start == 0 ? [] : [.withTransparentBounds, .withoutAnchoringBounds],
                                       range: NSRange(location: start, length: end - start)) { match, _, stop in
            guard let match, let index = grammar.inks.indices.first(where: { match.range(at: $0 + 1).location != NSNotFound }) else { return }
            marks.append(Mark(range: match.range, color: grammar.inks[index].color))
            if marks.count == limit { stop.pointee = true }
        }
        return marks
    }

    static func highlight(_ source: String, language: String) -> AttributedString {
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
            text[range].foregroundColor = grammar.inks[index].color
            count += 1
            if count == most { stop.pointee = true }
        }
        return text
    }
}
