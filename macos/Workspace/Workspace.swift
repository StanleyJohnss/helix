import AppKit
import Combine
import SwiftUI
import WebKit

/// Order of the one strip that web pages and documents share.
enum HelixTabStrip {
    /// Keeps the known order, drops closed tabs and appends new ones.
    static func merge(_ order: [String], _ ids: [String]) -> [String] {
        let present = Set(ids)
        var result = order.filter(present.contains)
        let known = Set(result)
        result += ids.filter { !known.contains($0) }
        return result
    }

    /// The dragged tab takes the place of the one it is dropped on.
    static func move(_ order: [String], _ id: String, onto target: String) -> [String] {
        guard id != target, let from = order.firstIndex(of: id), let to = order.firstIndex(of: target) else { return order }
        var result = order
        result.remove(at: from)
        result.insert(id, at: to)
        return result
    }

    /// What becomes selected when `id` closes.
    static func neighbor(_ order: [String], closing id: String) -> String? {
        guard let index = order.firstIndex(of: id) else { return nil }
        if index + 1 < order.count { return order[index + 1] }
        return index > 0 ? order[index - 1] : nil
    }
}

/// Whether a tab Astra shows may take the place of what the user is looking at.
enum HelixShowRules {
    static let recent: TimeInterval = 8

    static func switches(presented: Bool, sameThread: Bool, typing: Bool, selecting: Bool, readingOther: Bool,
                         coversComposer: Bool) -> Bool {
        guard sameThread else { return false }
        if !presented { return !coversComposer }
        return !typing && !selecting && !readingOther
    }
}

struct HelixRecentDocument: Codable, Equatable, Identifiable {
    let path: String
    var at: Int64
    var id: String { path }
    var name: String { (path as NSString).lastPathComponent }
}

private struct HelixWorkspaceState: Codable {
    struct Tab: Codable {
        let path: String
        let index: Int
        let location: String
        var unsaved: String?
    }
    var tabs: [Tab]
    var selected: String?
    var recents: [HelixRecentDocument]
}

/// A comment being written. Typing changes `text` without redrawing anything.
final class HelixCommentDraft {
    var selection: HelixSelection
    var text = ""
    init(_ selection: HelixSelection) { self.selection = selection }
}

/// Document tabs beside the web tabs, and what the two share.
@MainActor final class HelixWorkspace: ObservableObject {
    @Published private(set) var documents: [HelixDocumentTab] = []
    /// Nil shows the current web tab.
    @Published private(set) var selected: HelixDocumentTab? {
        didSet { pagesChanged() }
    }
    var pagesChanged: () -> Void = {}
    var panelVisible = true {
        didSet {
            pages.keeps = panelVisible && limit == Self.liveLimit
            if panelVisible { spare() }
        }
    }
    @Published private(set) var order: [String] = []
    /// Tabs with something the user has not seen.
    @Published private(set) var fresh: Set<String> = []
    @Published private(set) var recents: [HelixRecentDocument] = []
    /// Draft comments on web pages, by address.
    @Published private(set) var webComments: [String: [HelixComment]] = [:]
    /// Comments being written on web pages, by address.
    @Published var webDrafts: [String: HelixCommentDraft] = [:]
    /// Half written changes to existing comments, by comment.
    var commentEdits: [String: String] = [:]
    /// Places asked for while the user was busy, shown when the tab is next chosen.
    private var waiting: [String: String] = [:]
    @Published var notice: String?

    var service: HelixDocumentService?
    var thread: () -> String? = { nil }
    var mediaRoot: URL?
    /// Puts a place in the message field.
    var ask: (HelixContext, HelixPicture?) -> Void = { _, _ in }
    /// Sends places with comments to Astra.
    var send: ([HelixContext]) async -> Bool = { _ in false }
    var composing: () -> Bool = { false }

    /// Last click, key or scroll in the panel.
    var touched: Date?
    var typing = false
    /// Last key that went to a web page in the panel.
    var keyed: Date?
    var clickedInside = false
    weak var anchor: NSView?

    private var file: URL?
    private var saving: Task<Void, Never>?
    /// Closed tabs whose last edit is still being saved.
    private var leaving: [HelixDocumentTab] = []

    static let recentLimit = 12
    /// How many tabs keep their views. Each web view is a process of its own.
    static let liveLimit = 12
    /// And how many while the Mac is short of memory.
    static let shortLimit = 6
    private(set) var limit = HelixWorkspace.liveLimit
    let pages = HelixViewerPages()
    private let memory = DispatchSource.makeMemoryPressureSource(eventMask: [.normal, .warning, .critical], queue: .main)
    /// Tabs by last use, oldest first.
    private var used: [HelixDocumentTab] = []
    private var trimming = false

    init() {
        memory.setEventHandler { [weak self] in
            MainActor.assumeIsolated {
                guard let self else { return }
                self.short(!self.memory.data.isDisjoint(with: [.warning, .critical]))
            }
        }
        memory.activate()
    }

    deinit { memory.cancel() }

    /// Fewer views and no spare while memory is short.
    func short(_ short: Bool) {
        limit = short ? Self.shortLimit : Self.liveLimit
        pages.keeps = !short && panelVisible
        pagesChanged()
        Task { await trim() }
    }

    // MARK: Tabs

    /// The service answers with canonical paths, so links and their targets are one file.
    private static func key(_ path: String) -> String { URL(fileURLWithPath: path).resolvingSymlinksInPath().path }

    func document(at path: String) -> HelixDocumentTab? {
        let key = Self.key(path)
        return documents.first { $0.kind != .embedded && ($0.path == path || Self.key($0.path) == key) }
    }

    /// Adds or reuses the tab showing an artifact. It is not kept across restarts.
    func show(artifact key: String, title: String, panel: () -> HelixEmbeddedPanel) {
        for tab in documents {
            if case .artifact(let id, _, _) = tab.embedded, id == key { return select(tab) }
        }
        show(.artifact(key: key, title: title, panel: panel()))
    }

    /// A file click in the transcript can retarget an already visible Changes tab.
    func showChanges(_ view: AnyView) {
        for tab in documents {
            if case .changes = tab.embedded {
                tab.embedded = .changes(view)
                return select(tab)
            }
        }
        show(.changes(view))
    }

    func show(_ item: HelixEmbeddedTab) {
        let tab = HelixDocumentTab(embedded: item)
        documents.append(tab)
        order.append(tab.id)
        select(tab)
    }

    private func make(_ path: String, location: String = "") -> HelixDocumentTab {
        let tab = HelixDocumentTab(path: path, location: location)
        tab.service = service
        tab.mediaRoot = mediaRoot
        tab.thread = { [weak self] in self?.thread() }
        tab.opened = { [weak self, weak tab] in
            guard let self, let tab, self.documents.contains(where: { $0 === tab }) else { return }
            if !self.used.contains(where: { $0 === tab }) { self.used.append(tab) }
            Task { await self.trim() }
        }
        // Refused text is written down at once.
        tab.watching.append(tab.$held.dropFirst().sink { [weak self] _ in Task { self?.save() } })
        // An accent dot marks a background tab Astra changed.
        tab.watching.append(tab.$review.dropFirst().sink { [weak self, weak tab] review in
            guard let self, let tab, review?.comparing == false, self.selected !== tab else { return }
            self.fresh.insert(tab.id)
        })
        return tab
    }

    /// Adds or reuses the tab for a file.
    @discardableResult
    func open(_ address: HelixDocumentAddress, select: Bool = true) -> HelixDocumentTab {
        let path = URL(fileURLWithPath: address.path).standardizedFileURL.path
        let tab = document(at: path) ?? {
            let tab = make(path, location: address.location)
            documents.append(tab)
            order.append(tab.id)
            return tab
        }()
        if select {
            waiting[tab.id] = nil
            tab.go(to: address.location, fromLink: true)
            self.select(tab)
        } else {
            if !address.location.isEmpty { waiting[tab.id] = address.location }
            fresh.insert(tab.id)
        }
        note(path)
        return tab
    }

    func select(_ tab: HelixDocumentTab?) {
        if selected !== tab {
            if let old = selected { Task { await old.commit() } }
            selected = tab
            if let tab, tab.load == .ready, tab.kind != .embedded { Task { await tab.refreshComments() } }
        }
        if let tab {
            touch(tab)
            fresh.remove(tab.id)
            tab.start()
            if let at = waiting.removeValue(forKey: tab.id) { tab.go(to: at, fromLink: true) }
        }
        save()
    }

    private func touch(_ tab: HelixDocumentTab) {
        tab.visits += 1
        used.removeAll { $0 === tab }
        used.append(tab)
        if let panel = tab.panel {
            panel.wake()
            Task { await trim() }
        }
    }

    /// Evicts the views of the tabs used longest ago. One that holds what can't
    /// be saved stays, however many there are.
    private func trim() async {
        guard !trimming else { return }
        trimming = true
        defer { trimming = false }
        var pinned: Set<String> = []
        // A 3D model frees its drawing memory by itself and has no web page to give back.
        while used.filter({ $0.hasPage }).count > limit,
              let tab = used.first(where: { $0.hasPage && $0 !== selected && !pinned.contains($0.id) }) {
            if let panel = tab.panel {
                if !panel.park() || tab.hasPage { pinned.insert(tab.id) }
                continue
            }
            if await !tab.park(while: { self.selected !== tab }) { pinned.insert(tab.id) }
        }
        spare()
    }

    /// A page waits only while there are page tabs for it to serve.
    private func spare() {
        if documents.contains(where: { $0.page is HelixPageViewer || $0.kept is HelixPageViewer.Saved }) { pages.prepare() }
        else { pages.drop() }
    }

    /// Web tabs take their place in the strip as they open.
    func added(_ id: String) { order.append(id) }
    func removed(_ id: String) {
        order.removeAll { $0 == id }
        fresh.remove(id)
    }

    func seen(_ id: String) { if fresh.contains(id) { fresh.remove(id) } }
    func mark(_ id: String) { fresh.insert(id) }

    /// The strip's ids, with the web tabs supplied by the browser.
    func strip(_ web: [String]) -> [String] { HelixTabStrip.merge(order, web + documents.map(\.id)) }

    func move(_ id: String, onto target: String, web: [String]) {
        order = HelixTabStrip.move(strip(web), id, onto: target)
        save()
    }

    /// Returns the id that should be selected next when the closed tab was.
    /// A tab holding refused text stays until the text is copied or discarded.
    @discardableResult
    func close(_ tab: HelixDocumentTab, web: [String]) -> String? {
        if tab.held != nil {
            keep(tab)
            return nil
        }
        let ids = strip(web)
        let next = HelixTabStrip.neighbor(ids, closing: tab.id)
        let index = ids.firstIndex(of: tab.id) ?? ids.count
        leaving.append(tab)
        Task {
            await tab.commit()
            leaving.removeAll { $0 === tab }
            guard tab.held != nil else {
                tab.stop()
                return save()
            }
            // The last edit was refused after the tab left the strip.
            if let other = document(at: tab.path) {
                other.recover(tab.unsaved)
                tab.stop()
                return keep(other)
            }
            documents.append(tab)
            order.insert(tab.id, at: min(index, order.count))
            keep(tab)
        }
        if tab.kind != .embedded { note(tab.path) }
        documents.removeAll { $0 === tab }
        used.removeAll { $0 === tab }
        order = ids.filter { $0 != tab.id }
        fresh.remove(tab.id)
        waiting[tab.id] = nil
        spare()
        if selected === tab {
            selected = documents.first { $0.id == next }
            selected.map(touch)
            selected?.start()
        }
        save()
        return next
    }

    private func keep(_ tab: HelixDocumentTab) {
        if tab.notice == nil { tab.notice = "Copy or discard your text before closing." }
        select(tab)
    }

    private func note(_ path: String) {
        let key = Self.key(path)
        recents.removeAll { Self.key($0.path) == key }
        recents.insert(HelixRecentDocument(path: path, at: Int64(Date().timeIntervalSince1970)), at: 0)
        recents = Array(recents.prefix(Self.recentLimit))
        save()
    }

    /// Merges what the service knows, including files Astra opened.
    func refreshRecents() async {
        guard let reply = try? await service?.send("document.recent", [:]) as? [String: Any] else { return }
        var merged = recents
        var known = Set(merged.map { Self.key($0.path) })
        for row in reply.rows("documents") where known.insert(Self.key(row.string("path"))).inserted {
            merged.append(HelixRecentDocument(path: row.string("path"), at: row.number("at")))
        }
        merged = Array(merged.sorted { $0.at > $1.at }.prefix(Self.recentLimit))
        if merged != recents { recents = merged }
    }

    // MARK: Persistence

    func refreshComments() {
        for tab in documents where tab.load == .ready && tab.kind != .embedded { Task { await tab.refreshComments() } }
    }

    var hasPages: Bool { !leaving.isEmpty || documents.contains { $0.page is HelixPageViewer } }

    /// Saves what is being typed in any open document.
    func commit() async {
        for tab in documents + leaving { await tab.commit() }
    }

    /// Restores the open documents and saves later changes under `root`.
    func restore(from root: URL) {
        mediaRoot = root
        file = root.appendingPathComponent("workspace.json")
        documents.forEach { $0.mediaRoot = root }
        guard let file, let data = try? Data(contentsOf: file),
              let state = try? JSONDecoder().decode(HelixWorkspaceState.self, from: data) else { return }
        recents = state.recents
        for item in state.tabs.sorted(by: { $0.index < $1.index }) where document(at: item.path) == nil {
            let tab = make(item.path, location: item.location)
            tab.recover(item.unsaved)
            documents.append(tab)
            order.insert(tab.id, at: min(item.index, order.count))
        }
        // DocumentView starts the file watcher and read when the panel actually appears.
        selected = state.selected.flatMap(document(at:))
    }

    private func save() {
        guard file != nil, saving == nil else { return }
        saving = Task {
            do { try await Task.sleep(for: .milliseconds(400)) } catch { return }
            saving = nil
            writeState()
        }
    }

    func flush() {
        saving?.cancel()
        saving = nil
        writeState()
        HelixPreferenceWrites.flush()
    }

    private func writeState() {
        guard let file else { return }
        // A closed tab comes back only with words that were not saved.
        let kept = documents + leaving.filter { tab in tab.unsaved != nil && document(at: tab.path) == nil }
        let tabs = kept.filter { $0.kind != .embedded }.map { tab in
            HelixWorkspaceState.Tab(path: tab.path, index: order.firstIndex(of: tab.id) ?? order.count, location: tab.location,
                                    unsaved: tab.unsaved)
        }
        let state = HelixWorkspaceState(tabs: tabs, selected: selected?.kind == .embedded ? nil : selected?.path, recents: recents)
        HelixPreferenceWrites.write(state, to: file, privateFile: true) { [weak self] saved in
            if !saved { self?.notice = "Helix couldn’t save the open tabs. Keep a copy of any unsaved text before quitting." }
        }
    }

    // MARK: Web comments

    func loadComments(url: String) async {
        guard !url.isEmpty, let reply = try? await service?.send("document.comments", ["url": url]) as? [String: Any]
        else { return }
        webComments[url] = reply.rows("comments").map(HelixComment.init)
    }

    func comment(url: String, title: String, _ op: String, _ extra: [String: Any] = [:]) async {
        guard let service else { return }
        var args = extra
        args["url"] = url
        args["title"] = title
        args["op"] = op
        args["thread"] = thread()
        do {
            if let reply = try await service.send("document.comment", args) as? [String: Any], reply["comments"] != nil {
                webComments[url] = reply.rows("comments").map(HelixComment.init)
            }
        } catch {
            notice = "Couldn’t save the comment. " + error.localizedDescription
        }
    }

    func isTyping(in window: NSWindow) -> Bool {
        guard hasFocus(in: window), let responder = window.firstResponder else { return false }
        if responder is NSText { return true }
        guard responder is WKWebView else { return false }
        // Viewer pages report their editors. Other pages only show that keys arrive.
        return selected?.keepsUndo(responder) == true
            || keyed.map { Date().timeIntervalSince($0) < HelixShowRules.recent } == true
    }

    /// The anchor is a sibling of the panel controls. Only use geometry when
    /// the responder is in this window and has a real frame.
    func contains(_ view: NSView, in window: NSWindow) -> Bool {
        guard let anchor, anchor.window === window, view.window === window, !view.bounds.isEmpty else { return false }
        return anchor.bounds.insetBy(dx: -1, dy: -1).contains(anchor.convert(view.bounds, from: view))
    }

    /// SwiftUI may leave the entire hosting view as first responder after a click.
    func hasFocus(in window: NSWindow) -> Bool {
        guard window.attachedSheet == nil, anchor?.window === window else { return false }
        if let view = window.firstResponder as? NSView {
            if contains(view, in: window) { return true }
            if view is NSControl || (view as? NSText)?.isEditable == true { return false }
        }
        return clickedInside
    }
}
