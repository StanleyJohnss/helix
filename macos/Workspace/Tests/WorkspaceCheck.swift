import AppKit
import Combine
import PDFKit
import Quartz
import SwiftUI
import WebKit

@MainActor private final class Service: HelixDocumentService {
    var calls: [(cmd: String, args: [String: Any])] = []
    var reply: (String, [String: Any]) throws -> Any = { _, _ in [String: Any]() }
    /// How long a save takes.
    var slow: Duration?
    func send(_ cmd: String, _ args: [String: Any]) async throws -> Any {
        calls.append((cmd, args))
        if cmd == "document.edit", let slow { try await Task.sleep(for: slow) }
        return try reply(cmd, args)
    }
    var changes: [[String: Any]] {
        calls.filter { $0.cmd == "document.edit" }.flatMap { $0.args["changes"] as? [[String: Any]] ?? [] }
    }
}

private struct Failure: LocalizedError {
    let errorDescription: String?
}

@MainActor @main struct WorkspaceCheck {
    static func require(_ value: Bool, _ message: String, line: Int = #line) throws {
        if !value { throw Failure(errorDescription: "Line \(line): \(message)") }
    }

    static func wait(_ message: String, attempts: Int = 200, line: Int = #line, _ done: () async -> Bool) async throws {
        for _ in 0..<attempts {
            if await done() { return }
            try await Task.sleep(for: .milliseconds(25))
        }
        throw Failure(errorDescription: "Line \(line): \(message)")
    }

    /// WKWebView's native Copy and Paste actions use the general pasteboard.
    /// Read each representation before the first write invalidates the old items.
    @MainActor struct SavedClipboard {
        private let board: NSPasteboard
        private let items: [NSPasteboardItem]

        init(_ board: NSPasteboard) throws {
            self.board = board
            let original = board.changeCount
            let previous = board.pasteboardItems ?? []
            try require(!previous.isEmpty || (board.types ?? []).isEmpty, "unavailable clipboard items")
            items = try previous.map { source in
                let item = NSPasteboardItem()
                for type in source.types {
                    guard let data = source.data(forType: type), item.setData(data, forType: type) else {
                        throw Failure(errorDescription: "Could not preserve a clipboard representation.")
                    }
                }
                return item
            }
            try require(original == board.changeCount, "clipboard changed during capture")
        }

        func restore(after version: Int, matching text: String?) throws {
            guard version == board.changeCount, board.string(forType: .string) == text else { return }
            board.clearContents()
            if !items.isEmpty { try require(board.writeObjects(items), "restore clipboard items") }
        }
    }

    static func clipboardPreservation() throws {
        let board = NSPasteboard.withUniqueName()
        defer { board.releaseGlobally() }
        let first = NSPasteboardItem(), second = NSPasteboardItem()
        let extra = NSPasteboard.PasteboardType("org.helix.fixture")
        first.setString("first", forType: .string)
        first.setData(Data([1, 2]), forType: extra)
        second.setString("second", forType: .string)
        board.clearContents()
        try require(board.writeObjects([first, second]), "create clipboard fixture")
        let saved = try SavedClipboard(board)
        board.clearContents()
        board.setString("fixture", forType: .string)
        try saved.restore(after: board.changeCount, matching: "fixture")
        let items = board.pasteboardItems ?? []
        try require(items.count == 2 && items[0].data(forType: extra) == Data([1, 2])
                    && items[1].string(forType: .string) == "second", "lost a clipboard item or representation")
        let old = try SavedClipboard(board)
        board.clearContents()
        board.setString("fixture", forType: .string)
        let version = board.changeCount
        board.clearContents()
        board.setString("new copy", forType: .string)
        try old.restore(after: version, matching: "fixture")
        try require(board.string(forType: .string) == "new copy", "overwrote a newer clipboard change")
    }

    static func main() {
        NSApplication.shared.setActivationPolicy(.accessory)
        Task {
            do {
                let folder = FileManager.default.temporaryDirectory
                    .appendingPathComponent("helix-workspace-" + UUID().uuidString)
                try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
                defer { try? FileManager.default.removeItem(at: folder) }
                // The newest group alone, while working on it.
                if ProcessInfo.processInfo.environment["HELIX_CHECK"] == "reliability" {
                    try await reliability(folder)
                    print("Reliability checks passed")
                    exit(0)
                }
                try await pdfSearch(folder)
                if ProcessInfo.processInfo.environment["HELIX_CHECK"] == "pdf-search" {
                    print("PDF search checks passed")
                    exit(0)
                }
                try clipboardPreservation()
                try addresses()
                try rules()
                try await model(folder)
                try await dataStudio(folder)
                try await documents(folder)
                try await panel(folder)
                try await projectSearch(folder)
                try media(folder)
                try await viewer(folder)
                try await web()
                try await paged(folder)
                try entries(folder)
                try await interface(folder)
                try await saving(folder)
                try await reliability(folder)
                if CommandLine.arguments.count > 1 { try await render(folder, into: CommandLine.arguments[1]) }
                print("Workspace checks passed")
                exit(0)
            } catch {
                print(error.localizedDescription)
                exit(1)
            }
        }
        NSApplication.shared.run()
    }

    static func addresses() throws {
        let link = HelixDocumentAddress(url: URL(string: "helix-doc:///tmp/A%20b/R%26D.xlsx#cells=R%26D!B2:D5")!)
        try require(link == HelixDocumentAddress(path: "/tmp/A b/R&D.xlsx", location: "cells=R&D!B2:D5"), "helix-doc link")
        let made = HelixDocumentAddress(path: "/tmp/Отчёт #1.pdf", location: "page=2&text=50% more")
        try require(HelixDocumentAddress(url: made.url) == made, "address round trip \(made.url)")
        try require(HelixDocumentAddress(url: URL(string: "file:///tmp/a.txt")!)?.path == "/tmp/a.txt", "file URL")
        try require(HelixDocumentAddress(text: "/a/b.swift:12-14")?.location == "line=12-14", "line suffix")
        try require(HelixDocumentAddress(url: URL(string: "/a/b.pdf#page=3")!)?.location == "page=3", "bare path link")
        for unsafe in ["https://x.example/a.pdf", "mailto:a@b.invalid", "file://server/share/a", "relative/a.txt", "//host/a"] {
            try require(HelixDocumentAddress(url: URL(string: unsafe)!) == nil, "accepted " + unsafe)
        }
        for code in ["/Users/x/report.pdf", "~/notes/a.md:3", "a/b.txt", "main.swift:9", "src/Модуль.rs:3-6"] {
            try require(HelixDocumentAddress.reference(code, code: true) != nil, "missed code path " + code)
        }
        for code in ["/usr/bin/env", "/model", "// comment.swift", "/tmp/a.txt and more", "https://x.example/a.swift:4"] {
            try require(HelixDocumentAddress.reference(code, code: true) == nil, "linked code " + code)
        }

        let cells = HelixLocation("cells=R&D!B2&text=a&b=c&page=9")
        try require(cells.values["cells"] == "R&D!B2" && cells.text == "a&b=c&page=9" && cells.page == nil, "location parts")
        try require(HelixLocation("page=3&rect=0.1,0.2,0.5,0.9").rect == CGRect(x: 0.1, y: 0.2, width: 0.5, height: 0.8), "rect")
        try require(HelixLocation("rect=1,0,1,1").rect == nil && HelixLocation("page=0").page == nil, "bad location")
        try require(HelixLocation("line=10-20").lines == 10...20, "lines")
        let outside = HelixLocation("header=1&p=2")
        try require(outside.values["header"] == "1" && outside.label == "Header"
                    && HelixLocation("note=3").label == "Note 3", "places outside the body")
        let linked = HelixDocumentAddress(path: "/tmp/a.docx", location: "footer=2&p=1")
        try require(HelixDocumentAddress(url: linked.url) == linked, "footer link \(linked.url)")

        let box = CGRect(x: 10, y: 20, width: 600, height: 800)
        let area = CGRect(x: 70, y: 100, width: 120, height: 40)
        for rotation in [0, 90, 180, 270] {
            let back = HelixPageMath.page(HelixPageMath.fractions(area, box: box, rotation: rotation), box: box,
                                          rotation: rotation)
            try require(abs(back.minX - area.minX) < 0.001 && abs(back.minY - area.minY) < 0.001
                        && abs(back.width - area.width) < 0.001 && abs(back.height - area.height) < 0.001,
                        "page math \(rotation)")
        }
        // The unrotated bottom left corner is the top left of a page turned clockwise.
        let corner = HelixPageMath.fractions(CGRect(x: 10, y: 20, width: 60, height: 80), box: box, rotation: 90)
        try require(abs(corner.minX) < 0.001 && abs(corner.minY) < 0.001, "rotated corner")

        let place = HelixContext(path: "/tmp/a.pdf", title: "a.pdf", at: "page=2", quote: String(repeating: "q", count: 9000))
        try require(place.quote?.count == HelixContext.quoteLimit, "quote limit")
        var list: [HelixContext] = []
        for index in 0..<HelixContext.limit {
            list = HelixContext.adding(HelixContext(path: "/tmp/a", title: "a", at: "line=\(index + 1)"), to: list)!
        }
        try require(HelixContext.adding(place, to: list) == nil, "item limit")
        try require(HelixContext.adding(list[0], to: list)?.count == HelixContext.limit, "duplicate")
        var bytes: [HelixContext] = []
        for index in 0..<31 {
            bytes = HelixContext.adding(HelixContext(path: "/tmp/b", title: "b", at: "line=\(index + 1)",
                quote: String(repeating: "я", count: 4000)), to: bytes) ?? bytes
        }
        try require(bytes.count < 31, "byte limit")
        var picture = place
        picture.image = "/tmp/x.png"
        picture.commentID = "c1"
        try require(picture.wire["image"] == nil && picture.wire["id"] as? String == "c1"
                    && picture.wire["url"] == nil, "wire")
        let coded = try JSONDecoder().decode(HelixContext.self, from: JSONEncoder().encode(picture))
        try require(coded == picture, "draft round trip")
        try require(HelixContext(picture.wire)?.commentID == "c1" && HelixContext(["title": "x"]) == nil, "stored context")
    }

    static func version(_ id: String, _ author: String, _ digest: String? = nil) -> [String: Any] {
        ["id": id, "at": 1_700_000_000, "author": author, "digest": digest ?? id, "note": ""]
    }

    static func rules() throws {
        try require(HelixTabStrip.merge(["b", "gone", "a"], ["a", "b", "c"]) == ["b", "a", "c"], "merge")
        try require(HelixTabStrip.move(["a", "b", "c"], "a", onto: "c") == ["b", "c", "a"], "move right")
        try require(HelixTabStrip.move(["a", "b", "c"], "c", onto: "a") == ["c", "a", "b"], "move left")
        try require(HelixTabStrip.neighbor(["a", "b", "c"], closing: "b") == "c"
                    && HelixTabStrip.neighbor(["a", "b"], closing: "b") == "a"
                    && HelixTabStrip.neighbor(["a"], closing: "a") == nil, "neighbor")
        func switches(_ presented: Bool = true, thread: Bool = true, typing: Bool = false, selecting: Bool = false,
                      reading: Bool = false, covers: Bool = false) -> Bool {
            HelixShowRules.switches(presented: presented, sameThread: thread, typing: typing, selecting: selecting,
                                    readingOther: reading, coversComposer: covers)
        }
        try require(switches() && switches(false), "idle panel")
        try require(!switches(thread: false) && !switches(typing: true) && !switches(selecting: true)
                    && !switches(reading: true) && !switches(false, covers: true), "busy panel")

        let history = [version("1", "user"), version("2", "astra"), version("3", "astra")].map(HelixVersion.init)
        try require(HelixReview.base(versions: history, reviewed: nil) == "1", "unreviewed")
        try require(HelixReview.base(versions: history, reviewed: "1") == "1", "from reviewed")
        try require(HelixReview.base(versions: history, reviewed: "3") == nil, "reviewed")
        try require(HelixReview.base(versions: [HelixVersion(version("1", "astra"))], reviewed: nil) == nil, "created")
        let undone = [version("1", "user", "x"), version("2", "astra", "y"), version("3", "user", "x")].map(HelixVersion.init)
        try require(HelixReview.base(versions: undone, reviewed: "1") == nil, "undone work")
    }

    static func model(_ folder: URL) async throws {
        let a = folder.appendingPathComponent("a.txt"), b = folder.appendingPathComponent("b.pdf")
        try Data("a".utf8).write(to: a)
        pdf(b)
        let root = folder.appendingPathComponent("state")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        let workspace = HelixWorkspace()
        workspace.restore(from: root)
        let first = workspace.open(HelixDocumentAddress(path: a.path, location: "line=2"))
        let second = workspace.open(HelixDocumentAddress(path: b.path), select: false)
        try require(workspace.selected === first && workspace.fresh == [second.id], "background open")
        try require(workspace.open(HelixDocumentAddress(path: a.path)) === first && workspace.documents.count == 2, "reuse")
        try require(workspace.strip(["w"]) == [first.id, second.id, "w"], "shared strip \(workspace.strip(["w"]))")
        workspace.move("w", onto: first.id, web: ["w"])
        try require(workspace.strip(["w"]) == ["w", first.id, second.id], "reorder")
        workspace.select(second)
        try require(workspace.fresh.isEmpty, "seen")
        workspace.flush()

        let restored = HelixWorkspace()
        restored.restore(from: root)
        try require(restored.documents.map(\.path) == [a.path, b.path] && restored.selected?.path == b.path, "restore")
        try require(restored.documents[0].location == "line=2" && restored.documents[0].reveal == nil
                    && restored.recents.first?.path == a.path, "positions")
        let permissions = try FileManager.default.attributesOfItem(atPath: root.appendingPathComponent("workspace.json").path)
        try require((permissions[.posixPermissions] as? Int) == 0o600, "private state")

        try require(restored.close(restored.documents[1], web: []) == restored.documents.first?.id
                    && restored.selected?.path == a.path, "close selects neighbour")
        let roots = [root.path, folder.path]
        guard let url = HelixDocumentAddress.reference("a.txt:4-7", code: false),
              let address = HelixDocumentAddress(url: url, roots: roots),
              let existing = restored.selected else { throw Failure(errorDescription: "Missing file link") }
        try require(HelixDocumentAddress(typed: "a.txt:4-7", roots: roots) == address &&
                    restored.open(address) === existing && existing.reveal?.at == "line=4-7"
                    && restored.documents.count == 1, "A line link to a linked folder did not reuse the tab.")
        try require(HelixDocumentAddress(typed: "missing.txt", roots: roots) == nil &&
                    HelixDocumentAddress(typed: "state", roots: roots) == nil, "A missing file or folder replaced a search.")
    }

    /// Data files must never be copied into document history by opening or refreshing the grid.
    static func dataStudio(_ folder: URL) async throws {
        let file = folder.appendingPathComponent("Отчёт.csv")
        try Data("city,cost\nМосква,9\n".utf8).write(to: file)
        let service = Service(), workspace = HelixWorkspace()
        workspace.service = service
        let tab = workspace.open(HelixDocumentAddress(path: file.path))
        defer { tab.stop() }
        await tab.settled()
        await tab.diskChanged()
        try require(tab.model?.string("kind") == "data" && !tab.editable && service.calls.isEmpty,
                    "opening a dataset went through the full-document editor")

        // A profile calculation can finish after the user has switched chats.
        final class Delayed: HelixDocumentService {
            var resume: CheckedContinuation<Any, Never>?
            var running: String?
            var cancelled: String?
            func send(_ cmd: String, _ args: HelixObject) async throws -> Any {
                if cmd == "document.data" {
                    running = args.string("request")
                    return await withCheckedContinuation { resume = $0 }
                }
                if cmd == "document.data_cancel" { cancelled = args.string("request") }
                return HelixObject()
            }
        }
        let delayed = Delayed(), requests = HelixDataRequests()
        tab.service = delayed
        var thread = "first", attached = false, answered = false
        workspace.thread = { thread }
        workspace.ask = { _, _ in attached = true }
        let request: HelixObject = ["type": "data", "slot": "ask", "revision": "r", "query": ["limit": 1],
                                    "selection": ["c1": 0, "c2": 0, "r1": 0, "r2": 0]]
        let reply: HelixObject = ["revision": "r", "columns": ["city"], "total": 1, "rows": [["Москва"]]]
        requests.receive(request, tab: tab, workspace: workspace) { _ in answered = true }
        try await wait("no selection query") { delayed.resume != nil }
        thread = "second"
        delayed.resume?.resume(returning: reply)
        delayed.resume = nil
        try await wait("no answer to the stale selection") { answered }
        try require(!attached, "Data Studio attached a selection to a different chat")

        requests.receive(request, tab: tab, workspace: workspace) { _ in attached = true }
        try await wait("no second selection query") { delayed.resume != nil }
        requests.cancelAll()
        delayed.resume?.resume(returning: reply)
        try await wait("the service kept profiling a closed tab") { delayed.cancelled != nil }
        try require(delayed.running == delayed.cancelled && !attached, "cancelled query delivered a selection")

        // Trimming an encoded sample by byte count used to cut the last row and split UTF-8.
        let value = String(repeating: "Я", count: 28)
        let row = Array(repeating: value, count: 10)
        let selection: HelixObject = ["revision": "r", "query": HelixObject(),
                                      "selection": ["c1": 0, "c2": 9, "r1": 0, "r2": 4]]
        let result: HelixObject = ["revision": "r", "columns": (0..<10).map { "field\($0)" },
                                   "rows": Array(repeating: row, count: 5), "total": 5]
        let quote = HelixDataSelection.context(path: tab.path, message: selection, data: result)?.quote ?? ""
        let sample = quote.split(separator: "\n").last?.drop(while: { $0 != "[" }) ?? ""
        let decoded = try JSONSerialization.jsonObject(with: Data(sample.utf8)) as? [[String]]
        try require(decoded?.first == row && quote.count <= HelixContext.quoteLimit, "broken data selection in chat")
    }

    static func documents(_ folder: URL) async throws {
        let file = folder.appendingPathComponent("plan.md")
        try Data("one".utf8).write(to: file)
        let service = Service()
        var current = "1", history = [version("1", "user")], reviewed = "1"
        func opened() -> [String: Any] {
            ["document": ["id": "d", "version": current, "reviewed": reviewed, "editable": true],
             "model": ["kind": "text", "text": "one"], "versions": history, "comments": [[String: Any]]()]
        }
        func advance(_ author: String) {
            current = String(history.count + 1)
            history.append(version(current, author))
        }
        service.reply = { cmd, args in
            switch cmd {
            case "document.edit":
                if args["base"] as? String != current { throw Failure(errorDescription: "document changed") }
                advance("user")
            case "document.restore":
                if args["base"] as? String != current { throw Failure(errorDescription: "document changed since") }
                advance("user")
            case "document.review": reviewed = args["version"] as! String
            case "document.compare": return ["differences": [["at": "line=1", "change": "changed", "label": "Line 1",
                                                              "revert": ["at": "line=1", "text": "one"]]]]
            case "document.comment":
                return ["comments": [["id": "c", "at_place": args["at"] ?? "", "text": args["text"] ?? "", "state": "draft",
                                      "quote": "one", "replies": [["author": "astra", "text": "ok"]]]]]
            default: break
            }
            return opened()
        }
        let tab = HelixDocumentTab(path: file.path)
        tab.service = service
        await tab.settled()
        try require(tab.load == .ready && tab.version == "1" && tab.review == nil && !tab.canUndo, "open")
        history.insert(version("0", "user"), at: 0)
        let older = HelixDocumentTab(path: file.path)
        older.service = service
        await older.settled()
        try require(!older.canUndo, "undo reaches back before this session")
        older.stop()
        history.removeFirst()

        tab.edit([["at": "line=1", "text": "two"]])
        tab.edit([["at": "line=1", "text": "three"]])
        await tab.settled()
        try require(current == "3" && tab.version == "3" && tab.undoStack == ["1", "2"], "serial edits \(tab.undoStack)")
        await tab.undo()
        try require(service.calls.last { $0.cmd == "document.restore" }?.args["version"] as? String == "2"
                    && tab.redoStack == ["3"] && tab.undoStack == ["1"], "undo")
        await tab.redo()
        try require(service.calls.last { $0.cmd == "document.restore" }?.args["version"] as? String == "3"
                    && tab.redoStack.isEmpty && tab.undoStack.count == 2, "redo")

        // Undo never restores over something Astra wrote a moment ago.
        advance("astra")
        let written = current
        await tab.undo()
        try require(current == written && tab.version == written && tab.notice?.contains("nothing was restored") == true,
                    "undo over a newer version \(tab.notice ?? "")")
        tab.notice = nil

        // Astra writes while the user is typing: the edit keeps its old base and the words are kept.
        final class Typing: HelixDocumentViewer {
            var apply: () -> Void = {}
            func find(_ query: String, step: Int) async -> (count: Int, index: Int) { (0, 0) }
            func zoom(_ step: Int) {}
            func clearSelection() {}
            func commit() async { apply() }
        }
        let typing = Typing()
        typing.apply = { [weak tab] in
            typing.apply = {}
            tab?.edit([["at": "line=1", "text": "typed words"]])
        }
        tab.page = typing
        advance("astra")
        await tab.diskChanged()
        try require(tab.heldText == "typed words" && tab.notice?.contains("kept") == true, "stale base keeps text")
        tab.discardHeld()
        tab.page = nil

        // Text typed after a refused edit builds on it: neither is saved over the newer file, and both are kept.
        advance("astra")
        let moved = current
        tab.edit([["at": "line=1", "text": "first"]])
        tab.edit([["at": "line=1", "text": "second"]])
        await tab.settled()
        try require(current == moved && tab.heldText == "first\nsecond", "queued after refusal \(tab.heldText)")
        // A page still showing an old version says so, whatever was read since.
        tab.edit([["at": "line=1", "text": "third"]], from: "1")
        await tab.settled()
        try require(current == moved && tab.heldText == "first\nsecond\nthird", "page version \(tab.heldText)")
        tab.edit([["at": "line=1", "text": "fresh"]])
        await tab.settled()
        try require(current != moved && tab.heldText == "first\nsecond\nthird", "a later save dropped held text")
        tab.discardHeld()

        try require(tab.review?.differences.count == 1 && tab.review?.places == ["line=1"], "review after Astra")
        await tab.keep()
        try require(tab.review == nil && reviewed == current, "keep")

        await tab.comment("add", ["at": "line=1", "quote": "one", "text": "Why?"])
        try require(tab.drafts.count == 1 && tab.drafts[0].wire["at"] as? String == "line=1"
                    && tab.drafts[0].wire["count"] as? Int == 1, "comment")
        try require(tab.context(for: tab.drafts[0]).wire["id"] as? String == "c", "comment context")

        // The watcher follows an atomic replacement.
        var states: Int { service.calls.filter { $0.cmd == "document.state" }.count }
        let before = states
        try Data("four".utf8).write(to: file, options: .atomic)
        try await wait("no refresh after replacement") { states > before }
        try await Task.sleep(for: .milliseconds(600))
        let again = states
        try Data("five".utf8).write(to: file, options: .atomic)
        try await wait("watcher stopped following") { states > again }
        try FileManager.default.removeItem(at: file)
        try await wait("missing file") { tab.load == .missing }
        try Data("back".utf8).write(to: file)
        try await wait("file did not return") { tab.load == .ready }
        tab.stop()

        // Closing and quitting keep refused text.
        let store = folder.appendingPathComponent("kept")
        try FileManager.default.createDirectory(at: store, withIntermediateDirectories: true)
        let workspace = HelixWorkspace()
        workspace.service = service
        workspace.restore(from: store)
        let doc = workspace.open(HelixDocumentAddress(path: file.path))
        await doc.settled()
        advance("astra")
        doc.edit([["at": "line=1", "text": "not lost"]])
        workspace.close(doc, web: [])
        try await wait("a tab refused while closing did not return") {
            workspace.selected === doc && doc.heldText == "not lost"
        }
        workspace.close(doc, web: [])
        try require(workspace.documents.count == 1, "closed over held text")
        workspace.flush()
        let relaunched = HelixWorkspace()
        relaunched.restore(from: store)
        try require(relaunched.documents.first?.heldText == "not lost"
                    && relaunched.documents.first?.notice != nil, "held text after a restart")
        doc.discardHeld()
        workspace.close(doc, web: [])
        try require(workspace.documents.isEmpty, "close after discard")
        // A file asked for while the user is busy is marked, and moves only when chosen.
        let busy = HelixWorkspace()
        busy.service = service
        let read = busy.open(HelixDocumentAddress(path: file.path))
        await read.settled()
        busy.open(HelixDocumentAddress(path: file.path, location: "line=9"), select: false)
        try require(read.reveal == nil && busy.fresh.contains(read.id), "moved under the reader")
        busy.select(read)
        try require(read.reveal?.at == "line=9" && !busy.fresh.contains(read.id), "the asked place was lost")
        // A half written comment stays with its tab.
        read.compose(HelixSelection(at: "line=1", text: "one", rect: .zero))
        read.draft?.text = "half"
        busy.select(nil)
        busy.select(read)
        read.compose(HelixSelection(at: "line=2", text: "two", rect: .zero))
        try require(read.draft?.text == "half" && read.draft?.selection.at == "line=2", "draft lost")
        busy.close(read, web: [])

        let failing = Service()
        failing.reply = { _, _ in throw Failure(errorDescription: "Unknown command") }
        let broken = HelixDocumentTab(path: file.path)
        broken.service = failing
        await broken.settled()
        try require(broken.load == .unreadable("Unknown command"), "unreadable")
        let paper = folder.appendingPathComponent("b.pdf")
        let local = HelixDocumentTab(path: paper.path)
        local.service = failing
        await local.settled()
        try require(local.load == .ready, "a PDF opens without the service")
        broken.stop()
        local.stop()
    }

    static func projectSearch(_ folder: URL) async throws {
        let project = folder.appendingPathComponent("Checkout")
        for file in ["Sources/Entry.swift", "Sources/Entity.swift", "Tests/EntryTests.swift", "Résumé.md",
                     ".git/index", "pkg/target/Entry.swift", "web/node_modules/package/index.js"] {
            let url = project.appendingPathComponent(file)
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try Data().write(to: url)
        }
        let index = try await HelixProjectFiles.read([project.path])
        let swift = try await index.matches("eSW")
        try require(swift.map(\.relative) == ["Sources/Entry.swift", "Sources/Entity.swift", "Tests/EntryTests.swift"],
                    "workspace search should use matching files in the checkout: \(swift)")
        let exact = try await index.matches("entry.swift")
        try require(exact.first?.relative == "Sources/Entry.swift", "exact filename should win")
        let accent = try await index.matches("RE\u{301}S")
        try require(accent.first?.name == "Résumé.md", "decomposed filename search")
        let modules = try await index.matches("index")
        try require(modules.isEmpty, "generated files appeared in search")

        let broker = HelixBrowserBroker(store: .nonPersistent(), script: nil)
        broker.showBrowser()
        let start = broker.current
        try require(start?.isStartPage == true && start?.resident == false, "empty tab created a web view")
        broker.useStartPage {}
        try require(broker.current === start, "cancelled a file picker and lost the blank tab")
        broker.useStartPage { broker.workspace.showChanges(AnyView(Text("Changes"))) }
        try require(broker.strip.count == 1 && broker.workspace.selected?.name == "Changes" && broker.tabs.isEmpty,
                    "Changes should replace the blank tab")
    }

    static func panel(_ folder: URL) async throws {
        let file = folder.appendingPathComponent("a.txt")
        let other = folder.appendingPathComponent("b.pdf")
        let broker = HelixBrowserBroker(store: .nonPersistent(), script: nil)
        broker.workspace.thread = { "t1" }
        let web = broker.add(nil, owner: nil)
        broker.openDocument(HelixDocumentAddress(path: file.path))
        let document = broker.workspace.selected!
        try require(broker.current === web && broker.strip == [web.id, document.id], "one strip")
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 560, height: 640), styleMask: [.titled],
                              backing: .buffered, defer: false)
        try require(!broker.hasBrowserFocus(in: window), "a document is not a web page")
        broker.select(web)
        try require(broker.workspace.selected == nil, "selecting a web tab brings it up")
        broker.workspace.select(document)
        let second = broker.add(nil, owner: "agent")
        try require(broker.workspace.selected === document && broker.current === web && broker.agentTab === second,
                    "an agent tab displaced the open document")
        broker.close(second)
        broker.select(web)

        func show(_ extra: [String: Any]) async -> [String: Any] {
            var request: [String: Any] = ["surface": "workspace", "action": "show", "thread": "t1"]
            request.merge(extra) { _, new in new }
            return await broker.execute(request)
        }
        broker.handoff()
        var reply = await show(["path": other.path, "at": "page=2"])
        try require(reply["ok"] as? Bool == true && reply["shown"] as? Bool == true
                    && broker.workspace.selected?.path == other.path && broker.isPresented, "show \(reply)")
        try require(broker.workspace.selected?.location == "page=2", "show location")
        broker.workspace.select(document)
        document.selection = HelixSelection(at: "line=1", text: "a", rect: .zero)
        reply = await show(["path": other.path])
        try require(reply["shown"] as? Bool == false && broker.workspace.selected === document
                    && broker.workspace.fresh.contains(reply["tab"] as! String), "selection keeps the view")
        document.selection = nil
        broker.workspace.touched = Date()
        reply = await show(["url": "http://127.0.0.1:9/page"])
        try require(reply["shown"] as? Bool == false && broker.workspace.selected === document, "reading keeps the view")
        broker.workspace.touched = nil
        reply = await show(["url": "helix-doc://" + other.path, "thread": "another"])
        try require(reply["shown"] as? Bool == false && broker.workspace.selected === document, "other chat")
        reply = await show(["url": "ftp://x/y"])
        try require(reply["ok"] as? Bool == false, "bad target")

        broker.close(document)
        try require(!broker.workspace.documents.contains { $0 === document }
                    && (broker.workspace.selected != nil || broker.current != nil), "close document")
        for tab in broker.tabs { broker.close(tab) }
        try require(broker.isPresented && broker.workspace.selected != nil && broker.tabs.isEmpty,
                    "documents keep the panel open")
        while let left = broker.workspace.documents.first { broker.close(left) }
        try require(!broker.isPresented && broker.strip.isEmpty, "last tab hides the panel")
    }

    static func media(_ folder: URL) throws {
        let media = folder.appendingPathComponent("media")
        try FileManager.default.createDirectory(at: media, withIntermediateDirectories: true)
        try Data("m".utf8).write(to: media.appendingPathComponent("image1.png"))
        try FileManager.default.createSymbolicLink(atPath: media.appendingPathComponent("out.png").path,
                                                   withDestinationPath: folder.appendingPathComponent("a.txt").path)
        let page = folder.appendingPathComponent("photo.png")
        func served(_ url: String) -> URL? {
            HelixMediaScheme.file(URL(string: url)!, viewer: media, media: media, image: page)
        }
        try require(served("helix-media://document/image1.png") != nil, "media")
        try require(served("helix-media://document/photo.png") == page, "image document")
        for url in ["helix-media://document/out.png", "helix-media://document/%2E%2E%2Fa.txt",
                    "helix-media://document/..%2Fa.txt", "helix-media://viewer/image1.png",
                    "helix-media://viewer/../a.js", "helix-media://elsewhere/image1.png"] {
            try require(served(url) == nil, "served " + url)
        }
    }

    // MARK: The real viewer page in WebKit

    static func host(_ view: some View, width: CGFloat = 560, height: CGFloat = 640) -> NSWindow {
        let window = NSWindow(contentRect: NSRect(x: -4000, y: -4000, width: width, height: height),
                              styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: view)
        window.orderBack(nil)
        return window
    }

    static func find<T: NSView>(_ type: T.Type, in view: NSView) -> T? {
        if let view = view as? T { return view }
        return view.subviews.lazy.compactMap { find(type, in: $0) }.first
    }

    @discardableResult
    static func run(_ web: WKWebView, _ source: String, line: Int = #line) async throws -> Any? {
        do {
            return try await web.callAsyncJavaScript(source, contentWorld: .page)
        } catch {
            let detail = (error as NSError).userInfo["WKJavaScriptExceptionMessage"] as? String
            throw Failure(errorDescription: "Line \(line): \(detail ?? error.localizedDescription)")
        }
    }

    fileprivate static func page(_ folder: URL, _ name: String, _ model: [String: Any], at: String = "") async throws
        -> (HelixDocumentTab, Service, NSWindow, WKWebView) {
        let file = folder.appendingPathComponent(name)
        try Data("x".utf8).write(to: file)
        let service = Service()
        var count = 1
        service.reply = { cmd, _ in
            if cmd == "document.edit" { count += 1 }
            return ["document": ["id": "d", "version": String(count), "editable": true], "model": model]
        }
        let workspace = HelixWorkspace()
        workspace.service = service
        let tab = workspace.open(HelixDocumentAddress(path: file.path, location: at))
        await tab.settled()
        // The fixtures below exercise the full CSV and text editors.
        if tab.dataStudio { await tab.showDataStudio(false) }
        let window = host(HelixDocumentView(tab: tab, workspace: workspace, openLink: { _ in }))
        try await wait("\(name): the viewer page did not load") { !tab.position.isEmpty }
        guard let web = find(WKWebView.self, in: window.contentView!) else { throw Failure(errorDescription: "No web view") }
        return (tab, service, window, web)
    }

    private static func htmlSourceLink(_ folder: URL) async throws {
        let file = folder.appendingPathComponent("linked-form.html")
        let html = "<main>\n<input id='draft'>\n</main>"
        try Data(html.utf8).write(to: file)
        let workspace = HelixWorkspace(), service = Service()
        service.reply = { _, _ in
            ["document": ["id": "d", "version": "1", "editable": true],
             "model": ["kind": "text", "language": "html", "html": true, "text": html]]
        }
        workspace.service = service
        let tab = workspace.open(HelixDocumentAddress(path: file.path))
        await tab.settled()
        let window = host(HelixDocumentView(tab: tab, workspace: workspace, openLink: { _ in }))
        defer { window.close(); tab.stop() }
        try await wait("HTML form") {
            guard let web = find(WKWebView.self, in: window.contentView!) else { return false }
            return (try? await run(web, "return !!document.getElementById('draft')")) as? Bool == true
        }
        guard let live = find(WKWebView.self, in: window.contentView!) else { throw Failure(errorDescription: "Missing form") }
        try await run(live, """
            const field = document.getElementById('draft')
            field.value = 'Keep this text'
            field.dispatchEvent(new Event('input', { bubbles: true }))
            """)
        try require(workspace.open(HelixDocumentAddress(path: file.path, location: "line=2")) === tab, "duplicate HTML tab")
        try await wait("HTML source") { tab.source && tab.canEditSource }
        try require(await !tab.park(while: { true }), "evicted unsaved form input behind the source")
        await tab.toggleHTMLSource()
        try await wait("the source link discarded the form") { find(WKWebView.self, in: window.contentView!) === live }
        try require(try await run(live, "return document.getElementById('draft').value") as? String == "Keep this text",
                    "the HTML input was lost")
    }

    static func viewer(_ folder: URL) async throws {
        try await htmlSourceLink(folder)
        try await outsideTheBody(folder)
        // Code: edit one line, select it, find, and keep the network closed.
        let code = (1...300).map { "let value\($0) = \($0) // line" }.joined(separator: "\n")
        var (tab, service, window, web) = try await page(folder, "a.swift", ["kind": "text", "language": "swift", "text": code])
        let typed = code.replacingOccurrences(of: "let value2 = 2 ", with: "let value2 = 22 ")
        service.reply = { cmd, _ in
            ["document": ["id": "d", "version": "2", "editable": true],
             "model": ["kind": "text", "language": "swift", "text": typed]]
        }
        try await run(web, """
            const field = window.field = document.querySelector('textarea');
            field.focus();
            field.value = field.value.replace('let value2 = 2 ', 'let value2 = 22 ');
            field.setSelectionRange(40, 40);
            field.dispatchEvent(new Event('input'));
            """)
        try await wait("an open editor was not reported") { tab.typing }
        try require(tab.keepsUndo(web) && !tab.keepsUndo(window), "⌘Z while typing")
        try await run(web, "workspace.commit()")
        try await wait("code edit") { !service.changes.isEmpty }
        try require(service.changes[0]["at"] as? String == "line=2"
                    && (service.changes[0]["text"] as? String)?.hasPrefix("let value2 = 22") == true,
                    "code change \(service.changes[0])")
        try await wait("reload after edit") { tab.version == "2" }
        try await Task.sleep(for: .milliseconds(300))
        try require(try await run(web, """
            return document.activeElement === field && field.selectionStart === 40
            """) as? Bool == true, "saving took the caret")
        // A change from elsewhere redraws the text and leaves the keyboard where it was.
        try require(try await run(web, """
            workspace.load({ ...V.model, text: V.model.text + '\\n// more' }, V.options);
            const next = document.querySelector('textarea');
            return next !== window.field && document.activeElement === next && next.selectionStart === 40
            """) as? Bool == true, "a redraw took the caret")
        try await run(web, """
            const field = document.querySelector('textarea');
            const start = field.value.indexOf('let value3');
            field.setSelectionRange(start, start + 10);
            document.dispatchEvent(new Event('selectionchange'));
            """)
        try await wait("code selection") { tab.selection?.at == "line=3" }
        try require((tab.selection?.rect.width ?? 0) > 10, "selection rect")
        // An offscreen window runs no smooth scrolling.
        try await run(web, "V.theme.reduceMotion = true")
        tab.find("value250", step: 1)
        try await wait("find") { tab.found == "1 of 1" }
        try require(try await run(web, "return CSS.highlights.size") as? Int ?? 0 >= 1, "highlight")
        try await wait("find scrolls") {
            (try? await run(web, "return document.getElementById('stage').scrollTop > 3000")) as? Bool == true
        }
        tab.go(to: "line=290-292", fromLink: true)
        try await wait("show") { (try? await run(web, "return document.getElementById('stage').scrollTop > 4600")) as? Bool == true }
        try require(try await run(web, """
            const rows = document.querySelectorAll('.code-sheet .row.here')
            return rows.length === 3 && rows[0] === V.view.row(290) && rows[2] === V.view.row(292) &&
                rows[0].querySelector('.k-keyword')?.textContent === 'let' &&
                rows[0].dataset.line === '290' && rows[2].dataset.line === '292' &&
                getComputedStyle(rows[0], '::before').content !== 'none' &&
                !workspace.show('line=9007199254740992')
            """) as? Bool == true, "source line numbers, highlighting or range")
        try require(tab.canEditSource, "source editor unavailable")
        (tab.viewer as? HelixPageViewer)?.focusSource()
        try await wait("Edit source did not focus the linked line") {
            (try? await run(web, """
                const field = V.view.field
                return document.activeElement === field && field.selectionStart === field.selectionEnd &&
                    field.selectionStart === field.value.indexOf('let value290')
                """)) as? Bool == true
        }
        let network = try await run(web, """
            return await new Promise(done => {
                const image = new Image();
                image.onload = () => done('leaked');
                image.onerror = () => done('blocked');
                image.src = 'https://example.com/favicon.ico';
            })
            """) as? String
        try require(network == "blocked", "the network was reachable")
        let fetched = try await run(web, "try { await fetch('https://example.com'); return 'leaked' } catch { return 'blocked' }") as? String
        try require(fetched == "blocked", "fetch was reachable")
        let ink = try await run(web, "return getComputedStyle(document.documentElement).getPropertyValue('--ink')") as? String
        try require(ink?.hasPrefix("rgba(") == true, "theme colors")
        // A background tab can receive a save and a theme switch in one update.
        // Keep its editor, apply the new theme and clear both faces on switching back.
        let increased = HelixViewerTheme.values(dark: true, contrast: true, reduceMotion: true, size: 14, style: .instrument)
        try require(increased["ink"] as? String == "rgba(255,255,255,1.000)", "viewer missed Increase Contrast")
        let ledger = HelixViewerTheme.values(dark: false, contrast: false, reduceMotion: true, size: 14, style: .ledger)
        let themed = try await web.callAsyncJavaScript("""
            const before = V.theme, field = document.querySelector('textarea');
            workspace.load(V.model, { ...V.options, theme: ledger, at: undefined });
            const font = node => getComputedStyle(node).fontFamily;
            const row = document.querySelector('.code-sheet .row');
            const sample = document.createElement('span');
            sample.style.color = ledger.muted;
            const ok = row && getComputedStyle(row, '::before').color === sample.style.color &&
                field === document.querySelector('textarea') &&
                font(document.body).includes('Iowan Old Style') && font(field).includes('PT Mono') &&
                font(field) === font(document.querySelector('.code-sheet')) &&
                ['well', 'frame', 'syntaxRemoved'].every(key => ledger[key] &&
                    document.documentElement.style.getPropertyValue('--' + key) === ledger[key]);
            workspace.theme(before);
            return ok && !font(field).includes('PT Mono') && !font(document.body).includes('Iowan Old Style');
            """, arguments: ["ledger": ledger], contentWorld: .page)
        try require(themed as? Bool == true, "theme fonts or code colors did not follow a switch")
        // One web view per tab: it survives its view, with the scroll in place.
        let held = web
        window.contentView = NSView()
        window.close()
        let workspace = HelixWorkspace()
        window = host(HelixDocumentView(tab: tab, workspace: workspace, openLink: { _ in }))
        try await wait("web view reuse") { find(WKWebView.self, in: window.contentView!) === held }
        try require(try await run(held, "return document.getElementById('stage').scrollTop > 4600") as? Bool == true, "kept scroll")
        try require(try await run(held, """
            const field = V.view.field, original = field.value
            const numbered = n => V.view.row(n).dataset.line === String(n) && V.view.row(n).textContent.includes('value290')
            field.value = original.replace('\\n', '\\n\\n')
            V.view.typed()
            const moved = numbered(291)
            field.value = original
            V.view.typed()
            return moved && numbered(290)
            """) as? Bool == true, "line numbers after insertion and removal")
        window.close()
        tab.stop()

        // Markdown renders, and a restored position does not switch it to source.
        (tab, service, window, web) = try await page(folder, "a.md",
            ["kind": "text", "markdown": true, "text": "# Title\n\nSome **bold** words.\n"])
        try require(try await run(web, "return document.querySelector('article.markdown h1')?.textContent") as? String == "Title", "markdown")
        try require(try await run(web, """
            workspace.comments([{ id: 'note', at: 'line=3', text: 'Comment' }]);
            workspace.changes([{ change: 'added', at: 'line=3' }]);
            const y = node => node.getBoundingClientRect().top;
            const block = V.view.locate(V.parse('line=3'))[0], previous = y(block);
            workspace.theme({ ...V.theme, size: 22 });
            return y(block) > previous &&
                ['.pin', '.change'].every(selector => Math.abs(y(document.querySelector(selector)) - y(block)) < 1);
            """) as? Bool == true, "the comment and change stayed behind when Markdown reflowed")
        tab.go(to: "line=2-3", fromLink: true)
        try await wait("a Markdown link did not switch the existing preview to the requested source lines") {
            (try? await run(web, "return V.view.source && document.querySelectorAll('.code-sheet .row.here').length === 2"))
                as? Bool == true
        }
        window.close()
        tab.stop()

        // HTML keeps its live preview by default. A line link opens the same
        // editor as other source files. Leaving it must first save any edits.
        (tab, service, window, web) = try await page(folder, "linked.html",
            ["kind": "text", "language": "html", "html": true, "text": "<main>\nHello\n</main>"], at: "line=2")
        try require(tab.source && tab.canEditSource, "HTML link opened the live page instead of the editor")
        try await run(web, """
            const field = V.view.field
            field.value = field.value.replace('Hello', 'Welcome')
            field.dispatchEvent(new Event('input'))
            """)
        await tab.toggleHTMLSource()
        try require(!tab.source && service.changes.first?["at"] as? String == "line=2" &&
                    service.changes.first?["text"] as? String == "Welcome", "switching to preview lost the HTML edit")
        window.close()
        tab.stop()

        // Word: double click a paragraph and rewrite it.
        (tab, service, window, web) = try await page(folder, "a.docx",
            ["kind": "docx", "page": [String: Any](), "blocks": [
                ["i": 1, "type": "h", "level": 1, "runs": [["t": "Heading"]]],
                ["i": 2, "type": "p", "runs": [["t": "First paragraph."]]],
                ["i": 3, "type": "p", "runs": [["t": "10\u{a0}km"]]]]])
        // Opening a paragraph and leaving it changes nothing, its fixed spaces included.
        try await run(web, """
            document.querySelector('[data-i="3"] .line').dispatchEvent(new MouseEvent('dblclick', {bubbles: true}));
            """)
        await tab.commit()
        try require(service.changes.isEmpty, "an untouched paragraph was rewritten \(service.changes)")
        try await run(web, """
            const line = document.querySelector('[data-i="2"] .line');
            line.dispatchEvent(new MouseEvent('dblclick', {bubbles: true}));
            line.textContent = 'Rewritten paragraph.';
            """)
        await tab.commit()
        try require(service.changes.first?["at"] as? String == "p=2"
                    && service.changes.first?["text"] as? String == "Rewritten paragraph.", "paragraph \(service.changes)")
        try await wait("reload") { tab.version == "2" }
        try await Task.sleep(for: .milliseconds(300))
        try require(try await run(web, """
            const line = document.querySelector('[data-i="2"] .line');
            line.focus();
            line.dispatchEvent(new KeyboardEvent('keydown', {key: 'Enter', bubbles: true}));
            const open = V.editor !== null && V.editor !== undefined && line.isContentEditable;
            line.dispatchEvent(new KeyboardEvent('keydown', {key: 'Escape', bubbles: true}));
            return open
            """) as? Bool == true, "Return did not open the paragraph")
        window.close()
        tab.stop()

        // Slides: the same from the keyboard.
        (tab, service, window, web) = try await page(folder, "a.pptx",
            ["kind": "pptx", "w": 960, "h": 540, "slides": [["n": 1, "shapes": [["id": "2", "type": "text", "x": 40, "y": 40,
                "w": 600, "h": 80, "paragraphs": [["runs": [["t": "Title"]]]]]]]]])
        try require(try await run(web, """
            const words = document.querySelector('.words');
            words.focus();
            words.dispatchEvent(new KeyboardEvent('keydown', {key: 'Enter', bubbles: true}));
            return !!V.editor && words.isContentEditable
            """) as? Bool == true, "Return did not open the shape")
        window.close()
        tab.stop()

        // Markdown that once took minutes, and a page that never answers.
        (tab, service, window, web) = try await page(folder, "b.md", ["kind": "text", "markdown": true, "text": "x"])
        let spent = try await run(web, """
            const start = performance.now();
            V.markdown('**a '.repeat(40000));
            V.markdown('[a '.repeat(40000));
            V.markdown('# ' + ' '.repeat(100000) + 'x');
            V.markdown('- x\\n' + '\\n'.repeat(60000) + '  y');
            return performance.now() - start
            """) as? Double ?? .infinity
        try require(spent < 8000, "Markdown took \(spent) ms")
        try await run(web, "workspace.commit = () => new Promise(() => {})")
        let asked = Date()
        await tab.commit()
        try require(Date().timeIntervalSince(asked) < 4, "a stuck page held up saving")
        window.close()
        tab.stop()

        // A sheet longer than its first rows: copying, asking and clearing take all of the selection.
        let first: [String: Any] = ["A1": ["v": "row 1", "t": "s", "text": "row 1"]]
        (tab, service, window, web) = try await page(folder, "b.xlsx",
            ["kind": "xlsx", "styles": [[String: Any]](), "sheets": [["name": "Data", "rows": 900, "cols": 1,
                "window": [1, 400], "cells": first]]])
        let previousReply = service.reply
        service.reply = { cmd, args in
            guard cmd == "document.cells", let from = args["from"] as? Int, let to = args["to"] as? Int else {
                return try previousReply(cmd, args)
            }
            return ["window": [from, to], "cells": ["A\(to)": ["v": "row \(to)", "t": "s", "text": "row \(to)"]]]
        }
        try await run(web, """
            const grid = document.querySelector('.grid');
            grid.focus();
            grid.dispatchEvent(new KeyboardEvent('keydown', {key: 'a', metaKey: true, bubbles: true}));
            """)
        try await wait("the whole selection was not read for Astra") { tab.selection?.text.contains("row 900") == true }
        try require(try await run(web, """
            V.view.paint();
            const cell = document.querySelector('[role=grid] [role=row] [role=gridcell]');
            return !!cell && document.querySelector('.sr').textContent === 'A1:A900'
            """) as? Bool == true, "grid roles")
        try require(try await run(web, """
            const grid = document.querySelector('.grid');
            const key = name => grid.dispatchEvent(new KeyboardEvent('keydown', {key: name, bubbles: true, cancelable: true}));
            V.view.move(1, 1);
            const said = document.querySelector('.sr').textContent;
            const held = !key('Tab');
            key('Escape');
            return said === 'A1, row 1' && held && key('Tab')
            """) as? Bool == true, "Tab after Escape, and the spoken value")
        // Rows that were never read: cleared with the rest, even when only one is known.
        try await run(web, """
            V.view.sheet.loaded = [[1, 400]];
            V.view.sheet.cells = { A1: V.view.sheet.cells.A1 };
            V.view.clear({ r1: 1, c1: 1, r2: 900, c2: 1 });
            """)
        try await wait("clear") { !service.changes.isEmpty }
        try require(service.changes[0]["at"] as? String == "cells=Data!A1%3AA900" || service.changes[0]["at"] as? String == "cells=Data!A1:A900",
                    "cleared \(service.changes[0]["at"] ?? "")")
        try require((service.changes[0]["values"] as? [[Any]])?.count == 900, "cleared rows")
        window.close()
        tab.stop()

        // Sheet: type in a cell, then copy and paste through the responder chain.
        let cells = ["A1": ["v": 10, "t": "n", "text": "10"], "B1": ["v": "north", "t": "s", "text": "north"],
                     "A2": ["v": 20, "t": "n", "text": "20"]]
        (tab, service, window, web) = try await page(folder, "a.xlsx",
            ["kind": "xlsx", "styles": [[String: Any]](), "sheets": [["name": "Data", "rows": 2, "cols": 2, "cells": cells]]])
        try await run(web, """
            const grid = document.querySelector('.grid');
            grid.focus();
            grid.dispatchEvent(new KeyboardEvent('keydown', {key: 'Enter', bubbles: true}));
            document.querySelector('.cell-editor').value = '15';
            """)
        await tab.commit()
        try require(service.changes.first?["at"] as? String == "cells=Data!A1"
                    && service.changes.first?["value"] as? Int == 15, "cell \(service.changes)")
        try await wait("reload") { tab.version == "2" }
        try await Task.sleep(for: .milliseconds(300))
        window.makeFirstResponder(web)
        try require(try await run(web, "return document.activeElement.className") as? String == "grid", "saving took the grid's focus")
        // A newer load waits while a cell is being typed.
        try require(try await run(web, """
            const grid = document.querySelector('.grid');
            grid.dispatchEvent(new KeyboardEvent('keydown', {key: '7', bubbles: true}));
            const sheets = [{ ...V.model.sheets[0], cells: { ...V.model.sheets[0].cells, B2: { v: 'later', t: 's', text: 'later' } } }];
            workspace.load({ ...V.model, sheets }, V.options);
            const open = document.activeElement.className === 'cell-editor' && document.activeElement.value === '7';
            document.activeElement.dispatchEvent(new KeyboardEvent('keydown', {key: 'Escape', bubbles: true}));
            await null;
            V.view.paint();
            return open && [...document.querySelectorAll('.cell')].some(n => n.textContent === 'later')
                && document.activeElement.className === 'grid'
            """) as? Bool == true, "a load interrupted an open cell")
        let board = NSPasteboard.general
        let expected = try await run(web, "return V.view.table(V.view.sheet.state.area, 20000)") as? String
        guard let expected, !expected.isEmpty else { throw Failure(errorDescription: "Missing test cell.") }
        let saved = try SavedClipboard(board)
        // A failed Copy must not pass just because the clipboard already holds the same text.
        var version = board.clearContents()
        var temporary: String?
        do {
            NSApp.sendAction(#selector(NSText.copy(_:)), to: web, from: nil)
            try await wait("copy") { board.string(forType: .string) == expected }
            // Only replace the fixture's copy.
            try require(board.string(forType: .string) == expected, "clipboard changed before paste")
            version = board.clearContents()
            let paste = "1\t2\n3\t4"
            try require(board.setString(paste, forType: .string), "prepare the test paste")
            temporary = paste
            version = board.changeCount
            let before = service.changes.count
            NSApp.sendAction(#selector(NSText.paste(_:)), to: web, from: nil)
            try await wait("paste") { service.changes.count > before }
            try require((service.changes.last?["values"] as? [[Any]])?.count == 2, "expected two pasted rows")
        } catch {
            try saved.restore(after: version, matching: temporary)
            throw error
        }
        try saved.restore(after: version, matching: temporary)
        window.close()
        tab.stop()

        // An image is served from its own file.
        let picture = folder.appendingPathComponent("photo.png")
        let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 40, pixelsHigh: 30, bitsPerSample: 8,
            samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
        try bitmap.representation(using: .png, properties: [:])!.write(to: picture)
        let photo = HelixWorkspace().open(HelixDocumentAddress(path: picture.path))
        await photo.settled()
        window = host(HelixDocumentView(tab: photo, workspace: HelixWorkspace(), openLink: { _ in }))
        try await wait("image") {
            guard let view = find(WKWebView.self, in: window.contentView!) else { return false }
            return (try? await run(view, "return document.querySelector('.picture img')?.naturalWidth")) as? Int == 40
        }
        window.close()
        photo.stop()
    }

    /// Address bar entries, sent attachments and the picture of an image area.
    /// Places in a header and a note are found and selected under their own names.
    private static func outsideTheBody(_ folder: URL) async throws {
        func words(_ i: Int, _ text: String) -> [String: Any] { ["i": i, "type": "p", "runs": [["t": text]]] }
        let (tab, _, window, web) = try await page(folder, "parts.docx", [
            // The heading names the position, which tells that the page has loaded.
            "kind": "docx", "blocks": [["i": 1, "type": "h", "level": 1, "runs": [["t": "Body one"]]], words(2, "Body two")],
            "header": [words(1, "Head one"), words(2, "Head two")], "headerPart": 1,
            "notes": [["n": 3, "runs": [["t": "A source"]]]]])
        defer { window.close() }
        for (at, text) in [("header=1&p=2", "Head two"), ("note=3", "3 A source"), ("header=2&p=1", ""), ("p=2", "Body two")] {
            let found = try await run(web, "return V.view.locate(V.parse('\(at)')).map(node => node.textContent).join()") as? String
            try require(found == text, "\(at) found \(found ?? "nothing")")
        }
        for (selector, at) in [("header > [data-b='2'] .line", "header=1&p=2"), (".notes [data-note='3']", "note=3")] {
            try await run(web, """
                const range = document.createRange();
                range.selectNodeContents(document.querySelector("\(selector)"));
                getSelection().removeAllRanges();
                getSelection().addRange(range);
                document.dispatchEvent(new Event('selectionchange'));
                """)
            try await wait("selection at \(at), not \(tab.selection?.at ?? "none")") { tab.selection?.at == at }
        }
    }

    static func entries(_ folder: URL) throws {
        let named = folder.appendingPathComponent("My report #2.pdf")
        try Data("x".utf8).write(to: named)
        func typed(_ text: String, _ path: String, _ place: String = "", line: Int = #line) throws {
            let found = HelixDocumentAddress(typed: text)
            try require(found == HelixDocumentAddress(path: path, location: place), "\(text): \(String(describing: found))", line: line)
            try require(HelixBrowserSafety.destination(for: text) == nil, "\(text) left the Mac", line: line)
        }
        try typed("/tmp/a b/c.pdf#page=3", "/tmp/a b/c.pdf", "page=3")
        try typed("  '/tmp/a b/c.txt' ", "/tmp/a b/c.txt")
        try typed("\"/tmp/missing file\"", "/tmp/missing file")
        try typed("~/notes.md", NSHomeDirectory() + "/notes.md")
        try typed("file:///tmp/a%20b.txt", "/tmp/a b.txt")
        try typed("file:///tmp/a%23b.swift:7-8", "/tmp/a#b.swift", "line=7-8")
        try typed("file:///tmp/a b.pdf#page=2", "/tmp/a b.pdf", "page=2")
        try typed("file://localhost/tmp/a", "/tmp/a")
        try typed(named.path, named.path)
        let code = HelixDocumentAddress.reference(named.path + ":3", code: true)
        try require(code.flatMap { HelixDocumentAddress(url: $0) } == HelixDocumentAddress(path: named.path, location: "line=3"),
                    "an inline path treated a literal number sign as a fragment")
        try typed(named.path + "#page=3", named.path, "page=3")
        try typed(named.path.replacingOccurrences(of: " ", with: "\\ "), named.path)
        for other in ["example.com/a", "what is /etc", "//host/x", "file://server/share", "/", "C++"] {
            try require(HelixDocumentAddress(typed: other) == nil, "\(other) read as a file")
        }
        try require(HelixBrowserSafety.destination(for: "C++")?.host == "www.google.com"
                    && HelixBrowserSafety.webURL("file:///etc/hosts") == nil, "search and page rules")

        let sent = HelixSentFile.list(["a.docx", "b.pdf", "/old/queued.txt"], paths: ["/x/a.docx"])
        try require(sent == [HelixSentFile(name: "a.docx", path: "/x/a.docx"), HelixSentFile(name: "b.pdf", path: nil),
                             HelixSentFile(name: "queued.txt", path: "/old/queued.txt")], "sent files \(sent)")

        let picture = folder.appendingPathComponent("wide.png")
        let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 40, pixelsHigh: 30, bitsPerSample: 8,
            samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
        try bitmap.representation(using: .png, properties: [:])!.write(to: picture)
        let part = HelixPageViewer.crop(picture, to: CGRect(x: 0.25, y: 0.5, width: 0.5, height: 0.5))
            .flatMap { NSBitmapImageRep(data: $0) }
        try require(part?.pixelsWide == 20 && part?.pixelsHigh == 15, "crop \(String(describing: part))")
    }

    static func interface(_ folder: URL) async throws {
        let broken = folder.appendingPathComponent("broken.pdf")
        try Data("%PDF-1.7 cut off".utf8).write(to: broken)
        var workspace = HelixWorkspace()
        var tab = workspace.open(HelixDocumentAddress(path: broken.path))
        var window = host(HelixDocumentView(tab: tab, workspace: workspace, openLink: { _ in }))
        try await wait("a corrupt PDF left an empty pane") {
            if case .unreadable(let reason) = tab.load { return reason.contains("damaged") }
            return false
        }
        window.close()
        tab.stop()

        // Live HTML counts what is visible.
        let live = folder.appendingPathComponent("live.html")
        try Data("""
            <p>Apple and apple.</p><p hidden>apple</p><ul><li>APPLE</li><li>app<b>le</b></li></ul>
            <script>const apple = 1</script><!-- 🌙 今日 今日 -->
            """.utf8).write(to: live)
        tab = workspace.open(HelixDocumentAddress(path: live.path))
        await tab.settled()
        window = host(HelixDocumentView(tab: tab, workspace: workspace, openLink: { _ in }))
        try await wait("live page") {
            guard let web = find(WKWebView.self, in: window.contentView!) else { return false }
            return (try? await run(web, "return document.readyState + document.querySelectorAll('li').length")) as? String == "complete2"
        }
        tab.find("apple", step: 1)
        try await wait("live find \(tab.found)") { tab.found == "1 of 4" }
        tab.find("apple", step: 1)
        try await wait("live find next \(tab.found)") { tab.found == "2 of 4" }

        // Source owns the same toolbar. A match in a comment is absent from the rendered page.
        tab.query = "今日"
        tab.openFind(in: window)
        tab.find(tab.query, step: 1)
        try await wait("page matched a hidden comment") { tab.found == "No matches" }
        await tab.toggleHTMLSource()
        try await wait("source did not take over the toolbar") { tab.viewer is HelixSourceView.Viewer }
        try await wait("source did not refresh search results") { tab.found == "1 of 2" }
        tab.find("今日", step: -1)
        try await wait("source find wraps backwards") { tab.found == "2 of 2" }
        guard let viewer = tab.viewer as? HelixSourceView.Viewer,
              let source = find(NSTextView.self, in: viewer.content), let size = source.font?.pointSize else {
            throw Failure(errorDescription: "No source text.")
        }
        tab.viewer?.zoom(1)
        try require((source.font?.pointSize ?? 0) > size, "source zoom")
        tab.viewer?.zoom(0)
        try require(source.font?.pointSize == size, "source zoom reset")
        await tab.toggleHTMLSource()
        try await wait("page kept source search results") { tab.found == "No matches" }
        window.close()
        tab.stop()

        // A cut off file says so at both ends, and find speaks only for what is shown.
        var (text, _, shown, web) = try await page(folder, "big.log",
            ["kind": "text", "language": "plaintext", "text": "one\ntwo", "truncated": true])
        try require(try await run(web, """
            return document.querySelector('.text-body').firstChild.textContent.startsWith('Only the beginning')
                && document.querySelectorAll('.text-body .empty').length === 2
            """) as? Bool == true, "truncation notice")
        text.find("three", step: 1)
        try await wait("partial find \(text.found)") { text.found == "No matches in the shown part" }
        shown.close()
        text.stop()

        // A far jump fills the formula bar even while it has the keyboard; a chart and a picture can be picked.
        let cells = ["A1": ["v": "first", "t": "s", "text": "first"], "A300": ["v": "far", "t": "s", "text": "far"]]
        (tab, _, window, web) = try await page(folder, "c.xlsx",
            ["kind": "xlsx", "styles": [[String: Any]](), "sheets": [["name": "Data", "rows": 300, "cols": 4, "cells": cells,
                "charts": [["type": "column", "title": "Sales", "at": "B2:D9", "x": 60, "y": 20, "w": 200, "h": 120,
                            "labels": ["North"], "series": [["name": "Units", "values": [7]]]]]]]])
        try await run(web, """
            V.view.paint();
            const chart = document.querySelector('.float');
            chart.dispatchEvent(new PointerEvent('pointerdown', {bubbles: true, button: 0}));
            """)
        try await wait("chart selection \(String(describing: tab.selection))") {
            tab.selection?.at == "cells=Data!B2:D9" && tab.selection?.text.contains("North\t7") == true
        }
        try await run(web, "document.querySelector('.formula input').focus()")
        tab.go(to: "cells=Data!A300")
        try await wait("formula bar after a jump") {
            (try? await run(web, "return document.querySelector('.formula input').value")) as? String == "far"
        }
        window.close()
        tab.stop()

        (tab, _, window, web) = try await page(folder, "c.docx",
            ["kind": "docx", "page": [String: Any](), "blocks": [
                ["i": 1, "type": "h", "level": 1, "runs": [["t": "See "], ["img": ["src": "x.png", "alt": "Logo", "w": 40, "h": 40]]]]]])
        try await run(web, "document.querySelector('.paper img').dispatchEvent(new MouseEvent('click', {bubbles: true}))")
        try await wait("picture selection") { tab.selection?.at == "p=1" && tab.selection?.text == "Picture: Logo" }
        window.close()
        tab.stop()

        // An artifact tab is reused, never written down, and needs no file.
        let store = folder.appendingPathComponent("artifacts")
        try FileManager.default.createDirectory(at: store, withIntermediateDirectories: true)
        workspace = HelixWorkspace()
        workspace.restore(from: store)
        var built = 0
        for _ in 0..<2 {
            workspace.show(artifact: "a-1", title: "Plan") {
                built += 1
                return ({ AnyView(EmptyView()) }, { true }, {}, { false })
            }
        }
        workspace.flush()
        let again = HelixWorkspace()
        again.restore(from: store)
        try require(built == 1 && workspace.documents.count == 1 && workspace.selected?.name == "Plan"
                    && again.documents.isEmpty && workspace.recents.isEmpty, "artifact tab")

        workspace.showChanges(AnyView(Text("First turn")))
        let changes = workspace.selected
        workspace.select(workspace.documents[0])
        workspace.showChanges(AnyView(Text("Second turn")))
        try require(workspace.selected === changes && changes?.name == "Changes" && workspace.documents.count == 2,
                    "opening another turn should reuse the Changes tab")
        workspace.flush()
        let restored = HelixWorkspace()
        restored.restore(from: store)
        try require(restored.documents.isEmpty && restored.recents.isEmpty, "Changes was saved as a file")
        if let changes { workspace.close(changes, web: []) }

        // Under pressure the oldest page with unsaved edits refuses eviction.
        // The next oldest is released and can be recreated when selected.
        var resident = Set<Int>()
        for index in 0..<HelixWorkspace.shortLimit {
            workspace.show(artifact: "preview-\(index)", title: "Preview") {
                ({ AnyView(EmptyView()) }, { resident.contains(index) }, { _ = resident.insert(index) },
                 { resident.remove(index) != nil })
            }
        }
        workspace.short(true)
        try await wait("oldest discardable artifact") { resident == Set(1..<HelixWorkspace.shortLimit) }
        workspace.select(workspace.documents[1])
        try require(resident.contains(0), "missing artifact after switching back")
    }

    /// A service that saves slowly, can fail once, and refuses an outdated base as the real one does.
    final class Slow: HelixDocumentService {
        var cells: [String: Any] = [:]
        var text: String?
        var version = 1, edit = 300, open = 300, saves = 0
        /// Which save fails, counted from one.
        var failing = 0
        var written: [String] = []

        func send(_ cmd: String, _ args: [String: Any]) async throws -> Any {
            if cmd == "document.edit" {
                try await Task.sleep(for: .milliseconds(edit))
                saves += 1
                if saves == failing { throw Failure(errorDescription: "The service is restarting.") }
                guard args["base"] as? String == String(version) else { throw Failure(errorDescription: "document changed since it was opened.") }
                for change in args["changes"] as? [[String: Any]] ?? [] { apply(change) }
                version += 1
                if let text { written.append(text) }
                return ["document": ["id": "d", "version": String(version), "editable": true]]
            }
            var reply: [String: Any] = ["document": ["id": "d", "version": String(version), "editable": true]]
            if cmd == "document.open" {
                // The file is read at once; only the answer is slow.
                reply["model"] = text.map { ["kind": "text", "language": "plaintext", "text": $0] as [String: Any] }
                    ?? ["kind": "xlsx", "styles": [[String: Any]](), "sheets": [["name": "Data", "rows": 30, "cols": 2, "cells": cells]]]
                try await Task.sleep(for: .milliseconds(open))
            }
            return reply
        }

        private func apply(_ change: [String: Any]) {
            let at = change["at"] as? String ?? ""
            guard var whole = text else {
                let name = at.components(separatedBy: "!").last ?? ""
                if let value = change["value"] { cells[name] = ["v": value, "t": "n", "text": "\(value)"] }
                return
            }
            if let find = change["find"] as? String {
                if let range = whole.range(of: find) { whole.replaceSubrange(range, with: change["replace"] as? String ?? "") }
            } else {
                var lines = whole.components(separatedBy: "\n")
                let ends = at.dropFirst(5).split(separator: "-").compactMap { Int($0) }
                let first = min(ends.first ?? 1, lines.count) - 1, last = min(ends.last ?? 1, lines.count) - 1
                var block = change["text"] as? String ?? ""
                if block.hasSuffix("\n") { block.removeLast() }
                let new = block.components(separatedBy: "\n")
                if change["delete"] != nil { lines.removeSubrange(first...last) }
                else if change["insert"] as? String == "after" { lines.insert(contentsOf: new, at: last + 1) }
                else if change["insert"] as? String == "before" { lines.insert(contentsOf: new, at: first) }
                else { lines.replaceSubrange(first...last, with: new) }
                whole = lines.joined(separator: "\n")
            }
            text = whole
        }
    }

    private static func slow(_ folder: URL, _ name: String, _ service: Slow) async throws
        -> (HelixDocumentTab, NSWindow, WKWebView) {
        let file = folder.appendingPathComponent(name)
        try Data("x".utf8).write(to: file)
        let workspace = HelixWorkspace()
        workspace.service = service
        let tab = workspace.open(HelixDocumentAddress(path: file.path))
        await tab.settled()
        let window = host(HelixDocumentView(tab: tab, workspace: workspace, openLink: { _ in }))
        try await wait("\(name) did not load") { !tab.position.isEmpty }
        return (tab, window, find(WKWebView.self, in: window.contentView!)!)
    }

    private static func quiet(_ service: Slow, _ tab: HelixDocumentTab) async throws {
        var saves = -1
        while saves != service.saves || tab.unsaved != nil && tab.held == nil {
            saves = service.saves
            try await Task.sleep(for: .milliseconds(service.edit + service.open + 1500))
            await tab.settled()
        }
    }

    /// Cells typed one after another. Each is in the file or among the held words.
    private static func typeCells(_ folder: URL, _ name: String, _ service: Slow, gaps: [Int]) async throws -> HelixDocumentTab {
        let (tab, window, web) = try await slow(folder, name, service)
        try await run(web, "document.querySelector('.grid').focus()")
        let count = gaps.count / 2
        for index in 0..<count {
            for (half, key) in ["\(index + 1)", "Enter"].enumerated() {
                // A made up key event types nothing, so longer numbers are put in the editor.
                try await run(web, """
                    const key = '\(key)';
                    document.activeElement.dispatchEvent(new KeyboardEvent('keydown',
                        {key: key === 'Enter' ? key : key[0], bubbles: true, cancelable: true}))
                    if (key !== 'Enter') {
                        const field = document.querySelector('.cell-editor')
                        field.value = key; field.dispatchEvent(new Event('input'))
                    }
                    """)
                try await Task.sleep(for: .milliseconds(gaps[index * 2 + half]))
            }
        }
        try await quiet(service, tab)
        window.close()
        tab.stop()
        let held = Set((tab.held ?? []).map { "\($0["at"] ?? "") \($0["value"] ?? "")" })
        let lost = (1...count).filter { row in
            ((service.cells["A\(row)"] as? [String: Any])?["v"] as? NSNumber)?.intValue != row
                && !held.contains("cells=Data!A\(row) \(row)")
        }
        try require(lost.isEmpty, "\(name): rows \(lost) are neither saved nor held; \(tab.notice ?? "")")
        return tab
    }

    static func saving(_ folder: URL) async throws {
        // Fast entry is all saved.
        var service = Slow()
        let tab = try await typeCells(folder, "fast.xlsx", service, gaps: Array(repeating: 300, count: 24))
        try require(tab.held == nil && service.cells.count == 12, "fast entry: \(service.cells.count) of 12, \(tab.held?.count ?? 0) held")

        // Words typed while a save that fails is on its way are held, not saved to the wrong lines.
        service = Slow()
        service.text = "l1\nl2\nl3\nl4\nl5\nl6"
        service.failing = 1
        var (text, window, web) = try await slow(folder, "lines.txt", service)
        func type(_ script: String) async throws {
            try await run(web, "const field = document.querySelector('textarea'); field.focus(); " + script
                          + "; field.dispatchEvent(new Event('input')); workspace.commit()")
        }
        try await type("field.value = 'l1\\nnew\\nnew2\\nl2\\nl3\\nl4\\nl5\\nl6'")
        try await Task.sleep(for: .milliseconds(100))
        try await run(web, """
            const field = document.querySelector('textarea');
            field.value = field.value.replace('l3', 'l3 typed'); field.dispatchEvent(new Event('input'))
            """)
        try await quiet(service, text)
        try require(service.text == "l1\nl2\nl3\nl4\nl5\nl6" && text.heldText.contains("new2") && text.heldText.contains("l3 typed"),
                    "after a failed save: \(service.text!.debugDescription), held \(text.heldText.debugDescription)")
        // The page shows the file again, and saving goes on.
        try await type("field.value = field.value.replace('l5', 'l5 later')")
        try await quiet(service, text)
        try require(service.text == "l1\nl2\nl3\nl4\nl5 later\nl6", "saving after a failure: \(service.text!.debugDescription)")

        // A refused paste or clear can still be read back.
        text.discardHeld()
        service.version += 1
        text.edit([["at": "cells=Data!A1:B2", "values": [["a", NSNull()], [2, "d"]]],
                   ["at": "cells=Data!C1:C2", "values": [[NSNull()], [NSNull()]]],
                   ["at": "line=3", "delete": true]], from: "1")
        await text.settled()
        try require(text.heldText == "a\t\n2\td\nCleared Data · C1:C2\nDeleted Line 3", "held words \(text.heldText.debugDescription)")
        window.close()
        text.stop()

        // Other timings, with one save failing somewhere.
        var seed: UInt64 = 20261224
        func random(_ range: ClosedRange<Int>) -> Int {
            seed = seed &* 6364136223846793005 &+ 1442695040888963407
            return range.lowerBound + Int((seed >> 33) % UInt64(range.count))
        }
        for trial in 0..<(Int(ProcessInfo.processInfo.environment["HELIX_SAVE_TRIALS"] ?? "") ?? 2) {
            service = Slow()
            service.edit = random(50...600)
            service.open = random(50...600)
            service.failing = random(1...6)
            _ = try await typeCells(folder, "cells\(trial).xlsx", service, gaps: (0..<14).map { _ in random(50...400) })

            service = Slow()
            service.edit = random(50...600)
            service.open = random(50...600)
            service.failing = random(1...6)
            service.text = "a\nb\nc\nd\ne"
            (text, window, web) = try await slow(folder, "lines\(trial).txt", service)
            var shown: Set<String> = [service.text!], typed: [String] = [], replaced: Set<String> = []
            for step in 0..<7 {
                let word = "word\(step)."
                let result = try await run(web, """
                    const field = document.querySelector('textarea'), lines = field.value.split('\\n')
                    const at = \(random(0...50)) % lines.length, over = \(random(0...1))
                    const gone = over ? lines[at] : ''
                    lines.splice(at, over, '\(word)')
                    field.focus(); field.value = lines.join('\\n'); field.dispatchEvent(new Event('input'))
                    if (\(random(0...2))) workspace.commit()
                    return [field.value, gone]
                    """) as? [String] ?? []
                try require(result.count == 2, "typing failed")
                shown.insert(result[0])
                replaced.insert(result[1])
                typed.append(word)
                try await Task.sleep(for: .milliseconds(random(50...400)))
            }
            try await run(web, "workspace.commit()")
            try await quiet(service, text)
            let note = "trial \(trial) edit \(service.edit) open \(service.open) failing \(service.failing)"
            // Every write produces something the page showed.
            let wrong = service.written.filter { !shown.contains($0) }
            try require(wrong.isEmpty, "\(note): wrote \(wrong)")
            let lost = typed.filter { !service.text!.contains($0) && !text.heldText.contains($0) && !replaced.contains($0) }
            try require(lost.isEmpty, "\(note): lost \(lost), file \(service.text!.debugDescription), held \(text.heldText.debugDescription)")
            window.close()
            text.stop()
        }
    }

    // MARK: Places, races and values that once went wrong

    /// Collects every failure, so one run shows them all.
    fileprivate static func reliability(_ folder: URL) async throws {
        var failures: [String] = []
        let cases: [(String, () async throws -> Void)] = [
            ("tables", { try await tables(folder) }), ("untouched", { try await untouched(folder) }),
            ("objects", { try await objects(folder) }),
            ("comparing", { try await comparing(folder) }), ("keeping", { try await keeping(folder) }),
            ("late reading", { try await lateReading(folder) }), ("watching", { try await watching(folder) }),
            ("places", { try await places(folder) }), ("rows", { try await lateRows(folder) }),
            ("cells", { try await cellValues(folder) }), ("blocks", { try await copiedCells(folder) }),
            ("pdf", { try await changedPDF(folder) }), ("image", { try await changedImage(folder) }),
            ("comments", { try await refusedComment(folder) }), ("closing", { try await closing(folder) }),
            ("released", { try await released(folder) }), ("switching", { try await switching(folder) }),
            ("eviction", { try await eviction(folder) }), ("recycled", { try await recycledPictures(folder) }),
            ("visited", { try await visitedWhileDropping(folder) }), ("unprepared", { try await unprepared(folder) }),
            ("media", { try await hiddenMedia(folder) })
        ]
        for (name, check) in cases {
            do { try await check() } catch { failures.append(name + ": " + error.localizedDescription) }
        }
        if !failures.isEmpty { throw Failure(errorDescription: failures.joined(separator: "\n")) }
    }

    /// Quitting right after closing a tab waits for its last edit, and keeps it if the service never answers.
    fileprivate static func closing(_ folder: URL) async throws {
        let file = folder.appendingPathComponent("closing.txt"), state = folder.appendingPathComponent("closing")
        try FileManager.default.createDirectory(at: state, withIntermediateDirectories: true)
        try Data("one".utf8).write(to: file)
        // A file of the same name elsewhere is another document.
        let twin = state.appendingPathComponent("closing.txt")
        try Data("other".utf8).write(to: twin)
        let service = Gated()
        service.reply = { cmd, _ in
            ["document": ["id": "d", "version": cmd == "document.edit" ? "2" : "1", "editable": true],
             "model": ["kind": "text", "text": "one"]]
        }
        let workspace = HelixWorkspace()
        workspace.service = service
        workspace.restore(from: state)
        let other = workspace.open(HelixDocumentAddress(path: twin.path))
        let tab = workspace.open(HelixDocumentAddress(path: file.path))
        try require(other !== tab && workspace.documents.count == 2, "same names share a tab")
        await other.settled()
        await tab.settled()
        service.holding = ["document.edit"]
        tab.edit([["at": "line=1", "text": "last words"]])
        workspace.close(tab, web: [])
        try await wait("the edit was not sent") { service.waiting.count == 1 }
        try require(workspace.hasPages, "quitting would not wait for the closed tab")
        workspace.flush()
        let relaunched = HelixWorkspace()
        relaunched.restore(from: state)
        try require(relaunched.documents.first { $0.path == file.path }?.heldText == "last words", "the last edit is lost")
        service.letGo()
        await workspace.commit()
        try await wait("still waiting for the closed tab") { !workspace.hasPages }
        workspace.flush()
        let clean = HelixWorkspace()
        clean.restore(from: state)
        try require(clean.documents.map(\.path) == [twin.path], "a saved tab came back \(clean.documents.map(\.path))")
        other.stop()
    }

    /// A closed tab leaves no document, web page or subscription behind.
    fileprivate static func released(_ folder: URL) async throws {
        final class Held { weak var value: AnyObject?; init(_ value: AnyObject) { self.value = value } }
        let workspace = HelixWorkspace(), service = Service()
        service.reply = { _, _ in
            ["document": ["id": "d", "version": "1", "editable": true], "model": ["kind": "text", "text": "x"]]
        }
        workspace.service = service
        let window = host(EmptyView())
        defer { window.close() }
        var tabs: [Held] = [], pages: [Held] = [], subscriptions: [Held] = []
        let count = Int(ProcessInfo.processInfo.environment["HELIX_TABS"] ?? "") ?? 6
        for index in 0..<count {
            let file = folder.appendingPathComponent("closed\(index)." + ["txt", "pdf", "html"][index % 3])
            if index % 3 == 1 { pdf(file) } else { try Data("<p>x</p>".utf8).write(to: file) }
            let tab = workspace.open(HelixDocumentAddress(path: file.path))
            await tab.settled()
            window.contentView = NSHostingView(rootView: HelixDocumentView(tab: tab, workspace: workspace, openLink: { _ in }))
            if index % 3 != 1 {
                try await wait("no page for \(file.lastPathComponent)") { find(WKWebView.self, in: window.contentView!) != nil }
                pages.append(Held(find(WKWebView.self, in: window.contentView!)!))
            }
            try await Task.sleep(for: .milliseconds(40))
            tabs.append(Held(tab))
            subscriptions += tab.watching.map(Held.init)
            window.contentView = NSView()
            workspace.close(tab, web: [])
        }
        func left() -> (tabs: Int, pages: Int, subscriptions: Int) {
            func alive(_ list: [Held]) -> Int { list.filter { $0.value != nil }.count }
            return (alive(tabs), alive(pages), alive(subscriptions))
        }
        for _ in 0..<80 where left().tabs + left().pages > 0 { try await Task.sleep(for: .milliseconds(50)) }
        if count > 6 { print("after \(count) closed tabs:", left()) }
        try require(subscriptions.count == 2 * count && left() == (0, 0, 0), "after \(count) closed tabs \(left())")
    }

    /// What the panel shows: the selected tab, made anew by SwiftUI on every switch.
    struct Desk: View {
        @ObservedObject var workspace: HelixWorkspace
        var body: some View {
            VStack(spacing: 0) {
                if let tab = workspace.selected {
                    HelixDocumentView(tab: tab, workspace: workspace, openLink: { _ in }).id(tab.id)
                }
            }
        }
    }

    /// Going back to a tab shows the view it had, with what only that view holds.
    fileprivate static func switching(_ folder: URL) async throws {
        let text = folder.appendingPathComponent("kept.txt"), paper = folder.appendingPathComponent("kept.pdf")
        let live = folder.appendingPathComponent("kept.html")
        try Data("x".utf8).write(to: text)
        pdf(paper)
        try Data("<p>Counter</p>".utf8).write(to: live)
        let service = Service()
        service.reply = { _, _ in
            ["document": ["id": "d", "version": "1", "editable": true],
             "model": ["kind": "text", "language": "plaintext", "text": "one"]]
        }
        let workspace = HelixWorkspace()
        workspace.service = service
        let window = host(Desk(workspace: workspace))
        var tabs: [HelixDocumentTab] = []
        defer { window.close(); tabs.forEach { $0.stop() } }
        func shown() -> NSView? {
            find(PDFView.self, in: window.contentView!) ?? find(WKWebView.self, in: window.contentView!)
        }
        var views: [NSView] = []
        for file in [text, paper, live] {
            let tab = workspace.open(HelixDocumentAddress(path: file.path))
            tabs.append(tab)
            await tab.settled()
            try await wait("no view for \(tab.name)") {
                guard let view = shown() else { return false }
                if let view = view as? PDFView { return view.document != nil }
                return (view as! WKWebView).accessibilityLabel() == tab.name && !(view as! WKWebView).isLoading
            }
            views.append(shown()!)
            try await wait("\(tab.name) has no size: \(shown()!.bounds.size)") {
                shown()!.bounds.width > 400 && shown()!.bounds.height > 400
            }
        }
        try await run(views[2] as! WKWebView, "window.count = 7")
        let paged = views[1] as! PDFView
        paged.go(to: paged.document!.page(at: 2)!)
        try await wait("last page") { tabs[1].position == "Page 3 of 3" }
        paged.setCurrentSelection(paged.document!.page(at: 2)!.selection(for: NSRange(location: 0, length: 9)), animate: false)
        try await wait("PDF words picked") { tabs[1].selection != nil }
        let picked = tabs[1].selection?.text
        for (index, tab) in tabs.enumerated() {
            workspace.select(tab)
            try await wait("\(tab.name) did not come back") { shown()?.window != nil && (index != 1 || shown() is PDFView) }
            try await Task.sleep(for: .milliseconds(100))
            try require(shown() === views[index], "\(tab.name) was built again")
        }
        try require(try await run(views[2] as! WKWebView, "return window.count") as? Int == 7, "the live page was loaded again")
        try require(tabs[1].position == "Page 3 of 3", "the PDF moved to \(tabs[1].position)")
        try require(paged.currentSelection?.string == picked && tabs[1].selection?.text == picked,
                    "the PDF selection went: \(String(describing: paged.currentSelection?.string)) \(String(describing: tabs[1].selection)) was \(String(describing: picked))")
    }

    /// Views of tabs used longest ago are dropped. They come back as they were,
    /// and a tab that would lose something keeps its view.
    fileprivate static func eviction(_ folder: URL) async throws {
        final class Held { weak var value: AnyObject?; init(_ value: AnyObject) { self.value = value } }
        let lines = (1...400).map { "line \($0) of the report" }.joined(separator: "\n")
        let cells = ["A1": ["v": "first", "t": "s", "text": "first"], "B7": ["v": "seven", "t": "s", "text": "seven"]]
        let models: [String: [String: Any]] = [
            "read.txt": ["kind": "text", "language": "plaintext", "text": lines],
            "typed.txt": ["kind": "text", "language": "plaintext", "text": "one\ntwo"],
            "refused.txt": ["kind": "text", "language": "plaintext", "text": "one"],
            "book.xlsx": ["kind": "xlsx", "styles": [[String: Any]](), "sheets": [
                ["name": "First", "rows": 3, "cols": 2, "cells": [String: Any]()],
                ["name": "Data", "rows": 300, "cols": 4, "cells": cells]]]
        ]
        let service = Service()
        service.reply = { cmd, args in
            let path = args["path"] as? String ?? ""
            let name = (path as NSString).lastPathComponent
            if cmd == "document.edit" && name == "refused.txt" { throw Failure(errorDescription: "disk is full") }
            return ["document": ["id": "d", "version": cmd == "document.edit" ? "2" : "1", "editable": true],
                    "model": models[name] ?? ["kind": "text", "language": "plaintext", "text": "filler"]]
        }
        let workspace = HelixWorkspace()
        workspace.service = service
        let window = host(Desk(workspace: workspace))
        var tabs: [HelixDocumentTab] = []
        defer { window.close(); tabs.forEach { $0.stop() } }
        func web() -> WKWebView? { find(WKWebView.self, in: window.contentView!) }
        func open(_ name: String, _ body: String? = "x") async throws -> HelixDocumentTab {
            let file = folder.appendingPathComponent(name)
            if let body { try Data(body.utf8).write(to: file) } else { pdf(file) }
            let tab = workspace.open(HelixDocumentAddress(path: file.path))
            tabs.append(tab)
            await tab.settled()
            return tab
        }
        func page(_ tab: HelixDocumentTab) async throws -> WKWebView {
            try await wait("\(tab.name) has no page") {
                web()?.accessibilityLabel() == tab.name && web()?.isLoading == false
            }
            if tab.kind == .page {
                try await wait("\(tab.name) stayed empty") { !tab.position.isEmpty }
                try await Task.sleep(for: .milliseconds(150))
            }
            return web()!
        }

        // A file read halfway, searched and zoomed.
        let read = try await open("read.txt")
        var view = try await page(read)
        read.viewer?.zoom(1)
        read.finding = true
        read.query = "of the"
        read.find("of the", step: 1)
        try await wait("find") { !read.found.isEmpty }
        try await Task.sleep(for: .milliseconds(300))
        try await run(view, """
            const field = V.view.field, start = field.value.indexOf('line 120 ')
            field.focus({ preventScroll: true })
            field.setSelectionRange(start, start + 8)
            V.stage.scrollTop = 2000
            """)
        let top = try await run(view, "return V.stage.scrollTop") as? Double ?? 0
        try require(top > 1000, "did not scroll: \(top)")
        try await wait("selected \(String(describing: read.selection))") { read.selection?.text == "line 120" }
        let found = read.found
        var gone = [Held(view)]

        // Words still in the field.
        let typed = try await open("typed.txt")
        view = try await page(typed)
        try await run(view, """
            const field = document.querySelector('textarea')
            field.focus()
            field.value = 'one\\nunsaved words'
            field.dispatchEvent(new Event('input'))
            """)
        gone.append(Held(view))

        // A second sheet with a cell chosen.
        let book = try await open("book.xlsx")
        view = try await page(book)
        book.go(to: "cells=Data!B7")
        try await wait("sheet \(book.position)") { book.position == "Data · B7" }
        gone.append(Held(view))

        // A PDF on its last page, zoomed, with words picked.
        let paper = try await open("read.pdf", nil)
        try await wait("PDF view") { find(PDFView.self, in: window.contentView!)?.document != nil }
        var sheet: PDFView! = find(PDFView.self, in: window.contentView!)
        sheet.autoScales = false
        sheet.scaleFactor = 1.5
        sheet.go(to: sheet.document!.page(at: 2)!)
        try await wait("last page") { paper.position == "Page 3 of 3" }
        sheet.setCurrentSelection(sheet.document!.page(at: 2)!.selection(for: NSRange(location: 0, length: 9)), animate: false)
        let picked = sheet.currentSelection?.string
        let point = sheet.currentDestination!.point
        let pdfViewer = Held(paper.page!)
        let documents = [Held(sheet), Held(sheet.document!)]
        sheet = nil

        // A live page scrolled down, and one with words typed into it.
        let long = try await open("long.html", "<div style='height:3000px'>top</div>")
        view = try await page(long)
        try await run(view, "scrollTo(0, 900)")
        gone.append(Held(view))
        let form = try await open("form.html", "<input id=name>")
        view = try await page(form)
        try await run(view, """
            const input = document.getElementById('name')
            input.value = 'Anna'
            input.dispatchEvent(new Event('input', { bubbles: true }))
            """)
        let filled = view

        // A refused edit is only here.
        let refused = try await open("refused.txt")
        _ = try await page(refused)
        refused.edit([["at": "line=1", "text": "kept words"]])
        try await wait("refused") { refused.held != nil }

        for index in 1...HelixWorkspace.liveLimit { _ = try await page(try await open("more\(index).txt")) }
        let evicted = [read, typed, book, paper, long]
        try await wait("views stayed: \(tabs.filter { $0.page != nil }.map(\.name))") { evicted.allSatisfy { $0.page == nil } }
        try require(form.page != nil && refused.page != nil, "a tab with words of its own was evicted")
        try require(tabs.filter { $0.page != nil }.count == HelixWorkspace.liveLimit, "kept \(tabs.filter { $0.page != nil }.count)")
        try await wait("the tab kept its PDF viewer") { pdfViewer.value == nil }
        try await wait("web views were not released or reused") {
            // A dropped web view is gone, or has been emptied for the next tab.
            let dropped = Set(evicted.map(\.name))
            return gone.allSatisfy { !dropped.contains(($0.value as? WKWebView)?.accessibilityLabel() ?? "") }
        }
        let waiting = workspace.pages.spares.map(\.web)
        try require((1...HelixViewerPages.limit).contains(waiting.count) && waiting.allSatisfy { $0.window == nil },
                    "\(waiting.count) pages wait")
        for web in waiting {
            try await wait("a waiting page kept a document") { (try? await run(web, "return !V.model && !V.view")) as? Bool == true }
        }
        try require(service.changes.contains { "\($0)".contains("unsaved words") },
                    "typed words were lost: \(service.changes)")

        workspace.select(read)
        view = try await page(read)
        try require(waiting.contains(view), "a new web view was made for a returning tab")
        try await Task.sleep(for: .milliseconds(400))
        let state = try await run(view, """
            const field = V.view.field
            return [V.stage.scrollTop, V.scale, field.value.slice(field.selectionStart, field.selectionEnd),
                CSS.highlights.get('found')?.size ?? 0]
            """) as? [Any] ?? []
        try require(state.count == 4 && abs((state[0] as? Double ?? 0) - top) < 2, "scroll \(state) wanted \(top)")
        try require(abs((state[1] as? Double ?? 0) - 1.1) < 0.01, "zoom \(state)")
        try require(state[2] as? String == "line 120" && read.selection?.text == "line 120", "selection \(state) \(String(describing: read.selection))")
        try require(state[3] as? Int == 400 && read.found == found && read.query == "of the" && read.finding,
                    "search \(state) \(read.found) was \(found)")

        workspace.select(book)
        _ = try await page(book)
        try await wait("sheet came back at \(book.position)") { book.position == "Data · B7" }

        // PDFKit can keep the detached view and document for over eight seconds.
        try await wait("PDF view or document was not released", attempts: 600) {
            documents.allSatisfy { $0.value == nil }
        }
        workspace.select(paper)
        try await wait("PDF came back") { find(PDFView.self, in: window.contentView!)?.document != nil }
        sheet = find(PDFView.self, in: window.contentView!)!
        try await wait("PDF place \(paper.position) \(sheet.scaleFactor)") {
            paper.position == "Page 3 of 3" && abs(sheet.scaleFactor - 1.5) < 0.01
        }
        try await wait("PDF selection") { sheet.currentSelection?.string == picked && paper.selection?.text.isEmpty == false }
        try require(abs(sheet.currentDestination!.point.y - point.y) < 2, "PDF point \(sheet.currentDestination!.point) was \(point)")

        workspace.select(long)
        view = try await page(long)
        try await wait("live page came back at the top") { (try? await run(view, "return scrollY")) as? Double == 900 }

        workspace.select(form)
        try require(try await run(filled, "return document.getElementById('name').value") as? String == "Anna", "the form was emptied")
        try require(refused.heldText == "kept words", "held words")

        // A place asked for while the view is gone wins over where the reader was.
        for index in 1...HelixWorkspace.liveLimit { _ = try await page(try await open("later\(index).txt")) }
        try await wait("not evicted again") { read.page == nil }
        read.go(to: "line=5")
        workspace.select(read)
        view = try await page(read)
        try await Task.sleep(for: .milliseconds(400))
        let place = try await run(view, "return V.stage.scrollTop") as? Double ?? -1
        try require(place < 300, "the asked line was scrolled away: \(place)")

        // Short of memory, fewer views stay and none waits.
        workspace.short(true)
        try await wait("kept \(tabs.filter { $0.page != nil }.count) while short") {
            tabs.filter { $0.page != nil && $0 !== form && $0 !== refused }.count <= HelixWorkspace.shortLimit
                && workspace.pages.spares.isEmpty
        }
        workspace.short(false)
        try await wait("no page waits again") { !workspace.pages.spares.isEmpty }
        for tab in tabs where tab !== refused { workspace.close(tab, web: []) }
    }

    /// The panel with tabs that can be opened one after another.
    @MainActor fileprivate final class Panel {
        let workspace = HelixWorkspace(), service = Service()
        let window: NSWindow
        private(set) var tabs: [HelixDocumentTab] = []
        private let folder: URL

        init(_ folder: URL) {
            self.folder = folder
            workspace.service = service
            window = host(Desk(workspace: workspace))
        }
        deinit { MainActor.assumeIsolated { window.close(); tabs.forEach { $0.stop() } } }

        var web: WKWebView? { find(WKWebView.self, in: window.contentView!) }

        @discardableResult func open(_ name: String, _ body: String? = "x") async throws -> HelixDocumentTab {
            let file = folder.appendingPathComponent(name)
            if let body, !FileManager.default.fileExists(atPath: file.path) { try Data(body.utf8).write(to: file) }
            let tab = workspace.open(HelixDocumentAddress(path: file.path))
            tabs.append(tab)
            await tab.settled()
            return tab
        }

        /// The tab's web view, once it shows the document.
        func page(_ tab: HelixDocumentTab) async throws -> WKWebView {
            try await wait("\(tab.name) has no page") { web?.accessibilityLabel() == tab.name && web?.isLoading == false }
            try await Task.sleep(for: .milliseconds(300))
            return web!
        }
    }

    /// A page that served one document shows the next one's own pictures.
    fileprivate static func recycledPictures(_ folder: URL) async throws {
        func png(_ size: Int, _ file: URL) throws {
            try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
            let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: size, pixelsHigh: size, bitsPerSample: 8,
                samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
            try bitmap.representation(using: .png, properties: [:])!.write(to: file)
        }
        // Word files name their pictures alike.
        let first = folder.appendingPathComponent("media-a/image1.png"), second = folder.appendingPathComponent("media-b/image1.png")
        try png(40, first)
        try png(80, second)
        let panel = Panel(folder)
        panel.service.reply = { _, args in
            let name = ((args["path"] as? String ?? "") as NSString).lastPathComponent
            var reply: [String: Any] = ["document": ["id": name, "version": "1", "editable": true],
                                        "model": ["kind": "text", "language": "plaintext", "text": "filler"]]
            if name.hasSuffix(".docx") {
                reply["media"] = (name == "a.docx" ? first : second).deletingLastPathComponent().path
                reply["model"] = ["kind": "docx", "page": ["w": 600, "h": 800], "blocks": [
                    ["i": 1, "type": "p", "runs": [["img": ["src": "image1.png", "w": 50, "h": 50]]]]]]
            }
            return reply
        }
        let filler = try await panel.open("filler.txt")
        _ = try await panel.page(filler)
        /// Drops the tab's view, so that its web view is the one the next tab gets.
        func free(_ tab: HelixDocumentTab) async throws {
            panel.workspace.select(filler)
            _ = try await panel.page(filler)
            panel.workspace.pages.drop()
            let dropped = await tab.park(while: { panel.workspace.selected !== tab })
            try require(dropped && panel.workspace.pages.spares.count == 1, "\(tab.name) kept its view")
        }
        func width(_ name: String, in web: WKWebView) async throws -> Int {
            let tab = try await panel.open(name)
            let view = try await panel.page(tab)
            try require(view === web, "\(name) took another page")
            try await wait("\(name): no picture") {
                (try? await run(view, "return document.querySelector('#stage img').naturalWidth > 0")) as? Bool == true
            }
            return try await run(view, "return document.querySelector('#stage img').naturalWidth") as? Int ?? 0
        }
        for (one, other) in [("a.docx", "b.docx"), ("media-a/image1.png", "media-b/image1.png")] {
            try png(40, first)
            var tab = try await panel.open(one)
            let web = try await panel.page(tab)
            try await free(tab)
            var shown = try await width(other, in: web)
            try require(shown == 80, "\(other) shows the picture of \(one): \(shown)")
            // Closed, changed and opened again.
            panel.workspace.close(tab, web: [])
            tab = try await panel.open(other)
            try await free(tab)
            try png(120, first)
            shown = try await width(one, in: web)
            try require(shown == 120, "\(one) shows its old picture: \(shown)")
        }
    }

    /// A visit while a view is being dropped keeps it.
    fileprivate static func visitedWhileDropping(_ folder: URL) async throws {
        let panel = Panel(folder)
        let lines = (1...400).map { "line \($0)" }.joined(separator: "\n")
        panel.service.reply = { cmd, _ in
            ["document": ["id": "d", "version": cmd == "document.edit" ? "2" : "1", "editable": true],
             "model": ["kind": "text", "language": "plaintext", "text": lines]]
        }
        let tab = try await panel.open("visited.txt")
        var view = try await panel.page(tab)
        let other = try await panel.open("other.txt")
        _ = try await panel.page(other)
        // Words still in the field, which only dropping the view sends.
        try await run(view, """
            const field = document.querySelector('textarea')
            field.focus()
            field.value = 'typed\\n' + field.value
            field.dispatchEvent(new Event('input'))
            """)
        // Saving the typed words holds the drop back.
        panel.service.slow = .seconds(3)
        let dropping = Task { await tab.park(while: { panel.workspace.selected !== tab }) }
        try await wait("not saving") { panel.service.calls.contains { $0.cmd == "document.edit" } }
        panel.workspace.select(tab)
        view = try await panel.page(tab)
        try await run(view, "V.stage.scrollTop = 3000")
        panel.workspace.select(other)
        let dropped = await dropping.value
        try require(!dropped && tab.page != nil, "a view visited while being dropped was dropped")
        panel.workspace.select(tab)
        view = try await panel.page(tab)
        let top = try await run(view, "return V.stage.scrollTop") as? Double ?? 0
        try require(abs(top - 3000) < 2, "the visit was lost: \(top)")
    }

    /// A page that could not be prepared ahead still says so.
    fileprivate static func unprepared(_ folder: URL) async throws {
        let rules = HelixPageContainer.rules
        defer { HelixPageContainer.rules = rules }
        HelixPageContainer.rules = "not rules"
        let panel = Panel(folder)
        panel.service.reply = { _, _ in
            ["document": ["id": "d", "version": "1", "editable": true], "model": ["kind": "text", "text": "x"]]
        }
        panel.workspace.pages.prepare()
        try await Task.sleep(for: .seconds(1))
        let tab = try await panel.open("unprepared.txt")
        try await wait("the tab stayed blank and silent") { tab.notice?.contains("viewer") == true }
    }

    /// A kept view makes no sound while another tab is shown.
    fileprivate static func hiddenMedia(_ folder: URL) async throws {
        // Half a minute of silence.
        var wave = Data("RIFF".utf8)
        func add(_ value: UInt32, _ bytes: Int = 4) { for index in 0..<bytes { wave.append(UInt8(value >> (8 * index) & 255)) } }
        add(36 + 240_000)
        wave.append(contentsOf: "WAVEfmt ".utf8)
        add(16); add(1, 2); add(1, 2); add(8000); add(8000); add(1, 2); add(8, 2)
        wave.append(contentsOf: "data".utf8)
        add(240_000)
        wave.append(Data(repeating: 128, count: 240_000))
        try wave.write(to: folder.appendingPathComponent("silence.wav"))
        let panel = Panel(folder)
        let live = try await panel.open("sound.html", """
            <audio id=a src=silence.wav loop></audio>
            <script>window.c = new AudioContext(); const o = c.createOscillator(), g = c.createGain()
            g.gain.value = 0; o.connect(g).connect(c.destination); o.start()</script>
            """)
        let view = try await panel.page(live)
        func state() async throws -> (playing: Bool, time: Double, clock: Double) {
            let value = try await run(view, "return [!a.paused, a.currentTime, c.currentTime]") as? [Any] ?? []
            return (value[0] as? Bool ?? false, value[1] as? Double ?? 0, value[2] as? Double ?? 0)
        }
        // WebKit can block autoplay in an offscreen window.
        try await run(view, "a.play(); c.resume()")
        try await wait("did not play") {
            guard let now = try? await state() else { return false }
            return now.playing && now.time > 0 && now.clock > 0
        }
        let other = try await panel.open("other.html", "<p>x</p>")
        _ = try await panel.page(other)
        try await Task.sleep(for: .milliseconds(500))
        let left = try await state()
        try await Task.sleep(for: .seconds(1))
        let later = try await state()
        try require(!later.playing && later.time == left.time && later.clock - left.clock < 0.1,
                    "a hidden page is still heard: \(left) then \(later)")

        panel.workspace.select(live)
        _ = try await panel.page(live)
        let back = try await state()
        try require(!back.playing, "playback started again by itself")

        // Quick Look can't be paused, so a film or a recording is let go.
        let sound = try await panel.open("silence.wav", nil)
        try await wait("no preview") { find(QLPreviewView.self, in: panel.window.contentView!)?.previewItem != nil }
        let preview = find(QLPreviewView.self, in: panel.window.contentView!)!
        panel.workspace.select(other)
        try await wait("the recording stayed loaded") { preview.previewItem == nil }
        panel.workspace.select(sound)
        try await wait("the recording did not come back") {
            find(QLPreviewView.self, in: panel.window.contentView!) === preview && preview.previewItem != nil
        }
    }

    /// Notes and pictures stay whole while the words around them are edited, and are sent by their marks.
    fileprivate static func objects(_ folder: URL) async throws {
        let (tab, service, window, web) = try await page(folder, "objects.docx",
            ["kind": "docx", "page": [String: Any](), "blocks": [
                ["i": 1, "type": "h", "runs": [["t": "Title"]]],
                ["i": 2, "type": "p", "runs": [["t": "Sales in [^1] 202"], ["t": "1", "sup": true, "mark": "[^1]"], ["t": " and "],
                                               ["img": ["src": "x.png"], "mark": "[image: Chart]"], ["t": " end"]]]]])
        defer { window.close(); tab.stop() }
        let open = "document.querySelector('[data-i=\"2\"] .line').dispatchEvent(new MouseEvent('dblclick', {bubbles: true}));"
        try await run(web, open)
        await tab.commit()
        try require(service.changes.isEmpty, "looking rewrote \(service.changes)")
        let kept = try await run(web, open + """
            const line = document.querySelector('.editing'), first = line.firstChild
            const marks = [...line.querySelectorAll('[data-mark]')]
            const kept = [marks.length, line.querySelectorAll('img').length, marks.every(node => !node.isContentEditable)].join()
            getSelection().collapse(first, first.length)
            document.execCommand('insertText', false, '6')
            getSelection().collapse(line.lastChild, 0)
            document.execCommand('insertText', false, '!')
            return kept
            """) as? String
        try require(kept == "2,1,true", "objects while editing \(kept ?? "")")
        await tab.commit()
        try await wait("the edit") { !service.changes.isEmpty }
        let sent = service.changes.first?["text"] as? String
        try require(sent == "Sales in [^1] 2026[^1] and [image: Chart]! end", "sent \(sent ?? "")")
    }

    /// Lets a check decide when each reply arrives.
    private final class Gated: HelixDocumentService {
        var reply: (String, [String: Any]) throws -> Any = { _, _ in [String: Any]() }
        /// The commands to hold back, and those waiting now.
        var holding: Set<String> = []
        private(set) var waiting: [(cmd: String, resume: CheckedContinuation<Void, Never>)] = []

        /// The answer is made when the command arrives and delivered when it is let go.
        func send(_ cmd: String, _ args: [String: Any]) async throws -> Any {
            let answer = Result { try reply(cmd, args) }
            if holding.contains(cmd) { await withCheckedContinuation { waiting.append((cmd, $0)) } }
            return try answer.get()
        }
        func letGo(_ index: Int = 0) { waiting.remove(at: index).resume.resume() }
    }

    /// A cell is addressed by its own table and by its column in the grid.
    fileprivate static func tables(_ folder: URL) async throws {
        func text(_ words: String) -> [String: Any] { ["type": "p", "runs": [["t": words]]] }
        let inner: [String: Any] = ["type": "table", "rows": [[["blocks": [text("inner")]]]]]
        let title: [String: Any] = ["i": 2, "type": "h", "level": 1, "runs": [["t": "Title"]]]
        let rows: [[[String: Any]]] = [
            [["blocks": [text("wide")], "colspan": 2], ["blocks": [text("after")], "col": 3]],
            [["blocks": [text("left")]], ["blocks": [text("words"), inner]], ["blocks": [text("right")]]]
        ]
        let (tab, service, window, web) = try await page(folder, "tables.docx",
            ["kind": "docx", "page": [String: Any](), "blocks": [title, ["i": 1, "type": "table", "rows": rows]]])
        defer { window.close(); tab.stop() }
        func edit(_ words: String) async throws {
            try await run(web, """
                const line = [...document.querySelectorAll('.line')].find(node => node.textContent === '\(words)');
                line.dispatchEvent(new MouseEvent('dblclick', {bubbles: true}));
                if (V.editor) line.textContent = '\(words) changed';
                """)
            await tab.commit()
        }
        try await edit("after")
        try require(service.changes.last?["at"] as? String == "p=1&cell=1,3", "after a wide cell: \(service.changes)")
        let count = service.changes.count
        try await Task.sleep(for: .milliseconds(200))
        try await edit("inner")
        try require(service.changes.count == count, "a nested cell was written to \(service.changes.last?["at"] ?? "")")
        try await run(web, """
            const line = [...document.querySelectorAll('.line')].find(node => node.textContent === 'inner');
            getSelection().selectAllChildren(line);
            document.dispatchEvent(new Event('selectionchange'))
            """)
        try await wait("nested selection \(String(describing: tab.selection?.at))") { tab.selection?.at == "p=1&cell=2,2" }
    }

    /// Opening text that ends in a line break and leaving it changes nothing.
    fileprivate static func untouched(_ folder: URL) async throws {
        let (tab, service, window, web) = try await page(folder, "breaks.docx",
            ["kind": "docx", "page": [String: Any](), "blocks": [["i": 3, "type": "h", "runs": [["t": "Title"]]], ["i": 1, "type": "p", "runs": [["t": "ends here\n"]]],
                                                                 ["i": 2, "type": "p", "runs": [["t": "a\tb  c\nd"]]]]])
        defer { window.close(); tab.stop() }
        for index in 1...2 {
            try await run(web, """
                document.querySelector('[data-i="\(index)"] .line').dispatchEvent(new MouseEvent('dblclick', {bubbles: true}))
                """)
            await tab.commit()
            try require(service.changes.isEmpty, "paragraph \(index) was rewritten \(service.changes)")
        }
    }

    /// Taking back one difference moves the places of the others.
    fileprivate static func comparing(_ folder: URL) async throws {
        let file = folder.appendingPathComponent("compare.txt")
        try Data("x".utf8).write(to: file)
        let service = Gated()
        var current = 2, edits: [[String: Any]] = []
        service.reply = { cmd, args in
            if cmd == "document.edit" {
                guard args["base"] as? String == String(current) else { throw Failure(errorDescription: "document changed") }
                edits += args["changes"] as? [[String: Any]] ?? []
                current += 1
            }
            if cmd == "document.compare" {
                let last: [String: Any] = ["at": "line=\(current + 8)", "label": "Line", "revert": ["at": "line=\(current + 8)", "text": "old"]]
                let first: [String: Any] = ["at": "line=3", "label": "Line", "revert": ["at": "line=3", "insert": "before", "text": "gone"]]
                return ["differences": current == 2 ? [first, last] : [last], "from": "1", "to": String(current)]
            }
            return ["document": ["id": "d", "version": String(current), "reviewed": String(current), "editable": true],
                    "model": ["kind": "text", "text": "one"], "versions": (1...current).map { version(String($0), "user") }]
        }
        let tab = HelixDocumentTab(path: file.path)
        tab.service = service
        await tab.settled()
        defer { tab.stop() }
        await tab.compare(from: "1")
        try require(tab.review?.differences.count == 2, "comparison")
        await tab.revertChange()
        await tab.settled()
        try require(edits.count == 1 && tab.review?.comparing == true && tab.review?.places == ["line=11"],
                    "places after taking one back: \(tab.review?.places ?? [])")
        // The file moves on before the comparison is read again: nothing is written to an old place.
        current += 1
        service.holding = ["document.compare"]
        let reading = Task { await tab.read() }
        try await wait("no comparison") { !service.waiting.isEmpty }
        await tab.revertChange()
        await tab.settled()
        try require(edits.count == 1, "an old place was written \(edits)")
        service.holding = []
        service.letGo()
        await reading.value
    }

    /// Keep covers what the bar showed, not what Astra wrote meanwhile.
    fileprivate static func keeping(_ folder: URL) async throws {
        let file = folder.appendingPathComponent("keep.txt")
        try Data("x".utf8).write(to: file)
        let service = Gated()
        var history = [version("1", "user"), version("2", "astra")], reviewed = "1"
        service.reply = { cmd, args in
            if cmd == "document.review" { reviewed = args["version"] as! String }
            if cmd == "document.compare" { return ["differences": [["at": "line=1", "label": "Line 1"]], "to": history.last!["id"]!] }
            return ["document": ["id": "d", "version": history.last!["id"]!, "reviewed": reviewed, "editable": true],
                    "model": ["kind": "text", "text": "one"], "versions": history]
        }
        let tab = HelixDocumentTab(path: file.path)
        tab.service = service
        await tab.settled()
        defer { tab.stop() }
        try require(tab.review != nil, "no review")
        service.holding = ["document.review"]
        let keep = Task { await tab.keep() }
        try await wait("keep was not sent") { !service.waiting.isEmpty }
        history.append(version("3", "astra"))
        await tab.diskChanged()
        service.letGo()
        await keep.value
        try require(reviewed == "2" && tab.review != nil && tab.info["reviewed"] as? String == "2",
                    "unseen work counted as kept: \(tab.info["reviewed"] ?? "")")
    }

    /// A slow answer about an older state does not replace a newer one.
    fileprivate static func lateReading(_ folder: URL) async throws {
        let file = folder.appendingPathComponent("late.txt")
        try Data("x".utf8).write(to: file)
        let service = Gated()
        var current = 1
        service.reply = { _, _ in
            ["document": ["id": "d", "version": String(current), "editable": true],
             "model": ["kind": "text", "text": "text \(current)"], "versions": (1...current).map { version(String($0), "user") }]
        }
        let tab = HelixDocumentTab(path: file.path)
        tab.service = service
        await tab.settled()
        defer { tab.stop() }
        service.holding = ["document.open"]
        let old = Task { await tab.read() }
        try await wait("first reading") { service.waiting.count == 1 }
        current = 2
        let new = Task { await tab.read() }
        try await wait("second reading") { service.waiting.count == 2 }
        service.letGo(1)
        await new.value
        service.letGo()
        await old.value
        try require(tab.version == "2" && tab.model?["text"] as? String == "text 2",
                    "went back to version \(tab.version)")

        // The second notice of one save is answered before the contents arrive.
        current = 3
        let first = Task { await tab.diskChanged() }
        try await wait("contents") { service.waiting.count == 1 }
        await tab.diskChanged()
        service.letGo()
        await first.value
        try require(tab.model?["text"] as? String == "text 3", "stays on \(tab.model?["text"] ?? "")")
    }

    /// A branch switch can remove the whole folder and bring it back.
    fileprivate static func watching(_ folder: URL) async throws {
        let parent = folder.appendingPathComponent("branch/deep"), file = parent.appendingPathComponent("a.txt")
        func make(_ text: String) throws {
            try FileManager.default.createDirectory(at: parent, withIntermediateDirectories: true)
            try Data(text.utf8).write(to: file)
        }
        try make("one")
        let service = Service()
        service.reply = { _, _ in
            ["document": ["id": "d", "version": (try? String(contentsOf: file, encoding: .utf8)) ?? "", "editable": true],
             "model": ["kind": "text", "text": "x"]]
        }
        let tab = HelixDocumentTab(path: file.path)
        tab.service = service
        await tab.settled()
        defer { tab.stop() }
        try await Task.sleep(for: .milliseconds(100))
        try FileManager.default.removeItem(at: folder.appendingPathComponent("branch"))
        try await wait("missing file") { tab.load == .missing }
        try await Task.sleep(for: .milliseconds(400))
        try make("two")
        try await wait("the file came back unseen") { tab.load == .ready && tab.version == "two" }
        try Data("three".utf8).write(to: file, options: .atomic)
        try await wait("no longer watched") { tab.version == "three" }
    }

    /// Names and quotes with reserved characters lead to the same place everywhere.
    fileprivate static func places(_ folder: URL) async throws {
        let encoded = HelixLocation("cells=R%26D%20%D0%9B!B2&text=50%25%20%26%20more")
        try require(encoded.values["cells"] == "R&D Л!B2" && encoded.text == "50% & more", "encoded place \(encoded.values)")
        let link = HelixDocumentAddress(path: "/a.xlsx", location: "cells=R%26D!B2").url
        try require(link.fragment(percentEncoded: true) == "cells=R%26D!B2", "copied link \(link)")
        try require(HelixLocation("page=1&text=50% more").text == "50% more", "plain percent sign")
        let words = HelixDocumentAddress(url: URL(string: "helix-doc:///a.md#text=a%2520b%20at%2050%25")!)!
        try require(HelixLocation(words.location).text == "a%20b at 50%"
                    && HelixDocumentAddress(url: words.url) == words, "words decoded twice: \(words.location)")
        let named = folder.appendingPathComponent("C# notes")
        try FileManager.default.createDirectory(at: named, withIntermediateDirectories: true)
        let file = named.appendingPathComponent("a.md")
        try Data("x".utf8).write(to: file)
        try require(HelixDocumentAddress(text: file.path) == HelixDocumentAddress(path: file.path)
                    && HelixDocumentAddress(text: file.path + ":3") == HelixDocumentAddress(path: file.path, location: "line=3")
                    && HelixDocumentAddress(text: file.path + "#line=3") == HelixDocumentAddress(path: file.path, location: "line=3"),
                    "a number sign in a folder name")
        try require(HelixSourceView.lines(of: NSRange(location: 6, length: 1), in: "a\u{2028}b\r\nc") == 2...2, "source lines")

        let (tab, _, window, web) = try await page(folder, "places.docx",
            ["kind": "docx", "page": [String: Any](), "blocks": [["i": 1, "type": "h", "runs": [["t": "Rent"]]],
                                                                 ["i": 2, "type": "p", "runs": [["t": "R&D is 50% & up"]]]]])
        defer { window.close(); tab.stop() }
        for at in ["text=R&D is 50% & up", "text=R%26D%20is%2050%25%20%26%20up", "p=2&text=R&D is"] {
            let found = try await run(web, """
                workspace.show('\(at)');
                return [...(CSS.highlights.get('place') ?? [])].map(range => range.toString()).join('|')
                """) as? String ?? ""
            try require(found.hasPrefix("R&D is"), "\(at) showed \(found.debugDescription)")
        }
        // The same words stand twice, and lines above them pushed the wanted ones away.
        let same = ["Total due", "a", "b", "c", "d", "Total due", "e"].enumerated().map { index, words -> [String: Any] in
            ["i": index + 1, "type": index == 0 ? "h" : "p", "runs": [["t": words]]]
        }
        let (moved, _, second, shifted) = try await page(folder, "moved.docx", ["kind": "docx", "page": [String: Any](), "blocks": same])
        defer { second.close(); moved.stop() }
        for (at, block) in [("p=5&text=Total due", "6"), ("p=7&text=Total due", "6"), ("p=2&text=Total due", "1"),
                            ("p=6&text=Total due", "6"), ("p=1&text=Total due", "1"), ("text=Total due", "1"), ("p=12&text=Total due", "6")] {
            let found = try await run(shifted, """
                workspace.show('\(at)');
                return [...CSS.highlights.get('place')][0].startContainer.parentElement.closest('[data-i]').dataset.i
                """) as? String
            try require(found == block, "\(at) went to paragraph \(found ?? "none")")
        }
        let (source, _, fourth, lines) = try await page(folder, "moved.log",
            ["kind": "text", "language": "plaintext", "text": "Total due\na\nb\nTotal due\nc"])
        defer { fourth.close(); source.stop() }
        let row = try await run(lines, """
            workspace.show('line=40&text=Total due');
            const row = [...CSS.highlights.get('place')][0].startContainer.parentElement.closest('.row');
            return [...row.parentElement.children].indexOf(row) + 1
            """) as? Int
        try require(row == 4, "words past the end of a text went to line \(row ?? 0)")
        let paper = folder.appendingPathComponent("moved.pdf")
        pdf(paper, titles: ["Total due", "a", "b", "c", "Total due"])
        // Page 9 is from a longer version of the file.
        for page in [4, 9] {
            let printed = HelixWorkspace().open(HelixDocumentAddress(path: paper.path, location: "page=\(page)&text=Total due"))
            await printed.settled()
            let third = host(HelixDocumentView(tab: printed, workspace: HelixWorkspace(), openLink: { _ in }))
            defer { third.close(); printed.stop() }
            try await wait("words moved from page \(page) in a PDF") { printed.position == "Page 5 of 5" }
        }

        let sheets = try await run(web, """
            return ['cells=R&D!B2', 'cells=R%26D!B2', "cells=O''Neil!B2", "cells='O''Neil'!B2"]
                .map(at => V.parse(at).sheet + V.parse(at).area?.r1)
            """) as? [String]
        try require(sheets == ["R&D2", "R&D2", "O''Neil2", "O'Neil2"], "sheet names \(sheets ?? [])")
    }

    /// Rows read for the sheet as it was do not enter the sheet as it is.
    fileprivate static func lateRows(_ folder: URL) async throws {
        let file = folder.appendingPathComponent("rows.xlsx")
        try Data("x".utf8).write(to: file)
        let service = Gated()
        var current = 1
        service.reply = { cmd, args in
            if cmd == "document.cells" {
                return ["window": [args["from"]!, args["to"]!], "cells": ["A500": ["v": "v\(current)", "t": "s", "text": "v\(current)"]]]
            }
            return ["document": ["id": "d", "version": String(current), "editable": true],
                    "model": ["kind": "xlsx", "styles": [[String: Any]](), "sheets": [["name": "Data", "rows": 900, "cols": 1,
                        "window": [1, 400], "cells": ["A1": ["v": current, "t": "n", "text": "\(current)"]]]]]]
        }
        let workspace = HelixWorkspace()
        workspace.service = service
        let tab = workspace.open(HelixDocumentAddress(path: file.path))
        await tab.settled()
        let window = host(HelixDocumentView(tab: tab, workspace: workspace, openLink: { _ in }))
        defer { window.close(); tab.stop() }
        try await wait("sheet") { !tab.position.isEmpty }
        let web = find(WKWebView.self, in: window.contentView!)!
        service.holding = ["document.cells"]
        try await run(web, "V.view.need(500, 500)")
        try await wait("rows were not asked for") { !service.waiting.isEmpty }
        current = 2
        await tab.read()
        try await wait("new version") { (try? await run(web, "return V.view.sheet.cells.A1.v")) as? Int == 2 }
        service.letGo()
        try await Task.sleep(for: .milliseconds(200))
        let old = try await run(web, "return V.view.sheet.cells.A500?.v ?? 'none'") as? String
        try require(old == "none", "row 500 shows \(old ?? "") of an older version")
        try await run(web, "V.view.need(500, 500)")
        try await wait("rows are not asked for again") { !service.waiting.isEmpty }
        service.letGo()
        try await wait("new rows") { (try? await run(web, "return V.view.sheet.cells.A500?.v")) as? String == "v2" }
    }

    /// Typed values keep their meaning, and merged cells are read and written at their first cell.
    fileprivate static func cellValues(_ folder: URL) async throws {
        var (tab, service, window, web) = try await page(folder, "values.xlsx",
            ["kind": "xlsx", "styles": [[String: Any]](), "sheets": [["name": "Data", "rows": 3, "cols": 3, "merges": ["A1:B2"],
                "cells": ["A1": ["v": "merged", "t": "s", "text": "merged"]]]]])
        let read = try await run(web, """
            return ['0.30000000000000004', '1234.5678901234567', '1234567890123456', '007', '12.5%']
                .map(text => typeof V.view.value(text.replace('.', V.view.decimal)).value).join()
            """) as? String
        try require(read == "number,number,string,string,number", "typed values \(read ?? "")")
        let bar = try await run(web, """
            Object.assign(V.view.sheet.state, { from: { r: 2, c: 2 }, to: { r: 2, c: 2 } });
            V.view.span();
            V.view.selected();
            const input = document.querySelector('.formula input'), before = input.value;
            // In an inactive window focus() can change activeElement without firing focus.
            input.dispatchEvent(new FocusEvent('focus'));
            input.value = 'new';
            input.dispatchEvent(new FocusEvent('blur'));
            return before
            """) as? String
        await tab.commit()
        try await wait("formula bar") { !service.changes.isEmpty }
        try require(bar == "merged" && service.changes.first?["at"] as? String == "cells=Data!A1"
                    && service.changes.first?["value"] as? String == "new",
                    "merged cell showed \(bar ?? "") and wrote \(service.changes)")
        window.close()
        tab.stop()

        // A delimited file holds text: what was typed is what is saved.
        (tab, service, window, web) = try await page(folder, "values.csv",
            ["kind": "csv", "styles": [[String: Any]](), "sheets": [["name": "values", "rows": 1, "cols": 1, "cells": [String: Any]()]]])
        defer { window.close(); tab.stop() }
        let typed = ["1.50", "1,234", "12%", "TRUE", " x ", "1e5"]
        let kept = try await run(web, "return \(typed).map(text => V.view.value(text).value)") as? [Any]
        try require(kept as? [String] == typed, "delimited values \(kept ?? [])")
        // The service takes one leading apostrophe off.
        let quoted = try await run(web, "return V.view.value(`'05`).value") as? String
        try require(quoted == "''05", "leading apostrophe \(quoted ?? "")")
        let source = try await run(web, "V.view.decimal = ','; return V.view.source({ v: 1.5, t: 'n', text: '1.5' })") as? String
        try require(source == "1.5", "delimited source \(source ?? "")")
    }

    /// Cells with line breaks stay one cell through copy and paste.
    fileprivate static func copiedCells(_ folder: URL) async throws {
        let (tab, service, window, web) = try await page(folder, "blocks.xlsx",
            ["kind": "xlsx", "styles": [[String: Any]](), "sheets": [["name": "Data", "rows": 2, "cols": 2, "cells": [
                "A1": ["v": "a\nb", "t": "s", "text": "a\nb"], "B1": ["v": "say \"hi\"", "t": "s", "text": "say \"hi\""]]]]])
        defer { window.close(); tab.stop() }
        let copied = try await run(web, """
            const grid = document.querySelector('.grid');
            grid.focus();
            const send = (type, text) => {
                const data = new DataTransfer();
                if (text !== undefined) data.setData('text/plain', text);
                V.view.clipboard({ type, clipboardData: data, preventDefault() {} });
                return data.getData('text/plain')
            };
            V.view.move(1, 1);
            V.view.move(1, 2, true);
            const text = send('copy');
            V.view.move(5, 1);
            send('paste', text);
            return text
            """) as? String ?? ""
        try await wait("paste") { !service.changes.isEmpty }
        let values = service.changes[0]["values"] as? [[String]]
        try require(values == [["a\nb", "say \"hi\""]], "\(copied.debugDescription) was pasted as \(service.changes[0])")
        // A quotation mark inside plain words is not a quoted cell.
        let plain = try await run(web, "return JSON.stringify(V.view.pasted('5\" pipe\\tb\\n\"open\\tc'))") as? String
        try require(plain == #"[["5\" pipe","b"],["\"open","c"]]"#, "plain quotes \(plain ?? "")")
        // A mark that never closes belongs to its words, however long the rest is.
        let long = try await run(web, """
            const rows = V.view.pasted('"open\\tb\\n' + 'x\\n'.repeat(1500000))
            return [rows[0].join('|'), rows.length > 1500000].join()
            """) as? String
        try require(long == "\"open|b,true", "long paste \(long ?? "")")
    }

    /// A PDF written again keeps the reader's page, wherever a link led before.
    fileprivate static func changedPDF(_ folder: URL) async throws {
        let file = folder.appendingPathComponent("rebuilt.pdf")
        pdf(file)
        let service = Service()
        service.reply = { _, _ in ["document": ["id": "d", "version": "1"]] }
        let workspace = HelixWorkspace()
        workspace.service = service
        let tab = workspace.open(HelixDocumentAddress(path: file.path, location: "page=1"))
        await tab.settled()
        let window = host(HelixDocumentView(tab: tab, workspace: workspace, openLink: { _ in }))
        defer { window.close(); tab.stop() }
        try await wait("PDF position") { tab.position == "Page 1 of 3" }
        try await wait("PDF view") { find(PDFView.self, in: window.contentView!)?.document != nil }
        let view = find(PDFView.self, in: window.contentView!)!
        view.go(to: view.document!.page(at: 2)!)
        try await wait("last page") { tab.position == "Page 3 of 3" }
        let old = view.document
        await tab.read()
        try await wait("PDF reload") { view.document !== old }
        try await Task.sleep(for: .milliseconds(300))
        try require(tab.position == "Page 3 of 3", "a rebuilt PDF moved to \(tab.position)")
    }

    /// A picture written again is shown and cut from its new contents.
    fileprivate static func changedImage(_ folder: URL) async throws {
        let file = folder.appendingPathComponent("chart.png")
        func write(_ size: Int) throws {
            let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: size, pixelsHigh: size, bitsPerSample: 8,
                samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
            try bitmap.representation(using: .png, properties: [:])!.write(to: file)
        }
        try write(40)
        let workspace = HelixWorkspace(), tab = workspace.open(HelixDocumentAddress(path: file.path))
        await tab.settled()
        let window = host(HelixDocumentView(tab: tab, workspace: workspace, openLink: { _ in }))
        defer { window.close(); tab.stop() }
        func width() async -> Int? {
            guard let web = find(WKWebView.self, in: window.contentView!) else { return nil }
            return (try? await run(web, "return document.querySelector('.picture img')?.naturalWidth")) as? Int
        }
        try await wait("image") { await width() == 40 }
        let area: [String: Any] = ["type": "selection", "at": "rect=0,0,0.5,0.5", "text": "", "rect": ["x": 0, "y": 0, "w": 9, "h": 9]]
        let viewer = tab.page as! HelixPageViewer
        viewer.receive(area)
        guard let first = tab.selection.flatMap(tab.picture(for:)) else { throw Failure(errorDescription: "no picture") }
        let bytes = try await first()
        try require(NSBitmapImageRep(data: bytes)?.pixelsWide == 20, "first cut")
        try write(80)
        await tab.read()
        viewer.receive(area)
        try require((try? await first()) == nil, "old selection used a replacement file")
        guard let next = tab.selection.flatMap(tab.picture(for:)) else { throw Failure(errorDescription: "no replacement") }
        let replacement = try await next()
        try require(NSBitmapImageRep(data: replacement)?.pixelsWide == 40, "cut from the old picture")
        try await wait("the old picture is still shown") { await width() == 80 }
    }

    /// A comment the service refuses is still there to send again.
    fileprivate static func refusedComment(_ folder: URL) async throws {
        let file = folder.appendingPathComponent("refused.txt")
        try Data("x".utf8).write(to: file)
        let service = Service()
        service.reply = { cmd, _ in
            if cmd == "document.comment" { throw Failure(errorDescription: "The service is restarting.") }
            return ["document": ["id": "d", "version": "1"], "model": ["kind": "text", "text": "x"]]
        }
        let tab = HelixDocumentTab(path: file.path)
        tab.service = service
        await tab.settled()
        defer { tab.stop() }
        let selection = HelixSelection(at: "line=1", text: "x", rect: .zero)
        tab.compose(selection)
        await tab.saveComment("Long thought", on: selection)
        try require(tab.draft?.text == "Long thought" && tab.notice != nil, "the words were lost")
    }

    static func pdfSearch(_ folder: URL) async throws {
        let file = folder.appendingPathComponent("search.pdf")
        pdf(file)
        let viewer = HelixPDFContainer.Viewer(HelixDocumentTab(path: file.path))
        defer { viewer.close() }
        let document = PDFDocument(url: file)!
        viewer.view.document = document
        let pending = Task { await viewer.find("Revenue", step: 1) }
        let center = NotificationCenter.default
        let began = center.addObserver(forName: .PDFDocumentDidBeginFind, object: document, queue: .main) { _ in
            pending.cancel()
        }
        let cancelled = await pending.value
        center.removeObserver(began)
        try require(pending.isCancelled && cancelled.count == 0 && !document.isFinding, "PDF search survived cancellation")
        let again = await viewer.find("Revenue", step: 1)
        try require(again.count == 42 && again.index == 1, "A cancelled search lost or duplicated PDF matches")
    }

    static func paged(_ folder: URL) async throws {
        let file = folder.appendingPathComponent("paged.pdf")
        pdf(file)
        let service = Service()
        service.reply = { _, _ in
            ["document": ["id": "d", "version": "1"], "comments": [["id": "c", "state": "draft", "text": "Check",
                "at_place": "page=1&rect=0.1,0.1,0.5,0.05"]]]
        }
        let workspace = HelixWorkspace()
        workspace.service = service
        let tab = workspace.open(HelixDocumentAddress(path: file.path))
        await tab.settled()
        let window = host(HelixDocumentView(tab: tab, workspace: workspace, openLink: { _ in }))
        try await wait("PDF position") { tab.position == "Page 1 of 3" }
        try await wait("PDF view") { find(PDFView.self, in: window.contentView!) != nil }
        let view = find(PDFView.self, in: window.contentView!)!
        let marks = view.document!.page(at: 0)!.annotations
        try require(marks.count == 1 && marks[0].userName == "c" && abs(marks[0].bounds.minX - 61.2) < 1
                    && abs(marks[0].bounds.maxY - 712.8) < 1, "comment mark \(marks.map(\.bounds))")
        tab.find("Revenue", step: 1)
        try await wait("PDF find \(tab.found)") { tab.found == "1 of 42" }
        tab.go(to: "page=3")
        try await wait("PDF show") { tab.position == "Page 3 of 3" }
        view.setCurrentSelection(view.document!.findString("page 3", withOptions: [])[0], animate: false)
        try await wait("PDF selection") {
            tab.selection?.text == "page 3" && tab.selection?.at.hasPrefix("page=3&rect=") == true
        }
        window.close()
        tab.stop()
    }

    // MARK: Web pages

    static func web() async throws {
        // The script reports a selection and comment places without editing the page.
        let marks = HelixWebMarks()
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        HelixWebMarks.install(on: config.userContentController)
        let view = WKWebView(frame: CGRect(x: 0, y: 0, width: 500, height: 400), configuration: config)
        marks.attach(view)
        view.loadHTMLString("<p id=a>Revenue   grew\nby twelve percent.</p>", baseURL: nil)
        try await wait("page load") { !view.isLoading }
        marks.show([HelixComment(["id": "c", "quote": "grew by twelve", "state": "draft"])])
        try await wait("comment place") { marks.marks.first?.id == "c" && (marks.marks.first?.rect.width ?? 0) > 20 }
        try await run(view, "getSelection().selectAllChildren(document.getElementById('a'))")
        try await wait("web selection") { marks.selection?.at.hasPrefix("text=Revenue") == true }
        let visible = try await run(view, "return typeof helixMarks") as? String
        try require(visible == "undefined", "the page can see the script")
        try await handlers()
    }

    /// A popup shares its opener's controller. It still reports after the opener
    /// is gone, and the controller goes with the last page.
    static func handlers() async throws {
        weak var controller: WKUserContentController?
        func page(_ config: WKWebViewConfiguration) -> (WKWebView, HelixWebMarks) {
            let view = WKWebView(frame: CGRect(x: 0, y: 0, width: 500, height: 400), configuration: config)
            let marks = HelixWebMarks()
            marks.attach(view)
            return (view, marks)
        }
        var popup: (WKWebView, HelixWebMarks)?
        do {
            let config = WKWebViewConfiguration()
            config.websiteDataStore = .nonPersistent()
            HelixWebMarks.install(on: config.userContentController)
            controller = config.userContentController
            let opener = page(config)
            popup = page(opener.0.configuration)
        }
        try await Task.sleep(for: .milliseconds(100))
        if let (view, marks) = popup {
            view.loadHTMLString("<p id=a>Still here.</p>", baseURL: nil)
            try await wait("popup load") { !view.isLoading }
            try await run(view, "getSelection().selectAllChildren(document.getElementById('a'))")
            try await wait("popup selection") { marks.selection != nil }
        }
        popup = nil
        try await wait("release of the page controller") { controller == nil }
    }

    // MARK: Renders

    static func pdf(_ url: URL, titles: [String] = (1...3).map { "Quarterly report, page \($0)" }) {
        let data = NSMutableData()
        var box = CGRect(x: 0, y: 0, width: 612, height: 792)
        let context = CGContext(consumer: CGDataConsumer(data: data)!, mediaBox: &box, nil)!
        for title in titles {
            context.beginPDFPage(nil)
            NSGraphicsContext.current = NSGraphicsContext(cgContext: context, flipped: false)
            (title as NSString).draw(
                at: CGPoint(x: 72, y: 700), withAttributes: [.font: NSFont.boldSystemFont(ofSize: 24)])
            for line in 0..<14 {
                ("Revenue grew by twelve percent while costs stayed flat in the period." as NSString).draw(
                    at: CGPoint(x: 72, y: 650 - CGFloat(line) * 24), withAttributes: [.font: NSFont.systemFont(ofSize: 13)])
            }
            context.endPDFPage()
        }
        context.closePDF()
        NSGraphicsContext.current = nil
        try? data.write(to: url)
    }

    /// Draws the window, with web content composited from its own snapshots.
    static func snapshot(_ view: NSView, to url: URL) async throws {
        guard let bitmap = view.bitmapImageRepForCachingDisplay(in: view.bounds) else {
            throw Failure(errorDescription: "No bitmap")
        }
        view.cacheDisplay(in: view.bounds, to: bitmap)
        let image = NSImage(size: view.bounds.size)
        image.addRepresentation(bitmap)
        var pages: [(NSImage, NSRect)] = []
        func visit(_ node: NSView) async throws {
            if let web = node as? WKWebView, web.url != nil, !web.isHiddenOrHasHiddenAncestor, web.bounds.width > 1 {
                var frame = view.convert(web.bounds, from: web)
                if view.isFlipped { frame.origin.y = view.bounds.height - frame.maxY }
                // An offscreen page runs no animation frames, which the sheet draws in.
                _ = try? await web.callAsyncJavaScript("V.view?.paint?.()", contentWorld: .page)
                pages.append((try await web.takeSnapshot(configuration: nil), frame))
                return
            }
            for child in node.subviews { try await visit(child) }
        }
        try await visit(view)
        let result = NSImage(size: view.bounds.size, flipped: false) { rect in
            image.draw(in: rect)
            for (page, frame) in pages { page.draw(in: frame) }
            return true
        }
        let data = NSBitmapImageRep(data: result.tiffRepresentation!)!.representation(using: .png, properties: [:])!
        try data.write(to: url)
    }

    /// Bars, a damaged PDF and a cut off file at the default and narrowest widths.
    fileprivate static func states(_ folder: URL, _ output: URL, _ service: Service) async throws {
        let memo = folder.appendingPathComponent("Long report.docx"), log = folder.appendingPathComponent("server.log")
        let broken = folder.appendingPathComponent("Damaged.pdf")
        for file in [memo, log] { try Data("x".utf8).write(to: file) }
        try Data("%PDF-1.7 cut off".utf8).write(to: broken)
        let previous = service.reply
        defer { service.reply = previous }
        service.reply = { cmd, args in
            let path = args["path"] as? String ?? ""
            if cmd == "document.edit" { throw Failure(errorDescription: "document changed") }
            if cmd == "document.compare" {
                return ["differences": [["at": "p=1", "label": "Paragraph 1", "revert": ["at": "p=1", "text": "Before"]]]]
            }
            var reply: [String: Any] = ["document": ["id": "d", "version": "2", "reviewed": "1", "editable": true],
                                        "comments": [[String: Any]](), "versions": [version("1", "user"), version("2", "astra")]]
            if path.hasSuffix("docx") {
                reply["model"] = ["kind": "docx", "page": [String: Any](), "approximate": ["Text boxes are not placed."],
                                  "blocks": [["i": 1, "type": "p", "runs": [["t": "Revenue grew by twelve percent."]]]]]
            }
            if path.hasSuffix("log") {
                reply["model"] = ["kind": "text", "language": "plaintext", "text": "first line\nsecond line", "truncated": true]
                reply["versions"] = [version("1", "user")]
            }
            return reply
        }
        for width in [560.0, 380.0, 336.0] {
            for dark in [false, true] {
                for (scene, file) in [("review", memo), ("cut", log), ("damaged", broken)] {
                    let workspace = HelixWorkspace()
                    workspace.service = service
                    let tab = workspace.open(HelixDocumentAddress(path: file.path))
                    await tab.settled()
                    if scene == "cut" { await tab.showDataStudio(false) }
                    let window = host(HelixDocumentView(tab: tab, workspace: workspace, openLink: { _ in })
                        .background(Color.helixSidebar).environment(\.colorScheme, dark ? .dark : .light),
                        width: width, height: 560)
                    window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
                    if scene == "review" {
                        tab.edit([["at": "p=1", "text": "typed"]])
                        await tab.settled()
                    }
                    if scene == "cut" {
                        try await wait("cut page") { !tab.position.isEmpty }
                        tab.finding = true
                        tab.find("absent", step: 1)
                    }
                    try await Task.sleep(for: .milliseconds(1200))
                    try await snapshot(window.contentView!, to: output.appendingPathComponent(
                        "state-\(scene)-\(Int(width))-\(dark ? "dark" : "light").png"))
                    window.close()
                    tab.stop()
                }
            }
        }
    }

    static func render(_ folder: URL, into path: String) async throws {
        let output = URL(fileURLWithPath: path)
        try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
        let report = folder.appendingPathComponent("Quarterly report.pdf")
        pdf(report)
        let sheet = folder.appendingPathComponent("Budget.xlsx"), memo = folder.appendingPathComponent("Memo.docx")
        try Data("x".utf8).write(to: sheet)
        try Data("x".utf8).write(to: memo)
        let comments: [[String: Any]] = [
            ["id": "c", "at_place": "page=1&rect=0.1,0.2,0.5,0.03", "text": "Check this figure against the budget.",
             "quote": "Revenue grew by twelve percent", "state": "draft", "author": "user"]
        ]
        let service = Service()
        service.reply = { cmd, args in
            let path = args["path"] as? String ?? ""
            if cmd == "document.compare" {
                return ["differences": path.hasSuffix("xlsx") ? [["at": "cells=Data!B2", "change": "changed", "label": "Data!B2"]]
                        : [["at": "page=1&rect=0.1,0.25,0.6,0.03", "label": "Page 1"], ["at": "page=2", "label": "Page 2"]]]
            }
            var reply: [String: Any] = ["document": ["id": "d", "version": "2", "reviewed": "1", "editable": true],
                    "comments": path.hasSuffix("pdf") ? comments : [], "versions": [version("1", "user"), version("2", "astra")]]
            if path.hasSuffix("xlsx") {
                var cells: [String: Any] = [:]
                for (row, name) in ["Region", "North", "South", "East", "West"].enumerated() {
                    cells["A\(row + 1)"] = ["v": name, "t": "s", "text": name]
                    let value = row == 0 ? "Revenue" : "\(row * 1200)"
                    cells["B\(row + 1)"] = ["v": value, "t": "s", "text": value]
                }
                reply["model"] = ["kind": "xlsx", "styles": [[String: Any]](),
                                  "sheets": [["name": "Data", "rows": 5, "cols": 2, "cells": cells]]]
            }
            if path.hasSuffix("docx") {
                reply["model"] = ["kind": "docx", "page": [String: Any](), "approximate": ["Text boxes are not placed."], "blocks": [
                    ["i": 1, "type": "h", "level": 1, "runs": [["t": "Quarterly memo"]]],
                    ["i": 2, "type": "p", "runs": [["t": "Revenue grew by twelve percent while costs stayed flat. "], ["t": "Margins improved.", "b": true]]],
                    ["i": 3, "type": "li", "marker": "•", "runs": [["t": "North leads"]]]]]
                reply["versions"] = [version("1", "user")]
            }
            return reply
        }
        let chips = [
            HelixContext(path: report.path, title: report.lastPathComponent, at: "page=1",
                         quote: "Revenue grew by twelve percent while costs stayed flat"),
            HelixContext(url: "https://example.com/pricing", title: "Pricing", at: "text=Per seat")
        ]
        try await states(folder, output, service)
        for width in [1280.0, 540.0] {
            for dark in [false, true] {
                for scene in ["pdf", "sheet", "word", "start"] {
                    let broker = HelixBrowserBroker(store: .nonPersistent(), script: nil)
                    broker.workspace.service = service
                    if scene != "start" {
                        broker.add(nil, owner: nil)
                        let file = scene == "pdf" ? report : scene == "sheet" ? sheet : memo
                        broker.openDocument(HelixDocumentAddress(path: file.path))
                        broker.workspace.open(HelixDocumentAddress(path: folder.appendingPathComponent("plan.md").path),
                                              select: false)
                        await broker.workspace.selected?.settled()
                    } else {
                        broker.workspace.restore(from: folder.appendingPathComponent("state"))
                        broker.workspace.select(nil)
                        broker.add(nil, owner: nil)
                        broker.showBrowser()
                    }
                    let panel = HelixBrowserPanel(broker: broker)
                    let root = HStack(spacing: 0) {
                        if width > 800 {
                            VStack(alignment: .leading, spacing: 12) {
                                Spacer()
                                Text("Chat").foregroundStyle(Color.helixMuted)
                                HStack(spacing: 7) {
                                    ForEach(chips) { HelixContextChip(item: $0, open: {}, remove: {}) }
                                }
                            }
                            .padding(24).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottomLeading)
                            .background(Color.helixCanvas)
                            Color.helixLine.frame(width: 1)
                            panel.frame(width: 560)
                        } else {
                            panel
                        }
                    }
                    .font(.system(size: 13))
                    let window = NSWindow(contentRect: NSRect(x: -4000, y: -4000, width: width, height: 760),
                                          styleMask: [.borderless], backing: .buffered, defer: false)
                    window.isReleasedWhenClosed = false
                    window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
                    window.contentView = NSHostingView(rootView: root.environment(\.colorScheme, dark ? .dark : .light))
                    window.orderBack(nil)
                    try await Task.sleep(for: .milliseconds(1500))
                    let name = "\(scene)-\(Int(width))-\(dark ? "dark" : "light").png"
                    try await snapshot(window.contentView!, to: output.appendingPathComponent(name))
                    window.close()
                    for document in broker.workspace.documents { document.stop() }
                }
            }
        }
    }
}
