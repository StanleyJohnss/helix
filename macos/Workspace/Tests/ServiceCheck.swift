import AppKit
import SwiftUI
import WebKit

extension Transport: HelixDocumentService {}

private struct Failure: LocalizedError {
    let errorDescription: String?
}

@MainActor @main struct ServiceCheck {
    static func require(_ value: Bool, _ message: String, line: Int = #line) throws {
        if !value { throw Failure(errorDescription: "Line \(line): \(message)") }
    }

    static func wait(_ message: String, line: Int = #line, _ done: () async -> Bool) async throws {
        for _ in 0..<400 {
            if await done() { return }
            try await Task.sleep(for: .milliseconds(25))
        }
        throw Failure(errorDescription: "Line \(line): \(message)")
    }

    static func main() {
        NSApplication.shared.setActivationPolicy(.accessory)
        let transport = Transport()
        Task {
            var code: Int32 = 0
            do {
                try await run(transport, URL(fileURLWithPath: CommandLine.arguments[1]),
                              renders: CommandLine.arguments[2])
                print("Service checks passed")
            } catch {
                print(error.localizedDescription)
                code = 1
            }
            _ = try? await transport.send("stop", [:])
            exit(code)
        }
        NSApplication.shared.run()
    }

    @discardableResult
    static func script(_ web: WKWebView, _ source: String, line: Int = #line) async throws -> Any? {
        do {
            return try await web.callAsyncJavaScript(source, contentWorld: .page)
        } catch {
            let detail = (error as NSError).userInfo["WKJavaScriptExceptionMessage"] as? String
            throw Failure(errorDescription: "Line \(line): \(detail ?? error.localizedDescription)")
        }
    }

    static func find<T: NSView>(_ type: T.Type, in view: NSView) -> T? {
        if let view = view as? T { return view }
        return view.subviews.lazy.compactMap { find(type, in: $0) }.first
    }

    static func open(_ workspace: HelixWorkspace, _ file: URL) async throws
        -> (HelixDocumentTab, NSWindow, WKWebView) {
        let tab = workspace.open(HelixDocumentAddress(path: file.path))
        await tab.settled()
        try require(tab.load == .ready, "\(file.lastPathComponent): \(tab.load)")
        if !tab.dataStudio {
            try require(tab.editable && !tab.version.isEmpty, "\(file.lastPathComponent): not editable \(tab.info)")
        }
        let window = NSWindow(contentRect: NSRect(x: -4000, y: -4000, width: 620, height: 720),
                              styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: HelixDocumentView(tab: tab, workspace: workspace, openLink: { _ in }))
        window.orderBack(nil)
        try await wait("\(file.lastPathComponent): the page did not load") { !tab.position.isEmpty }
        guard let web = find(WKWebView.self, in: window.contentView!) else { throw Failure(errorDescription: "No web view") }
        return (tab, window, web)
    }

    static func picture(_ web: WKWebView, _ window: NSWindow, _ folder: String, _ name: String) async throws {
        guard !folder.isEmpty else { return }
        try await Task.sleep(for: .milliseconds(500))
        let image = try await web.takeSnapshot(configuration: nil)
        let data = NSBitmapImageRep(data: image.tiffRepresentation!)!.representation(using: .png, properties: [:])!
        try data.write(to: URL(fileURLWithPath: folder).appendingPathComponent("real-\(name).png"))
    }

    static func run(_ transport: Transport, _ folder: URL, renders: String) async throws {
        let workspace = HelixWorkspace()
        workspace.service = transport
        workspace.restore(from: Transport.root)
        var reads: [String: Any] = [:]

        func edited(_ tab: HelixDocumentTab, _ before: String, _ expect: String, line: Int = #line) async throws {
            try await wait("no new version \(tab.notice ?? "")", line: line) { tab.version != before }
            try require(tab.notice == nil && tab.versions.last?.author == "user", "author \(tab.versions)", line: line)
            reads = try await transport.send("document.open", ["path": tab.path]) as? [String: Any] ?? [:]
            let model = String(data: try JSONSerialization.data(withJSONObject: reads["model"] ?? [:]), encoding: .utf8)!
            try require(model.contains(expect), "model lacks \(expect): \(model.prefix(600))", line: line)
        }

        // Word
        var (tab, window, web) = try await open(workspace, folder.appendingPathComponent("memo.docx"))
        try require(try await script(web, "return document.querySelector('.paper h1')?.textContent") as? String
                    == "Quarterly memo", "heading level")
        let levels = try await script(web,
            "return [...document.querySelectorAll('.paper p.li')].map(n => parseFloat(getComputedStyle(n).marginLeft))")
        let margins = levels as? [Double] ?? []
        try require(margins.count == 2 && margins[1] > margins[0] && margins[0] > 0, "list levels \(margins)")
        try await picture(web, window, renders, "word")
        var before = tab.version
        try await script(web, """
            const line = [...document.querySelectorAll('.paper p .line')].find(n => n.textContent.startsWith('Revenue'));
            line.dispatchEvent(new MouseEvent('dblclick', {bubbles: true}));
            line.textContent = 'Revenue grew by fifteen percent.';
            """)
        await tab.commit()
        try await edited(tab, before, "fifteen percent")
        // A comment, a selection and undo.
        try await script(web, "getSelection().selectAllChildren(document.querySelector('.paper h1 .line'))")
        try await wait("selection") { tab.selection?.text == "Quarterly memo" }
        let at = tab.selection!.at
        await tab.comment("add", ["at": at, "quote": tab.selection!.text, "text": "Rename this"])
        try require(tab.drafts.first?.place == at, "comment place \(tab.comments)")
        before = tab.version
        await tab.undo()
        try require(tab.version != before && tab.notice == nil, "undo \(tab.notice ?? "")")
        try await wait("undone text") {
            (try? await script(web, "return document.querySelector('.paper').textContent.includes('twelve percent')")) as? Bool == true
        }
        // An outside change is never put on Astra.
        before = tab.version
        await tab.comment("delete", ["id": tab.drafts.first!.id])
        try require(tab.drafts.isEmpty && tab.review == nil, "review without Astra")
        window.close()

        // PowerPoint
        (tab, window, web) = try await open(workspace, folder.appendingPathComponent("deck.pptx"))
        let deck = try await script(web, """
            const image = document.querySelector('.slide[data-slide="3"] .shape.image img');
            await image.decode();
            return [document.querySelectorAll('.slide').length, document.querySelectorAll('.shape table col').length,
                    image.naturalWidth, parseFloat(image.style.width), parseFloat(image.style.left),
                    [...document.querySelectorAll('.slide[data-slide="1"] .shape p')].map(p => p.style.paddingLeft).join()]
            """) as? [Any] ?? []
        try require(deck.count == 6 && deck[0] as? Int == 3 && deck[1] as? Int == 2 && deck[2] as? Int == 80,
                    "slides, table widths and media \(deck)")
        try require(deck[3] as? Double == 200 && deck[4] as? Double == -100, "crop \(deck)")
        try require((deck[5] as? String)?.contains("2.4em") == true, "slide list level \(deck)")
        try await picture(web, window, renders, "slides")
        before = tab.version
        try await script(web, """
            const words = document.querySelector('.slide[data-slide="1"] .shape .words');
            words.dispatchEvent(new MouseEvent('dblclick', {bubbles: true}));
            words.textContent = 'Roadmap';
            """)
        await tab.commit()
        try await edited(tab, before, "Roadmap")
        window.close()

        // Markdown, through its source
        (tab, window, web) = try await open(workspace, folder.appendingPathComponent("notes.md"))
        try require(try await script(web, "return !!document.querySelector('article.markdown blockquote.note strong, article.markdown blockquote.note')") as? Bool == true, "callout")
        try await picture(web, window, renders, "markdown")
        before = tab.version
        try await script(web, """
            document.querySelectorAll('.modes button')[1].click();
            const field = document.querySelector('textarea');
            field.focus();
            field.value = field.value.replace('# Notes', '# Field notes');
            field.dispatchEvent(new Event('input'));
            """)
        await tab.commit()
        try await edited(tab, before, "Field notes")
        window.close()

        // Code
        let source = folder.appendingPathComponent("main.rs")
        (tab, window, web) = try await open(workspace, source)
        try await picture(web, window, renders, "code")
        before = tab.version
        try await script(web, """
            const field = document.querySelector('textarea');
            field.focus();
            field.value = field.value.replace('total = 1', 'total = 2');
            field.dispatchEvent(new Event('input'));
            """)
        await tab.commit()
        try await edited(tab, before, "total = 2")
        try require(try String(contentsOf: source, encoding: .utf8).contains("total = 2"), "the file on disk")

        // Another app writes: the page follows and Astra is not blamed.
        before = tab.version
        try Data("fn main() {\n    let total = 9;\n}\n".utf8).write(to: source, options: .atomic)
        try await wait("outside change") { tab.version != before }
        try require(tab.versions.last?.author == "outside" && tab.review == nil, "outside \(tab.versions)")
        try await wait("page follows") {
            (try? await script(web, "return document.querySelector('textarea').value.includes('total = 9')")) as? Bool == true
        }
        await tab.compare(from: tab.versions.first!.id)
        try require(tab.review?.comparing == true && !(tab.review?.places.isEmpty ?? true), "compare \(tab.notice ?? "")")
        window.close()

        // Excel: rows beyond the first window arrive on demand, formulas recalculate.
        (tab, window, web) = try await open(workspace, folder.appendingPathComponent("budget.xlsx"))
        func type(_ text: String) async throws {
            try await script(web, """
                const grid = document.querySelector('.grid');
                grid.focus();
                grid.dispatchEvent(new KeyboardEvent('keydown', {key: 'Enter', bubbles: true}));
                document.querySelector('.cell-editor').value = '\(text)';
                """)
            await tab.commit()
        }
        func shown(_ text: String) async -> Bool {
            (try? await script(web, """
                V.view.paint();
                return [...document.querySelectorAll('.cell')].some(n => n.textContent === '\(text)')
                """)) as? Bool == true
        }
        try await wait("first rows") { await shown("item 1") }
        tab.go(to: "cells=Data!A1400")
        try await wait("a later window of rows") { await shown("item 1399") }
        try await wait("formula bar") {
            (try? await script(web, "return document.querySelector('.formula input').value")) as? String == "item 1399"
        }
        try await picture(web, window, renders, "sheet")
        tab.go(to: "cells=Data!B2")
        try await wait("back to the top") { tab.position.hasSuffix("B2") }
        before = tab.version
        try await type("1001")
        try await wait("cell edit \(tab.notice ?? "")") { tab.version != before }
        try require(tab.notice == nil && tab.versions.last?.author == "user", "cell author \(tab.versions)")
        let total = try await transport.send("document.cells", ["path": tab.path, "sheet": "Data", "from": 1502, "to": 1502])
        let shownTotal = String(describing: (total as? [String: Any])?["cells"] ?? "")
        try require(shownTotal.contains("1126750"), "recalculated total \(shownTotal)")
        tab.find("item 1234", step: 1)
        // The match count returns directly. WebKit posts the selected cell on its next turn.
        try await wait("find the only match in A1235") {
            tab.found == "1 of 1" && tab.position.hasSuffix("A1235")
        }
        window.close()

        let people = folder.appendingPathComponent("people.csv")
        (tab, window, web) = try await open(workspace, people)
        let original = try Data(contentsOf: people)
        try require(tab.dataStudio && !tab.editable && tab.version.isEmpty, "opened CSV in the document editor")
        try await wait("CSV preview") {
            (try? await script(web, "return V.view?.ready && V.stage.innerText.includes('Boris')")) as? Bool == true
        }
        var context: HelixContext?
        workspace.ask = { place, _ in context = place }
        try await script(web, """
            const studio = V.view
            studio.headers.value = 'yes'
            studio.headers.dispatchEvent(new Event('change'))
            """)
        try await wait("CSV header") {
            (try? await script(web, "return V.view.ready && V.view.columns[1] === 'city'")) as? Bool == true
        }
        tab.go(to: "cells=B1")
        try await wait("a header link must resolve to the header, not the next city") {
            (try? await script(web, """
                return V.view.ready && V.view.grid.address() === 'cells=B1' &&
                    document.querySelector('[data-row="0"] [data-col="1"][aria-selected="true"]')?.textContent === 'city'
                """)) as? Bool == true
        }
        try await script(web, """
            V.view.headers.value = 'yes'
            V.view.headers.dispatchEvent(new Event('change'))
            """)
        try await wait("column names restored") {
            (try? await script(web, "return V.view.ready && V.view.columns[1] === 'city'")) as? Bool == true
        }
        try await script(web, """
            V.view.sqlToggle.click()
            V.view.editor.value = "SELECT city FROM data ORDER BY city DESC"
            V.view.sqlBox.querySelector('button').click()
            """)
        try await wait("read-only SQL") {
            (try? await script(web, "return V.view.ready && document.querySelector('[data-col]')?.textContent === 'Riga'")) as? Bool == true
        }
        try await script(web, """
            V.view.profileToggle.click()
            V.view.profileColumn.focus()
            V.restore(workspace.snapshot())
            document.querySelector('[data-col]').dispatchEvent(new PointerEvent('pointerdown', {bubbles: true}))
            V.view.ask.click()
            """)
        try await wait("Ask Astra with SQL selection") { context != nil }
        let sample = context?.quote?.split(separator: "\n").last
        try require(context?.path == tab.path && context?.at == "" && context?.quote?.contains("SELECT city") == true
                    && sample?.contains("Riga") == true && sample?.contains("Oslo") == false,
                    "query selection sent the wrong rows")
        try require(try Data(contentsOf: people) == original, "exploration changed the source file")
        try await picture(web, window, renders, "data")
        await tab.showDataStudio(false)
        try require(tab.editable && !tab.version.isEmpty, "CSV editor or versions missing")
        try await wait("csv rows") { await shown("Boris") }
        before = tab.version
        try await type("Name")
        try await wait("csv edit \(tab.notice ?? "")") { tab.version != before }
        try require(try String(contentsOf: people, encoding: .utf8).hasPrefix("Name;city\nAnna;Oslo"), "csv on disk")
        window.close()

        await workspace.refreshRecents()
        try require(workspace.recents.count == 6, "recents \(workspace.recents)")
        window.close()

        // Line ends survive autosave exactly, and saving leaves the caret where it was.
        let lines = folder.appendingPathComponent("lines.txt")
        try Data("one\r\ntwo\r\n".utf8).write(to: lines)
        (tab, window, web) = try await open(workspace, lines)
        func retype(_ text: String, _ disk: String, line: Int = #line) async throws {
            try await script(web, """
                const field = document.querySelector('textarea');
                field.focus();
                field.value = \(String(data: try JSONEncoder().encode(text), encoding: .utf8)!);
                field.dispatchEvent(new Event('input'));
                workspace.commit();
                """, line: line)
            try await wait("saved \(tab.notice ?? "") \((try? String(contentsOf: lines, encoding: .utf8))?.debugDescription ?? "")", line: line) {
                (try? Data(contentsOf: lines)) == Data(disk.utf8)
            }
            await tab.settled()
            try await Task.sleep(for: .milliseconds(300))
            try require(tab.notice == nil, tab.notice ?? "", line: line)
            try require(try await script(web, "return document.activeElement.tagName") as? String == "TEXTAREA",
                        "saving took the focus", line: line)
        }
        try await retype("one\ntwo\nthree", "one\r\ntwo\r\nthree")
        try await retype("one\ntwo\nthree\n", "one\r\ntwo\r\nthree\r\n")
        try await retype("one\ntwo\nthree", "one\r\ntwo\r\nthree")
        try await retype("one\ntwo\nthree\n", "one\r\ntwo\r\nthree\r\n")
        try await retype("one!\n\ntwo\nthree\n", "one!\r\n\r\ntwo\r\nthree\r\n")
        try await retype("one!\n\n\ntwo\nthree\n", "one!\r\n\r\n\r\ntwo\r\nthree\r\n")
        try await retype("", "")
        try await retype("again\n", "again\n")
    }
}
