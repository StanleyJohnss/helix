import AppKit
import PDFKit
import SwiftUI
import WebKit

@MainActor private final class Service: HelixDocumentService {
    var calls: [(cmd: String, args: [String: Any])] = []
    var reply: (String, [String: Any]) throws -> Any = { _, _ in [String: Any]() }
    func send(_ cmd: String, _ args: [String: Any]) async throws -> Any {
        calls.append((cmd, args))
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

    static func wait(_ message: String, line: Int = #line, _ done: () async -> Bool) async throws {
        for _ in 0..<200 {
            if await done() { return }
            try await Task.sleep(for: .milliseconds(25))
        }
        throw Failure(errorDescription: "Line \(line): \(message)")
    }

    static func main() {
        NSApplication.shared.setActivationPolicy(.accessory)
        Task {
            do {
                let folder = FileManager.default.temporaryDirectory
                    .appendingPathComponent("helix-workspace-" + UUID().uuidString)
                try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
                defer { try? FileManager.default.removeItem(at: folder) }
                try addresses()
                try rules()
                try await model(folder)
                try await documents(folder)
                try await panel(folder)
                try media(folder)
                try await viewer(folder)
                try await web()
                try await paged(folder)
                try entries(folder)
                try await interface(folder)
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
        try require(HelixDocumentAddress.inCode("/Users/x/report.pdf") != nil
                    && HelixDocumentAddress.inCode("~/notes/a.md:3") != nil, "code path")
        for code in ["/usr/bin/env", "a/b.txt", "/model", "// comment.swift", "/tmp/a.txt and more"] {
            try require(HelixDocumentAddress.inCode(code) == nil, "linked code " + code)
        }

        let cells = HelixLocation("cells=R&D!B2&text=a&b=c&page=9")
        try require(cells.values["cells"] == "R&D!B2" && cells.text == "a&b=c&page=9" && cells.page == nil, "location parts")
        try require(HelixLocation("page=3&rect=0.1,0.2,0.5,0.9").rect == CGRect(x: 0.1, y: 0.2, width: 0.5, height: 0.8), "rect")
        try require(HelixLocation("rect=1,0,1,1").rect == nil && HelixLocation("page=0").page == nil, "bad location")
        try require(HelixLocation("line=10-20").lines == 10...20, "lines")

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
            case "document.restore": advance("user")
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
        try require(broker.workspace.selected == nil && broker.current === second, "an agent's new tab comes up")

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

    fileprivate static func page(_ folder: URL, _ name: String, _ model: [String: Any]) async throws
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
        let tab = workspace.open(HelixDocumentAddress(path: file.path))
        await tab.settled()
        let window = host(HelixDocumentView(tab: tab, workspace: workspace, openLink: { _ in }))
        try await wait("\(name): the viewer page did not load") { !tab.position.isEmpty }
        guard let web = find(WKWebView.self, in: window.contentView!) else { throw Failure(errorDescription: "No web view") }
        return (tab, service, window, web)
    }

    static func viewer(_ folder: URL) async throws {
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
        tab.go(to: "line=290")
        try await wait("show") { (try? await run(web, "return document.getElementById('stage').scrollTop > 4600")) as? Bool == true }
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
        // One web view per tab: it survives its view, with the scroll in place.
        let held = web
        window.contentView = NSView()
        window.close()
        let workspace = HelixWorkspace()
        window = host(HelixDocumentView(tab: tab, workspace: workspace, openLink: { _ in }))
        try await wait("web view reuse") { find(WKWebView.self, in: window.contentView!) === held }
        try require(try await run(held, "return document.getElementById('stage').scrollTop > 4600") as? Bool == true, "kept scroll")
        window.close()
        tab.stop()

        // Markdown renders, and a restored position does not switch it to source.
        (tab, service, window, web) = try await page(folder, "a.md",
            ["kind": "text", "markdown": true, "text": "# Title\n\nSome **bold** words.\n"])
        try require(try await run(web, "return document.querySelector('article.markdown h1')?.textContent") as? String == "Title", "markdown")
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
        let board = NSPasteboard.general
        let previous = board.string(forType: .string)
        defer {
            board.clearContents()
            if let previous { board.setString(previous, forType: .string) }
        }
        board.clearContents()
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
        NSApp.sendAction(Selector(("copy:")), to: web, from: nil)
        try await wait("copy") { board.string(forType: .string)?.isEmpty == false }
        board.clearContents()
        board.setString("1\t2\n3\t4", forType: .string)
        let before = service.changes.count
        NSApp.sendAction(Selector(("paste:")), to: web, from: nil)
        try await wait("paste") { service.changes.count > before }
        try require((service.changes.last?["values"] as? [[Any]])?.count == 2, "pasted \(String(describing: service.changes.last))")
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
        try typed("file:///tmp/a b.pdf#page=2", "/tmp/a b.pdf", "page=2")
        try typed("file://localhost/tmp/a", "/tmp/a")
        try typed(named.path, named.path)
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
            <script>const apple = 1</script>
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
        for _ in 0..<2 { workspace.show(artifact: "a-1", title: "Plan") { built += 1; return { AnyView(EmptyView()) } } }
        workspace.flush()
        let again = HelixWorkspace()
        again.restore(from: store)
        try require(built == 1 && workspace.documents.count == 1 && workspace.selected?.name == "Plan"
                    && again.documents.isEmpty && workspace.recents.isEmpty, "artifact tab")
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
    }

    // MARK: Renders

    static func pdf(_ url: URL) {
        let data = NSMutableData()
        var box = CGRect(x: 0, y: 0, width: 612, height: 792)
        let context = CGContext(consumer: CGDataConsumer(data: data)!, mediaBox: &box, nil)!
        for page in 1...3 {
            context.beginPDFPage(nil)
            NSGraphicsContext.current = NSGraphicsContext(cgContext: context, flipped: false)
            ("Quarterly report, page \(page)" as NSString).draw(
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
