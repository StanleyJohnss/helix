import AppKit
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
    private let store: WKWebsiteDataStore
    private let script: String?
    @Published private(set) var isPresented = false
    private var generation = UUID()
    private var executing: String?
    private let pausePreference = "HelixManualControl"
    @Published private(set) var owner: String?
    @Published private(set) var paused = false
    @Published private(set) var clearing = false
    @Published private(set) var state = "You’re in control"
    @Published private(set) var tabs: [HelixWebTab] = []
    @Published private(set) var current: HelixWebTab?

    private override convenience init() {
        #if HELIX_UI_TESTING
        let store = WKWebsiteDataStore.nonPersistent()
        #else
        let store = WKWebsiteDataStore(forIdentifier: UUID(uuidString: "c3dc13c2-2dc5-4ac2-bc89-116a45630cd5")!)
        #endif
        let source = Bundle.main.url(forResource: "page", withExtension: "js", subdirectory: "HelixTab")
        self.init(store: store, script: source.flatMap { try? String(contentsOf: $0, encoding: .utf8) })
    }

    init(store: WKWebsiteDataStore, script: String?) {
        self.store = store
        self.script = script
        super.init()
        #if !HELIX_UI_TESTING
        if UserDefaults.standard.bool(forKey: pausePreference) {
            paused = true
            state = "Control paused"
        }
        #endif
        let events = NSWorkspace.shared.notificationCenter
        for name in [NSWorkspace.sessionDidResignActiveNotification, NSWorkspace.screensDidSleepNotification] {
            events.addObserver(self, selector: #selector(sessionLost), name: name, object: nil)
        }
    }

    @objc private func sessionLost() {
        if owner != nil || personal.site != nil { handoff() }
    }

    func toggle() {
        if isPresented { hideBrowser() } else { showBrowser() }
    }

    func showBrowser() {
        guard !clearing else { return }
        if current == nil { add(nil, owner: nil) }
        isPresented = true
        NotificationCenter.default.post(name: Notification.Name("HelixRevealBrowserPanel"), object: self)
    }

    func hideBrowser() {
        guard isPresented else { return }
        isPresented = false
        current?.dismissPicker()
        if owner != nil || executing != nil { handoff() }
    }

    // A mounted WebKit view can outlive a closing sidebar or a minimized
    // window. Check both the requested presentation and the actual surface.
    private func visible(_ tab: HelixWebTab) -> Bool {
        guard isPresented, current === tab, let window = tab.web.window,
              window.isVisible, !window.isMiniaturized, !NSApp.isHidden,
              window.occlusionState.contains(.visible), window.attachedSheet == nil,
              !tab.web.isHiddenOrHasHiddenAncestor, !tab.web.visibleRect.isEmpty else { return false }
        return true
    }

    private func reveal(_ tab: HelixWebTab, active: () -> Bool) async throws {
        showBrowser()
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
        if owner != nil { tab.authorizedOrigin = HelixBrowserSafety.origin(url) }
        tab.isSelected = { [weak self, weak tab] in
            guard let self, let tab else { return false }
            return self.isPresented && self.current === tab
        }
        tab.newPage = { [weak self, weak tab] config in
            guard let self, let tab, self.visible(tab), !self.clearing else { return nil }
            let child = self.add(nil, owner: tab.owner == self.owner ? self.owner : nil, popup: config)
            child.authorizedOrigin = tab.authorizedOrigin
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

    func select(_ tab: HelixWebTab) { current = tab }
    func manual() { if owner != nil { handoff() } }

    func clearProfile() async {
        guard !clearing else { return }
        clearing = true
        defer { clearing = false }
        if owner != nil || executing != nil { handoff() }
        for tab in tabs { tab.stop() }
        current = nil
        tabs.removeAll()
        hideBrowser()
        await store.removeData(ofTypes: WKWebsiteDataStore.allWebsiteDataTypes(), modifiedSince: .distantPast)
    }

    func handoff() {
        #if !HELIX_UI_TESTING
        UserDefaults.standard.set(true, forKey: pausePreference)
        #endif
        paused = true
        release()
        state = "Control paused"
    }

    func resume() {
        #if !HELIX_UI_TESTING
        UserDefaults.standard.removeObject(forKey: pausePreference)
        #endif
        paused = false
        state = "You’re in control"
    }

    func cancel(owner: String) {
        guard self.owner == owner || executing == owner else { return }
        release()
        state = "You’re in control"
    }

    private func release() {
        generation = UUID()
        executing = nil
        mac?.reset()
        personal.disconnect()
        if let owner {
            for tab in tabs where tab.owner == owner { tab.authorizedOrigin = nil; tab.stop() }
        }
        owner = nil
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
        guard owner == nil || owner == caller else {
            return ["ok": false, "error": "Another task is using the controls."]
        }
        if action == "handoff" { handoff(); return ["ok": true, "paused": true] }
        guard !clearing, !paused, HelixBrowserSafety.unlocked(), !Task.isCancelled else {
            return ["ok": false, "error": "Control is paused. Unlock the Mac and resume in Helix Browser.", "requires_user": true]
        }
        guard executing == nil else { return ["ok": false, "error": "A control action is already in progress."] }
        if let text = request["text"] as? String, text.utf8.count > 32_000 {
            return ["ok": false, "error": "This field accepts up to 32 KB of text."]
        }
        let lease = generation
        executing = caller
        defer { if generation == lease { executing = nil } }
        let active = { [weak self] in
            !Task.isCancelled && self?.generation == lease && HelixBrowserSafety.unlocked()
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
                cancel(owner: caller)
            } else if result["ok"] as? Bool == true, action != "status" || surface == "personal" {
                owner = caller
                state = surface == "mac" ? "Using Mac controls" : "Using the browser"
            }
            return result
        } catch {
            return ["ok": false, "error": (error as? HelixBrowserError)?.message ?? "The app or page did not confirm this action.",
                    "outcome_unknown": !(error is HelixBrowserError) && ["click", "type", "upload"].contains(action)]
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
            if request["origin"] as? String != origin {
                throw HelixBrowserError("The requested address does not match the approved origin.")
            }
            let tab = add(nil, owner: caller)
            tab.authorizedOrigin = origin
            owner = caller
            state = "Opening a page"
            do {
                try await reveal(tab, active: active)
            } catch {
                if active(), current === tab { handoff() }
                throw error
            }
            tab.load(url)
            for _ in 0..<240 {
                try await Task.sleep(for: .milliseconds(50))
                guard active(), current === tab, isPresented else { throw HelixBrowserError("Opening the tab was cancelled.") }
                if !tab.loading && (tab.origin != nil || tab.failure != nil || tab.blockedOrigin != nil) { break }
            }
            var result: [String: Any] = ["tab": tab.id, "origin": tab.origin ?? origin, "loading": tab.loading, "ok": true]
            if let site = tab.blockedOrigin {
                result["ok"] = false
                result["blocked_origin"] = site
                result["error"] = "Helix stopped a redirect to a different site."
            } else if let failure = tab.failure {
                result["ok"] = false
                result["error"] = failure
            } else if let final = tab.origin, final != origin {
                result["ok"] = false
                result["error"] = "The page redirected to a different site. Check the new origin."
            }
            return result
        }
        let origin = try HelixBrowserSafety.requireOrigin(request)
        guard let id = request["tab"] as? String, let tab = tabs.first(where: { $0.id == id }),
              tab.owner == caller, tab.origin == origin else { throw HelixBrowserError("Check the task, tab ID and current site.") }
        if action == "select" {
            select(tab)
            try await reveal(tab, active: active)
            return ["ok": true]
        }
        if action == "close" { close(tab); return ["ok": true] }
        if action == "status" {
            return ["ok": true, "loading": tab.loading, "selected": current === tab, "visible": visible(tab),
                    "file_status": tab.transfer, "blocked_origin": tab.blockedOrigin ?? ""]
        }
        guard ["read", "type", "click", "snapshot", "scroll", "upload"].contains(action)
            else { throw HelixBrowserError("Unsupported browser action.") }
        guard visible(tab) else { throw HelixBrowserError("Select the intended tab in the Helix browser panel first.") }
        var result = try await tab.interact(request, lease: generation.uuidString) {
            active() && visible(tab) && tab.origin == origin
        }
        if result["ok"] as? Bool == true, action == "read" || action == "snapshot" {
            guard visible(tab), tab.origin == origin else { throw HelixBrowserError("The page changed.") }
            result["origin"] = origin
            result["tab"] = tab.id
        }
        return result
    }
}
