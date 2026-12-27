import AppKit
import SwiftUI

@MainActor struct HelixSidePanel: View {
    @ObservedObject var session: HelixSession
    @ObservedObject private var stream = HelixStream.shared
    let inspector: HelixInspector
    var compact = false
    @ObservedObject private var layout = HelixLayout.shared
    @State private var forward = true
    @State private var arranging = false

    private var selected: HelixActivityItem? {
        guard case let .activity(item) = inspector, item.thread == session.threadID else { return nil }
        return item
    }

    private var loading: Bool { session.connected && session.threadID != nil && !session.current }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 6) {
                ZStack {
                    if selected != nil {
                        HStack(spacing: 6) { detailHeader }
                            .transition(HelixMotion.page(from: 18))
                    } else {
                        panelHeader.transition(HelixMotion.page(from: -18))
                    }
                }
                .clipped()
                .helixMotion(HelixMotion.navigation, value: selected != nil)
                if selected?.kind != .subagent {
                    HelixIconButton("xmark", session.panelTab == nil ? "Close Details" : "Hide panel", id: "inspector.close",
                                    hint: "Returns to the chat or the panel underneath.", size: 26) {
                        // A command or another project's changes cover the panel.
                        if session.panelTab == nil { session.inspector = nil } else { session.closePanel() }
                    }
                }
            }
            .foregroundStyle(Color.helixConversation)
            .padding(.horizontal, 8)
            // Beside the chat, the tabs share the title bar's center line.
            .frame(height: compact ? 34 : 36)
            .padding(.bottom, compact ? 0 : 8)
            ZStack {
                panel
                    .id(session.panelTab)
                    .transition(HelixMotion.page(from: 0))
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
            .clipped()
            .helixMotion(HelixMotion.navigation, value: session.panelTab)
        }
        .background {
            // An outgoing detail must release its shortcuts before the fade ends.
            if selected != nil, !session.settingsOpen, !layout.editing, session.dialog == nil {
                HelixDetailKeys(back: { session.showActivity() }, step: step)
            }
        }
    }

    private var panelHeader: some View {
        HStack(spacing: 6) {
            if case .shell(let operation) = inspector { title(operation.title) }
            else if let tab = session.panelTab { tabs(tab) }
            else { title("Changes") }
            Spacer(minLength: 0)
            if session.panelTab != nil {
                HelixIconButton("slider.horizontal.3", "Customize Tabs", id: "inspector.customize",
                                hint: "Choose which tabs to show and change their order.",
                                value: arranging ? "Open" : "Closed",
                                size: 26, selected: arranging) { arranging.toggle() }
                    .foregroundStyle(Color.helixMuted)
                    .popover(isPresented: $arranging, arrowEdge: .bottom) { HelixTabEditor(session: session) }
            }
        }
    }

    @ViewBuilder private var panel: some View {
        switch inspector {
        case .activity, .activityList: activityPanel
        case .shell(let saved): shell(saved).id(saved.id)
        case .changes(let project): HelixChangesPanel(session: session, project: project).id(project)
        // Until the chat has loaded, empty notes and zeros would be wrong.
        case .memory where loading:
            ProgressView().helixStatus("inspector.loading", "Loading panel").controlSize(.small).frame(maxWidth: .infinity, maxHeight: .infinity)
        case .memory(let page):
            HelixMemoryInspector(session: session, page: page)
                .id(session.threadID)
        }
    }

    private func title(_ text: String) -> some View {
        Text(verbatim: text).font(.system(size: 13, weight: .semibold)).lineLimit(1).padding(.leading, 6)
    }

    /// All titles while they fit, then only the title of the open tab.
    private func tabs(_ open: HelixPanelTab) -> some View {
        // A menu can open a tab that is hidden here.
        let shown = session.panelTabs + (session.panelTabs.contains(open) ? [] : [open])
        let items = shown.map { (value: $0, title: $0.title, icon: Optional($0.icon)) }
        let selection = Binding { open } set: { session.openTab($0) }
        return ViewThatFits(in: .horizontal) {
            HelixSegments(id: "inspector.tab", label: "Inspector tabs", items: items, selection: selection).fixedSize()
            HelixSegments(id: "inspector.tab", label: "Inspector tabs", items: items, selection: selection, tight: true).fixedSize()
        }
    }

    @ViewBuilder private var detailHeader: some View {
        Button { session.showActivity() } label: {
            HStack(spacing: 4) {
                HelixGlyph(.chevl, size: 14)
                Text("Activity").font(.system(size: 13, weight: .medium))
            }
            .padding(.leading, 6).padding(.trailing, 10).frame(height: 28)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .foregroundStyle(Color.helixOutput)
        .help("Back to activity (Esc)")
        .accessibilityLabel("Back to activity")
        .accessibilityIdentifier("helix.inspector.back")
        .accessibilityHint("Returns to the task list. Escape also goes back.")
        Spacer(minLength: 0)
        if selected?.kind != .subagent {
            HelixIconButton("chevron.up", "Previous task (⌥↑)", id: "inspector.previous",
                            hint: "Shows the previous task in Activity.", size: 26) { step(-1) }
            HelixIconButton("chevron.down", "Next task (⌥↓)", id: "inspector.next",
                            hint: "Shows the next task in Activity.", size: 26) { step(1) }
        }
    }

    private func step(_ offset: Int) {
        let items = HelixActivityList.ordered(in: session)
        guard items.count > 1, let index = items.firstIndex(where: { $0.id == selected?.id }) else { return }
        forward = offset > 0
        HelixActivityList.open(items[(index + offset + items.count) % items.count], in: session)
    }

    private var activityPanel: some View {
        ZStack(alignment: .top) {
            // Keep the list's scroll position on Back.
            HelixFadingScroll {
                HelixActivityList(session: session, hidden: selected != nil).equatable()
            }
            .transformEnvironment(\.helixWindowVisible) { if selected != nil { $0 = false } }
            .id(session.threadID)
            .modifier(HelixPagePhase(progress: selected == nil ? 1 : 0, distance: -18))
            .accessibilityHidden(selected != nil)
            .disabled(selected != nil)
            .allowsHitTesting(selected == nil)
            if let selected {
                page(selected)
                    .id(selected.id)
                    .transition(HelixMotion.page(from: forward ? 18 : -18))
            }
        }
        .helixMotion(HelixMotion.navigation, value: selected?.id)
        .onChange(of: selected?.id) { _, id in if id == nil { forward = true } }
    }

    private func page(_ selected: HelixActivityItem) -> some View {
        Group {
            if let item = selected.latest(in: session) {
                HelixActivityDetail(session: session, item: item, compact: compact)
            } else {
                Text("This item is no longer in the recent list. Check the chat history for its result.")
                    .foregroundStyle(.secondary)
                    .padding(18)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
            }
        }
    }

    @ViewBuilder private func shell(_ saved: HelixOperation) -> some View {
        if let run = session.run(id: saved.event.string("run")), run.string("thread") == session.threadID {
            let current = saved.latest(in: session, run: run)
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    HStack {
                        Text(HelixFormat.date(current.event.number("at"))).lineLimit(1)
                        Spacer(minLength: 4)
                        Text(current.status.capitalized)
                    }
                    .font(.callout.monospacedDigit()).foregroundStyle(Color.helixOutput)
                    HelixStep(session: session, event: current.event, readOnly: !run.string("parent").isEmpty)
                }
                .padding(16)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        } else {
            Text("This command is no longer available in this chat.")
                .foregroundStyle(.secondary).padding(16)
        }
    }
}

@MainActor struct HelixUsageDetails: View {
    @ObservedObject var session: HelixSession
    @ObservedObject private var stream = HelixStream.shared
    var height: CGFloat = 320

    var body: some View {
        Text("Usage Details").font(.title2.weight(.semibold))
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 12) {
                usage
            }
            .labeledContentStyle(HelixFigure())
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .frame(height: height)
    }

    @ViewBuilder private var usage: some View {
        let runs = session.runs
        let records = runs.map { $0.object("usage") }
        let chat = ChatUsage(runs)
        Text("This chat").font(.headline)
        if records.contains(where: { $0["requests"] != nil }) {
            let requests = records.reduce(0) { $0 + $1.number("requests") }
            LabeledContent("Model requests", value: requests.formatted())
            if requests > 0 {
                let duration = records.reduce(0) { $0 + $1.number("duration_ms") }
                let seconds = max(1, Int64((Double(duration) / 1000).rounded()))
                LabeledContent("Combined request time", value: HelixFormat.elapsed(seconds))
            }
        }
        LabeledContent("Input tokens", value: chat?.input?.formatted() ?? "—")
        LabeledContent("Cached input", value: chat?.cached?.formatted() ?? "—")
        LabeledContent("Output tokens", value: chat?.output?.formatted() ?? "—")
        if let ratio = chat?.share {
            LabeledContent("Cache hit rate", value: ratio.formatted(.percent.precision(.fractionLength(0...1))))
        }
        Text("Includes child agents. Cached tokens are part of input.")
            .font(.callout).foregroundStyle(.secondary)
        if chat?.partial == true {
            Text("Some usage data is missing. Totals may be incomplete.")
                .font(.callout).foregroundStyle(.secondary)
        }
        let tip = HelixDaily.shared.usage
        if tip.number("requests") > 0 {
            Text("Today’s daily tip used \(tip.number("input").formatted()) input and \(tip.number("output").formatted()) output tokens. They are not part of this chat.\(tip.number("missing") > 0 ? " Some of its usage data is missing." : "")")
                .font(.callout).foregroundStyle(.secondary)
        }
        Divider()
        HelixUsageBreakdown(transport: session.transport, thread: session.threadID) {
            session.dialog = nil
            HelixWorkflowModel.shared.start(session)
        }
        .id(session.threadID)
        Divider()
        LabeledContent("Local history", value: ByteCountFormatter.string(
            fromByteCount: session.snapshot.number("bytes"), countStyle: .file
        ))
        Text("Across all chats and projects. To delete saved records, open a chat or project’s shortcut menu.")
            .font(.callout).foregroundStyle(.secondary)
        // The totals already say everything about a single task.
        let listed = runs.count > 1 || runs.contains { $0["gmail"] is String } ? runs.reversed() : []
        let agents = Dictionary(HelixActivityItem.items(.subagent, in: session).map { ($0.run, $0) }) { first, _ in first }
        if !listed.isEmpty { Divider() }
        ForEach(listed, id: \.recordID) { run in
            VStack(alignment: .leading, spacing: 6) {
                HStack {
                    if run.string("parent").isEmpty {
                        Text("Task").fontWeight(.medium)
                    } else {
                        let item = agents[run.recordID] ?? HelixActivityItem(
                            kind: .subagent, record: run, thread: run.string("thread"), in: session)
                        if let identity = item.identity { HelixAgentEmblem(agent: identity) }
                        item.heading.lineLimit(1).help(item.label).accessibilityLabel(item.label)
                    }
                    Spacer()
                    if ["ready", "running"].contains(run.string("status")) {
                        let work = run.string("parent").isEmpty ? HelixWorkingStatus.background(in: session) : ""
                        let progress = HelixRunProgress.live(run, history: session.events, background: work)
                        Text(progress.label).foregroundStyle(.secondary)
                    } else {
                        Text(run.string("status").capitalized).foregroundStyle(.secondary)
                    }
                }
                Text(HelixFormat.date(run.number("started")) + (run.string("mode") == "persistent" ? " · Persistent" : ""))
                    .font(.callout)
                if let account = run["gmail"] as? String { Text(account).textSelection(.enabled) }
                let counters = run.object("usage")
                if let last = counters["last_input"] as? NSNumber {
                    Text("Last model request · \(last.int64Value.formatted()) input tokens").font(.callout)
                }
                let totals = ChatUsage([run])
                Text("\(totals?.input?.formatted() ?? "—") in · \(totals?.cached?.formatted() ?? "—") cached · \(totals?.output?.formatted() ?? "—") out")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            if run.recordID != listed.last?.recordID { Divider() }
        }
    }
}

/// A label with its value at the right edge.
private struct HelixFigure: LabeledContentStyle {
    func makeBody(configuration: Configuration) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            configuration.label.foregroundStyle(Color.helixOutput)
            Spacer(minLength: 0)
            configuration.content.monospacedDigit().foregroundStyle(Color.helixConversation)
        }
        .accessibilityElement(children: .combine)
    }
}

@MainActor struct HelixStep: View {
    @ObservedObject var session: HelixSession
    @ObservedObject private var stream = HelixStream.shared
    let event: HelixObject
    var readOnly = false
    var attachmentsOnly = false
    var inToolRow = false
    /// The detail page has its own Interrupt and Terminate buttons.
    var signals = ["INT", "TERM", "KILL"]
    /// Keep the output of a running command at its latest lines.
    var tail = false
    @State private var source: HelixObject = [:]
    @State private var loading = false
    @State private var input = ""
    @State private var fullCommand: String?

    private var data: HelixObject { event.object("data") }
    private var run: String { event.string("run") }
    private var job: String { data.string("job") }
    private var liveJob: HelixObject? {
        guard session.current, session.connected, !job.isEmpty,
              session.run(id: run)?.isActive == true else { return nil }
        return session.snapshot.rows("background_commands").first {
            $0.recordID == job && $0.string("run") == run && $0.string("status") == "running" && $0.flag("controllable")
        }
    }

    var body: some View {
        if !attachmentsOnly { content }
        if !readOnly, let liveJob { process(interactive: liveJob.flag("interactive")) }
        if !data.string("source_id").isEmpty { archive }
    }

    nonisolated static func duration(_ ms: Int64) -> String {
        HelixFormat.elapsed(ms / 1000)
    }

    static func exitLabel(_ data: HelixObject) -> String {
        let code = data.number("exit_code")
        return code == 0 ? "" : "Exit " + String(code)
    }

    // Pinned commands have a separate header outside the tool row.
    private var commandDetails: String {
        if inToolRow { return "" }
        return [Self.duration(data.number("duration_ms")), Self.exitLabel(data)]
            .filter { !$0.isEmpty }.joined(separator: " · ")
    }

    private func inputText(_ args: HelixObject) -> String {
        func json(_ value: Any) -> String {
            guard let bytes = try? JSONSerialization.data(withJSONObject: value,
                options: [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes, .fragmentsAllowed]) else { return "" }
            return String(decoding: bytes, as: UTF8.self)
        }
        if args.isEmpty || args.values.contains(where: { $0 is HelixObject || $0 is [Any] }) {
            return json(args)
        }
        let fields = args.sorted { a, b in
            if a.key == "op" || b.key == "op" { return b.key != "op" }
            return a.key < b.key
        }
        return fields.map { key, value in
            if let text = value as? String, !text.isEmpty, !text.contains(where: \.isNewline) {
                return key + ": " + text
            }
            return key + ": " + json(value)
        }.joined(separator: "\n")
    }

    @ViewBuilder private var content: some View {
        let output = data.string("output").isEmpty ? data.string("preview") : data.string("output")
        let args = data["args"] as? HelixObject
        if let url = HelixFormat.webURL(data.string("url")) {
            Link(data.string("title", url.absoluteString), destination: url)
                .textSelection(.enabled).help(url.absoluteString)
        }
        if let command = fullCommand ?? data["command"] as? String, !command.isEmpty {
            if fullCommand == nil && !data.string("command_source").isEmpty {
                commandPreview(command)
            } else {
                HelixOutputBlock(label: "Command", text: command, details: commandDetails)
            }
        } else if let args {
            HelixOutputBlock(label: "Input", text: inputText(args))
        } else if output.isEmpty && data.string("error").isEmpty {
            if !data.string("op").isEmpty {
                Text(verbatim: data.string("op")).textSelection(.enabled)
            } else {
                Text(verbatim: event.string("text")).textSelection(.enabled)
            }
        }
        if !output.isEmpty, output != data.string("error") {
            let tool = data.string("tool")
            let label = tool == "help" ? "Documentation" : args == nil ? "Output preview" : "Result"
            let literal = !data.string("command").isEmpty || ["workspace", "bash", "code"].contains(tool)
            HelixOutputBlock(label: label, text: output, literal: literal || (args != nil && tool != "help"))
                .defaultScrollAnchor(tail ? .bottom : .top)
        }
        if let error = data["error"] as? String { Text(verbatim: error).foregroundStyle(Color.helixBad).textSelection(.enabled) }
    }

    // A truncated shell command must never be offered as a copyable command.
    private func commandPreview(_ command: String) -> some View {
        let key = "command-" + run + "-" + data.string("command_source")
        return VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("Command preview")
                if !commandDetails.isEmpty { Text(commandDetails).monospacedDigit() }
            }
            .font(.callout.weight(.medium)).foregroundStyle(.secondary)
            Text(verbatim: command).font(.body.monospaced()).lineLimit(4)
            Button("Show Full Command") {
                session.request("command.full", ["run": run, "source_id": data.string("command_source")], key: key) { result in
                    fullCommand = (result as? HelixObject)?["text"] as? String
                }
            }
            .disabled(session.working.contains(key) || !session.connected)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(12)
        .background(Color.helixTint, in: HelixShape(12))
    }

    @ViewBuilder private var archive: some View {
        let id = data.string("source_id")
        Divider()
        Text("Saved output").font(.headline).help(id)
        if let text = source["text"] as? String {
            HelixOutputBlock(label: "Lines \(source.number("start"))–\(source.number("end"))", text: text)
        } else if let bytes = source["image_base64"] as? String, let data = Data(base64Encoded: bytes),
                  let image = NSImage(data: data) {
            Image(nsImage: image).resizable().scaledToFit().accessibilityLabel("Saved image")
        }
        if source.isEmpty || source.number("next") > 0 {
            Button(source.isEmpty ? "Open Source" : "Next Lines") {
                let offset = max(1, source.number("next"))
                loading = true
                Task {
                    defer { loading = false }
                    do {
                        let value = try await session.transport.send("source", ["run": run, "source_id": id, "offset": offset])
                        if let result = value as? HelixObject { source = result }
                    } catch { session.failure = error.localizedDescription }
                }
            }
            .disabled(loading || !session.connected)
        }
        if source.number("start") > 1 {
            Button("Back to Start") { source = [:] }
        }
    }

    @ViewBuilder private func process(interactive: Bool) -> some View {
        Divider()
        Text("Process controls").font(.headline)
        if interactive { TextField("Standard input", text: $input, axis: .vertical).lineLimit(1...5) }
        HStack {
            if interactive {
                Button("Send") {
                    guard liveJob?.flag("interactive") == true else { return }
                    let sent = input
                    session.request("job.control", ["run": run, "job": job, "stdin": sent + "\n"]) { _ in
                        if input == sent { input = "" }
                    }
                }
                Button("Close Input") {
                    guard liveJob?.flag("interactive") == true else { return }
                    session.request("job.control", ["run": run, "job": job, "stdin": "", "eof": true])
                }
            }
            Menu("Signal") {
                ForEach(signals, id: \.self) { signal in
                    Button("SIG" + signal) {
                        guard liveJob != nil else { return }
                        session.request("job.control", ["run": run, "job": job, "signal": signal])
                    }
                }
            }
            .fixedSize()
        }
    }
}


@MainActor enum HelixLocalFolder {
    static func existing(_ path: String) -> URL? {
        var directory: ObjCBool = false
        guard path.hasPrefix("/"), FileManager.default.fileExists(atPath: path, isDirectory: &directory),
              directory.boolValue else { return nil }
        return URL(fileURLWithPath: path, isDirectory: true)
    }

    static func chat(_ thread: HelixObject) -> URL? {
        if let id = thread["task_folder"] as? String { return task(id) }
        return workspace("chats", thread.recordID)
    }

    static func task(_ id: String) -> URL? {
        workspace("schedules", id)
    }

    static func project(_ id: String) -> URL? {
        workspace("projects", id)
    }

    private static func workspace(_ category: String, _ id: String) -> URL? {
        guard let uuid = UUID(uuidString: id), uuid.uuidString.lowercased() == id else { return nil }
        return existing(Transport.root.appending(path: "\(category)/\(id)/workspace").path)
    }
}

/// Share the same bounded disclosure in the chat and in a child transcript.
/// A selecting drag inside a detail must never toggle the enclosing row.
@MainActor struct HelixToolRow: View {
    @ObservedObject var session: HelixSession
    @ObservedObject private var stream = HelixStream.shared
    let event: HelixObject
    let title: String
    let expanded: Bool
    var readOnly = false
    let toggle: () -> Void

    private var effectiveStatus: String {
        let reported = event.object("data").string("status")
        guard reported == "running" else { return reported }
        guard let owner = session.run(id: event.string("run")) else { return "unknown" }
        switch owner.string("status") {
        case "cancelled", "failed": return owner.string("status")
        case "completed": return "unknown"
        default: return reported
        }
    }

    var body: some View {
        let data = event.object("data")
        let status = effectiveStatus
        let running = status == "running"
        let label = data.string("tool") == "help" ? data.documentationTitle(status: status)
            : data.actionTitle ?? title
        VStack(alignment: .leading, spacing: 9) {
            HelixLogButton(id: "event.\(event.number("id"))", kind: HelixStepKind.of(event), title: label,
                           open: expanded, failed: status == "failed", active: running,
                           succeeded: status == "success",
                           time: status == "cancelled" ? "stopped" : "", showsChevron: !readOnly, toggle: toggle)
            if expanded {
                VStack(alignment: .leading, spacing: 10) {
                    HStack(spacing: 8) {
                        let duration = HelixStep.duration(data.number("duration_ms"))
                        let date = HelixFormat.date(event.number("at"))
                        Text(duration.isEmpty ? date : date + " · " + duration)
                        Spacer(minLength: 0)
                        let outcome = [status.capitalized, HelixStep.exitLabel(data)].filter { !$0.isEmpty }
                        if !outcome.isEmpty { Text(outcome.joined(separator: " · ")) }
                    }
                    .font(.callout.monospacedDigit())
                    .foregroundStyle(Color.helixOutput)
                    HelixStep(session: session, event: event, readOnly: readOnly, inToolRow: true)
                }
                .padding(12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color.helixPanel, in: HelixShape(10))
                .overlay(HelixShape(10).strokeBorder(Color.helixPanelLine))
            }
        }
    }
}

/// Preserve literal tool output when displaying and copying text.
private struct HelixOutputBlock: View {
    @Environment(\.helixType) private var type
    let label: String
    let text: String
    var literal = true
    var details = ""
    @State private var copied = false

    var body: some View {
        VStack(alignment: .leading, spacing: 9) {
            HStack {
                Text(label)
                if !details.isEmpty { Text(details).monospacedDigit() }
                Spacer()
                let copyLabel = switch label {
                case "Command": "Copy command"
                case "Input": "Copy input"
                default: "Copy output"
                }
                HelixIconButton(copied ? "checkmark" : "doc.on.doc", copied ? "Copied" : copyLabel, id: "inspector.copy.\(label)",
                                hint: "Copies the displayed text to the clipboard.", size: 22) {
                    HelixFormat.copy(text)
                    copied = true
                }
                .task(id: copied) {
                    if copied {
                        try? await Task.sleep(for: .seconds(1.5))
                        copied = false
                    }
                }
            }
            .font(type.medium(12))
            .foregroundStyle(Color.helixOutput)
            ViewThatFits(in: .vertical) {
                content.fixedSize(horizontal: false, vertical: true)
                ScrollView { content.padding(.trailing, 10) }
                    .scrollBounceBehavior(.basedOnSize)
            }
            .frame(maxHeight: 218, alignment: .top)
            .fixedSize(horizontal: false, vertical: true)
        }
    }

    private var content: some View {
        Text(verbatim: text)
            .font(literal ? .system(size: type.monoSize, design: .monospaced) : type.body)
            .lineSpacing(3).textSelection(.enabled)
            .frame(maxWidth: .infinity, alignment: .leading)
    }
}
