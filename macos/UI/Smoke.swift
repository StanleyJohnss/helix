#if HELIX_UI_TESTING
import AppIntents
import AppKit
import QuartzCore
import SwiftUI
import WebKit

/// Fixture builds can drive the same service and state transitions as the
/// native controls. Only the application's own view is rasterized.
@MainActor enum HelixSmoke {
    private struct Failure: LocalizedError {
        let message: String
        var errorDescription: String? { message }
        init(_ text: String) { message = text }
    }

    static func run(_ session: HelixSession, window: NSWindow) async -> Int32 {
        let root = Transport.root
        let restored = FileManager.default.fileExists(atPath: root.appendingPathComponent("ui-restart.json").path)
        let file = root.appendingPathComponent("smoke.json")
        guard ProcessInfo.processInfo.environment["HELIX_UI_SMOKE"].map({
            URL(fileURLWithPath: $0).standardizedFileURL.resolvingSymlinksInPath() == file
        }) == true else { return 2 }
        var report: [Any] = []
        var output = root.appendingPathComponent("smoke-results.json")
        func save() throws {
            try JSONSerialization.data(withJSONObject: report, options: [.prettyPrinted, .sortedKeys])
                .write(to: output, options: .atomic)
        }
        do {
            guard let steps = try JSONSerialization.jsonObject(with: Data(contentsOf: file)) as? [HelixObject] else {
                throw Failure("Expected a command array.")
            }
            if steps.contains(where: { ["installUpdate", "restartInterface"].contains($0.string("cmd")) }) {
                output = root.appendingPathComponent("smoke-before.json")
            }
            window.alphaValue = 0
            if ProcessInfo.processInfo.environment["HELIX_UI_CHECK_AX"] == "1" {
                // AXWindows only includes windows on the active Space. Keep this
                // transparent fixture behind the user even when they switch Spaces.
                window.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]
            }
            if steps.contains(where: { $0.flag("accessibility") || ["pressQuestion", "pressAX", "sendOption", "shortcut", "escape",
                                                        "controls", "quickOpen", "keys", "click"].contains($0.string("cmd")) }) {
                // AppKit needs a window number for local events and the AX window list.
                window.orderBack(nil)
            }
            session.exitForUpdate = {}
            await session.refresh()
            if session.threadID != nil && !session.current { await settle(session) }
            guard session.fixture else { throw Failure(session.offline ?? "Missing test provider.") }
            // Never take focus from the user, even when a step opens a chat.
            session.openWindow = {}
            session.readingWindow = { true }
            session.markViewed()
            var queue = steps[...]
            while let step = queue.popFirst() {
                let command = step.string("cmd")
                var args = step.object("args")
                if session.failure != nil { throw Failure(session.failure!) }
                var outcome: Any = ["ok": true]
                switch command {
                case "quit":
                    report.append(outcome)
                    try save()
                    // The update helper verifies the live process as well as its receipt.
                    if restored && session.updateHealthy { try await Task.sleep(for: .milliseconds(1100)) }
                    return 0
                case "next":
                    // A long run arrives in parts, so the report does not grow with it.
                    // AppKit empties its outer autorelease pool after an event, and no user gives one here.
                    if let event = NSEvent.otherEvent(with: .applicationDefined, location: .zero, modifierFlags: [], timestamp: 0,
                                                      windowNumber: 0, context: nil, subtype: 0, data1: 0, data2: 0) {
                        NSApp.postEvent(event, atStart: false)
                    }
                    report = [["next": step.number("cycle")]]
                    try save()
                    let more = root.appendingPathComponent("smoke-next.json")
                    let parent = getppid()
                    while !FileManager.default.fileExists(atPath: more.path) {
                        // Without the script nobody would end this window.
                        if getppid() != parent { throw Failure("The script that gives the steps has ended.") }
                        try await Task.sleep(for: .milliseconds(20))
                    }
                    guard let steps = try JSONSerialization.jsonObject(with: Data(contentsOf: more)) as? [HelixObject] else {
                        throw Failure("Expected a command array.")
                    }
                    try FileManager.default.removeItem(at: more)
                    queue += steps
                    report = []
                    continue
                case "resize":
                    window.setContentSize(.init(width: CGFloat(max(540, min(step.number("width"), 1920))),
                                                height: CGFloat(max(460, min(step.number("height"), 1400)))))
                case "closePanels":
                    let broker = HelixBrowserBroker.shared
                    if step.flag("tabs") {
                        for tab in broker.workspace.documents { broker.close(tab) }
                        for tab in broker.tabs { broker.close(tab) }
                    }
                    broker.hideBrowser()
                    session.inspector = nil
                case "capture":
                    let name = step.string("name")
                    guard name.range(of: #"^[a-z0-9_-]{1,48}$"#, options: .regularExpression) != nil
                    else { throw Failure("Invalid capture name.") }
                    let width = CGFloat(max(540, min(step.number("width"), 1920)))
                    let height = CGFloat(max(460, min(step.number("height"), 1400)))
                    if step["width"] != nil { window.setContentSize(.init(width: width, height: height)) }
                    if let dark = step["dark"] as? Bool {
                        window.appearance = NSAppearance(named: HelixStyle.current.forced ?? (dark ? .darkAqua : .aqua))
                    }
                    if let show = step["sidebar"] as? Bool { session.sidebar = show }
                    try await Task.sleep(for: .milliseconds(350))
                    let output = root.appendingPathComponent(name + ".png")
                    let surface = step.string("surface")
                    if ["usage", "context", "activity", "effort", "setup", "account", "section", "tabs", "usageDetails"].contains(surface) {
                        let view = Group {
                            if surface == "setup" {
                                HelixSetupView(transport: session.transport,
                                    plan: SettingsSession("provider", session.transport, {}, initial: session.provider),
                                    mail: SettingsSession("gmail", session.transport, {}, initial: session.gmail)) { _ in }
                            } else if surface == "account" {
                                HelixAccountMenu(session: session) {}
                            } else if surface == "tabs" {
                                HelixTabEditor(session: session)
                            } else if surface == "usageDetails" {
                                VStack(alignment: .leading, spacing: 16) {
                                    HelixUsageDetails(session: session, height: CGFloat(step.number("height")))
                                }
                                .padding(24).frame(width: 430)
                            } else if surface == "section" {
                                HelixSectionStyle(id: HelixSections.shared.all.first?.id ?? "")
                            } else if surface == "effort" {
                                HelixEffortPicker(model: session.selectedModel, models: session.provider.rows("models"),
                                                  selection: .constant(step.string("effort", "persistent")),
                                                  speed: .constant(step.string("speed")),
                                                  chooseModel: session.selectModel)
                            } else if surface == "activity" {
                                HelixSidePanel(session: session, inspector: session.activityPanel ?? .activityList)
                                    .frame(width: 376, height: 620)
                            } else if surface == "context" {
                                HelixUsageControl(session: session).contextDetails
                            } else {
                                HelixUsageControl(session: session).usageDetails
                            }
                        }.background(Color(nsColor: .windowBackgroundColor))
                        let host = NSHostingView(rootView: view)
                        let panel = NSPanel(contentRect: NSRect(origin: .zero, size: host.fittingSize),
                                            styleMask: .borderless, backing: .buffered, defer: false)
                        panel.appearance = window.appearance
                        panel.contentView = host
                        try await Task.sleep(for: .milliseconds(surface == "usageDetails" ? 900 : 150))
                        if surface == "activity", step.number("scrollBack") > 0 {
                            let distance = CGFloat(step.number("scrollBack"))
                            guard let scroll = views(host).compactMap({ $0 as? NSScrollView }).first(where: {
                                $0.frame.height > 180 && ($0.documentView?.bounds.height ?? 0) > $0.frame.height + distance
                            }), let doc = scroll.documentView else { throw Failure("The activity view has no scroll range.") }
                            let end = doc.bounds.height - scroll.documentVisibleRect.height
                            scroll.contentView.scroll(to: CGPoint(x: 0, y: doc.isFlipped ? end - distance : distance))
                            scroll.reflectScrolledClipView(scroll.contentView)
                            try await Task.sleep(for: .milliseconds(180))
                        }
                        try rasterize(panel, file: output)
                    } else if surface == "sheet" {
                        guard let sheet = window.attachedSheet else { throw Failure("No open sheet to capture.") }
                        try await capture(front(sheet), file: output)
                    } else {
                        try await capture(window, file: output)
                    }
                    outcome = ["capture": name]
                case "document":
                    session.connectWorkspace()
                    outcome = try await document(window, step)
                case "style":
                    session.appearance.style = HelixStyle.named(step.string("id"))
                    try await Task.sleep(for: .milliseconds(250))
                case "daily":
                    if step["shown"] != nil { HelixDaily.shared.shown = step.flag("shown") }
                    if step["tip"] != nil {
                        _ = try await session.transport.send("tip.set", ["enabled": step.flag("tip")])
                        await HelixDaily.shared.prepare { try await session.transport.send($0) }
                    }
                    if step["turn"] != nil { HelixDaily.shared.next() }
                    if step["card"] != nil, !HelixDaily.shared.open(step.string("card")) { throw Failure("Unknown daily card.") }
                    outcome = ["card": HelixDaily.shared.card.id, "shown": HelixDaily.shared.shown,
                               "waiting": HelixDaily.shared.tipWaiting]
                case "action":
                    // What Shortcuts does with a filled in action.
                    let chat = try await HelixChatQuery().entities(for: [args.string("chat")]).first
                    do {
                        switch step.string("name") {
                        case "start":
                            var action = HelixStartChatIntent()
                            action.message = args.string("message")
                            action.project = try await HelixProjectQuery().entities(for: [args.string("project")]).first
                            action.files = args.strings("files").map { IntentFile(fileURL: URL(fileURLWithPath: $0)) }
                                + args.strings("contents").map { IntentFile(data: Data($0.utf8), filename: args.string("filename", "content.txt")) }
                            outcome = ["chat": try await action.perform().value?.id ?? ""]
                        case "reply":
                            guard let chat else { throw Failure("Missing chat.") }
                            var action = HelixChatResultIntent()
                            action.chat = chat
                            action.wait = args.flag("wait")
                            outcome = ["text": try await action.perform().value ?? ""]
                        case "open":
                            guard let chat else { throw Failure("Missing chat.") }
                            var action = HelixOpenChatIntent()
                            action.chat = chat
                            _ = try await action.perform()
                            outcome = ["thread": session.threadID ?? ""]
                        default:
                            outcome = ["projects": try await HelixProjectQuery().suggestedEntities().map(\.name),
                                       "chats": try await HelixChatQuery().suggestedEntities().map(\.id)]
                        }
                    } catch let error as HelixIntentError {
                        outcome = ["error": String(localized: error.localizedStringResource)]
                    } catch { outcome = ["error": error.localizedDescription] }
                case "checkpoint":
                    try session.checkpoint(preflight: true)
                    try session.checkpoint(preflight: false)
                case "restartInterface":
                    guard let delegate = NSApp.delegate as? HelixDelegate, !restored,
                          let next = step["after"] as? [HelixObject] else {
                        throw Failure("Expected an isolated restart and a second script.")
                    }
                    try JSONSerialization.data(withJSONObject: next).write(to: file, options: .atomic)
                    try await delegate.relaunchInterface()
                    report.append(outcome)
                    try save()
                    return 0
                case "update.check", "update.cancel":
                    let info = try await session.updateRequest(command)
                    session.receiveUpdate(info)
                    outcome = info
                case "installUpdate":
                    var path = [CChar](repeating: 0, count: Int(PATH_MAX))
                    guard realpath(Bundle.main.bundlePath, &path) != nil,
                          String(cString: path).hasPrefix("/private/tmp/"),
                          Bundle.main.bundleIdentifier == "org.helix.desktop.fixture",
                          Bundle.main.object(forInfoDictionaryKey: "HelixFixture") as? Bool == true,
                          session.fixture, session.updateHealthy else {
                        throw Failure("The swap check requires a healthy fixture copy in /private/tmp.")
                    }
                    let finish = ContinuousClock.now.advanced(by: .seconds(60))
                    while session.update.string("status") != "ready" && ContinuousClock.now < finish {
                        try await Task.sleep(for: .milliseconds(150))
                        await session.refresh(force: true)
                        if session.update.string("status") == "error" {
                            throw Failure(session.update.string("message", "Update preparation failed."))
                        }
                    }
                    guard session.update.string("status") == "ready" else { throw Failure("No prepared update.") }
                    let started = Int64(Date.now.timeIntervalSince1970 * 1000)
                    session.receiveUpdate(try await session.updateRequest("update.install"))
                    while !session.restarting && ContinuousClock.now < finish {
                        try await Task.sleep(for: .milliseconds(150))
                        await session.refresh(force: true)
                    }
                    guard session.restarting else { throw Failure("Update never reached a safe restart boundary.") }
                    var final = session.update
                    final["install_started_ms"] = started
                    final["exiting_ms"] = Int64(Date.now.timeIntervalSince1970 * 1000)
                    report.append(final)
                    try save()
                    return 0
                case "statusItem":
                    guard let delegate = NSApp.delegate as? HelixDelegate else { throw Failure("Missing UI delegate.") }
                    outcome = delegate.inspectMenuBar()
                case "quickEntry":
                    guard let entry = (NSApp.delegate as? HelixDelegate)?.quickEntry else { throw Failure("Missing UI delegate.") }
                    let quick = session.quick
                    if step.flag("close") { entry.close() } else { entry.open() }
                    if let text = step["text"] as? String { quick.draft.text = text }
                    if let path = step["file"] as? String { quick.draft.attach([URL(fileURLWithPath: path)]) }
                    if step["project"] != nil { quick.project = step["project"] as? String }
                    if let thread = step["lost"] as? String {
                        // As after a send whose reply never came.
                        quick.thread = thread
                        quick.attempted = step["attempted"] as? String ?? quick.message
                    }
                    try await Task.sleep(for: .milliseconds(400))
                    if let name = step["name"] as? String, let panel = entry.panel {
                        panel.appearance = NSAppearance(named: step.flag("dark") ? .darkAqua : .aqua)
                        try await Task.sleep(for: .milliseconds(250))
                        try rasterize(panel, file: root.appendingPathComponent(name + ".png"))
                    }
                    let thread = quick.thread
                    if step.flag("send") {
                        entry.send()
                        for _ in 0..<100 where entry.panel != nil && quick.error == nil { try await Task.sleep(for: .milliseconds(50)) }
                    }
                    outcome = ["open": entry.panel != nil, "text": quick.draft.text, "files": quick.draft.files.count,
                               "project": quick.project ?? "", "error": quick.error ?? "", "blocker": session.quickEntryBlocker ?? "",
                               "thread": thread, "selected": session.threadID ?? ""]
                case "inspect":
                    outcome = try await inspect(session, window, controls: step.flag("accessibility"))
                case "textStyle":
                    let title = step.string("title")
                    guard ["Larger Text", "Smaller Text", "Actual Size", "Inter", "System"].contains(title),
                          let menu = NSApp.mainMenu?.item(withTitle: "View")?.submenu,
                          let item = menu.item(withTitle: title) ?? menu.item(withTitle: "Chat Font")?.submenu?.item(withTitle: title),
                          let action = item.action, NSApp.sendAction(action, to: item.target, from: item)
                    else { throw Failure("The reading preference is unavailable.") }
                    outcome = ["size": session.typography.size, "system": session.typography.system]
                case "toggleSection":
                    guard HelixSidebarPreferences.shared.toggle(step.string("section")) else {
                        throw Failure("Could not save sidebar layout.")
                    }
                case "section":
                    let sections = HelixSections.shared
                    let id = sections.all.first { $0.name == args.string("section") }?.id
                    let success = switch step.string("action") {
                    case "add": sections.add(args.string("name"), chat: args["thread"] as? String)
                    case "assign": sections.assign(args.string("thread"), to: id)
                    case "remove": id.map(sections.remove) ?? false
                    case "chat": { session.newChat(section: id); return id != nil }()
                    default: false
                    }
                    guard success else { throw Failure("Could not change the sections.") }
                case "archive":
                    guard let thread = session.threads.first(where: { $0.recordID == args.string("thread") }),
                          session.archive(thread) else { throw Failure("Could not archive the chat.") }
                case "undoArchive":
                    guard let recent = HelixArchive.shared.recent else { throw Failure("Nothing to undo.") }
                    session.unarchive(recent.chats, open: recent.open)
                case "layout":
                    let layout = HelixLayout.shared, sections = HelixSections.shared
                    let ids = sections.all.map(\.id), name = args.string("group")
                    let group = sections.all.first { $0.name == name }?.id ?? name
                    let success = switch step.string("action") {
                    case "move": layout.move(group, to: Int(args.number("to")), sections: ids)
                    case "hide": layout.setHidden(group, true)
                    case "show": layout.setHidden(group, false)
                    case "compact": layout.setCompact(args.flag("on"))
                    case "reset": layout.reset()
                    case "style": sections.style(group, icon: args["icon"] as? String, color: args["color"] as? String)
                    case "edit": { args.flag("on") ? session.customizeSidebar() : (layout.editing = false); return true }()
                    case "tab": { HelixPanelTab(rawValue: name).map(session.openTab) != nil }()
                    case "moveTab": HelixPanelTab(rawValue: name).map { layout.move($0, to: Int(args.number("to"))) } ?? false
                    case "hideTab": HelixPanelTab(rawValue: name).map { layout.setHidden($0, true) } ?? false
                    case "showTab": HelixPanelTab(rawValue: name).map { layout.setHidden($0, false) } ?? false
                    default: false
                    }
                    guard success else { throw Failure("Could not change the layout.") }
                case "toggleBrowser":
                    HelixBrowserBroker.shared.toggle()
                case "controls":
                    // A window opened behind another app never becomes key, and
                    // must still leave room for its close button.
                    guard !window.isKeyWindow, session.controlsInset == 0 else { throw Failure("The window is in front.") }
                    // Keep the window out of the display list while its normal opacity
                    // enables title bar measurement. AppKit can clamp offscreen coordinates.
                    window.orderOut(nil)
                    window.alphaValue = 1
                    window.delegate?.windowDidResize?(Notification(name: NSWindow.didResizeNotification, object: window))
                    let inset = session.controlsInset
                    window.alphaValue = 0
                    window.orderBack(nil)
                    guard let zoom = window.standardWindowButton(.zoomButton),
                          inset >= zoom.convert(zoom.bounds, to: nil).maxX
                    else { throw Failure("The title covers the window controls.") }
                case "escape":
                    window.makeFirstResponder(nil)
                    guard let event = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [],
                        timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
                        context: nil, characters: "\u{1b}", charactersIgnoringModifiers: "\u{1b}", isARepeat: false, keyCode: 53)
                    else { throw Failure("No Escape event.") }
                    // Direct delivery to an inactive window skips AppKit's local monitors.
                    let detail = window.contentView.flatMap { views($0).compactMap { $0 as? HelixDetailKeys.Monitor }.first }
                    if detail?.handle(event) != true { window.sendEvent(event) }
                case "quickOpen":
                    // Type and choose as a person would: through the field.
                    let quick = HelixQuickOpenState.shared
                    // The soak check sends two bare toggles. A scripted
                    // selection may continue typing into an open field.
                    if step["text"] == nil, step["press"] == nil {
                        quick.toggle(in: window, session: session)
                        break
                    }
                    if !quick.presented { quick.toggle(in: window, session: session) }
                    try await Task.sleep(for: .milliseconds(300))
                    guard let field = window.firstResponder as? NSTextView, field.isFieldEditor else {
                        throw Failure("Quick Open did not take the keyboard.")
                    }
                    if let text = step["text"] as? String {
                        field.insertText(text, replacementRange: NSRange(location: 0, length: field.string.utf16.count))
                        try await Task.sleep(for: .milliseconds(step["wait"] == nil ? 600 : Int(step.number("wait"))))
                    }
                    let keys: [String: (UInt16, String)] = ["down": (125, "\u{F701}"), "up": (126, "\u{F700}"), "return": (36, "\r")]
                    for key in step.strings("press") {
                        guard let (code, text) = keys[key],
                              let event = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [],
                                timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
                                context: nil, characters: text, charactersIgnoringModifiers: text, isARepeat: false, keyCode: code)
                        else { throw Failure("Unknown key.") }
                        window.sendEvent(event)
                        try await Task.sleep(for: .milliseconds(60))
                    }
                    if step.strings("press").contains("return") { try await Task.sleep(for: .milliseconds(900)) }
                case "passage":
                    for _ in 0..<step.number("later") { await session.loadLater() }
                    if let view = session.shownArtifacts.first {
                        // One change by hand, one that only a regular update brings.
                        if let state = step["save"] as? HelixObject { session.saveArtifact(view, state: state) }
                        if let state = step["change"] as? HelixObject {
                            _ = try await session.transport.send("artifact_state", [
                                "artifact_id": view.string("artifact_id"), "revision": view.number("revision"), "state": state])
                            await session.refresh()
                        }
                    }
                    if step.flag("leave") { session.leavePassage() }
                    try await Task.sleep(for: .milliseconds(400))
                case "shortcut":
                    let key = step.string("key")
                    let codes: [String: UInt16] = ["f": 3, "k": 40, ",": 43, "1": 18, "3": 20, "w": 13, ".": 47]
                    if key == "w" {
                        guard let view = window.contentView, let field = views(view).compactMap({ $0 as? NSTextField })
                            .first(where: { $0.placeholderString == "Search files or enter a URL" }),
                              window.makeFirstResponder(field) else { throw Failure("Missing Workspace search field.") }
                    }
                    guard let code = codes[key],
                          let event = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: .command,
                                timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
                                context: nil, characters: key, charactersIgnoringModifiers: key, isARepeat: false, keyCode: code),
                          NSApp.mainMenu?.performKeyEquivalent(with: event) == true
                    else { throw Failure("Command-\(key) did not reach its menu action.") }
                    try await Task.sleep(for: .milliseconds(260))
                    if key == "f" {
                        let editor = window.firstResponder as? NSTextView
                        guard session.sidebar, editor?.isFieldEditor == true else {
                            throw Failure("Find did not open and focus the search field.")
                        }
                    }
                    if key == "w", !window.isVisible || HelixBrowserBroker.shared.current != nil {
                        throw Failure("Command-W did not close the only tab while keeping the window.")
                    }
                    if HelixBrowserBroker.shared.paused { throw Failure("A shortcut paused manual control.") }
                case "composition":
                    guard let field = front(window).firstResponder as? NSTextView else {
                        throw Failure("Missing text input for composition.")
                    }
                    if let commit = step["commit"] as? String {
                        guard field.hasMarkedText() else { throw Failure("Composition ended before the commit.") }
                        field.insertText(commit, replacementRange: field.markedRange())
                    } else {
                        field.setMarkedText("未", selectedRange: NSRange(location: 1, length: 0),
                                            replacementRange: field.selectedRange())
                    }
                    let tab = try keyEvent("tab", in: front(window))
                    var state = focus(session, window)
                    state["trapped"] = HelixQuickOpenState.shared.swallows(tab)
                    outcome = state
                case "pressAX":
                    let identifier = "helix." + step.string("control")
                    let result = await HelixAccessibilityProbe.read(in: window.title, controls: true, press: identifier)
                    guard result.pressed else {
                        let count = result.controls.filter { $0["id"] == identifier }.count
                        throw Failure("Could not press \(identifier) in the fixture window. Found \(count) matches.")
                    }
                    try await Task.sleep(for: .milliseconds(200))
                    outcome = focus(session, window)
                case "keys":
                    for key in step.strings("keys") {
                        try send(key, to: window)
                        try await Task.sleep(for: .milliseconds(max(120, step.number("pause_ms"))))
                    }
                    outcome = focus(session, window)
                case "click":
                    // A point in the front window, measured from its top left corner.
                    let target = front(window)
                    guard let content = target.contentView else { throw Failure("Nothing to click.") }
                    var point = NSPoint(x: Double(step.number("x")), y: content.bounds.height - Double(step.number("y")))
                    if step["row"] != nil {
                        guard let place = transcript(window)?.point(in: step) else { throw Failure("No row to click.") }
                        point = place
                    }
                    let hit = content.hitTest(point)
                    if let button = hit as? NSButton, let list = transcript(window), button.isDescendant(of: list) {
                        // NSButton tracks the real pointer during mouseDown. Activate only the
                        // button hit at the requested point in the offscreen transcript.
                        button.performClick(nil)
                        try await Task.sleep(for: .milliseconds(300))
                        break
                    }
                    if let text = hit, text is MarkdownTextView || text is MarkdownGridPage {
                        // These follow the pointer until the button is up.
                        let events = [NSEvent.EventType.leftMouseDown, .leftMouseUp].compactMap {
                            NSEvent.mouseEvent(with: $0, location: point, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                               windowNumber: target.windowNumber, context: nil, eventNumber: 1,
                                               clickCount: Int(max(1, step.number("times"))), pressure: 1)
                        }
                        if text is MarkdownTextView { target.makeFirstResponder(text) }
                        NSApp.postEvent(events[1], atStart: false)
                        text.mouseDown(with: events[0])
                        try await Task.sleep(for: .milliseconds(300))
                        break
                    }
                    let start = point
                    let dx = CGFloat(step.number("dragX"))
                    var events: [(NSEvent.EventType, CGFloat)] = [(.leftMouseDown, 0)]
                    if dx != 0 { events += [(.leftMouseDragged, dx / 2), (.leftMouseDragged, dx)] }
                    events.append((.leftMouseUp, dx))
                    for click in 1...max(1, step.number("times")) {
                        for (type, offset) in events {
                            let point = NSPoint(x: start.x + offset, y: start.y)
                            guard let event = NSEvent.mouseEvent(with: type, location: point, modifierFlags: [],
                                timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: target.windowNumber,
                                context: nil, eventNumber: 1, clickCount: Int(click), pressure: 1) else { throw Failure("No click event.") }
                            target.sendEvent(event)
                        }
                    }
                    try await Task.sleep(for: .milliseconds(max(350, step.number("pause_ms"))))
                    outcome = focus(session, window)
                case "pointAt":
                    // The pointer over a row, and then perhaps another chat. The real pointer
                    // is elsewhere, and the next change of the page finds that out.
                    guard let list = transcript(window), let point = list.point(in: step),
                          let event = NSEvent.mouseEvent(with: .mouseMoved, location: point, modifierFlags: [],
                            timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
                            context: nil, eventNumber: 1, clickCount: 0, pressure: 0) else { throw Failure("No row to point at.") }
                    if let page = window.contentView?.hitTest(point) as? MarkdownGridPage { page.mouseMoved(with: event) }
                    list.documentView?.mouseMoved(with: event)
                    if let other = step["thread"] as? String {
                        session.show(.chat(other))
                        window.contentView?.layoutSubtreeIfNeeded()
                    }
                    outcome = ["list": list.report]
                case "compare":
                    // While a reply grows, the list is what making it anew gives. The text is
                    // read aside, so a moment without it is no difference.
                    guard let list = transcript(window) else { throw Failure("No list.") }
                    let end = ContinuousClock.now.advanced(by: .seconds(max(1, step.number("seconds"))))
                    var rows: [String] = [], looks = 0, behind = 0, longest = 0, last = ""
                    let before = list.streamed?() ?? 0
                    session.start()
                    while ContinuousClock.now < end {
                        guard let found = list.compare?() else { throw Failure("Nothing to compare.") }
                        if !found.rows.isEmpty { rows.append(found.rows) }
                        behind = found.parts.isEmpty ? 0 : behind + 1
                        if behind > longest { (longest, last) = (behind, found.parts) }
                        looks += 1
                        try await Task.sleep(for: .milliseconds(20))
                    }
                    outcome = ["compared": ["rows": rows, "looks": looks, "longest": longest, "last": last, "streamed": (list.streamed?() ?? 0) - before]]
                case "bars":
                    // As when a mouse is connected or taken away.
                    MarkdownSideways.shows = step.flag("visible")
                    NotificationCenter.default.post(name: NSScroller.preferredScrollerStyleDidChangeNotification, object: nil)
                    try await Task.sleep(for: .milliseconds(300))
                case "leave":
                    // An answer grows, and another chat opens before the new text is read.
                    guard let last = session.events.last(where: { $0.string("kind") == "assistant" }) else { throw Failure("No answer.") }
                    var short = last
                    short["text"] = String(last.string("text").prefix(40))
                    session.replace(short)
                    try await Task.sleep(for: .milliseconds(500))
                    session.replace(last)
                    session.show(.chat(step.string("thread")))
                    window.contentView?.layoutSubtreeIfNeeded()
                    try await Task.sleep(for: .milliseconds(500))
                case "pasteImage":
                    guard let id = session.threadID, let view = window.contentView,
                          let editor = views(view).compactMap({ $0 as? NSTextView }).first(where: { $0.editsHelixDraft(session.draft(id)) }),
                          let tiff = NSImage(systemSymbolName: "photo", accessibilityDescription: nil)?.tiffRepresentation
                    else { throw Failure("Missing paste target.") }
                    let board = NSPasteboard.withUniqueName()
                    defer { board.releaseGlobally() }
                    let draft = session.draft(id)
                    let before = draft.files.count
                    guard board.setData(tiff, forType: .tiff), editor.readSelection(from: board, type: .tiff)
                    else { throw Failure("The editor rejected the TIFF paste.") }
                    while draft.pendingPaste > 0 { try await Task.sleep(for: .milliseconds(15)) }
                    guard draft.files.count == before + 1, let path = draft.files.last,
                          NSImage(contentsOfFile: path) != nil
                    else { throw Failure(session.failure ?? "No pasted image was saved.") }
                case "wake":
                    guard let active = session.active else { throw Failure("Expected a waiting task.") }
                    session.wake(active)
                case "scrollTranscript":
                    // A chat switch can finish before SwiftUI installs the new
                    // document. Wait for its geometry before measuring offsets.
                    func transcript() -> NSScrollView? {
                        guard session.current, let host = window.contentView else { return nil }
                        host.layoutSubtreeIfNeeded()
                        return views(host).compactMap { $0 as? NSScrollView }.first { view in
                            let size = view.frame.size
                            let content = view.documentView?.bounds.height ?? 0
                            return size.width > 400 && size.height > 180 && content > size.height + 620
                        }
                    }
                    let deadline = ContinuousClock.now.advanced(by: .seconds(2))
                    var ready = transcript()
                    while ready == nil && ContinuousClock.now < deadline {
                        try await Task.sleep(for: .milliseconds(30))
                        ready = transcript()
                    }
                    guard let id = session.threadID, let scroll = ready, let doc = scroll.documentView else {
                        throw Failure("No long transcript.")
                    }
                    let away = CGFloat(step.number("distance"))
                    let end = doc.bounds.height - scroll.documentVisibleRect.height
                    scroll.contentView.scroll(to: CGPoint(x: 0, y: doc.isFlipped ? end - away : away))
                    scroll.reflectScrolledClipView(scroll.contentView)
                    try await Task.sleep(for: .milliseconds(350))
                    let visible = scroll.documentVisibleRect
                    outcome = ["pinned": session.draft(id).pinned, "height": visible.height,
                               "gap": doc.isFlipped ? doc.bounds.maxY - visible.maxY : visible.minY]
                case "sidebarShortcut":
                    // A chat that just opened moves focus to its own editor.
                    try await Task.sleep(for: .milliseconds(300))
                    let before = session.sidebar
                    let focused = window.firstResponder
                    guard let event = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: .command,
                        timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
                        context: nil, characters: "b", charactersIgnoringModifiers: "b", isARepeat: false, keyCode: 11),
                        NSApp.mainMenu?.performKeyEquivalent(with: event) == true, session.sidebar != before
                    else { throw Failure("Command-B did not toggle the sidebar.") }
                    try await Task.sleep(for: .milliseconds(220))
                    if let focused, focused is NSTextView, focused !== window.firstResponder {
                        throw Failure("Command-B moved focus out of the editor.")
                    }
                case "editor":
                    outcome = try await editor(session, window, step)
                case "measure":
                    outcome = try await measure(session, window, root, step)
                case "front":
                    // On screen without taking the keyboard, so animations and occlusion are real.
                    window.setContentSize(.init(width: max(540, CGFloat(step.number("width"))), height: max(460, CGFloat(step.number("height")))))
                    window.alphaValue = 1
                    window.orderFrontRegardless()
                    try await Task.sleep(for: .milliseconds(500))
                case "probe":
                    outcome = try await HelixSmokeProbe(session, window).run(step)
                case "history":
                    outcome = try history(session, step)
                case "turnStatus":
                    // Wait for the live line of the latest turn to say this. Stages can be short.
                    let finish = ContinuousClock.now.advanced(by: .seconds(20))
                    var seen = ""
                    repeat {
                        try await Task.sleep(for: .milliseconds(40))
                        await session.refresh()
                        let draft = session.threadID.map { session.draft($0) }
                        let rows = HelixRow.make(session, expanded: draft?.expanded ?? [:])
                        let line = rows.last { row in
                            switch row.kind {
                            case .header, .tail: true
                            default: false
                            }
                        }
                        if let line, case .tail = line.kind { seen = HelixRunStatus(line.record, in: session).progress.label }
                        else { seen = line == nil ? "" : "header" }
                        if seen == step.string("label") { break }
                    } while ContinuousClock.now < finish
                    guard seen == step.string("label") else {
                        throw Failure("Expected the status \(step.string("label")). Last was \(seen).")
                    }
                    outcome = ["turn_status": seen]
                case "clickTurn":
                    let click = HelixTurnClick()
                    NotificationCenter.default.post(name: .helixClickTurn, object: click)
                    // New output while the clicked line is still held. The fixture's
                    // own replies take too uneven a time to arrive within that.
                    if step["grow"] as? Bool == true, let last = session.events.last {
                        try await Task.sleep(for: .milliseconds(150))
                        var output = last
                        output["id"] = last.number("id") + 1
                        output["kind"] = "user"
                        output["text"] = String(repeating: "One more line.\n\n", count: 10)
                        output["data"] = HelixObject()
                        session.append(output)
                    }
                    try await Task.sleep(for: .milliseconds(900))
                    guard let before = click.before, let after = click.place(), let id = session.threadID else {
                        throw Failure("No turn line to click.")
                    }
                    outcome = ["before": before, "after": after, "open": click.open, "clicked": session.draft(id).pinned]
                case "touch":
                    // Lets a fixture command that waits for this file go on.
                    try await Task.sleep(for: .seconds(step.number("after")))
                    try Data().write(to: URL(fileURLWithPath: step.string("path")))
                case "openMessage":
                    guard let id = session.threadID else { throw Failure("Select a chat first.") }
                    await session.openMessage(step.number("event"), in: id)
                case "earlier":
                    guard session.hasEarlier else { throw Failure("Expected an earlier page.") }
                    await session.prependActivity()
                case "newChat", "linkNewProject", "assignProject":
                    if command == "newChat" {
                        session.newChat(in: args["project"] as? String, section: args["section"] as? String)
                    } else if let id = session.threadID {
                        if command == "linkNewProject" {
                            session.newProject(name: args.string("name"), path: nil, forChat: id)
                        } else {
                            session.assignProject(args["project"] as? String, to: id)
                        }
                    } else { throw Failure("Select a chat to change projects.") }
                    let limit = ContinuousClock.now.advanced(by: .seconds(5))
                    while !session.working.isEmpty && ContinuousClock.now < limit {
                        try await Task.sleep(for: .milliseconds(25))
                    }
                case "git":
                    outcome = try await git(session, step)
                case "show":
                    switch step.string("page") {
                    case "scheduled": session.show(.scheduled)
                    case "newProject": session.dialog = .newProject
                    case "updateError": session.showUpdateError(Failure("Fixture update failed"))
                    case "settings": session.openSettings(step.string("pane"))
                    case "usage": session.showUsage()
                    case "changes": session.inspector = .changes(session.projects.first?.recordID ?? "")
                    case "memory":
                        let version = step.number("revision")
                        session.inspector = .memory(version > 0 ? .version(version) : .current)
                    case "memoryEdit":
                        guard let thread = session.threadID else { throw Failure("Expected a chat.") }
                        let context = session.snapshot.object("context_state")
                        session.inspector = .memory(.current)
                        let draft = HelixNoteDrafts.shared.open[thread] ?? HelixNoteDraft(step.string("from"))
                        HelixNoteDrafts.shared.open[thread] = draft
                        if let text = step["text"] as? String { draft.text = text }
                        if step.flag("save") {
                            await draft.save(session, thread: thread, run: context.string("run"))
                            HelixNoteDrafts.shared.settle(thread, session)
                        }
                    case "memoryHistory": session.inspector = .memory(.history)
                    case "activity": session.showActivity()
                    case "subagent", "command":
                        let kind: HelixActivityItem.Kind = step.string("page") == "subagent" ? .subagent : .command
                        guard let item = HelixActivityItem.items(kind, in: session).first else {
                            throw Failure("The requested activity was missing.")
                        }
                        session.showActivity(item)
                    case "question":
                        let index = Int(step.number("index"))
                        let pending = session.pendingQuestions
                        guard pending.indices.contains(index) else { throw Failure("Expected an open question.") }
                        session.showQuestion(pending[index])
                    case "step":
                        outcome = try history(session, ["level": "step"])
                    default:
                        let chat = session.threads.first { $0.string("title") == step.string("title") }
                        session.show(.chat(step.string("thread", chat?.recordID ?? session.lastThread ?? "")))
                    }
                case "review":
                    if step.flag("open") { session.startReview(project: session.projects.first?.recordID ?? "", folder: nil) }
                    try await Task.sleep(for: .milliseconds(300))
                    guard let id = session.threadID, case .review = session.draft(id).step else { throw Failure("The review step is not open.") }
                    session.draft(id).stepValues.merge(step.object("values").compactMapValues { $0 as? String }) { $1 }
                    try await Task.sleep(for: .milliseconds(200))
                    if step.flag("submit") {
                        guard let view = window.contentView, let field = views(view).compactMap({ $0 as? NSTextField })
                            .last(where: { field in
                                field.isEditable && [field.placeholderString, field.placeholderAttributedString?.string,
                                                     field.accessibilityLabel()].contains { $0?.hasPrefix("What to look at") == true }
                            }),
                              window.makeFirstResponder(field), let editor = field.currentEditor()
                        else { throw Failure("The review step has no field.") }
                        editor.doCommand(by: #selector(NSResponder.insertNewline(_:)))
                        try await Task.sleep(for: .milliseconds(400))
                    }
                    outcome = ["step": session.draft(id).step?.id ?? "", "text": session.draft(id).text]
                case "compose":
                    guard let id = session.threadID else { throw Failure("Select a chat before composing.") }
                    let draft = session.draft(id)
                    draft.text = step.string("text")
                    if let model = step["model"] as? String { session.selectModel(model) }
                    if let effort = step["effort"] as? String { draft.effort = effort }
                    if step.string("mode") == "persistent" { draft.effort = "persistent" }
                    if step.flag("draft"), step.flag("attach") {
                        draft.attach([root.appendingPathComponent("sample.txt")])
                    }
                    if step.flag("focus") { draft.focus += 1 }
                    if !step.flag("draft") {
                        // A refresh can return early when another poll is in flight.
                        // Wait for this selection, then submit exactly once.
                        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
                        while !session.current && session.threadID == id && ContinuousClock.now < deadline {
                            try await Task.sleep(for: .milliseconds(50))
                            await session.refresh()
                        }
                        guard session.threadID == id, try await session.submit(id) else {
                            throw Failure("The selected chat did not accept the fixture message.")
                        }
                    }
                case "pressQuestion":
                    try await press(step.string("control"), in: window)
                case "sendOption":
                    // Select from the native menu without moving the pointer.
                    let choice = step.string("title")
                    let center = NotificationCenter.default
                    let observer = center.addObserver(forName: NSMenu.didBeginTrackingNotification, object: nil, queue: .main) { note in
                        MainActor.assumeIsolated {
                            guard let menu = note.object as? NSMenu else { return }
                            // The notification precedes AppKit's tracking loop. Cancelling
                            // synchronously leaves that loop waiting for another click.
                            RunLoop.main.perform(inModes: [.eventTracking]) {
                                MainActor.assumeIsolated {
                                    menu.cancelTrackingWithoutAnimation()
                                    let index = menu.indexOfItem(withTitle: choice)
                                    if index >= 0 { menu.performActionForItem(at: index) }
                                }
                            }
                        }
                    }
                    defer { center.removeObserver(observer) }
                    try await press("send-options", in: window)
                    try await Task.sleep(for: .milliseconds(250))
                case "answerFirst":
                    guard let question = session.pendingQuestions.first
                    else { throw Failure("Expected a question in this chat.") }
                    outcome = try await session.transport.send("answer", [
                        "question": question.recordID, "answers": step.object("answers")
                    ])
                case "wait":
                    let timeout = max(1, min(120, step.number("timeout") == 0 ? 10 : step.number("timeout")))
                    let finish = ContinuousClock.now.advanced(by: .seconds(timeout))
                    repeat {
                        try await Task.sleep(for: .milliseconds(120))
                        await session.refresh()
                        if session.runs.last?.string("status") == step.string("status") { break }
                    } while ContinuousClock.now < finish
                    guard let run = session.runs.last, run.string("status") == step.string("status") else {
                        throw Failure("Expected a \(step.string("status")) task. Last state was \(session.runs.last?.string("status") ?? "absent").")
                    }
                    outcome = ["status": run.string("status"), "run": run.recordID,
                               "events": session.snapshot.rows("events").count,
                               "artifacts": session.snapshot.rows("artifacts").count,
                               "questions": session.questions.count]
                case "exportChat":
                    guard let format = HelixChatExport.Format(rawValue: step.string("format")) else {
                        throw Failure("Expected an export format.")
                    }
                    try await HelixChatExport.save(step.string("thread"), as: format, attachments: step.flag("attachments"),
                                                   to: URL(fileURLWithPath: step.string("path")), transport: session.transport)
                case "schedule.create", "schedule.update", "schedule.pause", "schedule.resume", "schedule.run_now", "schedule.delete",
                     "schedule.history", "schedule.cancel", "schedule.get", "schedule.list":
                    if command == "schedule.create" {
                        if args["project"] == nil { args["project"] = session.projects.first?.recordID }
                        if args["account"] == nil { args["account"] = session.provider["account"] }
                        if args["gmail"] == nil, let mailbox = session.connectedMailbox { args["gmail"] = mailbox }
                    } else if command != "schedule.list", let task = session.snapshot.rows("schedules").first {
                        if args["id"] == nil { args["id"] = task["id"] }
                        if args["revision"] == nil { args["revision"] = task["revision"] }
                    }
                    outcome = try await session.transport.send(command, args)
                case "snapshot", "project.create", "thread.create", "thread.pin", "pause", "resume", "cancel", "artifact_state", "stop":
                    if command == "thread.create" && args["project"] == nil { args["project"] = session.projects.first?.recordID }
                    if command == "thread.pin" && args["thread"] == nil { args["thread"] = session.threadID }
                    if ["pause", "resume", "cancel"].contains(command) && args["run"] == nil { args["run"] = session.active?.recordID }
                    outcome = try await session.transport.send(command, args)
                    if command == "thread.create", let object = outcome as? HelixObject {
                        session.show(.chat(object.recordID))
                    }
                default:
                    throw Failure("Unknown fixture command.")
                }
                if command != "stop" && !["measure", "capture", "probe", "turnStatus"].contains(command) {
                    await settle(session)
                }
                report.append(outcome)
                try save()
            }
            return 0
        } catch {
            report.append(["error": error.localizedDescription])
            try? save()
            return 1
        }
    }

    private static func settle(_ session: HelixSession) async {
        session.reload()
        try? await Task.sleep(for: .milliseconds(100))
        await session.refresh()
    }

    private static func history(_ session: HelixSession, _ step: HelixObject) throws -> HelixObject {
        guard let id = session.threadID else { throw Failure("Choose a chat for its activity.") }
        let draft = session.draft(id)
        let level = step.string("level", "turn")
        let rows = HelixRow.make(session, expanded: draft.expanded).filter { row in
            switch (level, row.kind) {
            case ("turn", .header), ("turn", .tail(disclosure: true)), ("group", .group), ("command", .command), ("step", .step), ("note", .note): return true
            default: return false
            }
        }
        let index = Int(step.number("index"))
        guard rows.indices.contains(index) else { throw Failure("Activity is not visible.") }
        let row = rows[index]
        let open = step["open"] as? Bool ?? true
        row.toggle(session: session, draft: draft, open: open)
        if step["align"] as? Bool != false { session.locating = row.id }
        var response: HelixObject = ["id": row.id, "open": open]
        switch row.kind {
        case .step: response["output"] = row.record.object("data").string("output")
        case .group(let group): response["summary"] = group.title
        case .command(let item):
            if step.flag("pin") { session.inspector = .shell(item) }
            response["summary"] = item.label
            response["status"] = item.status
            response["time"] = item.time
            response["exit"] = item.data["exit_code"]
            response["source"] = item.data["source_id"]
            if item.isWeb { response["sources"] = HelixWebSource.links(item.data).count }
        default: break
        }
        return response
    }

    private static func kind(_ row: HelixRow) -> String {
        let name = String(describing: row.kind)
        return String(name.prefix { $0 != "(" })
    }

    private static func views(_ view: NSView) -> [NSView] {
        [view] + view.subviews.flatMap(views)
    }

    static var controlProbes: [String: [HelixProbe]] = [:]

    // Send only to the isolated offscreen window. No global events or cursor changes.
    /// Drives the Git view of the first project's Changes panel.
    private static func git(_ session: HelixSession, _ step: HelixObject) async throws -> HelixObject {
        // A fresh HOME can still share the fixture's saved AppKit preferences.
        // Select Git only for this process and keep its other launch arguments.
        let defaults = UserDefaults.standard
        var arguments = defaults.volatileDomain(forName: UserDefaults.argumentDomain)
        arguments["HelixChangesView"] = "git"
        defaults.setVolatileDomain(arguments, forName: UserDefaults.argumentDomain)
        session.inspector = .changes(session.projects.first?.recordID ?? "")
        func ready() -> Bool {
            guard let model = HelixGitModel.shown else { return false }
            return model.state != nil && model.busy == nil && !model.readingHub
        }
        for _ in 0..<100 {
            try await Task.sleep(for: .milliseconds(100))
            if ready() { break }
        }
        guard ready(), let model = HelixGitModel.shown else { throw Failure("The Git view did not load.") }
        switch step.string("op") {
        case "stage": await model.stage(true, nil)
        case "unstage": await model.stage(false, nil)
        case "commit":
            model.message = step.string("message")
            await model.commit()
        case "push": await model.pushBranch()
        case "compose": model.compose()
        case "create": await model.create()
        case "sendComment": if let item = model.pull?.rows("comments").first { await model.send(comment: item) }
        case "sendCheck":
            if let item = model.pull?.rows("checks").first(where: { $0.string("state") == "failed" }) { await model.send(check: item) }
        default: await model.refreshAll()
        }
        return ["branch": model.branch, "staged": model.staged.count, "unstaged": model.unstaged.count,
                "error": model.error ?? "", "notice": model.notice ?? "", "pr": model.pull?.number("number") ?? 0,
                "context": session.threadID.map { session.draft($0).context.map(\.wire) } ?? []]
    }

    private static func press(_ id: String, in window: NSWindow) async throws {
        // Ask the live view. Reported geometry can arrive out of order when a
        // resize changes state during the same layout pass.
        func find() -> NSView? { controlProbes[id]?.last(where: { $0.view?.window === window })?.view }
        for _ in 0..<20 where find() == nil { try await Task.sleep(for: .milliseconds(100)) }
        guard let probe = find() else {
            throw Failure("Missing question button \(id).")
        }
        let point = probe.convert(NSPoint(x: probe.bounds.midX, y: probe.bounds.midY), to: nil)
        for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
            guard let event = NSEvent.mouseEvent(with: type, location: point, modifierFlags: [],
                timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
                context: nil, eventNumber: 1, clickCount: 1, pressure: 1) else {
                throw Failure("Missing button event.")
            }
            guard event.window === window else { throw Failure("Test window has no event target.") }
            window.sendEvent(event)
        }
    }

    /// The window a key would reach: a sheet or a popover over the main one.
    private static func transcript(_ window: NSWindow) -> TranscriptView? {
        window.contentView.flatMap { views($0).lazy.compactMap { $0 as? TranscriptView }.first }
    }

    private static func front(_ window: NSWindow) -> NSWindow {
        if let sheet = window.attachedSheet { return front(sheet) }
        return window.childWindows?.last { $0.isVisible && $0.canBecomeKey }.map(front) ?? window
    }

    /// "a", "shift+tab" or "cmd+n". Only this process receives it.
    private static func keyEvent(_ name: String, in target: NSWindow) throws -> NSEvent {
        let special: [String: (String, UInt16)] = [
            "tab": ("\t", 48), "return": ("\r", 36), "escape": ("\u{1b}", 53), "space": (" ", 49),
            "down": ("\u{F701}", 125), "up": ("\u{F700}", 126), "home": ("\u{F729}", 115), "end": ("\u{F72B}", 119),
            "pageup": ("\u{F72C}", 116), "pagedown": ("\u{F72D}", 121), "delete": ("\u{7f}", 51)
        ]
        let parts = name.split(separator: "+").map(String.init)
        var flags: NSEvent.ModifierFlags = []
        for part in parts.dropLast() {
            flags.formUnion(["shift": .shift, "cmd": .command, "alt": .option][part] ?? [])
        }
        guard let last = parts.last else { throw Failure("No key.") }
        var (text, code) = special[last] ?? (last, 0)
        if last == "tab", flags.contains(.shift) { text = "\u{19}" }
        if ["up", "down", "home", "end", "pageup", "pagedown"].contains(last) { flags.formUnion([.numericPad, .function]) }
        code = code == 0 ? ["n": 45, "k": 40, "l": 37, "e": 14, "b": 11, "f": 3, "s": 1, "1": 18, "2": 19][last.lowercased()] ?? 0 : code
        guard let event = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags,
            timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: target.windowNumber, context: nil,
            characters: text, charactersIgnoringModifiers: text, isARepeat: false, keyCode: code)
        else { throw Failure("No key event.") }
        return event
    }

    private static func send(_ name: String, to window: NSWindow) throws {
        let target = front(window)
        let event = try keyEvent(name, in: target)
        let flags = event.modifierFlags
        // AppKit runs key monitors first, but not in an inactive app. Ask this one directly.
        if HelixQuickOpenState.shared.swallows(event) { return }
        if let panel = HelixBrowserBroker.shared.workspace.anchor as? HelixPanelFocus.Anchor,
           panel.seen(event) { return }
        if flags.contains(.command), NSApp.mainMenu?.performKeyEquivalent(with: event) == true { return }
        if target.performKeyEquivalent(with: event) { return }
        target.sendEvent(event)
    }

    /// Where the keyboard is, and what it has changed.
    private static func focus(_ session: HelixSession, _ window: NSWindow) -> HelixObject {
        let target = front(window), draft = session.threadID.map(session.draft)
        let editor = target.firstResponder as? NSTextView
        // The usage meter's panel is in the window itself.
        let meters = window.contentView.map { views($0).contains { String(reflecting: type(of: $0)).contains("MeterDismissal") } } == true ? 1 : 0
        return ["popovers": window.childWindows?.filter(\.isVisible).count ?? 0, "meters": meters, "window": target === window ? "main" : target === window.attachedSheet ? "sheet" : "popover",
                "responder": target.firstResponder.map { String(describing: type(of: $0)) } ?? "",
                "text": editor?.string ?? "", "marked": editor?.hasMarkedText() == true,
                "composer": draft.map { editor?.editsHelixDraft($0) == true } ?? false,
                "quick_open": HelixQuickOpenState.shared.presented, "dialog": session.dialog?.id ?? "",
                "selection": editor.map { NSStringFromRange($0.selectedRange()) } ?? "",
                "page": String(describing: session.page), "sidebar": session.sidebar, "failure": session.failure ?? "",
                "draft": draft?.text ?? "", "fields": draft?.stepValues ?? [:], "folded": draft?.foldedRequests.count ?? 0,
                "prompt": session.settings.prompts.name, "problem": session.settings.prompts.failure]
    }

    private static func inspect(_ session: HelixSession, _ window: NSWindow, controls: Bool) async throws -> HelixObject {
        try await Task.sleep(for: .milliseconds(200))
        guard let view = window.contentView else { throw Failure("Window content is missing.") }
        view.layoutSubtreeIfNeeded()
        let accessibility = await HelixAccessibilityProbe.read(in: window.title, controls: controls)
        let menus = NSApp.mainMenu?.items.flatMap { $0.submenu?.items.compactMap(\.title) ?? [] } ?? []
        let draft = session.threadID.map { session.draft($0) }
        let editor = draft.flatMap { current in
            views(view).compactMap { $0 as? NSTextView }.first { $0.editsHelixDraft(current) }
        }
        let rows = HelixRow.make(session, expanded: draft?.expanded ?? [:])
        let events = session.snapshot.rows("events")
        let ids = events.map { $0.number("id") }
        let sidebar = HelixSidebarContent(session, filter: "")
        let broker = HelixBrowserBroker.shared
        var report: HelixObject = [
            "pending": session.pendingQuestions.count, "question": session.selectedQuestion?.recordID ?? "",
            "open_rows": rows.filter { $0.id.hasPrefix("question-") && $0.record.string("status") == "open" }.count,
            "events": ids.count, "unique": Set(ids).count, "earlier": session.hasEarlier,
            "artifacts": session.snapshot.rows("artifacts").count,
            "projects": session.projects.count, "chats": session.threads.count, "standalone": session.standalone,
            "project": session.project?.recordID ?? "", "can_assign": session.canAssignProject,
            "attachments": draft?.files.count ?? 0,
            "private_folder": session.thread.flatMap(HelixLocalFolder.chat) != nil,
            "thread": session.threadID ?? "", "title": session.thread?.string("title") ?? "",
            "sidebar": session.sidebar,
            "theme": HelixStyle.current.id,
            "build": Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String ?? "",
            "healthy": session.updateHealthy, "update": session.update,
            "mac_controls": CommandLine.arguments.contains("--reopen-mac-controls"),
            "interface_pid": getpid(),
            "healthy_ms": session.healthyAt, "observed_ms": Int64(Date.now.timeIntervalSince1970 * 1000),
            "send_options": controlProbes["send-options"]?.contains { $0.view?.window === window } == true,
            "labels": accessibility.labels, "menus": menus, "notices": HelixNotices.shared.recorded, "editor": editor != nil,
                                   "row": draft?.visibleRow ?? "", "pinned": draft?.pinned ?? false]
        if controls { report["ax"] = accessibility.controls }
        report["reading"] = session.reading != nil
        report["prompts"] = rows.filter { $0.id.hasPrefix("prompt-") }.map { $0.record.number("id") }
        report["corrections"] = rows.filter { $0.record.object("data").flag("correction") }.map(\.id)
        report["states"] = session.shownArtifacts.map { $0.object("state") }
        report["shown"] = [session.shownEvents.first?.number("id") ?? 0, session.shownEvents.last?.number("id") ?? 0]
        report["unread"] = session.threads.filter(session.hasUnreadResult).map(\.recordID)
        report["sidebar_needs"] = sidebar.needs.map(\.recordID)
        report["sidebar_pins"] = sidebar.pinned.map(\.recordID)
        report["sidebar_chats"] = sidebar.chats.map(\.recordID)
        report["sidebar_archived"] = sidebar.archived.map(\.recordID)
        report["sidebar_nested"] = sidebar.projects.flatMap(\.threads).map(\.recordID)
        report["sidebar_sections"] = sidebar.sections.map { ["id": $0.id, "name": $0.name, "chats": $0.threads.map(\.recordID)] as HelixObject }
        let layout = HelixLayout.shared, groups = HelixSections.shared.all.map(\.id)
        report["order"] = layout.order(groups).filter { !layout.isHidden($0) }
        report["tab"] = session.panelTab?.rawValue ?? ""
        report["panel_tabs"] = session.panelTabs.map(\.rawValue)
        report["folded"] = ["pinned", "projects", "chats"].filter(HelixSidebarPreferences.shared.isCollapsed)
        report["subagents"] = HelixActivityItem.items(.subagent, in: session).map(\.id)
        report["background"] = HelixActivityItem.items(.command, in: session).map(\.id)
        report["unsent"] = session.composingNewChat
        report["editor_focused"] = editor != nil && window.firstResponder === editor
        report["editor_size"] = editor?.font?.pointSize ?? 0
        report["editor_inter"] = editor?.font?.familyName == "Inter Variable"
        report["followups"] = session.followups.count
        report["effort"] = draft?.effort ?? ""
        report["model"] = session.selectedModel.string("slug")
        report["stage"] = session.active?.string("stage") ?? ""
        report["settings"] = session.settingsOpen ? session.settings.pane.rawValue : ""
        report["activity"] = session.activityPresented
        report["inspector"] = session.shownPanel != nil
        report["run_status"] = rows.compactMap { row -> String? in
            switch row.kind {
            case .header: return "header"
            case .tail: return HelixRunStatus(row.record, in: session).progress.label
            default: return nil
            }
        }
        report["row_kinds"] = rows.map(kind)
        report["kept"] = session.keptEvents.count
        report["running"] = HelixWorkingStatus.background(in: session)
        // The line under each sent message, by the rules the view draws it with.
        report["lines"] = rows.compactMap { row -> HelixObject? in
            guard case .user = row.kind else { return nil }
            return ["text": row.record.string("text"), "at": HelixChat.sentAt(row.record),
                    "rewind": HelixRewindAction.handler(session: session, row: row) != nil,
                    "copy": !row.record.string("text").isEmpty]
        }
        report["inline_details"] = rows.compactMap { row -> String? in
            guard case .step = row.kind, row.isOpen(draft?.expanded ?? [:]) else { return nil }
            return row.id
        }
        if case let .activity(item) = session.activityPanel { report["activity_id"] = item.id }
        report["browser"] = broker.isPresented
        report["workspace_attached"] = broker.workspace.anchor?.window === window
        report["workspace_path"] = broker.workspace.selected?.path
        report["web_resident"] = broker.current?.resident == true
        if !broker.isPresented, let handle = views(view).compactMap({ $0 as? HelixPaneHandle.Handle }).first {
            report["panel_width"] = handle.divider?.width
        }
        report["workspace_width"] = broker.workspace.anchor?.bounds.width
        report["tabs"] = broker.tabs.count
        if let list = transcript(window) { report["list"] = list.report }
        report["scrolls"] = views(view).compactMap { $0 as? NSScrollView }
            .filter { $0.frame.height > 80 }.map { [$0.frame.width, $0.frame.height, $0.documentVisibleRect.origin.y] }
        if let label = editor?.accessibilityLabel() { report["editor_label"] = label }
        return report
    }

    /// Exercise only our NSWindow. No synthesized input, cross-app focus or
    /// changes to the user's pasteboard, IME settings or system permissions.
    private static func editor(_ session: HelixSession, _ window: NSWindow, _ step: HelixObject) async throws -> HelixObject {
        try await Task.sleep(for: .milliseconds(200))
        guard let id = session.threadID, let view = window.contentView,
              let text = views(view).compactMap({ $0 as? NSTextView }).first(where: { $0.editsHelixDraft(session.draft(id)) })
        else { throw Failure("Message editor is missing.") }
        let draft = session.draft(id)
        if step.flag("focus"), !window.makeFirstResponder(text) { throw Failure("Could not focus the editor.") }
        if let expected = step["expect"] as? String, text.string != expected || draft.text != expected {
            throw Failure("The editor did not restore this chat’s draft.")
        }
        let before = session.runs.count
        if let message = step["text"] as? String {
            let replacement = NSRange(location: 0, length: text.string.utf16.count)
            text.setMarkedText("未", selectedRange: NSRange(location: 1, length: 0), replacementRange: replacement)
            guard text.hasMarkedText() else { throw Failure("The editor dropped marked text.") }
            text.insertText(message, replacementRange: text.markedRange())
            guard !text.hasMarkedText(), text.string == message, draft.text == message else {
                throw Failure("Marked input was not committed.")
            }
            // A selection closes the slash list, so list checks keep the caret.
            if !step.flag("keepCaret") {
                text.setSelectedRange(NSRange(location: 0, length: message.utf16.count))
                guard text.selectedRange().length == message.utf16.count else { throw Failure("Text selection failed.") }
            }
        }
        let keys = ["up": #selector(NSResponder.moveUp(_:)), "down": #selector(NSResponder.moveDown(_:)),
                    "return": #selector(NSResponder.insertNewline(_:)), "tab": #selector(NSResponder.insertTab(_:)),
                    "escape": #selector(NSResponder.cancelOperation(_:))]
        for key in step.strings("press") {
            guard let selector = keys[key] else { throw Failure("Unknown editor key.") }
            text.doCommand(by: selector)
            try await Task.sleep(for: .milliseconds(150))
        }
        if step["result"] != nil, text.string != step.string("result") {
            throw Failure("The editor holds " + text.string)
        }
        if step.flag("submit") {
            text.doCommand(by: #selector(NSResponder.insertNewline(_:)))
            // A busy Mac can take longer than a moment. The pause below still catches a second task.
            let deadline = ContinuousClock.now + .seconds(10)
            repeat {
                try await Task.sleep(for: .milliseconds(300))
                await session.refresh(force: true)
            } while session.failure == nil && (!draft.text.isEmpty || session.runs.count <= before)
                && ContinuousClock.now < deadline
            try await Task.sleep(for: .milliseconds(300))
            await session.refresh(force: true)
            guard draft.text.isEmpty, session.runs.count == before + 1 else {
                throw Failure(session.failure ?? "Return did not submit exactly one task.")
            }
        }
        return ["ok": true, "runs": session.runs.count]
    }

    /// Opens a file in the workspace panel, optionally edits it, and reports what the panel shows.
    private static func document(_ window: NSWindow, _ step: HelixObject) async throws -> HelixObject {
        let broker = HelixBrowserBroker.shared
        broker.openDocument(HelixDocumentAddress(path: step.string("path"), location: step.string("at")))
        guard let tab = broker.workspace.document(at: step.string("path")) else { throw Failure("The document has no tab.") }
        func until(_ what: String, _ done: () async -> Bool) async throws {
            for _ in 0..<160 {
                if await done() { return }
                try await Task.sleep(for: .milliseconds(100))
            }
            throw Failure("\(tab.name): \(what). \(tab.notice ?? "") \(tab.held?.description ?? "")")
        }
        try await until("did not load") { tab.load != .loading }
        if case .unreadable(let reason) = tab.load { throw Failure("\(tab.name): \(reason)") }
        var text = ""
        if tab.model != nil {
            try await until("the page stayed empty") {
                guard let web = (window.contentView.map(views) ?? []).compactMap({ $0 as? WKWebView }).first(where: { $0.accessibilityLabel() == tab.name }) else { return false }
                text = (try? await web.evaluateJavaScript("document.getElementById('stage')?.innerText || document.body.innerText")) as? String ?? ""
                let expected = step.string("expect")
                return expected.isEmpty ? !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty : text.contains(expected)
            }
        }
        if let changes = step["changes"] as? [[String: Any]] {
            let before = tab.version
            tab.edit(changes)
            try await until("the edit was not saved") { tab.version != before }
            try await Task.sleep(for: .milliseconds(500))
        }
        if let target = step["compare"] as? String { await tab.compare(from: target) }
        return ["document": tab.name, "load": "\(tab.load)", "editable": tab.editable, "version": tab.version,
                "versions": tab.versions.count, "text": String(text.prefix(4000)), "notice": tab.notice ?? "",
                "review": tab.review?.differences.count ?? 0]
    }

    /// AppKit can't draw web content into a bitmap, so pages are drawn on top from their own snapshots.
    private static func capture(_ window: NSWindow, file: URL) async throws {
        guard let content = window.contentView else { throw Failure("Missing window content.") }
        try rasterize(window, file: file)
        let pages = views(content).compactMap { $0 as? WKWebView }.filter { !$0.isHiddenOrHasHiddenAncestor && $0.window != nil && $0.bounds.width > 1 }
        guard !pages.isEmpty, let base = NSImage(contentsOf: file) else { return }
        base.size = content.bounds.size
        var drawn: [(NSImage, CGRect)] = []
        for page in pages {
            guard let image = try? await page.takeSnapshot(configuration: nil) else { continue }
            var frame = page.convert(page.bounds, to: content)
            if content.isFlipped { frame.origin.y = content.bounds.height - frame.maxY }
            drawn.append((image, frame))
        }
        let scale = window.backingScaleFactor
        guard let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: Int(content.bounds.width * scale), pixelsHigh: Int(content.bounds.height * scale),
                                            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                                            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0) else { return }
        bitmap.size = content.bounds.size
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: bitmap)
        base.draw(in: content.bounds)
        for (image, frame) in drawn { image.draw(in: frame) }
        NSGraphicsContext.restoreGraphicsState()
        try bitmap.representation(using: .png, properties: [:])?.write(to: file, options: .atomic)
    }

    private static func rasterize(_ window: NSWindow, file: URL) throws {
        guard let content = window.contentView else { throw Failure("Missing window content.") }
        content.layoutSubtreeIfNeeded()
        content.displayIfNeeded()
        guard let bitmap = content.bitmapImageRepForCachingDisplay(in: content.bounds) else {
            throw Failure("Unable to render window.")
        }
        content.cacheDisplay(in: content.bounds, to: bitmap)
        // AppKit draws the sheet material behind the captured content view.
        if window.sheetParent != nil, let context = NSGraphicsContext(bitmapImageRep: bitmap) {
            NSGraphicsContext.saveGraphicsState()
            NSGraphicsContext.current = context
            window.effectiveAppearance.performAsCurrentDrawingAppearance {
                NSColor.windowBackgroundColor.setFill()
                NSRect(origin: .zero, size: bitmap.size).fill(using: .destinationOver)
            }
            NSGraphicsContext.restoreGraphicsState()
        }
        guard let data = bitmap.representation(using: .png, properties: [:]) else { throw Failure("PNG failed.") }
        try data.write(to: file, options: .atomic)
    }

    private static func measure(_ session: HelixSession, _ window: NSWindow, _ root: URL, _ step: HelixObject) async throws -> HelixObject {
        let finish = ContinuousClock.now.advanced(by: .seconds(max(1, min(120, step.number("seconds")))))
        let delay = Duration.milliseconds(max(30, min(5000, step.number("interval_ms"))))
        var frames: [Double] = []
        try Data().write(to: root.appendingPathComponent("measure.ready"), options: .atomic)
        repeat {
            let started = ContinuousClock.now
            await session.refresh(force: true)
            if let error = session.offline { throw Failure(error) }
            await Task.yield()
            window.contentView?.layoutSubtreeIfNeeded()
            window.contentView?.displayIfNeeded()
            CATransaction.flush()
            let elapsed = started.duration(to: .now)
            let parts = elapsed.components
            frames.append(Double(parts.seconds) * 1_000 + Double(parts.attoseconds) / 1.0e15)
            if elapsed < delay { try await Task.sleep(for: delay - elapsed) }
        } while ContinuousClock.now < finish && !FileManager.default.fileExists(atPath: root.appendingPathComponent("measure.stop").path)
        return ["frame_ms": frames, "count": frames.count]
    }
}

struct HelixProbe {
    weak var view: NSView?
}

/// Marks a control that the interface check may click.
struct HelixControlProbe: NSViewRepresentable {
    let id: String

    func makeNSView(context: Context) -> NSView {
        let view = NSView()
        HelixSmoke.controlProbes[id, default: []].append(HelixProbe(view: view))
        return view
    }

    func updateNSView(_ view: NSView, context: Context) {}
}
#endif
