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

    @Published private(set) var isPresented = false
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
    @Published private(set) var current: HelixWebTab?

    private var activeSurface: String? {
        if let executing, !executing.passive { return executing.surface }
        return ownedSurface
    }

    var controlOwner: String? {
        if let executing, !executing.passive { return executing.owner }
        return owner
    }
    var hasControl: Bool { controlOwner != nil }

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
        let events = NSWorkspace.shared.notificationCenter
        for name in [NSWorkspace.sessionDidResignActiveNotification, NSWorkspace.screensDidSleepNotification] {
            events.addObserver(self, selector: #selector(sessionLost), name: name, object: nil)
        }
    }

    @objc private func sessionLost() {
        suspendInput()
    }

    func toggle() {
        if isPresented { hideBrowser() } else { showBrowser() }
    }

    func showBrowser() {
        guard !clearing else { return }
        if current == nil { add(nil, owner: nil) }
        isPresented = true
        // Only an explicit user action can bring the main window forward.
        NotificationCenter.default.post(name: Notification.Name("HelixRevealBrowserPanel"), object: self)
    }

    func hideBrowser() {
        guard isPresented else { return }
        isPresented = false
        current?.dismissPicker()
        if activeSurface == "browser" { suspendInput() }
    }

    // A mounted WebKit view can outlive a closing sidebar or a minimized
    // window. Check both the requested presentation and the actual surface.
    private func visible(_ tab: HelixWebTab) -> Bool {
        guard isPresented, current === tab, let window = tab.web.window,
              window.isVisible, !window.isMiniaturized, !NSApp.isHidden,
              window.attachedSheet == nil,
              !tab.web.isHiddenOrHasHiddenAncestor, !tab.web.visibleRect.isEmpty else { return false }
        return true
    }

    private func reveal(_ tab: HelixWebTab, active: () -> Bool) async throws {
        if !isPresented { isPresented = true }
        // SwiftUI attaches the selected web view on a later layout pass.
        for _ in 0..<60 {
            guard active(), isPresented, current === tab else { throw HelixBrowserError("Opening the browser was cancelled.") }
            if visible(tab) { return }
            try await Task.sleep(for: .milliseconds(25))
        }
        throw HelixBrowserError("Show the browser in the Helix window to continue.")
    }

    func open(_ url: URL) {
        guard !clearing, let validated = HelixBrowserSafety.webURL(url.absoluteString) else { return }
        manual()
        _ = add(validated, owner: nil)
        showBrowser()
    }

    @discardableResult
    func add(_ url: URL?, owner: String?, popup: WKWebViewConfiguration? = nil) -> HelixWebTab {
        let tab = HelixWebTab(store: store, owner: owner, script: script, popup: popup)
        tab.isSelected = { [weak self, weak tab] in
            guard let self, let tab else { return false }
            return self.isPresented && self.current === tab
        }
        tab.newPage = { [weak self, weak tab] config in
            guard let self, let tab, self.visible(tab), !self.clearing else { return nil }
            let child = self.add(nil, owner: tab.owner == self.controlOwner ? tab.owner : nil, popup: config)
            return child.web
        }
        if popup != nil {
            tab.closePopup = { [weak self, weak tab] in
                guard let self, let tab, self.tabs.contains(where: { $0 === tab }) else { return }
                self.close(tab)
            }
        }
        tabs.append(tab)
        current = tab
        if let url { tab.load(url) }
        return tab
    }

    func close(_ tab: HelixWebTab) {
        tab.stop()
        tabs.removeAll { $0 === tab }
        if current === tab { current = tabs.last }
        if tabs.isEmpty {
            if owner != nil { add(nil, owner: nil) } else { hideBrowser() }
        }
    }

    func select(_ tab: HelixWebTab) {
        if current !== tab { current = tab }
    }
    func manual() {
        if activeSurface == "browser" { handoff() }
    }

    func hasBrowserFocus(in window: NSWindow) -> Bool {
        guard isPresented, window.attachedSheet == nil, let tab = current, tab.web.window === window,
              let responder = window.firstResponder as? NSView else { return false }
        if responder === tab.web || responder.isDescendant(of: tab.web) { return true }
        guard let editor = responder as? NSTextView, editor.isFieldEditor,
              let field = editor.delegate as? NSTextField, let area = tab.addressArea,
              area.window === window, field.window === window else { return false }
        return field.convert(field.bounds, to: area).intersects(area.bounds)
    }

    @discardableResult
    func closeFocusedTab(in window: NSWindow) -> Bool {
        guard hasBrowserFocus(in: window), let tab = current else { return false }
        if activeSurface == "browser" { suspendInput() }
        close(tab)
        return true
    }

    func clearProfile() async {
        guard !clearing else { return }
        clearing = true
        defer { clearing = false }
        if activeSurface == "browser" { suspendInput() }
        for tab in tabs { tab.stop() }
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

    // A hidden window invalidates outstanding handles. Only a manual
    // handoff requires Resume Control, and only in this interface session.
    func suspendInput() {
        guard owner != nil || executing != nil else { return }
        generation = UUID()
        mac?.reset()
        // Only an in-flight reply needs to be interrupted. An idle Chrome
        // attachment belongs to the user and can serve the next request.
        if executing?.surface == "personal" { personal.disconnect() }
        // A script can open a popup, changing the selected tab while it runs.
        if let executing, executing.action == "js" {
            for tab in tabs where tab.owner == executing.owner { tab.cancelJavaScript() }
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
        for tab in tabs where tab.owner == owner { tab.stop() }
    }

    func execute(_ request: [String: Any]) async -> [String: Any] {
        guard let caller = request["owner"] as? String, !caller.isEmpty,
              let action = request["action"] as? String,
              let surface = request["surface"] as? String, ["browser", "personal", "mac"].contains(surface)
            else { return ["ok": false, "error": "Missing task, action or target."] }
        #if HELIX_UI_TESTING
        if surface == "mac", action != "status", action != "handoff",
           (request["bundle"] as? String)?.hasPrefix("org.helix.fixture.form.") != true {
            return ["ok": false, "error": "The test client only controls the isolated form."]
        }
        if surface == "browser", action == "open" {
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
                ["click", "type", "key", "scroll", "upload", "activate", "focus", "js"].contains(action)
            let message = (error as? HelixBrowserError)?.message ?? "The app or page did not confirm this action."
            return macFailure(["ok": false, "error": message, "outcome_unknown": unknown])
        }
    }

    private func load(_ url: URL, in tab: HelixWebTab, active: () -> Bool) async throws {
        // Wake for WebKit changes, handoff or tab selection, with the same
        // deadline for returning a still-loading page. Coalesce KVO bursts.
        let (changes, signal) = AsyncStream<Void>.makeStream(bufferingPolicy: .bufferingNewest(1))
        let observer = tab.objectWillChange.merge(with: objectWillChange).sink { signal.yield(()) }
        let deadline = Task {
            try await Task.sleep(for: .seconds(12))
            signal.finish()
        }
        defer { deadline.cancel(); observer.cancel() }
        tab.load(url)
        var iterator = changes.makeAsyncIterator()
        while true {
            let finished = await iterator.next() == nil
            guard active(), current === tab, isPresented else { throw HelixBrowserError("Opening the tab was cancelled.") }
            if finished || (!tab.loading && (tab.origin != nil || tab.failure != nil)) { return }
        }
    }

    private func browser(_ action: String, caller: String, request: [String: Any],
                         active: () -> Bool) async throws -> [String: Any] {
        if action == "tabs" {
            return ["ok": true, "tabs": tabs.filter { $0.owner == caller }.map {
                ["tab": $0.id, "origin": $0.origin ?? "", "selected": $0 === current] as [String: Any]
            }]
        }
        if action == "open" {
            guard let raw = request["url"] as? String, let url = HelixBrowserSafety.webURL(raw),
                  let origin = HelixBrowserSafety.origin(url) else { throw HelixBrowserError("Enter a valid HTTP or HTTPS address.") }
            let previous = current
            let tab = add(nil, owner: caller)
            if owner != caller { owner = caller }
            ownedSurface = "browser"
            do {
                try await reveal(tab, active: active)
            } catch {
                if active(), current === tab {
                    suspendInput()
                    // A hidden window never mounted the new tab. Repeated
                    // retries must not accumulate unreachable blank web views.
                    if tab.web.url == nil, !tab.loading {
                        if let previous, tabs.contains(where: { $0 === previous }) { select(previous) }
                        close(tab)
                    }
                }
                throw error
            }
            try await load(url, in: tab, active: active)
            var result: [String: Any] = ["tab": tab.id, "origin": tab.origin ?? origin, "loading": tab.loading, "ok": true]
            if let failure = tab.failure {
                result["ok"] = false
                result["error"] = failure
            }
            return result
        }
        guard let id = request["tab"] as? String, let tab = tabs.first(where: { $0.id == id }),
              tab.owner == caller else { throw HelixBrowserError("Check the task and tab ID.") }
        if action == "select" {
            select(tab)
            try await reveal(tab, active: active)
            return ["ok": true]
        }
        if action == "close" { close(tab); return ["ok": true] }
        if action == "status" {
            return ["ok": true, "loading": tab.loading, "selected": current === tab, "visible": visible(tab),
                    "file_status": tab.transfer, "origin": tab.origin ?? ""]
        }
        guard ["read", "type", "key", "js", "click", "snapshot", "scroll", "upload"].contains(action)
            else { throw HelixBrowserError("Unsupported browser action.") }
        guard visible(tab) else { throw HelixBrowserError("Select the intended tab in the Helix browser panel first.") }
        var result = try await tab.interact(request, lease: generation.uuidString) {
            active() && visible(tab)
        }
        if result["ok"] as? Bool == true, action == "read" || action == "snapshot" || action == "js" {
            guard visible(tab) else { throw HelixBrowserError("The page changed.") }
            result["origin"] = tab.origin ?? ""
            result["tab"] = tab.id
        }
        return result
    }
}
