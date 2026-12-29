import AppKit
import Combine
import SwiftUI
import WebKit

@MainActor
final class HelixBrowserBroker: NSObject, ObservableObject {
    static let shared = HelixBrowserBroker()
    static var help: [String: Any] {
        guard let url = Bundle.main.url(forResource: "HelixBrowserHelp", withExtension: "json"),
              let data = try? Data(contentsOf: url),
              let value = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return [:] }
        return value
    }

    let personal = HelixPersonalTab()
    let workspace = HelixWorkspace()
    private var mac: HelixMacControl?
    // The main window observes the broker even in sessions without a browser.
    private lazy var store: WKWebsiteDataStore = {
        #if HELIX_UI_TESTING
        return .nonPersistent()
        #else
        return WKWebsiteDataStore(forIdentifier: UUID(uuidString: "c3dc13c2-2dc5-4ac2-bc89-116a45630cd5")!)
        #endif
    }()
    private lazy var script: String? = {
        let source = Bundle.main.url(forResource: "page", withExtension: "js", subdirectory: "HelixTab")
        return source.flatMap { try? String(contentsOf: $0, encoding: .utf8) }
    }()

    @Published private(set) var isPresented = false {
        didSet {
            updatePages()
        }
    }
    private var generation = UUID()
    // The main window observes this broker. Repeated actions on the same
    // surface leave the control indicator unchanged unless a page is opening.
    private var executing: (owner: String, surface: String, action: String, passive: Bool)? {
        willSet {
            guard let operation = newValue ?? executing, !operation.passive else { return }
            if operation.surface != ownedSurface || operation.action == "open" {
                objectWillChange.send()
            }
        }
    }
    private var ownedSurface: String?
    @Published private(set) var owner: String?
    @Published private(set) var paused = false
    @Published private(set) var clearing = false
    @Published private(set) var tabs: [HelixWebTab] = []
    @Published private(set) var current: HelixWebTab? {
        didSet {
            if oldValue !== current { oldValue?.display(false) }
            updatePages()
        }
    }

    private func updatePages() {
        let visible = isPresented && NSApp?.isHidden != true
        if workspace.panelVisible != visible { workspace.panelVisible = visible }
        current?.display(visible && workspace.selected == nil)
        // SwiftUI detaches the former view after the selection changes.
        Task { [weak self] in self?.trimPages() }
    }

    private func trimPages() {
        let resident = tabs.filter { $0.owner == nil && $0.resident }
        var excess = resident.count - workspace.limit
        guard excess > 0 else { return }
        for tab in resident.sorted(by: { $0.lastUse < $1.lastUse }) where tab !== current {
            if tab.park() { excess -= 1 }
            if excess == 0 { break }
        }
    }

    // The user's web pages and documents never compete with the task for
    // selection, first responder or the size of the viewport.
    @Published private(set) var agentTabs: [HelixWebTab] = []
    @Published private(set) var agentTab: HelixWebTab?
    private var agentWindow: HelixAgentWindow?
    private var appearanceUpdates: AnyCancellable?

    /// The task window has its own SwiftUI root. Refresh its chrome after
    /// the new palette is installed, keeping the same web view and focus.
    func observeAppearance(_ appearance: HelixAppearance) {
        appearanceUpdates = appearance.objectWillChange.receive(on: DispatchQueue.main).sink { [weak self] in
            guard let self, let window = agentWindow, window.contentView != nil else { return }
            guard let tab = agentTab else { return window.showWaitingPage() }
            objectWillChange.send()
            tab.objectWillChange.send()
            tab.pointer?.refreshTint()
        }
    }

    private var activeSurface: String? {
        if let executing, !executing.passive { return executing.surface }
        return ownedSurface
    }

    var controlOwner: String? {
        if let executing, !executing.passive { return executing.owner }
        return owner
    }
    var hasControl: Bool { controlOwner != nil }
    var controllingBrowser: Bool { activeSurface == "browser" }

    var state: String {
        if paused { return "Control paused" }
        if executing?.surface == "browser" && executing?.action == "open" { return "Opening a page" }
        guard let activeSurface else { return "You’re in control" }
        return activeSurface == "mac" ? "Using Mac controls" : "Using the browser"
    }

    #if HELIX_UI_TESTING
    convenience init(store: WKWebsiteDataStore, script: String?) {
        self.init()
        self.store = store
        self.script = script
    }
    #endif

    private override init() {
        super.init()
        for event in [NSApplication.didHideNotification, NSApplication.didUnhideNotification] {
            NotificationCenter.default.addObserver(self, selector: #selector(visibilityChanged(_:)), name: event, object: nil)
        }
        workspace.panelVisible = false
        workspace.pagesChanged = { [weak self] in self?.updatePages() }
        let events = NSWorkspace.shared.notificationCenter
        for name in [NSWorkspace.sessionDidResignActiveNotification, NSWorkspace.screensDidSleepNotification] {
            events.addObserver(self, selector: #selector(sessionLost), name: name, object: nil)
        }
    }

    @objc private func visibilityChanged(_ note: Notification) { updatePages() }

    @objc private func sessionLost() {
        suspendInput()
    }

    func toggle() {
        if isPresented { hideBrowser() } else { showBrowser() }
    }

    func showBrowser() {
        guard !clearing else { return }
        if current == nil {
            if workspace.documents.isEmpty { add(nil, owner: nil) }
            else if workspace.selected == nil { workspace.select(workspace.documents.last) }
        }
        isPresented = true
        // Only an explicit user action can bring the main window forward.
        NotificationCenter.default.post(name: Notification.Name("HelixRevealBrowserPanel"), object: self)
    }

    func hideBrowser() {
        guard isPresented else { return }
        isPresented = false
        current?.dismissPicker()
    }

    func mainWindowClosed() {
        if activeSurface != "browser" { suspendInput() }
        hideBrowser()
    }

    private let media = HelixWebMedia()
    var agentMediaPaused: Bool {
        get { media.paused }
        set {
            // WebKit counts suspension requests. Match every pause with one resume.
            guard media.paused != newValue else { return }
            media.paused = newValue
            for tab in agentTabs { media.apply(to: tab.web) }
        }
    }

    private func taskWindow() -> HelixAgentWindow {
        if let agentWindow { return agentWindow }
        let window = HelixAgentWindow()
        agentWindow = window
        return window
    }

    func watchBrowser() {
        guard !clearing else { return }
        let window = taskWindow()
        if agentTab == nil { window.showWaitingPage() }
        if window.isMiniaturized { window.deminiaturize(nil) }
        window.makeKeyAndOrderFront(nil)
    }

    private func mounted(_ tab: HelixWebTab) -> Bool {
        guard let window = agentWindow, agentTab === tab, tab.web.window === window,
              window.attachedSheet == nil, !tab.web.bounds.isEmpty else { return false }
        return true
    }

    private func visible(_ tab: HelixWebTab) -> Bool {
        guard let window = tab.web.window, window.isVisible, !window.isMiniaturized, !NSApp.isHidden,
              window.attachedSheet == nil, !tab.web.isHiddenOrHasHiddenAncestor,
              !tab.web.visibleRect.isEmpty else { return false }
        return mounted(tab) || (isPresented && current === tab && workspace.selected == nil)
    }

    func open(_ url: URL) {
        guard !clearing, let validated = HelixBrowserSafety.webURL(url.absoluteString) else { return }
        _ = add(validated, owner: nil)
        showBrowser()
    }

    // MARK: Documents

    /// Consume only the blank tab from which the user picked a destination.
    /// Cancelling a file dialog leaves its query and position intact.
    func useStartPage(_ open: () -> Void) {
        let start = workspace.selected == nil && current?.isStartPage == true ? current : nil
        let order = strip
        open()
        guard let start, let selected = workspace.selected, tabs.contains(start) else { return }
        if !order.contains(selected.id) {
            workspace.move(selected.id, onto: start.id, web: tabs.map(\.id))
        }
        close(start)
    }

    func openTerminal(in directory: String?) {
        guard !clearing else { return }
        let folder: String
        if let directory {
            folder = directory
        } else {
            // A new standalone chat has no private folder until its first run.
            let picker = NSOpenPanel()
            picker.canChooseFiles = false
            picker.canChooseDirectories = true
            picker.prompt = "Open Terminal"
            guard picker.runModal() == .OK, let url = picker.url else { return }
            folder = url.path
        }
        useStartPage {
            workspace.show(.terminal(HelixTerminalSession(directory: folder)))
            showBrowser()
        }
    }

    /// The user opening a file, from anywhere in the app.
    func openDocument(_ address: HelixDocumentAddress) {
        guard !clearing else { return }
        workspace.open(address)
        workspace.clickedInside = true
        showBrowser()
    }

    /// An artifact beside the chat. `content` is built only for a new tab.
    func openArtifact(key: String, title: String, content: () -> HelixEmbeddedPanel) {
        guard !clearing else { return }
        workspace.show(artifact: key, title: title, panel: content)
        showBrowser()
    }

    func chooseFile() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = true
        guard panel.runModal() == .OK else { return }
        for url in panel.urls { openDocument(HelixDocumentAddress(path: url.path)) }
    }

    /// The user following a place: a chip, a link or a comment.
    func openPlace(_ place: HelixContext) {
        if let path = place.path { openDocument(HelixDocumentAddress(path: path, location: place.at)); return }
        guard let raw = place.url, let url = HelixBrowserSafety.webURL(raw) else { return }
        if let tab = tabs.first(where: { $0.shown == url.absoluteString && $0.failed == nil }) {
            select(tab)
            showBrowser()
        } else {
            open(url)
        }
        if let quote = place.quote ?? HelixLocation(place.at).text, let tab = current { reveal(quote, in: tab) }
    }

    private func reveal(_ quote: String, in tab: HelixWebTab) {
        tab.whenPageReady { [weak tab] ready in
            if ready { tab?.marks.reveal(quote) }
        }
    }

    /// Links that may open from a document or a page.
    func openLink(_ url: URL) {
        if let address = HelixDocumentAddress(url: url), url.scheme != "file" { openDocument(address) }
        else { open(url) }
    }

    /// Ids in the order of the shared strip.
    var strip: [String] { workspace.strip(tabs.map(\.id)) }

    /// Astra asks to show a file or page. It takes no lease and never steals
    /// the view from a user who is busy in it.
    private func show(_ request: [String: Any]) -> [String: Any] {
        guard request["action"] as? String == "show", !clearing else {
            return ["ok": false, "error": "The panel can’t show this now."]
        }
        let at = request["at"] as? String ?? ""
        let thread = request["thread"] as? String
        let web = (request["url"] as? String).flatMap(HelixBrowserSafety.webURL)
        var address = (request["path"] as? String).flatMap { $0.hasPrefix("/") ? HelixDocumentAddress(path: $0) : nil }
        if address == nil, web == nil, let raw = request["url"] as? String { address = HelixDocumentAddress(text: raw) }
        guard address != nil || web != nil else { return ["ok": false, "error": "Give an absolute path or a web address."] }
        if !at.isEmpty { address?.location = at }

        let window = workspace.anchor?.window ?? NSApp.mainWindow
        let existing = address.flatMap { workspace.document(at: $0.path)?.id }
            ?? tabs.first { $0.shown == web?.absoluteString && $0.failed == nil }?.id
        let front = workspace.selected?.id ?? current?.id
        let selecting = workspace.selected.map { $0.selection != nil } ?? (current?.marks.selection != nil)
        let recent = workspace.touched.map { Date().timeIntervalSince($0) < HelixShowRules.recent } == true
        let typing = window.map { isPresented && workspace.isTyping(in: $0) } == true
        // A narrow window lays the panel over the chat and its editor.
        let covers = window.map { $0.contentLayoutRect.width < 888 } == true && workspace.composing()
        let switches = HelixShowRules.switches(
            presented: isPresented, sameThread: thread == nil || thread == workspace.thread(), typing: typing,
            selecting: isPresented && selecting, readingOther: isPresented && recent && front != nil && front != existing,
            coversComposer: covers)

        let id: String
        if let address {
            id = workspace.open(address, select: switches).id
        } else {
            let tab = tabs.first { $0.shown == web!.absoluteString && $0.failed == nil }
                ?? add(web, owner: nil, select: switches)
            if switches { select(tab) }
            id = tab.id
            // A page the user is busy in is not scrolled under them.
            if let quote = HelixLocation(at).text, switches || current !== tab { reveal(quote, in: tab) }
        }
        if switches {
            workspace.seen(id)
            if !isPresented { isPresented = true }
        } else {
            workspace.mark(id)
        }
        if let note = request["note"] as? String, !note.isEmpty, switches { workspace.notice = String(note.prefix(300)) }
        return ["ok": true, "shown": switches, "tab": id]
    }

    @discardableResult
    func add(_ url: URL?, owner: String?, popup: WKWebViewConfiguration? = nil, select: Bool = true,
             inViewer: Bool = false) -> HelixWebTab {
        let tab = HelixWebTab(store: store, owner: owner, script: script, popup: popup)
        tab.loaded = { [weak self] in self?.trimPages() }
        tab.isSelected = { [weak self, weak tab] in
            guard let self, let tab else { return false }
            return self.agentTab === tab || (self.isPresented && self.current === tab && self.workspace.selected == nil)
        }
        tab.openFile = { [weak self] file in self?.openDocument(HelixDocumentAddress(path: file.path)) }
        tab.newPage = { [weak self, weak tab] config in
            guard let self, let tab, !self.clearing, self.mounted(tab) || self.visible(tab) else { return nil }
            let task = tab.owner == self.controlOwner ? tab.owner : nil
            // A popup after handoff belongs to the user. Keep it with its
            // opener without bringing the chat to the current Space.
            return self.add(nil, owner: task, popup: config, inViewer: self.agentTab === tab).web
        }
        if popup != nil {
            tab.closePopup = { [weak self, weak tab] in
                guard let self, let tab, self.tabs.contains(tab) || self.agentTabs.contains(tab) else { return }
                self.close(tab)
            }
        }
        if owner != nil || inViewer {
            if agentMediaPaused { media.apply(to: tab.web) }
            agentTabs.append(tab)
            selectAgentTab(tab)
        } else {
            tabs.append(tab)
            workspace.added(tab.id)
            if select || current == nil {
                current = tab
                if select { workspace.select(nil) }
            } else { tab.display(false) }
        }
        if let url { tab.load(url) }
        return tab
    }

    func close(_ tab: HelixWebTab) {
        tab.stop()
        if agentTabs.contains(tab) {
            agentTabs.removeAll { $0 === tab }
            if agentTab === tab { selectAgentTab(agentTabs.last) }
            return
        }
        tabs.removeAll { $0 === tab }
        if current === tab { current = tabs.last }
        workspace.removed(tab.id)
        if tabs.isEmpty {
            if !workspace.documents.isEmpty {
                if workspace.selected == nil { workspace.select(workspace.documents.last) }
            } else { hideBrowser() }
        }
    }

    /// Closing by the user, for either kind of tab.
    func close(_ document: HelixDocumentTab) {
        let showing = workspace.selected === document
        let next = workspace.close(document, web: tabs.map(\.id))
        if showing, workspace.selected == nil {
            if let tab = tabs.first(where: { $0.id == next }) ?? current { select(tab) }
        }
        if tabs.isEmpty && workspace.documents.isEmpty { hideBrowser() }
    }

    func select(_ tab: HelixWebTab) {
        if current !== tab { current = tab }
        workspace.seen(tab.id)
        if workspace.selected != nil { workspace.select(nil) }
    }

    func selectAgentTab(_ tab: HelixWebTab?) {
        guard agentTab !== tab else { return }
        agentTab?.pointer?.dismiss()
        agentTab = tab
        guard let tab else {
            // Keep the window on the desktop the user chose between tasks.
            if let window = agentWindow {
                if window.isVisible || window.isMiniaturized { window.showWaitingPage() }
                else { window.contentView = nil }
            }
            return
        }
        taskWindow().display(tab, broker: self)
    }

    func manual(_ tab: HelixWebTab) {
        if agentTab === tab && controllingBrowser { handoff() }
    }

    func hasBrowserFocus(in window: NSWindow) -> Bool {
        let panel = isPresented && workspace.selected == nil ? current : nil
        guard let tab = window === agentWindow ? agentTab : panel, window.attachedSheet == nil,
              let responder = window.firstResponder as? NSView else { return false }
        if tab.resident, tab.web.window === window,
           responder === tab.web || responder.isDescendant(of: tab.web) { return true }
        // A toolbar button can own the keyboard before the user has clicked in the panel.
        // The last mouse event alone is not evidence that Command-W belongs to this tab.
        if window !== agentWindow, responder is NSControl, workspace.contains(responder, in: window) { return true }
        guard let editor = responder as? NSTextView, editor.isFieldEditor,
              let field = editor.delegate as? NSTextField, let area = tab.addressArea,
              area.window === window, field.window === window else { return false }
        return field.convert(field.bounds, to: area).intersects(area.bounds)
    }

    @discardableResult
    func closeFocusedTab(in window: NSWindow) -> Bool {
        if isPresented, let document = workspace.selected, workspace.hasFocus(in: window) {
            close(document)
            return true
        }
        guard window !== agentWindow, isPresented, let tab = current,
              hasBrowserFocus(in: window) || workspace.hasFocus(in: window) else { return false }
        close(tab)
        return true
    }

    func clearProfile() async {
        guard !clearing else { return }
        clearing = true
        defer { clearing = false }
        if activeSurface == "browser" { suspendInput() }
        for tab in tabs { tab.stop() }
        for tab in agentTabs { tab.stop() }
        agentTabs.removeAll()
        selectAgentTab(nil)
        agentWindow?.orderOut(nil)
        agentWindow?.contentView = nil
        agentWindow = nil
        current = nil
        tabs.removeAll()
        hideBrowser()
        await store.removeData(ofTypes: WKWebsiteDataStore.allWebsiteDataTypes(), modifiedSince: .distantPast)
    }

    @discardableResult
    func handoffBrowserIfActive() -> Bool {
        guard activeSurface == "browser" || activeSurface == "personal" else { return false }
        return handoffIfActive()
    }

    func handoff() { handoffIfActive() }

    @discardableResult
    func handoffIfActive() -> Bool {
        guard let controller = controlOwner else { return false }
        stopTabs(owner: controller)
        suspendInput()
        paused = true
        return true
    }

    func resume() {
        paused = false
    }

    // A lost session invalidates outstanding handles. Only a manual
    // handoff requires Resume Control, and only in this interface session.
    func suspendInput() {
        guard owner != nil || executing != nil else { return }
        generation = UUID()
        mac?.reset()
        agentTab?.pointer?.dismiss()
        // Only an in-flight reply needs to be interrupted. An idle Chrome
        // attachment belongs to the user and can serve the next request.
        if executing?.surface == "personal" { personal.disconnect() }
        // A script can open a popup, changing the selected tab while it runs.
        if let executing, executing.action == "js" {
            for tab in agentTabs where tab.owner == executing.owner { tab.cancelJavaScript() }
        }
        executing = nil
        ownedSurface = nil
        owner = nil
    }

    func cancel(owner: String) {
        stopTabs(owner: owner)
        guard self.owner == owner || executing?.owner == owner else { return }
        suspendInput()
    }

    private func stopTabs(owner: String) {
        for tab in agentTabs where tab.owner == owner { tab.stop() }
    }

    func execute(_ request: [String: Any]) async -> [String: Any] {
        if request["surface"] as? String == "workspace" { return show(request) }
        guard let caller = request["owner"] as? String, !caller.isEmpty,
              let action = request["action"] as? String,
              let surface = request["surface"] as? String, ["browser", "personal", "mac"].contains(surface)
            else { return ["ok": false, "error": "Missing task, action or target."] }
        #if HELIX_UI_TESTING
        if surface == "mac", action != "status", action != "handoff",
           (request["bundle"] as? String)?.hasPrefix("org.helix.fixture.form.") != true {
            return ["ok": false, "error": "The test client only controls the isolated form."]
        }
        if surface == "browser", action == "open" || action == "navigate" {
            let host = (request["url"] as? String).flatMap(HelixBrowserSafety.webURL)?.host ?? ""
            guard ["127.0.0.1", "[::1]", "localhost"].contains(host) else {
                return ["ok": false, "error": "The test client only opens local fixtures."]
            }
        }
        #endif
        if action == "handoff" { handoff(); return ["ok": true, "paused": paused] }
        if paused { return ["ok": false, "error": "Use Resume Control in Helix to continue.", "requires_user": true] }
        guard HelixBrowserSafety.unlocked() else {
            return ["ok": false, "error": "Unlock this Mac to continue.", "requires_user": true]
        }
        if clearing || Task.isCancelled { return ["ok": false, "error": "Control ended."] }
        guard executing == nil else { return ["ok": false, "error": "A control action is already in progress."] }
        // Serialize individual actions. A parent waiting on a child must
        // leave the controls free for that child's own browser or app work.
        let passive = action == "status" || action == "tabs"
        if !passive, owner != caller { suspendInput() }
        let lease = generation
        executing = (caller, surface, action, passive)
        defer { if generation == lease { executing = nil } }
        let active = { [weak self] in
            !Task.isCancelled && self?.generation == lease && HelixBrowserSafety.unlocked()
        }
        // Sample the foreground at failure time. A later status call may see
        // another app. Keep the original action's outcome and recovery advice.
        func macFailure(_ reply: [String: Any]) -> [String: Any] {
            guard surface == "mac", let target = request["bundle"] as? String, !target.isEmpty,
                  let message = reply["error"] as? String, active() else { return reply }
            let foreground = NSWorkspace.shared.frontmostApplication?.bundleIdentifier
            #if HELIX_UI_TESTING
            guard foreground?.hasPrefix("org.helix.fixture.form.") == true else { return reply }
            #endif
            guard target != foreground || action == "focus" || action == "activate" else { return reply }
            var failure = reply
            failure["requested_bundle"] = target
            failure["foreground_bundle"] = foreground
            failure["error"] = "\(message) Requested \(target). Foreground app is \(foreground ?? "unknown")."
            return failure
        }
        do {
            let result: [String: Any]
            switch surface {
            case "mac":
                let controller = mac ?? HelixMacControl()
                mac = controller
                result = try await controller.run(action, request: request, active: active)
            case "personal":
                result = try await personal.run(action, request: request)
            default:
                result = try await browser(action, caller: caller, request: request, active: active)
            }
            guard active() else { return ["ok": false, "error": "Control ended.", "outcome_unknown": true] }
            if action == "disconnect" {
                suspendInput()
            } else if result["ok"] as? Bool == true, !passive {
                if owner != caller { owner = caller }
                ownedSurface = surface
            }
            return result["ok"] as? Bool == false ? macFailure(result) : result
        } catch {
            let unknown = !(error is HelixBrowserError) &&
                (["click", "move", "drag", "type", "select", "key", "scroll", "upload", "activate", "focus", "js", "viewport"]
                    .contains(action) || request["clear"] as? Bool == true)
            let message = (error as? HelixBrowserError)?.message ?? "The app or page did not confirm this action."
            return macFailure(["ok": false, "error": message, "outcome_unknown": unknown])
        }
    }

    private func load(_ url: URL?, in tab: HelixWebTab, active: () -> Bool) async -> [String: Any] {
        let origin = HelixBrowserSafety.origin(url ?? tab.failed ?? tab.web.url)
        // Wake for WebKit changes, handoff or tab selection, with the same
        // deadline for returning a still-loading page. Coalesce KVO bursts.
        let (changes, signal) = AsyncStream<Void>.makeStream(bufferingPolicy: .bufferingNewest(1))
        let observer = tab.objectWillChange.merge(with: objectWillChange).sink { signal.yield(()) }
        let deadline = Task {
            try await Task.sleep(for: .seconds(12))
            signal.finish()
        }
        defer { deadline.cancel(); observer.cancel() }
        if let url { tab.load(url) } else { tab.reload() }
        var iterator = changes.makeAsyncIterator()
        while true {
            let finished = await iterator.next() == nil
            guard active(), agentTab === tab else {
                return ["ok": false, "outcome_unknown": true, "error": "Navigation interrupted. Check the tab."]
            }
            if finished || (!tab.loading && (tab.origin != nil || tab.failure != nil || tab.downloaded)) { break }
        }
        var result: [String: Any] = ["tab": tab.id, "origin": tab.origin ?? origin ?? "", "loading": tab.loading, "ok": true]
        if agentMediaPaused { result["media_paused"] = true }
        if tab.downloaded { result["download"] = true }
        if let failure = tab.failure {
            result["ok"] = false
            result["error"] = failure
        }
        return result
    }

    private func browser(_ action: String, caller: String, request: [String: Any],
                         active: () -> Bool) async throws -> [String: Any] {
        if action == "tabs" {
            return ["ok": true, "tabs": agentTabs.filter { $0.owner == caller }.map {
                ["tab": $0.id, "origin": $0.origin ?? "",
                 "selected": $0 === agentTab] as [String: Any]
            }]
        }
        func destination() throws -> URL {
            guard let raw = request["url"] as? String, let url = HelixBrowserSafety.webURL(raw),
                  HelixBrowserSafety.origin(url) != nil else { throw HelixBrowserError("Enter a valid HTTP or HTTPS address.") }
            return url
        }
        if action == "open" {
            let url = try destination()
            guard agentWindow?.attachedSheet == nil else { throw HelixBrowserError("Finish the browser dialog first.") }
            let firstTab = !agentTabs.contains { $0.owner == caller }
            let tab = add(nil, owner: caller)
            if owner != caller { owner = caller }
            ownedSurface = "browser"
            guard mounted(tab) else {
                close(tab)
                throw HelixBrowserError("The browser couldn’t attach the page.")
            }
            // Show the first page without taking keyboard focus. Respect a
            // hidden or minimized viewer as the run opens more tabs.
            if firstTab, let window = agentWindow, !window.isMiniaturized {
                window.orderFront(nil)
            }
            return await load(url, in: tab, active: active)
        }
        guard let id = request["tab"] as? String, let tab = agentTabs.first(where: { $0.id == id }),
              tab.owner == caller else { throw HelixBrowserError("Check the task and tab ID.") }
        if action == "select", request.screenOption("element") == nil {
            guard ["text", "value", "label"].allSatisfy({ request.screenOption($0) == nil }) else {
                throw HelixBrowserError("Pass the dropdown’s element ID to select an option.")
            }
            guard agentWindow?.attachedSheet == nil else { throw HelixBrowserError("Finish the browser dialog first.") }
            selectAgentTab(tab)
            guard mounted(tab) else { throw HelixBrowserError("The browser couldn’t attach the page.") }
            return ["ok": true]
        }
        if action == "close" { close(tab); return ["ok": true] }
        if action == "status" {
            return ["ok": true, "media_paused": agentMediaPaused,
                    "loading": tab.loading, "selected": agentTab === tab,
                    "visible": visible(tab) && tab.web.window?.isOnActiveSpace == true,
                    "file_status": tab.transfer, "origin": tab.origin ?? ""]
        }
        guard mounted(tab) else { throw HelixBrowserError("Select this tab first and finish any browser dialog.") }
        if action == "navigate" { return await load(try destination(), in: tab, active: active) }
        if action == "reload" {
            guard !tab.shown.isEmpty else { throw HelixBrowserError("Navigate to a page first.") }
            return await load(nil, in: tab, active: active)
        }
        let diagnostics = ["console", "network", "inspect", "viewport"].contains(action)
        guard diagnostics || ["read", "type", "select", "key", "js", "click", "move", "drag", "snapshot", "sample", "scroll", "upload"].contains(action)
            else { throw HelixBrowserError("Unsupported browser action. See screen help for browser actions.") }
        if action == "upload" && (!visible(tab) || tab.web.window?.isOnActiveSpace != true) {
            return ["ok": false, "requires_user": true, "error": "Use Watch Browser in Helix to choose a file."]
        }
        var result = try await tab.interact(request, lease: generation.uuidString) {
            active() && mounted(tab)
        }
        if result["ok"] as? Bool == true, diagnostics || ["read", "snapshot", "sample", "js"].contains(action) {
            guard mounted(tab) else { throw HelixBrowserError("The page changed.") }
            result["origin"] = tab.origin ?? ""
            result["tab"] = tab.id
        }
        return result
    }
}
