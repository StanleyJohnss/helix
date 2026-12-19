#if HELIX_UI_TESTING
import AppKit
import QuartzCore
import SwiftUI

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
            session.exitForUpdate = {}
            await session.refresh()
            if session.threadID != nil && !session.current { await settle(session) }
            guard session.fixture else { throw Failure(session.offline ?? "Missing test provider.") }
            // Never take focus from the user, even when a step opens a chat.
            session.openWindow = {}
            for step in steps {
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
                case "capture":
                    let name = step.string("name")
                    guard name.range(of: #"^[a-z0-9_-]{1,48}$"#, options: .regularExpression) != nil
                    else { throw Failure("Invalid capture name.") }
                    let width = CGFloat(max(540, min(step.number("width"), 1920)))
                    let height = CGFloat(max(460, min(step.number("height"), 1400)))
                    if step["width"] != nil { window.setContentSize(.init(width: width, height: height)) }
                    if let dark = step["dark"] as? Bool { window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua) }
                    if let show = step["sidebar"] as? Bool { session.sidebar = show }
                    try await Task.sleep(for: .milliseconds(350))
                    let output = root.appendingPathComponent(name + ".png")
                    let surface = step.string("surface")
                    if ["usage", "activity", "effort", "setup", "chatgpt", "background", "browser"].contains(surface) {
                        let view = Group {
                            if surface == "setup" {
                                HelixSetupView(transport: session.transport,
                                    plan: SettingsSession("provider", session.transport, {}, initial: session.provider),
                                    mail: SettingsSession("gmail", session.transport, {}, initial: session.gmail),
                                    firstRun: true) { _ in }
                            } else if ["chatgpt", "background", "browser"].contains(surface) {
                                HelixSettings(transport: session.transport, initialPane: surface, snapshot: session.snapshot,
                                              onChange: {}, onStop: {}).frame(width: 768, height: 560)
                            } else if surface == "effort" {
                                HelixEffortPicker(provider: session.provider, selection: .constant(step.string("effort", "persistent")))
                            } else if surface == "activity" {
                                HelixSidePanel(session: session, inspector: .activityList).frame(width: 352, height: 520)
                            } else {
                                HelixUsageControl(provider: session.provider).details
                            }
                        }.background(Color(nsColor: .windowBackgroundColor))
                        let host = NSHostingView(rootView: view)
                        let panel = NSPanel(contentRect: NSRect(origin: .zero, size: host.fittingSize),
                                            styleMask: .borderless, backing: .buffered, defer: false)
                        panel.appearance = window.appearance
                        panel.contentView = host
                        try await Task.sleep(for: .milliseconds(150))
                        try capture(panel, file: output)
                    } else {
                        try capture(window, file: output)
                    }
                    outcome = ["capture": name]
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
                case "inspect":
                    outcome = try await inspect(session, window)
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
                case "toggleBrowser":
                    HelixBrowserBroker.shared.toggle()
                case "editor":
                    outcome = try await editor(session, window, step)
                case "measure":
                    outcome = try await measure(session, window, root, step)
                case "history":
                    outcome = try history(session, step)
                case "earlier":
                    guard session.hasEarlier else { throw Failure("Expected an earlier page.") }
                    await session.prependActivity()
                case "newChat", "linkNewProject", "assignProject":
                    if command == "newChat" {
                        session.newChat(in: args["project"] as? String)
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
                case "show":
                    switch step.string("page") {
                    case "questions": session.show(.questions)
                    case "scheduled": session.show(.scheduled)
                    case "usage": session.inspector = .usage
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
                        guard let item = session.snapshot.rows("events").last(where: { $0.string("kind") == "result" })
                        else { throw Failure("Expected an activity result.") }
                        session.inspector = .step(item)
                    default:
                        let chat = session.threads.first { $0.string("title") == step.string("title") }
                        session.show(.chat(step.string("thread", chat?.recordID ?? session.lastThread ?? "")))
                    }
                case "compose":
                    guard let id = session.threadID else { throw Failure("Select a chat before composing.") }
                    let draft = session.draft(id)
                    draft.text = step.string("text")
                    draft.topic = step.string("topic")
                    draft.grants = Set(step.strings("grants"))
                    if let effort = step["effort"] as? String { draft.effort = effort }
                    if step.string("mode") == "persistent" { draft.effort = "persistent" }
                    if step.flag("draft"), step.flag("attach") {
                        draft.attach([root.appendingPathComponent("sample.txt")])
                    }
                    if !step.flag("draft") { try await session.submit(id) }
                case "answerFirst":
                    guard let question = session.questions.first(where: { $0.string("thread") == session.threadID && !$0.flag("approval") })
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
                case "schedule.create", "schedule.update", "schedule.pause", "schedule.resume",
                     "schedule.history", "schedule.cancel", "schedule.get", "schedule.list":
                    if command == "schedule.create" {
                        if args["project"] == nil { args["project"] = session.projects.first?.recordID }
                        if args["account"] == nil { args["account"] = session.provider["account"] }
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
                if command != "stop" && command != "measure" && command != "capture" {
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
            case ("turn", .header), ("group", .group), ("command", .command), ("note", .note): return true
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
        case .group(let group): response["summary"] = group.title
        case .command(let item, _, _):
            response["summary"] = item.label
            response["status"] = item.status
            response["exit"] = item.data["exit_code"]
            response["source"] = item.data["source_id"]
            if item.isWeb { response["sources"] = HelixWebSource.links(item.data).count }
        default: break
        }
        return response
    }

    private static func views(_ view: NSView) -> [NSView] {
        [view] + view.subviews.flatMap(views)
    }

    private static func inspect(_ session: HelixSession, _ window: NSWindow) async throws -> HelixObject {
        try await Task.sleep(for: .milliseconds(200))
        guard let view = window.contentView else { throw Failure("Window content is missing.") }
        view.layoutSubtreeIfNeeded()
        var labels: [String] = []
        var seen = Set<ObjectIdentifier>()
        func visit(_ element: Any, depth: Int) {
            guard let element = element as? NSAccessibilityProtocol, depth < 18,
                  seen.insert(ObjectIdentifier(element)).inserted else { return }
            if let label = element.accessibilityLabel(), !label.isEmpty { labels.append(label) }
            for child in element.accessibilityChildren() ?? [] { visit(child, depth: depth + 1) }
        }
        visit(view, depth: 0)
        let menus = NSApp.mainMenu?.items.flatMap { $0.submenu?.items.compactMap(\.title) ?? [] } ?? []
        let editor = views(view).compactMap { $0 as? NSTextView }.first { $0.accessibilityLabel() == "Message Astra" }
        let draft = session.threadID.map { session.draft($0) }
        let rows = HelixRow.make(session, expanded: draft?.expanded ?? [:])
        let events = session.snapshot.rows("events")
        let ids = events.map { $0.number("id") }
        let sidebar = HelixSidebarContent(projects: session.projects, threads: session.threads, filter: "")
        let broker = HelixBrowserBroker.shared
        var report: HelixObject = [
            "pending": session.pendingQuestions.count, "question": session.selectedQuestion?.recordID ?? "",
            "open_rows": rows.filter { $0.id.hasPrefix("question-") && $0.record.string("status") == "open" }.count,
            "events": ids.count, "unique": Set(ids).count, "earlier": session.hasEarlier,
            "artifacts": session.snapshot.rows("artifacts").count,
            "projects": session.projects.count, "chats": session.threads.count, "standalone": session.standalone,
            "project": session.project?.recordID ?? "", "can_assign": session.canAssignProject,
            "has_topic": draft?.topic.isEmpty == false, "attachments": draft?.files.count ?? 0,
            "private_folder": session.thread.flatMap(HelixLocalFolder.chat) != nil,
            "thread": session.threadID ?? "", "title": session.thread?.string("title") ?? "",
            "sidebar": session.sidebar, "grants": draft?.grants.sorted() ?? [],
            "build": Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String ?? "",
            "healthy": session.updateHealthy, "update": session.update,
            "mac_controls": CommandLine.arguments.contains("--reopen-mac-controls"),
            "interface_pid": getpid(),
            "healthy_ms": session.healthyAt, "observed_ms": Int64(Date.now.timeIntervalSince1970 * 1000),
            "labels": labels, "menus": menus, "editor": editor != nil,
                                   "row": draft?.visibleRow ?? "", "pinned": draft?.pinned ?? false]
        report["sidebar_pins"] = sidebar.pinned.map(\.recordID)
        report["sidebar_chats"] = sidebar.chats.map(\.recordID)
        report["sidebar_nested"] = sidebar.projects.flatMap(\.threads).map(\.recordID)
        report["folded"] = ["pinned", "projects", "chats"].filter(HelixSidebarPreferences.shared.isCollapsed)
        report["subagents"] = HelixActivityItem.items(.subagent, in: session).map(\.id)
        report["background"] = HelixActivityItem.items(.command, in: session).map(\.id)
        report["unsent"] = session.composingNewChat
        report["editor_focused"] = editor != nil && window.firstResponder === editor
        report["editor_size"] = editor?.font?.pointSize ?? 0
        report["editor_inter"] = editor?.font?.familyName == "Inter Variable"
        report["followups"] = session.followups.count
        report["effort"] = draft?.effort ?? ""
        report["stage"] = session.active?.string("stage") ?? ""
        report["activity"] = session.shownPanel?.isActivity == true
        if case let .activity(item) = session.shownPanel { report["activity_id"] = item.id }
        report["browser"] = broker.isPresented
        report["browser_attached"] = broker.current?.web.window === window
        report["tabs"] = broker.tabs.count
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
              let text = views(view).compactMap({ $0 as? NSTextView }).first(where: { $0.accessibilityLabel() == "Message Astra" })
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
            text.setSelectedRange(NSRange(location: 0, length: message.utf16.count))
            guard text.selectedRange().length == message.utf16.count else { throw Failure("Text selection failed.") }
        }
        if step.flag("submit") {
            draft.grants = Set(step.strings("grants"))
            text.doCommand(by: #selector(NSResponder.insertNewline(_:)))
            try await Task.sleep(for: .milliseconds(300))
            await session.refresh(force: true)
            guard draft.text.isEmpty, session.runs.count == before + 1 else {
                throw Failure(session.failure ?? "Return did not submit exactly one task.")
            }
        }
        return ["ok": true, "runs": session.runs.count]
    }

    private static func capture(_ window: NSWindow, file: URL) throws {
        guard let content = window.contentView else { throw Failure("Missing window content.") }
        content.layoutSubtreeIfNeeded()
        content.displayIfNeeded()
        guard let bitmap = content.bitmapImageRepForCachingDisplay(in: content.bounds) else {
            throw Failure("Unable to render window.")
        }
        content.cacheDisplay(in: content.bounds, to: bitmap)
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
#endif
