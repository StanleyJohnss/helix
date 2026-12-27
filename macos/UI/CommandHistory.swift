import AppKit
import SwiftUI

extension Dictionary where Key == String, Value == Any {
    var actionTitle: String? {
        let title = string("title").trimmingCharacters(in: .whitespacesAndNewlines)
        return title.isEmpty ? nil : title
    }

    func documentationTitle(status: String) -> String {
        let topic = string("topic")
        let subject = topic.isEmpty || topic == "tools" ? "tool documentation" : topic + " documentation"
        return switch status {
        case "running": "Reading " + subject
        case "cancelled": "Stopped reading " + subject
        case "failed", "unknown": "Couldn’t read " + subject
        default: "Read " + subject
        }
    }
}

/// Classifications come from the service. The UI never reparses command
/// syntax to decide whether a tool was granted access.
struct HelixOperation: Identifiable {
    let event: HelixObject
    let data: HelixObject
    let id: String
    let usesToolRow: Bool
    let activity: String
    let status: String

    init?(_ event: HelixObject, runStatus: String) {
        let data = event.object("data")
        let search = event.string("kind") == "activity" && data.string("tool") == "web_search"
        let summary = event.string("kind") == "summary"
        guard search || summary || event.string("kind") == "tool" else { return nil }
        let tool = data.string("tool")
        usesToolRow = !search && tool != "workspace"
        self.event = event
        self.data = data
        // Keep saved scroll positions and disclosures addressable across updates.
        let prefix = usesToolRow ? "event-" + event.string("run") + "-" : "operation-"
        id = prefix + String(event.number("id"))
        if summary {
            activity = "summary"
            status = data.flag("streaming") ? "running" : data.flag("interrupted") ? "failed" : "success"
            return
        }
        if usesToolRow {
            activity = tool == "help" ? "help" : "tool"
        } else {
            activity = data.string("activity", search ? "web" : "command")
        }
        let state = data.string("status")
        if state == "failed" || state == "cancelled" || state == "success" {
            status = state
        } else if let exit = data["exit_code"] as? NSNumber {
            status = exit.intValue == 0 ? "success" : "failed"
        } else if state == "completed" && data.string("error").isEmpty {
            status = "success"
        } else if !data.string("error").isEmpty || runStatus == "failed" {
            status = "failed"
        } else if runStatus == "cancelled" || runStatus == "completed" {
            status = runStatus == "cancelled" ? "cancelled" : "unknown"
        } else {
            status = "running"
        }
    }

    var isWeb: Bool { data.string("tool") == "web_search" }

    // A pinned command outlives its inline row. Match the latest receipt
    // by run and event, including when the original is on an earlier page.
    @MainActor func latest(in session: HelixSession, run: HelixObject) -> Self {
        let number = event.number("id")
        let operation = data.string("operation_id")
        var records = ((session.reading?.events ?? []) + session.events).filter { row in
            guard row.string("run") == run.recordID else { return false }
            let fields = row.object("data")
            return row.number("id") == number || (!operation.isEmpty &&
                (fields.string("operation_id") == operation || fields.string("job") == operation))
        }
        if !records.contains(where: { $0.number("id") == number }) { records.insert(event, at: 0) }
        let latest = HelixRow.activity(records).first { $0.number("id") == number } ?? event
        return Self(latest, runStatus: run.string("status")) ?? self
    }

    var showsCommand: Bool {
        !isWeb && title == "Shell" && !data.string("command").isEmpty
            && data.actionTitle == nil
    }

    private var output: String {
        for key in ["output", "preview", "error"] where !data.string(key).isEmpty { return data.string(key) }
        return ""
    }
    private var lines: [Substring] {
        output.suffix(2000).split(whereSeparator: \.isNewline).filter { !$0.allSatisfy(\.isWhitespace) }
    }

    /// The last printed line usually states the result.
    var lastLine: String {
        guard !isWeb, ["command", "git", "cargo", "code"].contains(activity), status == "success", let line = lines.last else { return "" }
        return line.prefix(160).trimmingCharacters(in: .whitespaces)
    }

    var time: String {
        // A queued command's first receipt measures launch, not completion.
        if status == "running" { return "" }
        if status == "failed" { return data.number("exit_code") != 0 ? "exit " + String(data.number("exit_code")) : "failed" }
        if status == "cancelled" { return "stopped" }
        return HelixStep.duration(data.number("duration_ms"))
    }

    var kind: HelixStepKind {
        if activity == "summary" { return .reasoning }
        if usesToolRow { return HelixStepKind.of(event) }
        return HelixStepKind.of(tool: data.string("tool", "workspace"), op: data.string("op"), activity: activity)
    }

    var stepState: HelixStepState {
        switch status {
        case "running": .running
        case "success": .success
        case "failed": .failed
        default: .idle
        }
    }

    var title: String {
        switch data.string("op") {
        case "code": return "Code Mode"
        case "patch": return "Patch"
        case "image": return "Image"
        case "wait_file": return "File watch"

        default: return "Shell"
        }
    }

    var actionTitle: String? {
        activity == "help" || isWeb || activity == "summary" ? nil : data.actionTitle
    }

    @MainActor var label: String {
        if activity == "summary" { return HelixReasoningSummary.heading(event) }
        if activity == "help" { return data.documentationTitle(status: status) }
        if let actionTitle { return actionTitle }
        if usesToolRow { return event.string("text", "Tool") }
        if isWeb {
            let action = data.object("action")
            let query = data.string("query", action.string("query", action.string("pattern")))
            if status == "cancelled" || status == "failed" {
                let outcome = status == "cancelled" ? "Web search interrupted" : "Web search failed"
                return query.isEmpty ? outcome : outcome + " · " + query
            }
            let running = status == "running"
            if activity == "open_page" {
                let target = data.rows("sources").first?.string("title") ?? data.string("url", "a source")
                return (running ? "Opening " : "Opened ") + target
            }
            let scope = activity == "find_in_page" ? "a page" : "the web"
            return (running ? "Searching " : "Searched ") + scope + (query.isEmpty ? "" : " for " + query)
        }
        if showsCommand {
            // Drop a simple working-directory prefix only in the one-line preview.
            let line = data.string("command").prefix(300).split(whereSeparator: \.isWhitespace).joined(separator: " ")
            guard line.hasPrefix("cd ") else { return line }
            let preview = line.replacingOccurrences(of: #"^cd (?:"[^"]+"|'[^']+'|[^ "';&|]+) *(?:;|&&) *"#,
                                                    with: "", options: .regularExpression)
            return preview.isEmpty ? line : preview
        }
        if status == "running" { return event.string("text") }
        switch title {
        case "Code Mode": return "Ran Code Mode"
        case "Patch": return status == "success" ? "Applied a patch" : "Patch"
        case "Image": return status == "success" ? "Viewed an image" : "Image"
        case "File watch": return "Waited for a file"
        default: return "Command"
        }
    }
}

struct HelixOperationGroup {
    let id: String
    let kind: HelixStepKind
    let heading: String
    let count: String
    var title: String { heading + count }
    let failures: Int
    let running: Bool
    let open: Bool

    @MainActor init(first: HelixOperation, operations: [HelixOperation], choice: (String) -> Bool?) {
        id = "group-" + first.id
        kind = first.kind
        failures = operations.lazy.filter { $0.status == "failed" }.count
        running = operations.contains { $0.status == "running" }
        open = choice(id) ?? operations.contains { choice($0.id) == true }
        count = operations.count > 1 ? " · \(operations.count) steps" : ""
        if operations.count == 1 {
            heading = first.label
            return
        }
        // Keep the latest named action even when an untitled receipt follows it.
        if let action = operations.reversed().lazy.compactMap(\.actionTitle).first {
            heading = action
            return
        }
        if let summary = operations.last(where: { $0.activity == "summary" }) {
            heading = summary.label
            return
        }
        var seen = Set<String>()
        let categories = operations.map { operation -> String in
            switch operation.activity {
            case "help": return "documentation"
            case "tool": return "tool calls"
            case "web": return "web searches"
            case "open_page": return "web pages"
            case "find_in_page": return "page searches"
            case "read": return "file reads"
            case "search": return "file searches"
            case "git": return "Git"
            case "cargo": return "Cargo"
            case "code": return "Code Mode"
            case "edit": return "patches"
            case "image": return "images"
            case "wait": return "file watches"
            default: return "shell commands"
            }
        }.filter { seen.insert($0).inserted }.joined(separator: ", ")
        heading = categories.prefix(1).uppercased() + categories.dropFirst()
    }
}

extension HelixOperationGroup {
    @MainActor func button(prefix: String = "", toggle: @escaping () -> Void) -> some View {
        HelixLogButton(id: "group." + id, kind: kind, title: prefix + heading, open: open, active: running && !open,
                       group: self, toggle: toggle)
    }
}

struct HelixStepGuide: View {
    var body: some View {
        Color.helixGuide.frame(width: 1).allowsHitTesting(false).accessibilityHidden(true)
    }
}

/// The disclosure button is separate from selectable command text so that
/// a drag to copy output never folds the history.
struct HelixLogButton: View {
    let id: String
    @Environment(\.helixType) private var type
    let kind: HelixStepKind
    let title: String
    let open: Bool
    var failed = false
    var active = false
    var succeeded = false
    var command = false
    var group: HelixOperationGroup?
    private var count: String { group?.count ?? "" }
    private var groupFailures: Int { group?.failures ?? 0 }
    var detail = ""
    var time = ""
    var started: Int64 = 0
    var showsChevron = true
    let toggle: () -> Void
    @State private var hover = false
    @FocusState private var focused: Bool

    var body: some View {
        Button(action: toggle) { row }
            .buttonStyle(.plain)
            .focused($focused)
            .focusEffectDisabled()
            .onHover { hover = $0 }
            .onDisappear { hover = false }
            .accessibilityIdentifier("helix.command." + id)
            .accessibilityLabel(accessibilityTitle)
            .accessibilityValue(statusDescription)
            .accessibilityHint(open ? "Collapse details" : "Expand details")
    }

    private var statusDescription: String {
        var words = [open ? "Expanded" : "Collapsed"]
        if active { words.append("Running") }
        if failed || groupFailures > 0 {
            words.append(failure)
        } else {
            if succeeded { words.append("Succeeded") }
            if !time.isEmpty { words.append(time) }
        }
        return words.joined(separator: ", ")
    }

    private var accessibilityTitle: String {
        command ? "Command " + title : title + count
    }

    private var ink: Color {
        if hover || focused { return .helixConversation }
        // A collapsed group reports activity through its icon's motion.
        return active && group == nil ? .helixOutput : .helixMuted
    }

    private var row: some View {
        HStack(spacing: 0) {
            HelixStepIcon(kind: kind, state: active ? .running : failed ? .failed : succeeded ? .success : .idle,
                          color: ink)
                .frame(width: 18, height: 18)
            heading
            if showsChevron {
                HelixGlyph(.chevr, size: 12)
                    .rotationEffect(.degrees(open ? 90 : 0))
                    .helixMotion(HelixMotion.quick, value: open)
                    .padding(.leading, 5)
                    .opacity(hover || open || focused ? 1 : 0.65)
            }
            if (hover || focused) && !detail.isEmpty {
                Text(verbatim: detail).font(type.regular(12)).monospacedDigit().lineLimit(1)
                    .foregroundStyle(Color.helixMuted).padding(.leading, 8)
            }
            Spacer(minLength: 8)
            outcome
        }
        .frame(height: max(20, type.monoSize + 6))
        .foregroundStyle(ink)
        .helixRowHover(hover || focused)
    }

    @ViewBuilder private var heading: some View {
        Text(verbatim: title)
            .font(command ? type.code(type.monoSize) : type.regular(type.monoSize)).monospacedDigit()
            .lineLimit(1)
            .truncationMode(.tail)
            .layoutPriority(1)
            .padding(.leading, 8)
        if !count.isEmpty {
            Text(verbatim: count).font(type.regular(12)).monospacedDigit().fixedSize()
                .foregroundStyle(Color.helixMuted)
        }
    }

    private var failure: String {
        if groupFailures > 0 { return "\(groupFailures) failed" }
        return time.isEmpty ? "failed" : time
    }

    @ViewBuilder private var outcome: some View {
        if failed {
            Text(failure).font(type.regular(12)).monospacedDigit().fixedSize()
                .foregroundStyle(Color.helixBad)
                .padding(.horizontal, 6).padding(.vertical, 2)
                .background(Color.helixBad.opacity(0.09), in: HelixShape(5))
        } else if groupFailures > 0 || time == "stopped" || hover || focused || open {
            Group {
                if groupFailures > 0 { Text(failure).monospacedDigit().fixedSize() }
                else if !time.isEmpty { Text(time).monospacedDigit().fixedSize() }
                else if active && started > 0 { HelixElapsed(started: started) }
            }
            .font(type.regular(12))
            .foregroundStyle(Color.helixMuted)
        }
    }
}

@MainActor struct HelixCommandRow: View {
    @ObservedObject var session: HelixSession
    @ObservedObject private var stream = HelixStream.shared
    let operation: HelixOperation
    let open: Bool
    var readOnly = false
    let toggle: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: operation.isWeb ? 1 : open ? 12 : 6) {
            HelixLogButton(id: operation.id, kind: operation.kind, title: operation.label, open: open,
                           failed: operation.status == "failed", active: operation.status == "running",
                           succeeded: operation.status == "success",
                           command: operation.showsCommand, detail: open ? "" : operation.lastLine,
                           time: operation.time, started: operation.event.number("at"),
                           showsChevron: !readOnly, toggle: toggle)
            if open {
                if operation.isWeb {
                    HelixSourceGrid(operation: operation)
                } else {
                    HelixShell(session: session, operation: operation, readOnly: readOnly)
                }
            }
        }
    }
}

@MainActor private struct HelixShell: View {
    @Environment(\.helixType) private var type
    @ObservedObject var session: HelixSession
    @ObservedObject private var stream = HelixStream.shared
    let operation: HelixOperation
    let readOnly: Bool
    @State private var completeCommand: String?
    @State private var loadIssue: String?
    @State private var hovering = false
    @FocusState private var focusedAction: String?
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver
    private var showActions: Bool { hovering || focusedAction != nil || voiceOver }

    private var data: HelixObject { operation.data }
    private var command: String { completeCommand ?? data.string("command") }
    private var full: Bool { data.string("command_source").isEmpty || completeCommand != nil }
    private var output: String {
        for key in ["output", "preview", "error"] where !data.string(key).isEmpty { return data.string(key) }
        return ""
    }
    private var elapsed: String {
        HelixStep.duration(data.number("duration_ms"))
    }

    @State private var more = false
    private var hasDetails: Bool {
        !data.string("source_id").isEmpty || (!readOnly && operation.status == "running" && !data.string("job").isEmpty)
    }

    private var pinned: Bool {
        guard case .shell(let current) = session.inspector else { return false }
        return current.id == operation.id && current.event.string("run") == operation.event.string("run")
    }

    private func toggleInspector() {
        session.inspector = pinned ? nil : .shell(operation)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 4) {
                Text(operation.title).font(type.medium(13))
                Spacer(minLength: 4)
                Group {
                    if !command.isEmpty {
                        HelixIconButton("doc.on.doc", "Copy command", id: "command.copy.\(operation.id)",
                                        hint: "Copies the command to the clipboard.",
                                        size: 22) { HelixFormat.copy(command) }
                            .disabled(!full)
                            .focused($focusedAction, equals: "copy")
                    }
                    if !output.isEmpty {
                        HelixIconButton("doc.text", "Copy visible output", id: "command.copyOutput.\(operation.id)",
                                        hint: "Copies the text shown here.", size: 22) { HelixFormat.copy(output) }
                            .focused($focusedAction, equals: "output")
                    }
                    if hasDetails {
                        HelixIconButton(more ? "chevron.up" : "ellipsis", more ? "Hide details" : "Show process and saved output", id: "command.details.\(operation.id)",
                                        hint: "Shows or hides process information and saved output.", size: 22) {
                            more.toggle()
                        }
                        .focused($focusedAction, equals: "details")
                    }
                }
                .opacity(showActions ? 1 : 0)
                if operation.title == "Shell" {
                    HelixIconButton(pinned ? "pin.fill" : "pin",
                                    pinned ? "Unpin Shell" : "Pin Shell in inspector", id: "command.pin.\(operation.id)",
                                    hint: "Keeps the shell visible beside the chat or returns to the panel.", size: 22,
                                    action: toggleInspector)
                        .focused($focusedAction, equals: "pin")
                }
            }
            .frame(height: 22)
            .padding(.bottom, 12)
            if !command.isEmpty {
                HelixLogText(text: command, prompt: operation.title == "Shell", limit: 104)
            }
            if let loadIssue {
                Text(loadIssue).font(.callout).foregroundStyle(Color.helixAmber)
            } else if !full {
                Text("Loading the full command…").font(.callout)
            }
            if !output.isEmpty {
                HelixLogText(text: output, prompt: false, limit: 145)
                    .padding(.top, command.isEmpty ? 0 : 3)
            }
            HStack(spacing: 6) {
                if !elapsed.isEmpty {
                    Text(elapsed).font(type.code(12))
                        .opacity(showActions ? 1 : 0)
                }
                Spacer()
                status
            }
            .font(type.regular(12).monospacedDigit())
            .foregroundStyle(Color.helixMuted)
            .padding(.top, 13)
            if more && hasDetails {
                VStack(alignment: .leading, spacing: 10) {
                    HelixStep(session: session, event: operation.event, readOnly: readOnly, attachmentsOnly: true)
                }
                .font(.body)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.vertical, 8)
            }
        }
        .font(type.regular(13))
        .foregroundStyle(Color.helixOutput)
        .padding(.horizontal, 9)
        .padding(.vertical, 6)
        .background(Color.helixPanel, in: HelixShape(10))
        .overlay(HelixShape(10).strokeBorder(Color.helixPanelLine))
        .onHover { hovering = $0 }
        .contextMenu {
            if operation.title == "Shell" { Button(pinned ? "Unpin Shell" : "Pin Shell in Inspector", action: toggleInspector) }
            if !command.isEmpty { Button("Copy Command") { HelixFormat.copy(command) }.disabled(!full) }
            if !output.isEmpty { Button("Copy Visible Output") { HelixFormat.copy(output) } }
            if hasDetails { Button(more ? "Hide Details" : "Show Details") { more.toggle() } }
        }
        .task(id: data.string("command_source")) {
            guard !full else { return }
            do {
                let result = try await session.transport.send("command.full", [
                    "run": operation.event.string("run"), "source_id": data.string("command_source")
                ])
                guard let text = (result as? HelixObject)?["text"] as? String else {
                    throw CocoaError(.coderReadCorrupt)
                }
                loadIssue = nil
                completeCommand = text
            } catch {
                if !Task.isCancelled { loadIssue = "Full command unavailable. Showing the saved preview." }
            }
        }
    }

    @ViewBuilder private var status: some View {
        switch operation.status {
        case "success": Text("✓ Success")
        case "failed":
            if let code = data["exit_code"] as? NSNumber {
                Text("✕ Exit " + code.stringValue).foregroundStyle(Color.helixBad)
            } else { Text("✕ Failed").foregroundStyle(Color.helixBad) }
        case "running": Text("Running")
        case "cancelled": Text("Cancelled")
        default: Text("Outcome unknown")
        }
    }
}

private struct HelixLogText: View {
    @Environment(\.helixType) private var type
    let text: String
    let prompt: Bool
    let limit: CGFloat
    private var content: some View {
        Text(verbatim: (prompt ? "$ " : "") + text)
            .font(type.code(type.monoSize))
            .lineSpacing(3.5)
            .frame(maxWidth: .infinity, alignment: .leading)
            .fixedSize(horizontal: false, vertical: true)
            .textSelection(.enabled)
    }

    var body: some View {
        ViewThatFits(in: .vertical) {
            content
            ScrollView { content.padding(.trailing, 8) }
                .scrollBounceBehavior(.basedOnSize)
        }
        .frame(maxHeight: limit, alignment: .top)
        .fixedSize(horizontal: false, vertical: true)
    }
}
