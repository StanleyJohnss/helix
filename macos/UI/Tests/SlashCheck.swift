import AppKit

@main struct SlashCheck {
    @MainActor static func main() {
        parsing()
        matching()
        keyboard()
        markedText()
        prompts()
        review()
        print("Passed the slash list: parsing, order, keys, Esc, marked text, prompt arguments and the review request")
    }

    static func parsing() {
        func query(_ text: String, _ caret: Int? = nil) -> String? {
            HelixSlashQuery.at(text: text, caret: caret ?? text.utf16.count)?.query
        }
        precondition(query("/") == "" && query("/rev") == "rev" && query("") == nil)
        precondition(query("/review", 4) == "rev", "The caret ends the query")
        precondition(query("/rev", 0) == nil && query("a\n/rev", 2) == nil && query("/rev", 99) == nil)
        precondition(query("say /rev") == nil && query(" /rev") == nil, "Only the start of a line")
        precondition(query("/re view") == nil && query("/rev ") == nil && query("/rev\n") == nil)
        precondition(query("/usr/bin") == nil && query("//") == nil && query("see a/b") == nil)
        precondition(query("/usr/bin", 4) == "usr")
        precondition(HelixSlashQuery.at(text: "one 😀\n/né😀", caret: 12)
                     == HelixSlashQuery(range: NSRange(location: 7, length: 5), query: "né😀"), "Offsets are UTF-16")
        precondition(query("😀/a") == nil && query("a\r\n/b") == "b" && query("a\u{2028}/b") == "b")
        precondition(query("/a\nsecond\n/c") == "c" && query("/a\nsecond", 2) == "a")
    }

    static func entry(_ kind: HelixSlashEntry.Kind, _ name: String, _ title: String) -> HelixSlashEntry {
        HelixSlashEntry(kind: kind, name: name, title: title, detail: "")
    }

    static func matching() {
        let entries = [entry(.skill, "review", "Review"), entry(.prompt, "preview", "preview"),
                       entry(.prompt, "code-review", "code-review"), entry(.command, "settings", "Settings"),
                       entry(.prompt, "review", "review"), entry(.command, "model", "Model and Effort"),
                       entry(.prompt, "resume", "Résumé"), entry(.prompt, "rework", "rework")]
        func names(_ query: String) -> [String] { HelixSlashEntry.matches(entries, query: query).map(\.id) }
        precondition(names("") == ["command:settings", "command:model", "prompt:preview", "prompt:code-review",
                                   "prompt:review", "prompt:resume", "prompt:rework", "skill:review"])
        precondition(names("REV") == ["prompt:review", "prompt:code-review", "prompt:preview", "skill:review"])
        precondition(names("re") == ["prompt:review", "prompt:resume", "prompt:rework", "prompt:code-review",
                                     "prompt:preview", "skill:review"], "Equal ranks keep their order")
        precondition(names("eff") == ["command:model"] && names("resum") == ["prompt:resume"] && names("zz").isEmpty)
        precondition(names("ume") == ["prompt:resume"], "Accents are ignored")
    }

    static let up = #selector(NSResponder.moveUp(_:)), down = #selector(NSResponder.moveDown(_:))
    static let enter = #selector(NSResponder.insertNewline(_:)), tab = #selector(NSResponder.insertTab(_:))
    static let esc = #selector(NSResponder.cancelOperation(_:))

    static func keyboard() {
        var state = HelixSlashState()
        func type(_ text: String, _ caret: Int? = nil) {
            state.update(text: text, caret: caret ?? text.utf16.count, marked: false)
        }
        func press(_ key: Selector, _ count: Int = 3) -> HelixSlashAction? { state.handle(key, marked: false, count: count) }

        precondition(press(enter) == nil, "A closed list takes no keys")
        type("/")
        precondition(press(up) == .moved && state.selected == 2 && press(down) == .moved && state.selected == 0)
        precondition(press(down) == .moved && press(enter) == .choose(1) && press(tab) == .choose(1))
        precondition(press(#selector(NSResponder.moveLeft(_:))) == nil)
        precondition(press(enter, 0) == nil && press(esc, 0) == nil, "An empty list takes no keys")
        precondition(press(tab, 1) == .choose(0), "The selection stays inside a shorter list")
        precondition(press(down) == .moved)
        type("/r")
        precondition(state.selected == 0, "A new query starts at the top")

        precondition(press(esc) == .dismiss && state.query == nil && press(enter) == nil)
        type("/re")
        type("/re", 2)
        type("/re and more")
        type("/r")
        precondition(state.query == nil, "Closed until the token goes")
        type("intro\n/r", 8)
        precondition(state.query == nil, "Typing before the slash keeps it closed")
        type("/r")
        precondition(state.query == nil)
        type("/r\n/")
        precondition(state.query?.range.location == 3, "A new slash opens")
        type("/r", 2)
        precondition(state.query == nil, "The first one is still closed")
        type("")
        type("/")
        precondition(state.query?.query == "", "Deleting the slash forgets Esc")
        precondition(press(esc) == .dismiss)
        type("x")
        type("/")
        precondition(state.query != nil)
    }

    @MainActor static func markedText() {
        let view = NSTextView(frame: NSRect(x: 0, y: 0, width: 200, height: 100))
        var state = HelixSlashState()
        func update() { state.update(text: view.string, caret: view.selectedRange().location, marked: view.hasMarkedText()) }
        view.string = "/re"
        view.setSelectedRange(NSRange(location: 3, length: 0))
        update()
        precondition(state.handle(down, marked: view.hasMarkedText(), count: 3) == .moved)
        view.setMarkedText("に ほ", selectedRange: NSRange(location: 3, length: 0),
                           replacementRange: NSRange(location: NSNotFound, length: 0))
        precondition(view.hasMarkedText())
        let before = state.query
        update()
        for key in [up, down, enter, tab, esc] {
            precondition(state.handle(key, marked: view.hasMarkedText(), count: 3) == nil)
        }
        precondition(state.query == before && state.selected == 1 && state.dismissed == nil)
        view.insertText("v", replacementRange: view.markedRange())
        precondition(!view.hasMarkedText())
        update()
        precondition(state.query?.query == "rev" && state.selected == 0)
    }

    static func review() {
        for good in ["", "main", "origin/feat/é_1", "v1.2.0", "HEAD~2", "a1b2c3d^"] {
            precondition(HelixReviewRequest.validRevision(good), good)
        }
        for bad in ["-x", "--output=a", "a b", "a;b", "$(a)", "`a`", "a|b", "a\nb", "a'b"] {
            precondition(!HelixReviewRequest.validRevision(bad), bad)
        }
        func quoted(_ text: String) -> [String] { text.split(separator: "\n").filter { $0.hasPrefix("> ") }.map(String.init) }
        let plain = HelixReviewRequest.text(.uncommitted)
        precondition(plain.contains("git diff HEAD") && quoted(plain).count == 2)
        precondition(HelixReviewRequest.text(.branch).contains("the repository’s default branch"))
        precondition(HelixReviewRequest.text(.branch, revision: "dev").contains("`git diff dev...HEAD`"))
        precondition(HelixReviewRequest.text(.commit).contains("`git show --diff-merges=first-parent HEAD`"))
        // The agent sees only the quoted task, so it has to name everything.
        let task = quoted(HelixReviewRequest.text(.commit, revision: "a1b2", folder: "/tmp/api", focus: " locks "))
        precondition(task.count == 3 && task[0].contains("first-parent a1b2`") && task[0].contains("`/tmp/api`"))
        precondition(task[2].hasSuffix(": locks"))
        // Working copies live under Application Support, so the link must
        // survive a space.
        let link = plain.components(separatedBy: "`").first { $0.hasPrefix("[src/") }!
            .replacingOccurrences(of: "/full/path", with: "/Application Support/é (1")
        let parsed = try! AttributedString(markdown: link)
        precondition(parsed.runs.contains { $0.link?.path == "/Application Support/é (1/src/name.rs:12" }, link)
    }

    static func prompts() {
        let body = "Review {{pr}} for {{ focus }}, then {{pr}} {{a_b-2}}. Not {{}}, {{a b}} or {x}."
        precondition(HelixPromptText.arguments(in: body) == ["pr", "focus", "a_b-2"])
        precondition(HelixPromptText.arguments(in: "plain").isEmpty)
        precondition(HelixPromptText.fill("😀 {{a}} {{ b }} {{a}} {{c}}", ["a": "{{b}}", "b": "$1\\"])
                     == "😀 {{b}} $1\\ {{b}} {{c}}", "One pass, and a missing value stays")

        let text = "😀\n/rev rest"
        let result = HelixPromptText.replacing(HelixSlashQuery.at(text: text, caret: 7)!, in: text, with: "Hi 🙂")
        precondition(result.text == "😀\nHi 🙂 rest" && result.caret == 8)

        for name in ["a", "9", "code-review_2", String(repeating: "a", count: 64)] { precondition(HelixPromptText.validName(name)) }
        for name in ["", "-a", "_a", "a b", "a/b", "a.md", "a\n", String(repeating: "a", count: 65)] {
            precondition(!HelixPromptText.validName(name))
        }
    }
}
