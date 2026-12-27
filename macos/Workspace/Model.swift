import AppKit
import Combine
import PDFKit
import SwiftUI
import WebKit

/// The service's `document.*` commands. A check injects its own replies.
@MainActor protocol HelixDocumentService: AnyObject {
    func send(_ cmd: String, _ args: [String: Any]) async throws -> Any
}

struct HelixVersion: Equatable, Identifiable {
    let id: String
    let at: Int64
    let author: String
    let note: String
    let digest: String

    init(_ value: [String: Any]) {
        id = value.string("id")
        at = value.number("at")
        author = value.string("author")
        note = value.string("note")
        digest = value.string("digest")
    }

    var authorName: String {
        switch author {
        case "astra": "Astra"
        case "user": "You"
        // Rebuilt from a kept copy after the history was lost.
        case "recovered": "Recovered"
        default: "Another app"
        }
    }
}

struct HelixComment: Equatable, Identifiable {
    struct Reply: Equatable {
        let author: String
        let text: String
    }

    let id: String
    let place: String
    let quote: String
    let text: String
    let author: String
    let state: String
    let replies: [Reply]

    init(_ value: [String: Any]) {
        id = value.string("id")
        place = value.string("at_place")
        quote = value.string("quote")
        text = value.string("text")
        author = value.string("author")
        state = value.string("state")
        replies = value.rows("replies").map { Reply(author: $0.string("author"), text: $0.string("text")) }
    }

    var draft: Bool { state == "draft" }
    var resolved: Bool { state == "resolved" }
    /// The shape the viewer page takes.
    var wire: [String: Any] { ["id": id, "at": place, "quote": quote, "text": text, "state": state, "count": replies.count] }
}

/// What the user has selected. The rect is in the content view's points from
/// its top left corner.
struct HelixSelection: Equatable {
    var at: String
    var text: String
    var rect: CGRect
    /// A solid model already has its rendered picture. Image and PDF selections
    /// only need their pixels if the user chooses Ask Astra.
    var image: Data?
    enum Area: Equatable {
        case image(CGRect)
        case pdf(PDFPage, CGRect)
    }
    var area: Area?
    var revision: Int?
}

typealias HelixPicture = @MainActor () async throws -> Data

/// What a viewer does on request. Content and marks reach it through the tab.
@MainActor protocol HelixDocumentViewer: AnyObject {
    func find(_ query: String, step: Int) async -> (count: Int, index: Int)
    func zoom(_ step: Int)
    func clearSelection()
    /// Applies an edit still being typed.
    func commit() async
    func close()
}

extension HelixDocumentViewer {
    func commit() async {}
    func close() {}
}

/// Astra's unreviewed work, or a comparison the user asked for.
struct HelixReview: Equatable {
    var base: String
    var differences: [[String: AnyHashable]] = []
    var index = 0
    var comparing = false
    /// The version the places belong to.
    var version = ""

    /// Others changed the file too after Astra's first change.
    var mixed = false

    var places: [String] { differences.map { $0["at"] as? String ?? "" } }

    /// The version before Astra's first change since the last review.
    static func base(versions: [HelixVersion], reviewed: String?) -> String? {
        let start = reviewed.flatMap { id in versions.firstIndex { $0.id == id } }.map { $0 + 1 } ?? 0
        guard start < versions.count,
              let first = versions[start...].firstIndex(where: { $0.author == "astra" }), first > 0,
              let current = versions.last, versions[first - 1].digest != current.digest else { return nil }
        return versions[first - 1].id
    }

    static func mixed(versions: [HelixVersion], base: String) -> Bool {
        guard let start = versions.firstIndex(where: { $0.id == base }) else { return false }
        return versions[(start + 1)...].contains { $0.author != "astra" }
    }
}

/// Keep the artifact model while allowing a hidden HTML view to relinquish
/// its WebKit process. Native artifact controls have no page to release.
typealias HelixEmbeddedPanel = (view: () -> AnyView, live: () -> Bool, wake: () -> Void, park: () -> Bool)

/// These tabs share selection and ordering with documents, but have no path to
/// watch, save in the recent files list or restore on a later launch.
@MainActor enum HelixEmbeddedTab: View {
    case artifact(key: String, title: String, panel: HelixEmbeddedPanel)
    case changes(AnyView)
    case terminal(HelixTerminalSession)

    var title: String {
        switch self {
        case .artifact(_, let title, _): title
        case .changes: "Changes"
        case .terminal: "Terminal"
        }
    }

    var help: String {
        if case .terminal(let session) = self { return session.directory }
        return title
    }

    var icon: String {
        switch self {
        case .artifact: "square.on.square"
        case .changes: "plus.forwardslash.minus"
        case .terminal: "terminal"
        }
    }

    var body: some View {
        switch self {
        case .artifact(_, _, let panel): panel.view()
        case .changes(let view): view
        case .terminal(let session): HelixTerminalView(session: session)
        }
    }
}

@MainActor final class HelixDocumentTab: ObservableObject, Identifiable {
    enum Load: Equatable { case loading, ready, missing, unreadable(String) }
    struct Reveal: Equatable { let at: String; let token: Int; let source: Bool }

    let id = UUID().uuidString.lowercased()
    let path: String
    let kind: HelixDocumentKind
    var url: URL { URL(fileURLWithPath: path) }
    var name: String { embedded?.title ?? url.lastPathComponent }
    @Published var embedded: HelixEmbeddedTab?
    var panel: HelixEmbeddedPanel? {
        if case .artifact(_, _, let panel) = embedded { return panel }
        return nil
    }
    var hasPage: Bool { page is HelixRetainedViewer || panel?.live() == true }

    @Published private(set) var load = Load.loading
    @Published private(set) var info: [String: Any] = [:]
    @Published private(set) var model: [String: Any]?
    @Published private(set) var comments: [HelixComment] = []
    @Published private(set) var versions: [HelixVersion] = []
    /// Grows whenever the content on screen is out of date.
    @Published private(set) var revision = 0
    @Published private(set) var review: HelixReview?
    @Published private(set) var reveal: Reveal?
    @Published var selection: HelixSelection?
    @Published var position = ""
    /// Where the reader is, restored after a reload or a restart.
    var location = ""
    @Published var notice: String?
    /// What the service says about a history it had to rebuild. It says so once.
    @Published var recovery: String?
    /// Edits the service refused because the file had moved on.
    @Published private(set) var held: [[String: Any]]?
    @Published var openComment: String?
    @Published private(set) var draft: HelixCommentDraft?
    @Published var finding = false {
        didSet {
            if !finding {
                query = ""
                findOrigin = nil
            }
        }
    }
    @Published private(set) var findRequest = 0
    private var findOrigin: HelixFocusTarget?
    @Published private(set) var found = ""
    @Published private(set) var source = false
    @Published var canEditSource = false
    @Published var thumbnails = false
    @Published private(set) var dataStudio = false
    var hasDataEditor: Bool { HelixDocumentKind.dataEditorTypes.contains(url.pathExtension.lowercased()) }
    /// Register the file in Recents once per tab, not once per window of rows.
    var openedData = false

    weak var viewer: HelixDocumentViewer?
    /// The tab's viewer, kept while another tab is shown.
    var page: HelixDocumentViewer?
    /// A live HTML form can hold unsaved input while its source is visible.
    var livePreview: HelixLiveHTML.Viewer?
    /// What an evicted viewer showed, for the next one.
    var kept: Any?
    /// Words in the find field.
    var query = ""
    /// A new viewer was made.
    var opened: () -> Void = {}
    /// The version of `model`, which the viewer page sends back with its edits.
    private(set) var shown = ""
    /// What the user's own edits made of a version the page may still show.
    private var own: [String: String] = [:]
    /// Edits that are on their way to the service.
    private var queued: [[[String: Any]]] = []
    private(set) var failures = 0
    /// Page loads handed out, and the last one that predates a failed save.
    private var loads = 0, barred = 0
    /// From a failed save until the file has been read again.
    private var blocked = false
    /// Requests are numbered, so an answer that others have overtaken is dropped.
    private var asked = 0, applied = 0
    /// New when pictures may have changed under the same name. No two tabs get
    /// the same one: a web view is handed on, and WebKit keeps pictures by address.
    private(set) var pictures = 0
    private static var readings = 0
    /// Raised each time the tab is chosen.
    var visits = 0
    /// Whether the viewer page has an open editor.
    var typing = false
    var service: HelixDocumentService?
    var thread: () -> String? = { nil }

    private var watcher: HelixFileWatcher?
    private var opening: Task<Void, Never>?
    private var edits: Task<Void, Never>?
    private var tokens = 0
    private var modified: Date?
    private(set) var undoStack: [String] = []
    private(set) var redoStack: [String] = []

    init(path: String, location: String = "") {
        self.path = path
        self.location = location
        kind = HelixDocumentKind(path: path)
        dataStudio = HelixDocumentKind.dataTypes.contains(url.pathExtension.lowercased())
    }

    init(embedded: HelixEmbeddedTab) {
        path = ""
        kind = .embedded
        self.embedded = embedded
        load = .ready
    }

    var version: String { info.string("version") }
    var editable: Bool { !dataStudio && info.flag("editable") }
    var approximate: [String] { model?.strings("approximate") ?? [] }
    var canUndo: Bool { !dataStudio && !undoStack.isEmpty }
    var canRedo: Bool { !dataStudio && !redoStack.isEmpty }

    /// Starts loading once. Views call this when the tab first appears.
    func start() {
        guard kind != .embedded, opening == nil else { return }
        watcher = HelixFileWatcher(path: path) { [weak self] in Task { await self?.diskChanged() } }
        opening = Task { await read() }
    }

    /// The viewer could not make sense of the file. A later change reads it again.
    func fail(_ reason: String) { load = .unreadable(reason) }

    /// What the workspace follows here. It ends with the tab.
    var watching: [AnyCancellable] = []

    func stop() {
        if case .terminal(let session) = embedded { session.close() }
        page?.close()
        page = nil
        livePreview?.close()
        livePreview = nil
        closeData()
        watcher?.stop()
        watcher = nil
        opening?.cancel()
        opening = nil
    }

    private func closeData() {
        guard openedData, let service else { return }
        openedData = false
        let path = path
        Task { _ = try? await service.send("document.data_close", ["path": path]) }
    }

    func settled() async {
        start()
        await opening?.value
        await edits?.value
    }

    /// A file link requests the source lines. A comment or a saved scroll
    /// position can refer to the same lines in Markdown preview.
    func go(to at: String, fromLink: Bool = false) {
        guard !at.isEmpty else { return }
        let lines = fromLink && HelixLocation(at).lines != nil
        if kind == .html && lines && !source {
            finding = false
            showHTMLSource(true)
        }
        location = at
        tokens += 1
        reveal = Reveal(at: at, token: tokens, source: lines)
    }

    func toggleHTMLSource() async {
        let showing = source
        if showing {
            await commit()
            guard unsaved == nil, source == showing else { return }
        }
        showHTMLSource(!showing)
    }

    private func showHTMLSource(_ enabled: Bool) {
        guard source != enabled else { return }
        selection = nil
        position = ""
        canEditSource = false
        source = enabled
    }

    private var needsModel: Bool { kind == .page }

    private func modificationDate() -> Date? {
        (try? FileManager.default.attributesOfItem(atPath: path))?[.modificationDate] as? Date
    }

    /// Only open a complete, versioned document when the user asks for the editor.
    /// Wait for the last edit to reach disk before switching back to the grid.
    func showDataStudio(_ enabled: Bool) async {
        guard hasDataEditor, dataStudio != enabled else { return }
        if enabled {
            await commit()
            guard held == nil, !dataStudio else { return }
            guard draft == nil else {
                notice = "Finish your comment before switching to Data Studio."
                return
            }
            dataStudio = true
        }
        await read(editor: !enabled)
    }

    private func resetDataView() {
        selection = nil
        finding = false
        openComment = nil
        position = ""
        location = ""
        reveal = nil
        kept = nil
    }

    /// Hand the composer a recipe so it can reserve the right draft before
    /// waiting for pixels. A replacement file must never supply an old crop.
    func picture(for selection: HelixSelection) -> HelixPicture? {
        if let image = selection.image { return { image } }
        guard let area = selection.area else { return nil }
        return { [self] in
            guard load == .ready, revision == selection.revision else { throw CocoaError(.fileReadUnknown) }
            let bytes: Data?
            switch area {
            case .image(let rect):
                let file = url, expected = modified
                bytes = await Task.detached(priority: .userInitiated) { () -> Data? in
                    func current() -> Bool {
                        let stamp = try? FileManager.default.attributesOfItem(atPath: file.path)[.modificationDate] as? Date
                        return stamp == expected
                    }
                    guard current() else { return nil }
                    let data = HelixPageViewer.crop(file, to: rect)
                    return current() ? data : nil
                }.value
            case let .pdf(page, rect):
                // Use a private page, including unlocked content and edited form fields.
                // PDFKit's live page belongs to its view on the main thread.
                guard let copy = page.copy() as? PDFPage else { throw CocoaError(.fileReadUnknown) }
                bytes = await Task.detached(priority: .userInitiated) { HelixPDFView.png(copy, rect) }.value
            }
            guard load == .ready, revision == selection.revision, let bytes else { throw CocoaError(.fileReadUnknown) }
            return bytes
        }
    }

    /// `own` marks the reading that follows the user's own save.
    func read(own saved: Bool = false, editor: Bool = false) async {
        var folder: ObjCBool = false
        guard FileManager.default.fileExists(atPath: path, isDirectory: &folder) else { load = .missing; return }
        guard !folder.boolValue, FileManager.default.isReadableFile(atPath: path) else {
            load = .unreadable(folder.boolValue ? "This is a folder." : "Helix doesn’t have permission to read this file.")
            return
        }
        modified = modificationDate()
        asked += 1
        let request = asked
        if dataStudio && !editor {
            // document.open and document.state both read and version the entire file.
            // The grid requests its first rows only once it has a page to show them in.
            if model != nil, model?.string("kind") != "data" { resetDataView() }
            applied = request
            model = ["kind": "data", "format": url.pathExtension.lowercased(), "name": name]
            shown = ""
            media = nil
            review = nil
            load = .ready
            revision += 1
            return
        }
        var failure: String?
        if let service {
            do {
                guard let reply = try await service.send("document.open", ["path": path]) as? [String: Any]
                else { throw CocoaError(.coderReadCorrupt) }
                // Kept even if the rest of this answer is dropped below.
                if let told = (reply["document"] as? [String: Any])?["notice"] as? String { recovery = told }
                // Words sent while this was read are missing from it. Their own saving reads again.
                if saved && queued.count > 1 { return }
                // A later request has already been answered.
                if request < applied { return }
                if editor {
                    guard reply["model"] is [String: Any] else {
                        notice = (reply["document"] as? [String: Any])?["reason"] as? String
                            ?? "Helix couldn’t open this file in the editor."
                        return
                    }
                    resetDataView()
                    closeData()
                    dataStudio = false
                }
                applied = request
                apply(reply)
                // Every page loaded until now may show words that were never saved.
                if blocked { (blocked, barred) = (false, loads) }
            } catch {
                failure = error.localizedDescription
            }
        }
        if editor && dataStudio {
            notice = failure ?? "Start Helix Service to open the editor."
            return
        }
        if kind == .image {
            model = ["kind": "image", "src": name, "name": name]
        }
        if needsModel && model == nil {
            load = .unreadable(failure ?? "Helix couldn’t read this file.")
            return
        }
        load = .ready
        if !saved {
            Self.readings += 1
            pictures = Self.readings
        }
        revision += 1
        await updateReview()
    }

    private func apply(_ reply: [String: Any]) {
        if let value = reply["document"] as? [String: Any] { info = value }
        if let value = reply["model"] as? [String: Any] {
            // The native 3D viewer reads its meshes and parameters from
            // document.solid. Only the version is needed here for edits.
            if kind != .solid {
                model = value
                media = reply["media"] as? String
            }
            shown = version
        }
        if reply["comments"] != nil { comments = reply.rows("comments").map(HelixComment.init) }
        if reply["versions"] != nil { versions = reply.rows("versions").map(HelixVersion.init) }
    }

    func diskChanged() async {
        await opening?.value
        // The user's own save also changes the file.
        await edits?.value
        guard FileManager.default.fileExists(atPath: path) else { load = .missing; return }
        if dataStudio || load != .ready { await read(); return }
        let date = modificationDate()
        asked += 1
        let request = asked
        guard let service, let reply = try? await service.send("document.state", ["path": path]) as? [String: Any] else {
            if date != modified { modified = date; revision += 1 }
            return
        }
        // Something was saved or read meanwhile, so this answer is out of date.
        if request < applied { return await diskChanged() }
        modified = date
        guard (reply["document"] as? [String: Any])?.string("version") != version else {
            // Nothing new. A reading still on its way brings the contents, so it stays due.
            apply(reply)
            if blocked { await reload() }
            return
        }
        applied = request
        // What is being typed belongs to the old version, so it goes first and is held.
        await commit()
        let before = version
        apply(reply)
        remember(before)
        await reload()
    }

    private func reload(own: Bool = false) async {
        selection = nil
        await read(own: own)
    }

    func settledEdits() async { await edits?.value }

    /// Applies what is being typed and waits until it is saved.
    func commit() async {
        await page?.commit()
        await edits?.value
    }

    private func remember(_ before: String) {
        guard !before.isEmpty, before != version else { return }
        if undoStack.last != before { undoStack.append(before) }
        redoStack = []
    }

    // MARK: Editing

    /// Numbers a load of the page, which sends the number back with its edits.
    func nextLoad() -> Int {
        loads += 1
        return loads
    }

    /// Whether ⌘Z belongs to the text being typed rather than to the file.
    func keepsUndo(_ responder: NSResponder?) -> Bool { responder is NSText || typing && responder is WKWebView }

    /// Edits run one after another. `version` is what the writer was looking at;
    /// only the user's own saved edits move it forward. After a failed save
    /// nothing is sent from a page that has not been loaded again: its places
    /// may count words that the file never got.
    func edit(_ changes: [[String: Any]], from version: String? = nil, load: Int? = nil) {
        guard !changes.isEmpty else { return }
        // A direct document edit has source addresses. A grid selection can be
        // filtered or sorted, and must never be interpreted as a source address.
        let openEditor = dataStudio && hasDataEditor && version == nil && load == nil
        let previous = edits, seen = version ?? shown, failed = failures
        queued.append(changes)
        edits = Task {
            await previous?.value
            if openEditor && dataStudio { await read(editor: true) }
            // The reading after the failure may have failed as well.
            if blocked { await reload() }
            if dataStudio || blocked || failed != failures || load.map({ $0 <= barred }) == true {
                hold(changes)
                if notice == nil { notice = "Your edit wasn’t saved. Your text is kept." }
            } else {
                await apply(changes, from: openEditor ? shown : seen)
            }
            queued.removeFirst()
        }
    }

    private func apply(_ changes: [[String: Any]], from seen: String) async {
        guard let service else { return }
        let base = own[seen] ?? seen
        var args: [String: Any] = ["path": path, "base": base, "changes": changes]
        args["thread"] = thread()
        do {
            guard let reply = try await service.send("document.edit", args) as? [String: Any]
            else { throw CocoaError(.coderReadCorrupt) }
            // Whatever was asked before this answer may not know of the edit.
            asked += 1
            applied = asked
            apply(reply)
            for (start, latest) in own where latest == base { own[start] = version }
            // A page may still show either of these, or have been loaded with the base.
            (own[seen], own[base]) = (version, version)
            remember(base)
            // The page already shows what is still on its way.
            if queued.count == 1 { await reload(own: true) }
        } catch {
            failures += 1
            blocked = true
            hold(changes)
            let moved = error.localizedDescription.contains("document changed")
            await reload()
            notice = moved ? "The file changed before your edit was saved. Your text is kept."
                : "Your edit wasn’t saved. " + error.localizedDescription
        }
    }

    private func hold(_ changes: [[String: Any]]) { held = (held ?? []) + changes }

    /// Everything typed that the file doesn't have yet, kept across a restart.
    var unsaved: String? {
        let changes = (held ?? []) + queued.flatMap { $0 }
        guard !changes.isEmpty, let data = try? JSONSerialization.data(withJSONObject: changes) else { return nil }
        return String(decoding: data, as: UTF8.self)
    }

    /// Takes back what a closed app had not saved.
    func recover(_ unsaved: String?) {
        guard let unsaved, let changes = try? JSONSerialization.jsonObject(with: Data(unsaved.utf8)) as? [[String: Any]],
              !changes.isEmpty else { return }
        hold(changes)
        notice = "Your edit wasn’t saved. Your text is kept."
    }

    /// What was held, to put on the clipboard. Cells come as rows of tabs, and
    /// a removal is described, so it is never empty.
    var heldText: String {
        (held ?? []).map { change in
            let place = HelixLocation(change["at"] as? String ?? "").label
            if let rows = change["values"] as? [[Any]], !rows.joined().allSatisfy({ $0 is NSNull }) {
                return rows.map { row in row.map { $0 is NSNull ? "" : "\($0)" }.joined(separator: "\t") }
                    .joined(separator: "\n")
            }
            if let value = change["text"] ?? change["formula"] ?? change["replace"] ?? change["value"],
               !(value is NSNull), !"\(value)".isEmpty { return "\(value)" }
            if let find = change["find"] as? String { return "Removed “\(find)”" }
            return (change["delete"] == nil ? "Cleared " : "Deleted ") + place
        }.joined(separator: "\n")
    }

    func discardHeld() {
        held = nil
        notice = nil
    }

    func undo() async { await step(undoing: true) }
    func redo() async { await step(undoing: false) }

    private func step(undoing: Bool) async {
        guard !dataStudio else { return }
        await commit()
        guard let target = undoing ? undoStack.last : redoStack.last else { return }
        let before = version
        guard await restore(target, record: false) else { return }
        if undoing {
            undoStack.removeLast()
            redoStack.append(before)
        } else {
            redoStack.removeLast()
            undoStack.append(before)
        }
    }

    /// Writes an earlier version as a new one.
    @discardableResult
    func restore(_ target: String, record: Bool = true) async -> Bool {
        guard let service else { return false }
        await commit()
        let before = version
        do {
            var args: [String: Any] = ["path": path, "base": before, "version": target]
            args["thread"] = thread()
            _ = try await service.send("document.restore", args)
        } catch {
            if error.localizedDescription.contains("document changed") {
                await diskChanged()
                notice = "The file changed just now, so nothing was restored. Try again."
            } else {
                notice = "Couldn’t restore that version. " + error.localizedDescription
            }
            return false
        }
        review = nil
        let kept = (undoStack, redoStack)
        await reload()
        if record { remember(before) } else { (undoStack, redoStack) = kept }
        return true
    }

    // MARK: Review

    private func updateReview() async {
        guard let base = HelixReview.base(versions: versions, reviewed: info["reviewed"] as? String) else {
            // The places of a comparison the user asked for move with every edit.
            if let shown = review, shown.comparing { await compare(from: shown.base, refreshing: true) } else { review = nil }
            return
        }
        await compare(from: base, comparing: false)
    }

    func compare(from base: String, comparing: Bool = true, refreshing: Bool = false) async {
        let current = version
        guard let service,
              let reply = try? await service.send("document.compare", ["path": path, "from": base]) as? [String: Any]
        else {
            if refreshing { review = nil } else if comparing { notice = "Couldn’t compare these versions." }
            return
        }
        let rows = reply.rows("differences").map { row in row.compactMapValues { $0 as? AnyHashable } }
        if rows.isEmpty {
            review = nil
            if comparing && !refreshing { notice = "That version has the same contents." }
            return
        }
        let index = refreshing ? min(review?.index ?? 0, rows.count - 1) : 0
        review = HelixReview(base: base, differences: rows, index: index, comparing: comparing,
                             version: reply["to"] as? String ?? current,
                             mixed: HelixReview.mixed(versions: versions, base: base))
    }

    func showChange(_ index: Int) {
        guard let count = review?.differences.count, count > 0 else { return }
        let next = (index % count + count) % count
        review?.index = next
        if let at = review?.places[next] { go(to: at) }
    }

    func changeSeen(_ index: Int) {
        if let count = review?.differences.count, (0..<count).contains(index) { review?.index = index }
    }

    func dismissReview() { review = nil }

    /// Takes back the difference the bar is showing.
    func revertChange() async {
        guard let review, review.differences.indices.contains(review.index),
              let change = review.differences[review.index]["revert"] as? [String: AnyHashable] else { return }
        await commit()
        // Its place counts what was in the file when the versions were compared.
        guard review.version == version else {
            notice = "The file changed, so nothing was undone. Look at the change again."
            return
        }
        edit([change], from: review.version)
    }

    func keep() async {
        guard let service else { return }
        // Only what the bar showed. Astra may write more meanwhile.
        let seen = review?.version ?? version
        do {
            _ = try await service.send("document.review", ["path": path, "version": seen])
            info["reviewed"] = seen
            review = nil
            if seen != version { await updateReview() }
        } catch {
            notice = "Couldn’t keep these changes. " + error.localizedDescription
        }
    }

    // MARK: Comments

    /// Starts a comment on a place. Words already typed move with it.
    func compose(_ selection: HelixSelection) {
        let next = HelixCommentDraft(selection)
        next.text = draft?.text ?? ""
        draft = next
    }

    func endComment() { draft = nil }

    func saveComment(_ text: String, on selection: HelixSelection) async {
        endComment()
        guard await !comment("add", ["at": selection.at, "quote": selection.text, "text": text]), draft == nil else { return }
        compose(selection)
        draft?.text = text
    }

    /// Whether the service took it.
    @discardableResult
    func comment(_ op: String, _ extra: [String: Any] = [:]) async -> Bool {
        guard let service else { return false }
        var args = extra
        args["path"] = path
        args["op"] = op
        args["thread"] = thread()
        do {
            if let reply = try await service.send("document.comment", args) as? [String: Any], reply["comments"] != nil {
                comments = reply.rows("comments").map(HelixComment.init)
            }
            return true
        } catch {
            notice = "Couldn’t save the comment. " + error.localizedDescription
            return false
        }
    }

    var drafts: [HelixComment] { comments.filter(\.draft) }

    /// Astra replies and message withdrawals change comments without touching the file.
    func refreshComments() async {
        guard !dataStudio else { return }
        guard let reply = try? await service?.send("document.comments", ["path": path]) as? [String: Any],
              reply["comments"] != nil else { return }
        let next = reply.rows("comments").map(HelixComment.init)
        if next != comments { comments = next }
    }

    func context(for comment: HelixComment) -> HelixContext {
        HelixContext(path: path, title: name, at: comment.place, quote: comment.quote,
                     comment: comment.text, commentID: comment.id)
    }

    // MARK: Find

    func openFind(in window: NSWindow?) {
        if !finding && !dataStudio { findOrigin = HelixFocusTarget(in: window) }
        finding = true
        findRequest &+= 1
    }

    func closeFind() {
        let previous = findOrigin
        find("", step: 1)
        finding = false
        DispatchQueue.main.async { [weak self] in
            if self?.finding == false { previous?.restore() }
        }
    }

    /// A live page and its source share a search field but have different matches.
    func refreshFind(in viewer: HelixDocumentViewer) {
        if self.viewer === viewer && finding && !query.isEmpty { find(query, step: 1) }
    }

    /// The latest words asked for. Answers for earlier ones are dropped.
    private var wanted = ""

    func find(_ query: String, step: Int) {
        guard let viewer else { return }
        wanted = query
        Task {
            let result = await viewer.find(query, step: step)
            guard wanted == query, self.viewer === viewer else { return }
            if query.isEmpty { found = "" } else { setFound(count: result.count, index: result.index) }
        }
    }

    /// `index` counts from 1. A long sheet reports again as rows arrive.
    /// A negative count means there is a match but no telling how many.
    func setFound(count: Int, index: Int) {
        let text = count < 0 ? "Found" : count == 0 ? "No matches" : index == 0 ? "\(count) matches" : "\(index) of \(count)"
        found = model?.flag("truncated") == true ? "\(text) in the shown part" : text
    }

    /// Cell windows the page asks for while scrolling.
    func cells(sheet: String, from: Int, to: Int) async -> [String: Any]? {
        try? await service?.send("document.cells", ["path": path, "sheet": sheet, "from": from, "to": to]) as? [String: Any]
    }

    var mediaFolder: URL? {
        if let media { return URL(fileURLWithPath: media, isDirectory: true) }
        let id = info.string("id")
        guard !id.isEmpty, !id.contains("/"), id != "..", let root = mediaRoot else { return nil }
        return root.appendingPathComponent("documents/\(id)/media", isDirectory: true)
    }
    var mediaRoot: URL?
    private var media: String?
}
