import AppKit
import CoreText
import SwiftUI

/// Local fixture for the chat rendering regression. No provider, clipboard
/// access, accessibility privileges or visible application window required.
@main @MainActor private struct MarkdownCheck {
    static let reply = #"""
    ## Сводка за неделю


    По сравнению с прошлой неделей объём вырос на **12 %**. Короткая строка
    продолжается здесь, рядом с [источником](https://example.invalid/report).

    ### Что изменилось

    | Направление | Состояние | За неделю |
    | :--- | :---: | ---: |
    | Почта | Проверено | **128** |
    | Поддержка \| чат | В работе | 24 |
    | `Система` | Без изменений | 8 |

    ### Дальше

    1. Сверить исходные данные.
    2. Подготовить итог.
       - Уточнить дату публикации.
       - Проверить версию `report.json`.

    > Данные предварительные. Следующая проверка запланирована на пятницу.

    ---

    ```bash
    printf '%s\n' 'Отчёт готов'
    ```
    """#

    static let citations: [HelixObject] = {
        let end = reply[..<reply.range(of: "**12 %**")!.upperBound].unicodeScalars.count
        return [["url": "https://example.invalid/weekly", "title": "Weekly report",
                 "start_index": end - 8, "end_index": end]]
    }()

    static func capture(_ source: String, width: CGFloat, dark: Bool, destination: URL) async throws {
        let content = HelixMarkdown(text: source, citations: citations)
            .frame(width: width, alignment: .leading).padding(24)
            .background(Color.helixCanvas)
            .environment(\.helixType, HelixTypography(soften: dark))
            .environment(\.colorScheme, dark ? .dark : .light)
        let host = NSHostingView(rootView: content)
        let window = NSWindow(contentRect: .init(origin: .zero, size: host.fittingSize),
                              styleMask: .borderless, backing: .buffered, defer: false)
        window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
        window.isReleasedWhenClosed = false
        window.contentView = host
        defer { window.close() }
        try await Task.sleep(for: .milliseconds(120))
        window.setContentSize(host.fittingSize)
        host.layoutSubtreeIfNeeded()
        host.displayIfNeeded()
        guard let bitmap = host.bitmapImageRepForCachingDisplay(in: host.bounds) else { exit(2) }
        host.cacheDisplay(in: host.bounds, to: bitmap)
        try bitmap.representation(using: .png, properties: [:])?.write(to: destination)
    }

    static func main() async throws {
        _ = NSApplication.shared
        NSApp.setActivationPolicy(.prohibited)
        let test = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
        HelixTypography.register(in: test.appendingPathComponent("../../../assets/macos/Fonts").standardizedFileURL)
        precondition(HelixTypography.available)
        if let path = CommandLine.arguments.dropFirst().first {
            let folder = URL(filePath: path)
            try await capture(reply, width: 650, dark: true, destination: folder.appending(path: "dark.png"))
            try await capture(reply, width: 334, dark: false, destination: folder.appending(path: "narrow.png"))
        }
        verifyBlocks()
        verifyDarkTableWeight()
        verifyLinks()
        verifyStream()
        verifyBreaks()
        verifyTaskMarkers()
        verifyCitationBoundary()
        verifyPartialLink()
        verifyStreamReplacement()
        verifyReplyFlow()
        print("PASS · Native Markdown, restricted links, Unicode citations and streaming fences")
    }

    static func fail(_ message: String) -> Never {
        print("FAIL · \(message)")
        exit(1)
    }

    static func verifyBlocks() {
        let parts = HelixMarkdown.parse(reply)
        guard parts.first?.text == "Сводка за неделю", parts.count >= 8,
              case .heading(2) = parts[0].kind, case .heading(3) = parts[2].kind,
              case .table(let table) = parts[3].kind else {
            fail("Heading and table syntax remained in a single paragraph.")
        }
        guard table.columns == [.left, .center, .right], table.rows.count == 4,
              let text = table.rows[2][0], String(text.characters) == "Поддержка | чат",
              parts[5].nesting.marker == "1.", parts[7].nesting.listDepth == 2,
              parts.contains(where: { $0.nesting.quoteIDs.count == 1 }),
              parts.contains(where: { if case .divider = $0.kind { return true }; return false }) else {
            fail("Lost column alignment, escaped data or block nesting.")
        }
    }

    static func verifyDarkTableWeight() {
        let type = HelixTypography(soften: true)
        let cell = type.tableFont(header: false)
        let sample = "Состояние" as CFString
        let cyrillic = CTFontCreateForString(cell, sample, CFRangeMake(0, CFStringGetLength(sample)))
        for face in [type.editor as CTFont, cell as CTFont, cyrillic] {
            let axes = CTFontCopyVariation(face) as? [NSNumber: NSNumber]
            // Core Text can omit the wght axis at Inter's default of 400.
            guard (CTFontCopyPostScriptName(face) as String).hasPrefix("InterVariable"),
                  (axes?[0x77676874]?.doubleValue ?? 400) >= 400 else {
                fail("Dark-mode text and Cyrillic table cells must use at least regular Inter.")
            }
        }
    }

    static func verifyLinks() {
        let unsafe = "[file](file:///tmp/none) [account](https://person@example.invalid) ![preview](https://example.invalid/p.png)"
        // A file link opens in the panel. It never reaches the system.
        let content = HelixMarkdown.parse(unsafe).flatMap { $0.content.runs }
        guard content.allSatisfy({ ($0.link == nil || $0.link?.scheme == "helix-doc") && $0.imageURL == nil }),
              content.filter({ $0.link != nil }).count == 1 else {
            fail("An unsafe link or automatic image load survived parsing.")
        }
        let sources = citations.enumerated().compactMap(MarkdownSource.init)
        let linked = HelixMarkdown.parse(reply, sources: sources)
        guard linked.count >= 2, linked[1].text.contains("12 %\u{202f}[1]."),
              linked[1].content.runs.contains(where: { $0.link?.path == "/weekly" }),
              linked[1].content.runs.contains(where: { $0.link?.path == "/report" }) else {
            fail("Unicode citation drifted through emphasis or replaced an existing link.")
        }
    }

    static func verifyStream() {
        let code = "let value = 1\n\n# Keep this heading and | markers"
        let source = "### In progress\n\n```swift\n" + code
        let reference: HelixObject = ["url": "https://example.invalid", "start_index": 0,
                                      "end_index": source.unicodeScalars.count]
        let links = [reference].enumerated().compactMap(MarkdownSource.init)
        for chunk in [source, source + "\n```"] {
            let blocks = HelixMarkdown.parse(chunk, sources: links)
            guard blocks.count == 2, case .code("swift") = blocks[1].kind,
                  blocks[1].text == code else { fail("A stream or citation changed copied code.") }
        }
        let listCode = HelixMarkdown.parse("- ~~~text\n  [x] literal\n  ~~~")
        guard listCode.first?.text == "[x] literal" else { fail("Task formatting changed a code sample.") }
    }

    static func verifyBreaks() {
        let input = """
        **Сейчас**
        Проверяю `<br>`.

        | Файл | Состояние |
        | --- | --- |
        | a<br />b | Готово |
        """
        let parts = HelixMarkdown.parse(input)
        guard parts.count == 2, parts[0].text == "Сейчас\nПроверяю <br>.",
              case .table(let table) = parts[1].kind, let cell = table.rows[1][0],
              String(cell.characters) == "a\nb" else {
            fail("Line breaks disappeared from the reply or a literal code span was changed.")
        }
    }

    static func verifyTaskMarkers() {
        let parts = HelixMarkdown.parse("- \\[x] literal\n- [x] done\n- [ ] pending")
        guard parts.map(\.nesting.marker) == ["•", "☑", "☐"], parts.first?.text == "[x] literal" else {
            fail("An escaped task marker was shown as a completed task.")
        }
    }

    static func verifyPartialLink() {
        let source = "См. [сводку](https://example.invalid/report"
        let pending = HelixMarkdown.parse(source, streaming: true).first
        let ready = HelixMarkdown.parse(source + ")").first
        guard pending?.text == ready?.text, pending?.content.runs.allSatisfy({ $0.link == nil }) == true,
              ready?.content.runs.last?.link?.path == "/report" else {
            fail("A streaming reply exposed an incomplete URL or jumped when the link closed.")
        }
    }

    static func verifyCitationBoundary() {
        let sources = [["url": "https://example.invalid", "start_index": 0, "end_index": 6] as HelixObject]
        let block = HelixMarkdown.parse("Отчёт готов.", sources: sources.enumerated().compactMap(MarkdownSource.init)).first
        guard block?.text == "Отчёт\u{202f}[1] готов." else { fail("A citation joined the next word.") }
    }

    static func verifyReplyFlow() {
        let flow = MarkdownFlow()
        let start = Date(timeIntervalSinceReferenceDate: 0)
        func update(_ text: String, _ seconds: Double, streaming: Bool = true) -> [Int: [MarkdownReveal]] {
            flow.update(HelixMarkdown.parse(text, streaming: streaming), streaming: streaming,
                        now: start.addingTimeInterval(seconds))
        }
        let text = "Текст **без** рывков 👩‍💻"
        let first = update(text, 0)[0] ?? []
        let next = update(text + " и пауз.", 0.1)[0] ?? []
        let last = update(text + " и пауз.\n\nГотово.", 0.2, streaming: false)
        let deadline = start.addingTimeInterval(0.65)
        guard first.reduce(0, { $0 + $1.count }) == "Текст без рывков 👩‍💻".count,
              first.first?.opacity(at: start.addingTimeInterval(0.07)) == 0.5,
              first.last?.opacity(at: start.addingTimeInterval(0.07)) == 0,
              next.first == first.first,
              let end = last[1]?.last, end.opacity(at: deadline) == 1 else {
            fail("Bursty updates replayed visible text or left the final paragraph behind.")
        }
    }

    static func verifyStreamReplacement() {
        let stream = MarkdownStream()
        let prefix = String(repeating: "Пример. ", count: 200) + "\n\n1. First\n\n"
        _ = stream.blocks(prefix + "Another paragraph", sources: [], streaming: true)
        let next = stream.blocks(prefix + "1. Second", sources: [], streaming: true)
        guard next.last?.nesting.marker == "2." else { fail("A revised stream kept stale list numbering.") }
    }
}
