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

    static let rich = #"""
    > [!WARNING]
    > Save a copy first. The file is **replaced**.

    Energy is \(E = mc^2\), the mean is $\bar{x} = \frac{1}{n}\sum_{i=1}^n x_i$ and lunch costs $5 or $6. H<sub>2</sub>O, press <kbd>⌘K</kbd>.

    $$
    x = \frac{-b \pm \sqrt{b^2 - 4ac}}{2a} \qquad \sum_{k=0}^{n} \binom{n}{k} = 2^n
    $$

    \[ f(x) = \begin{cases} x^2 & x \geq 0 \\ -x & \text{otherwise} \end{cases} \quad A = \begin{pmatrix} 1 & 0 \\ 0 & \lambda_1 \end{pmatrix} \]

    ```mermaid
    flowchart LR
        A[Open file] --> B{Changed?}
        B -->|yes| C[(Save version)]
        B -->|no| D([Show])
        C --> D
        D -.-> A
    ```

    ```mermaid
    sequenceDiagram
        participant U as User
        participant H as Helix
        U->>H: Ask about a cell
        loop Until done
            H->>H: Read the sheet
            H-->>U: Progress
        end
        Note over U,H: The panel shows the place
    ```

    ```mermaid
    xychart-beta
        title "Revenue"
        x-axis [Q1, Q2, Q3, Q4]
        y-axis "EUR"
        bar "2025" [12, 18, 9, 21]
        line "2026" [14, 16, 19, 24]
    ```

    ```mermaid
    pie title Time spent
        "Reading" : 45
        "Editing" : 30
        "Review" : 25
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
            try await capture(rich, width: 650, dark: true, destination: folder.appending(path: "rich-dark.png"))
            try await capture(rich, width: 650, dark: false, destination: folder.appending(path: "rich-light.png"))
            try await capture(rich, width: 334, dark: false, destination: folder.appending(path: "rich-narrow.png"))
        }
        verifyBlocks()
        verifyDarkTableWeight()
        verifyLinks()
        verifyFileReferences()
        verifyStream()
        verifyBreaks()
        verifyTaskMarkers()
        verifyCitationBoundary()
        verifyProviderCitation()
        verifyPartialLink()
        verifyStreamingTail()
        verifyStreamReplacement()
        verifyReplyFlow()
        verifyFormulas()
        verifyMatrix()
        verifyDiagrams()
        verifyCallouts()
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
        let images = HelixMarkdown.parse("Before ![plot](<charts/a b.png>) and ![](/tmp/detail.png) after")
        let pages = MarkdownImage.pages(in: images)
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent("../../..").standardizedFileURL.path
        let icon = HelixMarkdown.parse("![Icon](docs/images/helix-icon.png)")
        guard images.map(\.text) == ["Before", "plot", "and", "detail.png", "after"],
              pages[1]?.image.resolved(in: ["/checkout"])?.url.path == "/checkout/charts/a b.png",
              pages[3]?.image.resolved(in: [])?.url.path == "/tmp/detail.png",
              pages[3]?.index == 1, pages[3]?.images.count == 2,
              MarkdownImage.pages(in: icon)[0]?.image.thumbnail(in: [root]) != nil else {
            fail("Local images must appear in order, without losing surrounding text.")
        }
        let unsafe = "[file](file:///tmp/none) [account](https://person@example.invalid) ![preview](https://example.invalid/p.png)"
        // A file link opens in the panel. It never reaches the system.
        let parsed = HelixMarkdown.parse(unsafe)
        let content = parsed.flatMap { $0.content.runs }
        guard MarkdownImage.pages(in: parsed).isEmpty,
              content.allSatisfy({ ($0.link == nil || $0.link?.scheme == "helix-doc") && $0.imageURL == nil }),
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

    static func verifyFileReferences() {
        let source = """
        [Go to code](src/Hello%20World.swift:12-14), `src/Модуль.rs:5`, src/tests.py:2-6.
        Also (file:///tmp/a%20b.swift:17), [file](file:///tmp/other.rs#L3-L5) and [root](main.swift:8).

        [Web](https://example.invalid/src/foo.rs:4) [remote](file://server/foo.txt)
        [account](mailto:alice@example.invalid) localhost:8080 example.org:443

        ```
        src/inside.swift:9
        ```
        """
        let blocks = HelixMarkdown.parse(source)
        let links = blocks.flatMap { block in
            block.content.runs.compactMap { run in
                run.link.map { (String(block.content[run.range].characters), $0) }
            }
        }
        guard links.map({ $0.0 }) == ["Go to code", "src/Модуль.rs:5", "src/tests.py:2-6",
                                     "file:///tmp/a%20b.swift:17", "file", "root", "Web"],
              links.last?.1.scheme == "https" else {
            fail("Chat file references were lost or misidentified: \(links)")
        }
        guard HelixDocumentAddress(url: links[0].1) == nil,
              HelixDocumentAddress(url: links[0].1, roots: ["/checkout"]) ==
                HelixDocumentAddress(path: "/checkout/src/Hello World.swift", location: "line=12-14"),
              HelixDocumentAddress(url: links[1].1, roots: ["/other"]) ==
                HelixDocumentAddress(path: "/other/src/Модуль.rs", location: "line=5"),
              HelixDocumentAddress(url: links[5].1, roots: ["/checkout"]) ==
                HelixDocumentAddress(path: "/checkout/main.swift", location: "line=8")
        else { fail("A relative link did not follow the selected project.") }
        guard HelixDocumentAddress(url: links[3].1) == HelixDocumentAddress(path: "/tmp/a b.swift", location: "line=17"),
              HelixDocumentAddress(url: links[4].1) == HelixDocumentAddress(path: "/tmp/other.rs", location: "line=3-5")
        else { fail("The lines in a file URL became part of the file name.") }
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

        // Recover the byte offset in the original text only once. Rebuilding
        // every earlier prefix makes a stream of short formulas quadratic.
        let prefix = String(repeating: "Вычислите $x^2$ 👩‍💻.\n\n", count: 64)
        var offsets: [Int] = []
        _ = HelixMarkdown.parse(prefix + "Next **part", streaming: true) { offset, _ in offsets.append(offset) }
        guard offsets == [prefix.utf8.count] else { fail("A stream needs only the last safe source offset.") }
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
        let label = "См. [**сводку** (PDF)", source = label + "](https://example.invalid/report"
        let stream = MarkdownStream()
        let ready = HelixMarkdown.parse(source + ")").first
        for part in [label, label + "]", label + "](", label + "](htt", source, source + "/[a]", source + " \"Отчёт за"] {
            let pending = stream.blocks(part, sources: [], streaming: true).first
            guard pending?.text == ready?.text, pending?.content.runs.allSatisfy({ $0.link == nil }) == true else {
                fail("A streaming reply exposed a partial link: \(part)")
            }
        }
        guard stream.blocks(source + ")", sources: [], streaming: true).first == ready,
              ready?.content.runs.last?.link?.path == "/report" else { fail("A completed link lost its destination.") }
        let reference = "[ref]: https://example.org\n\nRead [ref]"
        guard stream.blocks(reference, sources: [], streaming: true) == HelixMarkdown.parse(reference) else {
            fail("A complete reference link lost its destination in the preview.")
        }
    }

    static func verifyStreamingTail() {
        let stream = MarkdownStream()
        func preview(_ text: String) -> [MarkdownBlock] { stream.blocks(text, sources: [], streaming: true) }
        func finished(_ text: String) -> [MarkdownBlock] { MarkdownParsed.of(text, sources: []).blocks }

        for (start, closing) in [("Итог **приве́т 👩🏽‍💻", "**"), ("## *Заголовок", "*"), ("См. `a_b **x** $z", "`"),
                                 ("**Начало\nсередина\nконец", "**"), ("Площадь $x^2", "$"), ("$$x^2", "$$"),
                                 ("```swift\nlet x = \"**текст\"\n", "```")] {
            let expected = finished(start + closing)
            for count in 0...closing.count {
                let source = start + closing.prefix(count)
                guard preview(source) == expected else { fail("Unstable stream at \(source.debugDescription).") }
            }
            guard stream.blocks(start, sources: [], streaming: false) == finished(start) else {
                fail("An unfinished construct changed the final answer: \(start)")
            }
        }
        let prefix = "Начало\n\n", header = "| Имя | Значение |", grid = header + "\n|---|---|"
        for tail in ["#", "## ", "`", "``", "```sw", "- ```swift\n", "~~", "**`", "$", "$$", "| Им", header, header + "\n--", header + "\n|---|:"] {
            guard preview(prefix + tail) == finished(prefix) else { fail("A partial block flashed in \(tail.debugDescription).") }
        }
        guard preview(grid + "\n|") == finished(grid),
              preview(grid + "\n| А | **раз") == finished(grid + "\n| А | **раз** |") else {
            fail("An incomplete table row escaped the table.")
        }
        let title = "Имя | Значение"
        for divider in ["--", "---|"] {
            guard preview(title + "\n" + divider) == finished(title) else { fail("A possible table title changed height.") }
        }
        for literal in ["2 * 3, $5 and $6", "\\*literal and `**code`", "a_b_c[0]", "**a *nested***", "> [!TIP]\nUse this.",
                        "Open /tmp/_report",
                        "```text\n**x\n| a\n[test](http://foo", "    ```swift\n    x\n    `", "[word](unclosed then more prose"] {
            guard preview(literal) == finished(literal) else { fail("Streaming changed a literal: \(literal)") }
        }
        let before = "Пример 👩‍💻", pending = before + " **слово"
        let mark = MarkdownSource((0, ["url": "https://example.org", "start_index": 0, "end_index": before.unicodeScalars.count]))!
        guard stream.blocks(pending, sources: [mark], streaming: true) == HelixMarkdown.parse(pending + "**", sources: [mark]) else {
            fail("Preview styling moved a citation.")
        }
    }

    static func verifyProviderCitation() {
        let marker = "\u{E200}cite\u{E202}turn316847search3\u{E202}turn810706view0\u{E201}"
        let prefix = "Скорость **1,5×**."
        let text = prefix + " " + marker
        let url = "https://example.org/speed"
        let link: HelixObject = ["url": url, "start_index": prefix.unicodeScalars.count + 1,
                                 "end_index": text.unicodeScalars.count]
        let blocks = HelixMarkdown.parse(text + " Подробнее.", sources: [link].enumerated().compactMap(MarkdownSource.init))
        guard blocks.first?.text == "Скорость 1,5×.\u{202f}[1] Подробнее.",
              blocks.first?.content.runs.compactMap({ $0.link?.absoluteString }) == [url] else {
            fail("A provider citation leaked into the reply or lost its link.")
        }
        let stream = MarkdownStream()
        for length in 1...marker.count {
            let preview = stream.blocks(prefix + " " + marker.prefix(length), sources: [], streaming: true)
            guard preview.first?.text == "Скорость 1,5×." else { fail("A partial citation flashed while streaming.") }
        }
        let sample = "turn316847search3 `\(marker)`\n\n```\n\(marker)\n```"
        guard HelixMarkdown.parse(sample).map(\.text) == ["turn316847search3 " + marker, marker] else {
            fail("A literal reference or code sample changed.")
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

    static func verifyFormulas() {
        let parts = HelixMarkdown.parse("Costs $5 and $6, area \\(\\pi r^2\\), `$x^2$`.\n\n$$\na_1 \\cdot b\n$$\n\n```\n$$ raw $$\n```\nEnd $x$.")
        guard parts.count == 4, parts[0].text == "Costs $5 and $6, area πr², $x^2$.",
              case .formula(let source) = parts[1].kind, source.contains("a_1"), parts[2].text == "$$ raw $$", parts[3].text == "End x." else {
            fail("A formula changed money or code, or was not recognized: \(parts.map(\.text))")
        }
        let text = "Формула \\(\\alpha\\) готова."
        let link: HelixObject = ["url": "https://example.invalid", "start_index": 0, "end_index": text.unicodeScalars.count - 1]
        let cited = HelixMarkdown.parse(text, sources: [link].enumerated().compactMap(MarkdownSource.init)).first
        guard cited?.text == "Формула α готова\u{202f}[1]." else { fail("A formula moved a citation: \(cited?.text ?? "")") }
        for bad in ["\\frac{", "x^", "\\left( \\begin{matrix} 1 &", "{{{{", "\\\\", "\\sqrt[", "\\end{x}", "a & b \\\\ c", "\\right"] {
            _ = MarkdownMath.parse(bad).inline()
        }
        // Streaming with formulas must reach the same answer.
        let long = rich + "\n\n" + String(repeating: "Абзац текста с формулой $a_1$ внутри. ", count: 90) + "\n\nПоследний абзац $x_2$.\n\nКонец."
        let stream = MarkdownStream()
        for count in stride(from: 40, to: long.count, by: 97) { _ = stream.blocks(String(long.prefix(count)), sources: [], streaming: true) }
        guard stream.blocks(long, sources: [], streaming: true).map(\.text) == HelixMarkdown.parse(long, streaming: true).map(\.text) else {
            fail("Streaming a reply with formulas lost or repeated text.")
        }
    }

    static func verifyMatrix() {
        guard case .fence("{", .matrix(let rows, _), "") = MarkdownMath.parse("\\begin{cases} x^2 & x \\geq 0 \\\\ -x & 1 \\end{cases}"), rows.map(\.count) == [2, 2] else {
            fail("Rows and columns of a formula were lost.")
        }
    }

    static func verifyDiagrams() {
        guard case .flow(let flow) = MarkdownDiagram.parse("graph TD; A[\"Start (now)\"]-->|yes| B(Next) & C{Ask}; B-- text -->D; C-.->A; D==>D"),
              flow.nodes.map(\.label) == ["Start (now)", "Next", "Ask", "D"], flow.edges.count == 5,
              flow.edges[0].label == "yes", flow.edges[2].label == "text", flow.edges[3].dashed, flow.edges[4].thick else {
            fail("A flowchart was read incorrectly: \(String(describing: MarkdownDiagram.parse("graph TD; A[\"Start (now)\"]-->|yes| B(Next) & C{Ask}; B-- text -->D; C-.->A; D==>D")))")
        }
        for sideways in [true, false] {
            let layout = FlowLayout(flow, sideways: sideways, measure: { _ in CGSize(width: 80, height: 30) }, label: { _ in CGSize(width: 40, height: 14) })
            for (i, frame) in layout.frames.enumerated() {
                guard frame.minX >= -0.5, frame.minY >= -0.5, frame.maxX <= layout.size.width + 0.5, frame.maxY <= layout.size.height + 0.5,
                      layout.frames.dropFirst(i + 1).allSatisfy({ !$0.intersects(frame) }) else { fail("Diagram nodes overlap or leave the drawing.") }
            }
        }
        guard case .sequence(let sequence) = MarkdownDiagram.parse("sequenceDiagram\nA->>+B: Hi\nB-->>-A: Bye\nalt ok\nA->>A: Think\nelse bad\nA-xB: No\nend"),
              sequence.actors == ["A", "B"], sequence.steps.count == 7,
              case .flow(let states) = MarkdownDiagram.parse("stateDiagram-v2\n[*] --> Idle\nIdle --> Busy: start\nBusy --> [*]"), states.nodes.count == 4,
              MarkdownDiagram.parse("gantt\ntitle x") == nil, MarkdownDiagram.parse("graph TD\nA[broken") == nil,
              MarkdownDiagram.parse("") == nil, MarkdownDiagram.parse("pie\n\"A\": -1") == nil else { fail("A sequence, state or unsupported diagram was read incorrectly.") }
        // These cases catch quadratic parser work. Other builds on the same Mac
        // can take most of the wall time while this process is off the CPU.
        func checkBudget(_ name: String, since start: clock_t, seconds: Double = 1) {
            let cpu = Double(clock() - start) / Double(CLOCKS_PER_SEC)
            guard cpu < seconds else { fail("\(name) took \(cpu) CPU seconds (limit \(seconds)).") }
        }
        let hostile = clock()
        // A row spacing that never closes moved the parser past the end.
        _ = MarkdownMath.parse("\\begin{matrix}\\begin{matrix}a\\\\[")
        // Long words in a stylesheet or in markup, and many formulas in one paragraph.
        for (language, word) in [("css", "a"), ("html", "a.")] {
            let began = clock()
            _ = MarkdownSyntax.highlight(String(repeating: word, count: 16_000 / word.count), language: language)
            checkBudget("Highlighting \(language)", since: began)
        }
        let many = clock()
        let formulas = HelixMarkdown.parse(String(repeating: "the value \\(x\\) and ", count: 1_000))
        guard formulas.first?.text.hasSuffix("x and ") == true || formulas.first?.text.hasSuffix("x and") == true else {
            fail("A paragraph of formulas lost its final value.")
        }
        checkBudget("A paragraph of formulas", since: many, seconds: 1.5)
        // A lazy last line of a list or a quote gets a column past the end.
        let cited = [MarkdownSource((0, ["url": "https://example.invalid/a", "title": "A", "start_index": 0, "end_index": 3]))!]
        for text in ["- a\nm\n", "- a\n*m*", "> a\nm\n"] {
            guard !HelixMarkdown.parse(text, sources: cited).isEmpty else { fail("A lazy line lost the reply.") }
        }
        // Source positions are asked for by task markers, citations and streams.
        guard HelixMarkdown.parse("a\0b\n", sources: cited).first?.text.hasSuffix("[1]") == true else { fail("A NUL byte lost a citation.") }
        // Every unclosed opener searched the rest of the paragraph again.
        for open in ["\\(a ", "\\[a "] {
            let began = clock()
            _ = MarkdownMath.extract(String(repeating: open, count: 60_000 / open.utf8.count), streaming: false)
            checkBudget("Unclosed formulas", since: began)
        }
        // A failed search says nothing about the text after a blank line or a code span.
        guard MarkdownMath.extract("\\( a\n\n\\(x\\) \\( b `c` \\(y\\)", streaming: false).spans.map(\.source) == ["x", "y"] else {
            fail("A formula after an unclosed one was lost.")
        }
        // An id is not a colour because its first letters are hex digits.
        let selector = MarkdownSyntax.highlight("#add-button:hover { }", language: "css")
        guard let suffix = selector.range(of: "-button"), selector[suffix].runs.allSatisfy({ $0.foregroundColor == HelixStyle.current.colors.syntaxName }) else {
            fail("A CSS id was read as a colour.")
        }
        // Found by fuzz-markdown.sh: a quoted name that is missing, and runs that
        // made the arrow pattern take quadratic time.
        _ = MarkdownDiagram.parse("stateDiagram\nstate as x\nA --> B")
        for run in [" ", "."] {
            let began = clock()
            _ = MarkdownDiagram.parse("graph TD\nA-- x" + String(repeating: run, count: 30_000))
            checkBudget("A long diagram line", since: began)
        }
        guard case .flow(let dotted) = MarkdownDiagram.parse("graph TD\nA-. a. b .->B"), dotted.edges.first?.label == "a. b",
              dotted.edges.first?.dashed == true else { fail("A dotted link lost its label.") }
        guard MarkdownDiagram.parse("pie\n\"a\": 1e999") == nil, MarkdownDiagram.parse("pie\n\"a\": nan") == nil,
              MarkdownDiagram.parse("xychart-beta\nbar [1, inf]") == nil else { fail("A chart accepted a number that cannot be drawn.") }
        let crowd = Array(repeating: "a", count: 1_000).joined(separator: "&")
        guard MarkdownDiagram.parse("graph TD\n\(crowd)-->\(crowd)") == nil else { fail("A flowchart accepted too many edges.") }
        for formula in ["a" + String(repeating: "^1", count: 1_000), String(repeating: "\\sqrt", count: 1_000), String(repeating: "\\frac{", count: 1_000),
                        String(repeating: "x", count: 9_000)] {
            guard case .text(formula, _) = MarkdownMath.parse(formula) else { fail("A formula nested without a limit.") }
        }
        let deep = String(repeating: "\\sqrt{x+", count: 11) + String(repeating: "}", count: 11)
        guard case .root = MarkdownMath.parse(deep) else { fail("A formula of ordinary depth was given up.") }
        guard let formula = ImageRenderer(content: MarkdownFormula(source: deep).frame(width: 600)).nsImage, formula.size.height > 0 else { fail("A deep formula did not draw.") }
        _ = HelixMarkdown.parse(String(repeating: "<b>x ", count: 2_000))
        checkBudget("Hostile Markdown", since: hostile, seconds: 3)
    }

    static func verifyCallouts() {
        let parts = HelixMarkdown.parse("> [!TIP]\n> One\n>\n> Two\n\n> Plain [!TIP]\n\n> [!NOPE]\n> x")
        guard parts.count == 4, parts[0].nesting.titled, parts[0].text == "One", parts[1].nesting.callout == .tip, !parts[1].nesting.titled,
              parts[2].nesting.callout == nil, parts[3].text.hasPrefix("[!NOPE]") else { fail("A callout was read incorrectly: \(parts.map(\.text))") }
        let tags = HelixMarkdown.parse("H<sub>2</sub>O <!-- hidden --> <b>bold</b> <video>").first
        guard tags?.text == "H2O  bold <video>" else { fail("Inline tags were read incorrectly: \(tags?.text ?? "")") }
    }

    static func verifyStreamReplacement() {
        let stream = MarkdownStream()
        let prefix = String(repeating: "Пример. ", count: 200) + "\n\n1. First\n\n"
        _ = stream.blocks(prefix + "Another paragraph", sources: [], streaming: true)
        let next = stream.blocks(prefix + "1. Second", sources: [], streaming: true)
        guard next.last?.nesting.marker == "2." else { fail("A revised stream kept stale list numbering.") }
    }
}
