import AppKit
import Combine
import SwiftUI
import UserNotifications

enum HelixRestartError: LocalizedError {
    case busy, launch

    var errorDescription: String? {
        switch self {
        case .busy: "Wait for pending changes or an update to finish. If Helix is controlling an app, choose Take Control first."
        case .launch: "Helix couldn’t reopen this copy of the app. Try again from its original location."
        }
    }
}

@_cdecl("helix_main")
@MainActor public func helix_main() -> Int32 {
    #if HELIX_UI_TESTING
    guard Transport.validFixture else { return 2 }
    #endif
    let app = NSApplication.shared
    #if HELIX_UI_TESTING
    // An offscreen accessory has no SwiftUI accessibility children on macOS
    // 27. Only the accessibility check needs the regular application policy.
    app.setActivationPolicy(ProcessInfo.processInfo.environment["HELIX_UI_CHECK_AX"] == "1" ? .regular : .accessory)
    #else
    app.setActivationPolicy(.regular)
    #endif
    HelixTypography.register(in: Bundle.main.resourceURL)
    let delegate = HelixDelegate()
    if delegate.session.transport.otherInterface {
        let current = NSRunningApplication.current
        if let bundle = current.bundleIdentifier {
            NSRunningApplication.runningApplications(withBundleIdentifier: bundle).first {
                $0 != current && $0.executableURL == current.executableURL
            }?.activate(options: [.activateAllWindows])
        }
        return 0
    }
    app.delegate = delegate
    withExtendedLifetime(delegate) { app.run() }
    HelixPreferenceWrites.flush()
    return delegate.exitCode
}

@MainActor final class HelixDelegate: NSObject, NSApplicationDelegate, NSWindowDelegate, UNUserNotificationCenterDelegate, NSMenuItemValidation {
    let session = HelixSession()
    private(set) lazy var quickEntry = HelixQuickEntry(session)
    private var main: NSWindow!
    private let visibility = HelixWindowVisibility()
    private var item: NSStatusItem?
    private var serviceAction: NSMenuItem?
    private var notificationAction: NSMenuItem?
    private var noticeStatus: AnyCancellable?
    private var showedPlanNotice = false
    private var statusSignature: [String] = []
    private var chatFonts: NSMenu?
    private var appearanceChanges: AnyCancellable?
    private var iconChanges: AnyCancellable?
    private var themeChanges: AnyCancellable?
    private var systemAppearance: NSKeyValueObservation?
    private let themes = NSMenu(title: "Theme")
    /// A link that starts the app arrives before the window is set up.
    private var linked: String?
    private var launched = false
    var exitCode: Int32 = 0

    func applicationDidFinishLaunching(_ notification: Notification) {
        NotificationCenter.default.addObserver(self, selector: #selector(restartForScreenRecording(_:)),
            name: Notification.Name("HelixRestartForScreenRecording"), object: nil)
        NotificationCenter.default.addObserver(self, selector: #selector(revealBrowser(_:)),
            name: Notification.Name("HelixRevealBrowserPanel"), object: nil)
        HelixPreferenceWrites.report = { [weak self] in self?.session.failure = $0 }
        session.openWindow = { [weak self] in self?.showMain() }
        session.refreshMenu = { [weak self] in
            guard let self else { return }
            self.updateStatus()
            if self.session.connected {
                HelixFirstRun.presentIfNeeded(in: self.main, transport: self.session.transport,
                    snapshot: self.session.snapshot, onChange: { [weak self] in self?.session.reload() },
                    openSettings: { [weak self] in self?.session.openSettings($0) })
            }
            self.planNotice()
        }
        session.notify = { [weak self] question in self?.notify(question) }
        session.notifyEnded = { [weak self] thread in self?.notifyEnded(thread) }

        #if HELIX_UI_TESTING
        session.appearance.openThemes(in: Transport.root.appending(path: ".helix/themes"))
        let defaults: UserDefaults? = nil
        #else
        session.appearance.openThemes(in: FileManager.default.homeDirectoryForCurrentUser.appending(path: ".helix/themes"))
        let defaults = UserDefaults.standard
        HelixBrowserBroker.shared.agentMediaPaused = defaults.bool(forKey: "PauseAgentBrowserMedia")
        let points = defaults.integer(forKey: "ChatTextSize")
        if HelixTypography.sizes.contains(points) { session.typography.size = CGFloat(points) }
        session.typography.system = defaults.bool(forKey: "SystemChatFont")
        session.appearance.load(from: defaults)
        #endif
        iconChanges = session.appearance.$icon.removeDuplicates().sink { icon in
            // Passing nil restores the signed bundle's original white icon.
            NSApp.applicationIconImage = icon == .white ? nil : icon.image
            #if !HELIX_UI_TESTING
            UserDefaults.standard.set(icon.rawValue, forKey: HelixAppearance.iconKey)
            #endif
        }
        session.appearance.editing = { [weak self] in
            guard let self, let main = self.main else { return false }
            return main.attachedSheet != nil || self.session.dialog != nil || self.session.rewindTarget != nil ||
                HelixQuickOpenState.shared.presented ||
                (main.firstResponder as? NSTextView)?.hasMarkedText() == true ||
                (self.quickEntry.panel?.firstResponder as? NSTextView)?.hasMarkedText() == true
        }
        session.appearance.follow(NSApp.effectiveAppearance)
        session.observeAppearance(defaults: defaults)
        themeChanges = session.appearance.$displayed
            .sink { [weak self] display in
                guard let self else { return }
                let style = display.style
                // Published still holds the previous value here.
                if style != self.session.appearance.displayed.style {
                    HelixMessageEditor.rememberSelection(in: self.main)
                    HelixMessageEditor.rememberSelection(in: self.quickEntry.panel)
                }
                NSApp.appearance = display.appearance
                self.main?.backgroundColor = NSColor(Color.helixCanvas)
                self.main?.invalidateShadow()
                self.session.objectWillChange.send()
                let face = NSApp.mainMenu?.items.lazy.compactMap { $0.submenu?.item(withTitle: "Chat Font")?.submenu }.first?.items.first
                face?.title = style.textFace ?? "Inter"
                face?.isEnabled = HelixTypography.available || style.textFace != nil
            }
        systemAppearance = NSApp.observe(\.effectiveAppearance, options: [.initial, .new]) { [weak self] _, _ in
            // Assigning NSApp.appearance can itself trigger this observation
            // before the published selection has finished changing.
            DispatchQueue.main.async { self?.session.appearance.follow(NSApp.effectiveAppearance) }
        }
        // Forced and chosen modes name a contrast variant, so pick it again.
        NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.accessibilityDisplayOptionsDidChangeNotification, object: nil, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let appearance = self?.session.appearance else { return }
                NSApp.appearance = appearance.displayed.appearance
            }
        }
        NSApp.mainMenu = mainMenu()
        appearanceChanges = session.appearance.$typography.removeDuplicates().dropFirst().sink { [weak self] type in
            guard let self else { return }
            self.session.objectWillChange.send()
            for item in self.chatFonts?.items ?? [] {
                item.state = (item.tag == 1) == type.system ? .on : .off
            }
            #if !HELIX_UI_TESTING
            UserDefaults.standard.set(type.system, forKey: "SystemChatFont")
            UserDefaults.standard.set(Int(type.size), forKey: "ChatTextSize")
            #endif
        }
        main = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 1100, height: 760),
            styleMask: [.titled, .fullSizeContentView, .closable, .resizable, .miniaturizable],
            backing: .buffered, defer: false
        )
        main.title = "Helix"
        main.titleVisibility = .hidden
        main.titlebarAppearsTransparent = true
        main.titlebarSeparatorStyle = .none
        main.backgroundColor = NSColor(Color.helixCanvas)
        main.isOpaque = true
        main.minSize = NSSize(width: 540, height: 460)
        main.isReleasedWhenClosed = false
        main.delegate = self
        session.mainWindow = main
        observeControls()
        session.readingWindow = { [weak main] in
            main?.isKeyWindow == true && main?.occlusionState.contains(.visible) == true
        }
        let host = NSHostingView(rootView: HelixWindow(session: session, visibility: visibility))
        host.safeAreaRegions = []
        host.sizingOptions = []
        host.wantsLayer = true
        if #available(macOS 26.0, *) {
            host.layer?.preferredDynamicRange = .standard
        }
        main.contentView = host
        main.center()
        #if HELIX_UI_TESTING
        if ProcessInfo.processInfo.environment["HELIX_UI_SMOKE"] != nil {
            launched = true
            Task {
                exitCode = await HelixSmoke.run(session, window: main)
                NSApp.stop(nil)
                // Wake the AppKit event loop so the Rust launcher receives the exit code.
                if let event = NSEvent.otherEvent(with: .applicationDefined, location: .zero, modifierFlags: [],
                                                  timestamp: 0, windowNumber: 0, context: nil, subtype: 0,
                                                  data1: 0, data2: 0) {
                    NSApp.postEvent(event, atStart: true)
                }
            }
            return
        }
        #endif
        main.setFrameAutosaveName("HelixWindow")
        setUpStatusItem()
        if Bundle.main.bundleIdentifier != nil {
            UNUserNotificationCenter.current().delegate = self
            noticeStatus = HelixNotices.shared.$status.sink { [weak self] status in
                self?.updateNotificationState(status)
                // Let the first check use the Mac's current notification permission.
                if status != nil { ResetMonitor.shared.start() }
            }
            HelixNotices.shared.refresh()
        }
        HelixQuickKeys.shared.action = { [weak self] in self?.quickEntry.toggle() }
        HelixQuickKeys.shared.restore()
        session.start()
        launched = true
        showMain()
        if let linked { openChat(linked) }
        if CommandLine.arguments.contains("--reopen-mac-controls") { session.openSettings("browser") }
    }

    @objc private func restartForScreenRecording(_ note: Notification) {
        guard !session.restarting else { return }
        Task {
            do {
                try await relaunchInterface()
                NSApp.terminate(nil)
            } catch {
                let alert = NSAlert()
                alert.messageText = "Helix couldn’t restart"
                alert.informativeText = error.localizedDescription
                _ = await alert.beginSheetModal(for: main)
            }
        }
    }

    func relaunchInterface() async throws {
        let configuration = NSWorkspace.OpenConfiguration()
        configuration.createsNewApplicationInstance = true
        configuration.arguments = ["--reopen-mac-controls"]
        configuration.environment = Transport.launchEnvironment
        #if HELIX_UI_TESTING
        var path = [CChar](repeating: 0, count: Int(PATH_MAX))
        guard Transport.validFixture, session.fixture,
              Bundle.main.bundleIdentifier == "org.helix.desktop.fixture",
              realpath(Bundle.main.bundlePath, &path) != nil,
              String(cString: path).hasPrefix("/private/tmp/") else {
            throw CocoaError(.fileReadNoPermission)
        }
        configuration.activates = false
        configuration.environment["HELIX_UI_SMOKE"] = Transport.root.appendingPathComponent("smoke.json").path
        #endif
        try session.prepareRestart(forUpdate: false)
        main.orderOut(nil)
        do {
            let replacement = try await NSWorkspace.shared.openApplication(at: Bundle.main.bundleURL,
                                                                           configuration: configuration)
            guard replacement.processIdentifier != getpid(), !replacement.isTerminated else {
                throw HelixRestartError.launch
            }
        } catch {
            // A concurrently opened copy may already own the interface and its checkpoint.
            guard session.resumeAfterFailedRestart() else { return }
            session.openSettings("browser")
            throw error
        }
    }

    /// `helix://chat/<id>`, as sent by `helix open`. A link only shows a chat.
    func application(_ application: NSApplication, open urls: [URL]) {
        guard let url = urls.last, url.scheme == "helix", url.host == "chat",
              let id = UUID(uuidString: url.lastPathComponent)?.uuidString.lowercased() else { return }
        if launched { openChat(id) } else { linked = id }
    }

    private func openChat(_ id: String) {
        linked = nil
        showMain()
        session.show(.chat(id))
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        showMain()
        return true
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }

    /// An edit still being typed in a document is saved before quitting.
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        let workspace = HelixBrowserBroker.shared.workspace
        guard workspace.hasPages else { return .terminateNow }
        var done = false
        let finish = { @MainActor in
            guard !done else { return }
            done = true
            sender.reply(toApplicationShouldTerminate: true)
        }
        Task { @MainActor in
            await workspace.commit()
            finish()
        }
        Task { @MainActor in
            try? await Task.sleep(for: .seconds(3))
            finish()
        }
        return .terminateLater
    }

    func applicationWillTerminate(_ notification: Notification) {
        HelixBrowserBroker.shared.suspendInput()
        HelixBrowserBroker.shared.workspace.flush()
        if let item { NSStatusBar.system.removeStatusItem(item) }
    }

    // The zoom button is the rightmost traffic light. Its position varies
    // with the window style and the whole group disappears in full screen.
    /// Center the native controls on the 52-point title row, inside the
    /// floating sidebar. A toolbar would do this too, but it blanks scroll
    /// views below it and adds a bar in full screen.
    private func placeControls() {
        guard !main.styleMask.contains(.fullScreen),
              let close = main.standardWindowButton(.closeButton),
              let miniaturize = main.standardWindowButton(.miniaturizeButton),
              let zoom = main.standardWindowButton(.zoomButton),
              let bar = close.superview, let container = bar.superview, let frame = container.superview else { return }
        let height: CGFloat = 52
        let target = NSRect(x: 0, y: frame.bounds.height - height, width: frame.bounds.width, height: height)
        if container.frame != target { container.frame = target }
        let step = max(20, close.frame.width + 6)
        for (index, button) in [close, miniaturize, zoom].enumerated() {
            let origin = NSPoint(x: 20 + CGFloat(index) * step, y: ((bar.bounds.height - button.frame.height) / 2).rounded())
            if button.frame.origin != origin { button.setFrameOrigin(origin) }
        }
    }

    func windowDidUpdate(_ notification: Notification) {
        if notification.object as? NSWindow === main {
            session.appearance.resumeIfNeeded()
        }
    }

    func windowDidEndSheet(_ notification: Notification) {
        DispatchQueue.main.async { [weak self] in self?.session.appearance.resumeIfNeeded() }
    }

    // AppKit sometimes restores its own layout, even before a window becomes key.
    // Watch only those frames and let the current layout pass finish first.
    private var measurementPending = false

    private func observeControls() {
        let center = NotificationCenter.default
        let name = NSView.frameDidChangeNotification
        center.removeObserver(self, name: name, object: nil)
        let close = main.standardWindowButton(.closeButton)
        let views: [NSView?] = [close, main.standardWindowButton(.miniaturizeButton), main.standardWindowButton(.zoomButton),
                                close?.superview, close?.superview?.superview]
        for case let view? in views {
            view.postsFrameChangedNotifications = true
            center.addObserver(self, selector: #selector(controlsMoved(_:)), name: name, object: view)
        }
    }

    @objc private func controlsMoved(_ notification: Notification) {
        guard !measurementPending else { return }
        measurementPending = true
        DispatchQueue.main.async { [weak self] in
            self?.measureControls()
            self?.measurementPending = false
        }
    }

    private func measureControls() {
        placeControls()
        var inset: CGFloat = 0
        if main.alphaValue > 0, !main.styleMask.contains(.fullScreen),
           let button = main.standardWindowButton(.zoomButton), !button.isHiddenOrHasHiddenAncestor {
            inset = ceil(button.convert(button.bounds, to: nil).maxX) + 12
        }
        if session.controlsInset != inset { session.controlsInset = inset }
    }

    func windowDidResize(_ notification: Notification) { measureControls() }
    func windowDidEnterFullScreen(_ notification: Notification) { measureControls() }
    func windowDidExitFullScreen(_ notification: Notification) {
        observeControls()
        measureControls()
    }
    func windowDidBecomeKey(_ notification: Notification) {
        measureControls()
        session.markViewed()
    }
    func windowDidChangeOcclusionState(_ notification: Notification) {
        guard let window = notification.object as? NSWindow, window === main else { return }
        visibility.visible = window.occlusionState.contains(.visible)
        session.transport.windowVisible(visibility.visible)
        session.markViewed()
    }

    func windowWillClose(_ notification: Notification) {
        if let window = notification.object as? NSWindow, window === main {
            HelixQuickOpenState.shared.close()
            HelixBrowserBroker.shared.mainWindowClosed()
        }
    }

    func windowWillMiniaturize(_ notification: Notification) {
        if let window = notification.object as? NSWindow, window === main {
            HelixBrowserBroker.shared.hideBrowser()
        }
    }

    @objc private func revealBrowser(_ note: Notification) {
        session.coverPanel()
        #if HELIX_UI_TESTING
        if ProcessInfo.processInfo.environment["HELIX_UI_SMOKE"] != nil { return }
        #endif
        showMain()
    }

    @objc private func showMain() {
        if main.isMiniaturized { main.deminiaturize(nil) }
        measureControls()
        main.makeKeyAndOrderFront(nil)
        NSApp.activate()
    }

    @objc private func checkForUpdates() { session.openWindow(); session.checkUpdates() }

    @objc private func settingsAction() { session.openSettings() }

    private func mainMenu() -> NSMenu {
        let menu = NSMenu()
        func submenu(_ title: String) -> NSMenu {
            let sub = NSMenu(title: title)
            let item = menu.addItem(withTitle: title, action: nil, keyEquivalent: "")
            item.submenu = sub
            return sub
        }
        let app = submenu("Helix")
        app.addItem(withTitle: "About Helix", action: #selector(NSApplication.orderFrontStandardAboutPanel(_:)), keyEquivalent: "")
        app.addItem(withTitle: "Check for Updates…", action: #selector(checkForUpdates), keyEquivalent: "")
        app.addItem(.separator())
        app.addItem(withTitle: "Settings…", action: #selector(settingsAction), keyEquivalent: ",")
        notificationAction = app.addItem(withTitle: "Enable Notifications…", action: #selector(enableNotifications), keyEquivalent: "")
        serviceAction = app.addItem(withTitle: "Stop Helix Service…", action: #selector(manageService), keyEquivalent: "")
        app.addItem(.separator())
        app.addItem(withTitle: "Hide Helix", action: #selector(NSApplication.hide(_:)), keyEquivalent: "h")
        app.addItem(withTitle: "Hide Others", action: #selector(NSApplication.hideOtherApplications(_:)), keyEquivalent: "h")
            .keyEquivalentModifierMask = [.option, .command]
        app.addItem(withTitle: "Show All", action: #selector(NSApplication.unhideAllApplications(_:)), keyEquivalent: "")
        app.addItem(.separator())
        app.addItem(withTitle: "Quit Interface", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        let file = submenu("File")
        file.addItem(withTitle: "New Chat", action: #selector(newChat), keyEquivalent: "n")
        let project = file.addItem(withTitle: "New Project…", action: #selector(newProject), keyEquivalent: "n")
        project.keyEquivalentModifierMask = [.command, .shift]
        project.target = self
        file.addItem(withTitle: "Quick Entry…", action: #selector(openQuickEntry), keyEquivalent: "").target = self
        file.addItem(withTitle: "Open File…", action: #selector(openFile), keyEquivalent: "o").target = self
        file.addItem(.separator())
        file.addItem(withTitle: "Close", action: #selector(closeWindowOrTab), keyEquivalent: "w").target = self
        let edit = submenu("Edit")
        edit.addItem(withTitle: "Undo", action: Selector(("undo:")), keyEquivalent: "z")
        edit.addItem(withTitle: "Redo", action: Selector(("redo:")), keyEquivalent: "z")
            .keyEquivalentModifierMask = [.command, .shift]
        edit.addItem(.separator())
        for (title, action, key) in [
            ("Cut", #selector(NSText.cut(_:)), "x"),
            ("Copy", #selector(NSText.copy(_:)), "c"),
            ("Paste", #selector(NSText.paste(_:)), "v"),
            ("Select All", #selector(NSText.selectAll(_:)), "a")
        ] {
            edit.addItem(withTitle: title, action: action, keyEquivalent: key)
        }
        edit.addItem(.separator())
        edit.addItem(withTitle: "Find Chats", action: #selector(findChats), keyEquivalent: "k").target = self
        let find = edit.addItem(withTitle: "Find Chats", action: #selector(findChats), keyEquivalent: "f")
        find.target = self
        find.isHidden = true
        find.allowsKeyEquivalentWhenHidden = true
        let view = submenu("View")
        let quick = view.addItem(withTitle: "Quick Open…", action: #selector(quickOpen), keyEquivalent: "K")
        quick.target = self
        quick.keyEquivalentModifierMask = [.command, .shift]
        let activity = view.addItem(withTitle: "Toggle Activity", action: #selector(toggleActivity), keyEquivalent: "i")
        activity.target = self
        activity.keyEquivalentModifierMask = [.option, .command]
        view.addItem(withTitle: "Toggle Sidebar", action: #selector(toggleSidebar), keyEquivalent: "b").target = self
        let alternate = view.addItem(withTitle: "Toggle Sidebar", action: #selector(toggleSidebar), keyEquivalent: "s")
        alternate.target = self
        alternate.keyEquivalentModifierMask = [.command, .control]
        alternate.isHidden = true
        alternate.allowsKeyEquivalentWhenHidden = true
        view.addItem(withTitle: "Customize Sidebar…", action: #selector(customizeSidebar), keyEquivalent: "").target = self
        view.addItem(withTitle: "Chat", action: #selector(showChat), keyEquivalent: "1").target = self
        view.addItem(withTitle: "Schedules", action: #selector(scheduled), keyEquivalent: "2").target = self
        view.addItem(withTitle: "Next Chat Needing Attention", action: #selector(nextPendingChat), keyEquivalent: "3").target = self
        view.addItem(withTitle: "Archived Chats", action: #selector(archivedChats), keyEquivalent: "4").target = self
        view.addItem(withTitle: "Toggle Workspace", action: #selector(browser), keyEquivalent: "b")
            .keyEquivalentModifierMask = [.command, .shift]
        view.addItem(withTitle: "Watch Browser", action: #selector(watchBrowser), keyEquivalent: "").target = self
        view.addItem(withTitle: "Pause Media in Astra’s Browser", action: #selector(toggleBrowserMedia),
                     keyEquivalent: "").target = self
        view.addItem(withTitle: "Usage Details…", action: #selector(showUsage), keyEquivalent: "u")
            .keyEquivalentModifierMask = [.command, .shift]
        view.addItem(withTitle: "Working Memory", action: #selector(showMemory), keyEquivalent: "").target = self
        view.addItem(withTitle: "Review Changes", action: #selector(showChanges), keyEquivalent: "").target = self
        view.addItem(withTitle: "Stop Task", action: #selector(stopTask), keyEquivalent: ".").target = self
        view.addItem(withTitle: "Take Control", action: #selector(takeControl), keyEquivalent: "").target = self
        view.addItem(.separator())
        view.addItem(withTitle: "Daily Card", action: #selector(toggleDailyCard), keyEquivalent: "").target = self
        themes.delegate = self
        view.addItem(withTitle: themes.title, action: nil, keyEquivalent: "").submenu = themes
        let fonts = NSMenu(title: "Chat Font")
        for title in [HelixStyle.current.textFace ?? "Inter", "System"] {
            let option = fonts.addItem(withTitle: title, action: #selector(changeFont(_:)), keyEquivalent: "")
            option.target = self
            option.tag = fonts.numberOfItems - 1
            option.state = (option.tag == 1) == session.typography.system ? .on : .off
            option.isEnabled = option.tag != 0 || HelixTypography.available || HelixStyle.current.textFace != nil
        }
        fonts.autoenablesItems = false
        chatFonts = fonts
        view.addItem(withTitle: fonts.title, action: nil, keyEquivalent: "").submenu = fonts
        for (title, key, change) in [("Larger Text", "+", 1), ("Smaller Text", "-", -1), ("Actual Size", "0", 0), ("Larger Text", "=", 1)] {
            let option = view.addItem(withTitle: title, action: #selector(changeTextSize(_:)), keyEquivalent: key)
            option.target = self
            option.tag = change
            if key == "=" {
                option.isHidden = true
                option.allowsKeyEquivalentWhenHidden = true
            }
        }
        let window = submenu("Window")
        window.addItem(withTitle: "Show Helix", action: #selector(showMain), keyEquivalent: "")
        window.addItem(withTitle: "Minimize", action: #selector(NSWindow.performMiniaturize(_:)), keyEquivalent: "m")
        window.addItem(withTitle: "Zoom", action: #selector(NSWindow.performZoom(_:)), keyEquivalent: "")
        NSApp.windowsMenu = window
        return menu
    }

    private func setUpStatusItem() {
        let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        if let icon = HelixMark.template {
            item.button?.image = icon
        } else {
            item.button?.title = "Helix"
        }
        item.button?.setAccessibilityLabel("Helix")
        self.item = item
        updateStatus()
    }

    #if HELIX_UI_TESTING
    func inspectMenuBar() -> HelixObject {
        setUpStatusItem()
        guard let status = item else { return [:] }
        defer {
            NSStatusBar.system.removeStatusItem(status)
            item = nil
            statusSignature = []
        }
        let icon = status.button?.image
        let titles = status.menu?.items.map(\.title) ?? []
        session.pretendStopped()
        let stopped = status.menu?.items.map(\.title) ?? []
        session.start()
        return [
            "visible": status.isVisible,
            "template": icon?.isTemplate ?? false,
            "pixels": icon?.representations.map(\.pixelsWide) ?? [],
            "label": status.button?.accessibilityLabel() ?? "",
            "titles": titles, "stopped": stopped, "started": status.menu?.items.map(\.title) ?? []
        ]
    }
    #endif

    private func planNotice() {
        guard !session.fixture, main.attachedSheet == nil, !showedPlanNotice, session.provider.flag("welcome") else { return }
        showedPlanNotice = true
        let alert = NSAlert()
        alert.messageText = "You’re using your ChatGPT plan"
        alert.informativeText = "Eligible requests in Helix use your ChatGPT plan or credits. You can review your usage and limits in ChatGPT settings."
        alert.addButton(withTitle: "Got it")
        alert.addButton(withTitle: "Manage usage")
        alert.beginSheetModal(for: main) { [weak self] response in
            self?.session.request("provider.acknowledge")
            if response == .alertSecondButtonReturn { HelixFormat.manageUsage() }
        }
    }

    private func updateStatus() {
        guard let item else { return }
        let active = session.threads.filter(\.isActive)
        let signature = [String(session.stopped)] + active.map(\.recordID) + session.questions.map(\.recordID)
            + session.threads.map { $0.string("title") }
        guard signature != statusSignature else { return }
        statusSignature = signature
        let menu = NSMenu()
        let serviceTitle = session.stopped ? "Start Helix Service" : "Stop Helix Service…"
        serviceAction?.title = serviceTitle
        menu.addItem(withTitle: "Show Helix", action: #selector(showMain), keyEquivalent: "").target = self
        menu.addItem(withTitle: "Quick Entry…", action: #selector(openQuickEntry), keyEquivalent: "").target = self
        menu.addItem(withTitle: "Schedules", action: #selector(scheduled), keyEquivalent: "").target = self
        item.button?.toolTip = "Helix · \(active.count) active · \(session.questions.count) questions"
        if !session.stopped {
            for (title, rows) in [("Questions", session.questions), ("Active chats", active)] where !rows.isEmpty {
                menu.addItem(.separator())
                menu.addItem(withTitle: title, action: nil, keyEquivalent: "")
                for row in rows.prefix(12) {
                    let threadID = row.string("thread", row.recordID)
                    let thread = session.threads.first { $0.recordID == threadID }
                    let name = thread?.string("title") ?? "Open chat"
                    let action = menu.addItem(withTitle: String(name.prefix(55)), action: #selector(openStatusItem(_:)), keyEquivalent: "")
                    action.representedObject = row
                    action.target = self
                }
            }
        }
        menu.addItem(.separator())
        menu.addItem(withTitle: serviceTitle, action: #selector(manageService), keyEquivalent: "").target = self
        menu.addItem(withTitle: "Quit Interface", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        item.menu = menu
    }

    @objc private func openStatusItem(_ sender: NSMenuItem) {
        guard let row = sender.representedObject as? HelixObject else { return }
        if row["items"] != nil { session.showQuestion(row) }
        else { session.show(.chat(row.recordID)) }
    }

    @objc private func newChat() {
        let quick = HelixQuickOpenState.shared
        // Reusing an unsent draft leaves the page unchanged, so the normal
        // page-change dismissal would leave the editor behind Quick Open.
        if quick.presented {
            quick.close { [weak self] in self?.newChat() }
            return
        }
        session.openWindow()
        session.newChat()
    }
    @objc private func changeFont(_ sender: NSMenuItem) {
        session.typography.system = sender.tag == 1
    }

    @objc private func changeTextSize(_ sender: NSMenuItem) {
        let points = sender.tag == 0 ? HelixTypography.normal : Int(session.typography.size) + sender.tag
        guard HelixTypography.sizes.contains(points) else { return }
        session.typography.size = CGFloat(points)
    }
    @objc private func newProject() { session.openWindow(); if session.connected { session.dialog = .newProject } }
    @objc private func scheduled() { session.show(.scheduled) }
    @objc private func nextPendingChat() { session.showNextPendingChat() }
    @objc private func browser() { HelixBrowserBroker.shared.toggle() }
    @objc private func watchBrowser() { HelixBrowserBroker.shared.watchBrowser() }
    @objc private func toggleBrowserMedia() {
        let broker = HelixBrowserBroker.shared
        broker.agentMediaPaused.toggle()
        UserDefaults.standard.set(broker.agentMediaPaused, forKey: "PauseAgentBrowserMedia")
    }
    @objc private func showUsage() {
        guard session.current else { return }
        showMain()
        session.showUsage()
    }
    @objc private func showChanges() {
        guard session.current, let project = session.project else { return }
        showMain()
        session.inspector = .changes(project.recordID)
    }
    @objc private func showMemory() {
        guard session.current else { return }
        showMain()
        session.inspector = .memory(.current)
    }
    func validateMenuItem(_ item: NSMenuItem) -> Bool {
        switch item.action {
        // A sheet belongs to its page and goes with it, together with anything typed there.
        case #selector(settingsAction), #selector(newChat), #selector(newProject), #selector(showChat), #selector(chooseTheme(_:)),
             #selector(scheduled), #selector(openStatusItem(_:)), #selector(quickOpen), #selector(findChats),
             #selector(archivedChats), #selector(showUsage), #selector(checkForUpdates):
            return main.attachedSheet == nil && session.dialog == nil
        // A wide window always shows the list of settings.
        case #selector(toggleSidebar):
            return main.attachedSheet == nil && (!session.settingsOpen || main.contentLayoutRect.width < HelixWindow.compactWidth)
        case #selector(showMemory), #selector(toggleActivity): return session.current
        case #selector(showChanges): return session.current && session.project != nil
        case #selector(nextPendingChat): return main.attachedSheet == nil && session.connected && !session.pendingThreadIDs.isEmpty
        case #selector(stopTask): return session.connected && session.active != nil
        case #selector(takeControl): return HelixBrowserBroker.shared.hasControl
        case #selector(watchBrowser): return !HelixBrowserBroker.shared.clearing
        case #selector(toggleBrowserMedia):
            item.state = HelixBrowserBroker.shared.agentMediaPaused ? .on : .off
            return true
        case #selector(toggleDailyCard):
            item.state = HelixDaily.shared.shown ? .on : .off
            return true
        default: return true
        }
    }

    @objc private func openFile() {
        showMain()
        HelixBrowserBroker.shared.chooseFile()
    }

    @objc private func closeWindowOrTab() {
        guard let window = NSApp.keyWindow ?? NSApp.mainWindow ?? main else { return }
        if window === main, HelixBrowserBroker.shared.closeFocusedTab(in: window) { return }
        window.performClose(nil)
    }

    @objc private func showChat() { session.showChat() }
    @objc private func customizeSidebar() { session.customizeSidebar() }
    @objc private func findChats() { session.showSidebar(.search) }
    @objc private func archivedChats() { session.showSidebar(.toggleArchive) }
    @objc private func openQuickEntry() { quickEntry.open() }
    @objc private func quickOpen() {
        session.openWindow()
        HelixQuickOpenState.shared.toggle(in: main, session: session)
    }
    @objc private func toggleActivity() {
        guard session.current else { return }
        showMain()
        if session.activityPresented { session.closeActivity() } else { session.showActivity() }
    }
    @objc private func stopTask() {
        guard session.current, let run = session.active else { return }
        session.stopTask(run)
    }
    @objc private func takeControl() { HelixBrowserBroker.shared.handoffIfActive() }
    @objc private func toggleDailyCard() { HelixDaily.shared.shown.toggle() }
    @objc private func chooseTheme(_ item: NSMenuItem) {
        if let id = item.representedObject as? String { session.appearance.style = .named(id) }
    }
    @objc private func toggleSidebar() { session.openWindow(); session.sidebar.toggle() }
    @objc private func manageService() {
        showMain()
        if session.stopped { session.start() }
        else { session.confirmStop() }
    }

    private func updateNotificationState(_ status: UNAuthorizationStatus?) {
        notificationAction?.title = (status ?? .notDetermined) == .notDetermined ? "Enable Notifications…" : "Notification Settings…"
    }

    @objc private func enableNotifications() {
        Task {
            do { try await HelixNotices.shared.allow() } catch { session.failure = error.localizedDescription }
        }
    }

    func applicationDidBecomeActive(_ notification: Notification) {
        // The user may be back from macOS settings.
        HelixNotices.shared.refresh()
    }

    /// The user cannot see this chat now.
    private func away(from thread: String) -> Bool {
        !main.isKeyWindow || session.settingsOpen || session.threadID != thread
    }

    private func notify(_ question: HelixObject) {
        let thread = question.string("thread")
        if away(from: thread) { HelixNotices.shared.question(question.recordID, in: thread) }
    }

    /// With Helix in front, the chat list already shows what ended.
    private func notifyEnded(_ thread: HelixObject) {
        if !NSApp.isActive { HelixNotices.shared.ended(thread) }
    }

    /// A reset is usually hidden in the Usage popover. Questions need a
    /// foreground banner only while Settings covers the chat.
    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification,
        withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void
    ) {
        let reset = notification.request.content.userInfo["reset"] != nil
        Task { @MainActor in completionHandler(reset || self.session.settingsOpen ? [.banner, .list] : []) }
    }

    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping () -> Void
    ) {
        let info = response.notification.request.content.userInfo
        if info["reset"] != nil {
            #if !HELIX_UI_TESTING
            let link = (info["announcement"] as? String).flatMap(HelixFormat.webURL)
            Task { @MainActor in NSWorkspace.shared.open(link ?? HelixFormat.usageURL) }
            #endif
        } else if let thread = info["thread"] as? String, let question = info["question"] as? String {
            Task { @MainActor in self.session.showQuestion(question, in: thread) }
        } else if let thread = info["thread"] as? String {
            Task { @MainActor in self.session.show(.chat(thread)) }
        }
        completionHandler()
    }
}

extension HelixDelegate: NSMenuDelegate {
    func menuNeedsUpdate(_ menu: NSMenu) {
        guard menu === themes else { return }
        menu.removeAllItems()
        for style in HelixStyle.all {
            let item = menu.addItem(withTitle: style.name, action: #selector(chooseTheme(_:)), keyEquivalent: "")
            item.target = self
            item.representedObject = style.id
            item.state = session.appearance.style == style ? .on : .off
        }
    }
}
