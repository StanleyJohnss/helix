import AppKit
import SwiftUI

@MainActor struct HelixSidePanel: View {
    @ObservedObject var session: HelixSession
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
                switch inspector {
                case .shell(let operation): title(operation.title)
                case .activity where selected != nil: detailHeader
                default:
                    if let tab = session.panelTab { tabs(tab) } else { title("Changes") }
                }
                Spacer(minLength: 0)
                if selected == nil, session.panelTab != nil {
                    HelixIconButton("slider.horizontal.3", "Customize Tabs", size: 26, selected: arranging) { arranging.toggle() }
                        .foregroundStyle(Color.helixMuted)
                        .popover(isPresented: $arranging, arrowEdge: .bottom) { HelixTabEditor(session: session) }
                }
                HelixIconButton("xmark", session.panelTab == nil ? "Close Details" : "Hide panel", size: 26) {
                    // A command or another project's changes cover the panel.
                    if session.panelTab == nil { session.inspector = nil } else { session.closePanel() }
                }
            }
            .foregroundStyle(Color.helixConversation)
            .padding(.horizontal, 8)
            .frame(height: compact ? 34 : 48)
            switch inspector {
            case .activity, .activityList: activityPanel
            case .shell(let saved): shell(saved).id(saved.id)
            case .changes(let project): HelixChangesPanel(session: session, project: project).id(project)
            // Until the chat has loaded, empty notes and zeros would be wrong.
            case .memory where loading, .usage where loading:
                ProgressView().controlSize(.small).frame(maxWidth: .infinity, maxHeight: .infinity)
            case .memory(let page):
                HelixMemoryInspector(session: session, page: page)
                    .id(session.threadID)
            case .usage:
                ScrollView {
                    VStack(alignment: .leading, spacing: 15) {
                        usage
                    }
                    .labeledContentStyle(HelixFigure())
                    .padding(18)
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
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
            HelixSegments(items: items, selection: selection).fixedSize()
            HelixSegments(items: items, selection: selection, tight: true).fixedSize()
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
        Spacer(minLength: 0)
        HelixIconButton("chevron.up", "Previous task (⌥↑)", size: 26) { step(-1) }
        HelixIconButton("chevron.down", "Next task (⌥↓)", size: 26) { step(1) }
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
            HelixFadingScroll { HelixActivityList(session: session) }
                .id(session.threadID)
                .opacity(selected == nil ? 1 : 0)
                .offset(x: selected == nil ? 0 : -18)
                .accessibilityHidden(selected != nil)
                .disabled(selected != nil)
                .allowsHitTesting(selected == nil)
            if let selected {
                page(selected)
                    .id(selected.id)
                    .transition(HelixMotion.page(forward))
            }
        }
        .helixMotion(value: selected?.id)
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
        .background(HelixDetailKeys(back: { if session.dialog == nil { session.showActivity() } },
                                    step: { if session.dialog == nil { step($0) } }))
    }

    @ViewBuilder private func shell(_ saved: HelixOperation) -> some View {
        if session.current, let run = session.runs.first(where: {
            $0.recordID == saved.event.string("run") && $0.string("thread") == session.threadID
        }) {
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

    @ViewBuilder private var usage: some View {
        let runs = session.runs
        let records = runs.map { $0.object("usage") }
        let input = records.reduce(0) { $0 + $1.number("input") }
        let cached = records.reduce(0) { $0 + $1.number("cached") }
        let output = records.reduce(0) { $0 + $1.number("output") }
        let missing = records.reduce(0) { $0 + $1.number("missing") }
        HStack {
            Text("This chat").font(.headline)
            Spacer()
            if !session.fixture { Button("Manage usage") { HelixFormat.manageUsage() }.buttonStyle(.link) }
        }
        if records.contains(where: { $0["requests"] != nil }) {
            let requests = records.reduce(0) { $0 + $1.number("requests") }
            let duration = records.reduce(0) { $0 + $1.number("duration_ms") }
            LabeledContent("Model requests", value: requests.formatted())
            LabeledContent("Combined request time", value: duration < 1000
                           ? "\(duration) ms" : HelixFormat.elapsed(duration / 1000))
        }
        LabeledContent("Input tokens", value: input.formatted())
        LabeledContent("Cached input", value: cached.formatted())
        LabeledContent("Output tokens", value: output.formatted())
        if missing == 0 && input > 0 {
            let ratio = Double(cached) / Double(input)
            LabeledContent("Cache share", value: ratio.formatted(.percent.precision(.fractionLength(1))))
        }
        Text("Includes child agents. Cached tokens are part of input.")
            .font(.callout).foregroundStyle(.secondary)
        if missing > 0 {
            Text("Some usage data is missing for \(missing) requests. Totals may be incomplete.")
                .font(.callout).foregroundStyle(.secondary)
        }
        let tip = HelixDaily.shared.usage
        if tip.number("requests") > 0 {
            Text("Today’s daily tip used \(tip.number("input").formatted()) input and \(tip.number("output").formatted()) output tokens. They are not part of this chat.\(tip.number("missing") > 0 ? " Some of its usage data is missing." : "")")
                .font(.callout).foregroundStyle(.secondary)
        }
        Divider()
        Button {
            session.inspector = .memory(.current)
        } label: {
            HStack(spacing: 8) {
                Label("Working memory", systemImage: "doc.text")
                Spacer()
                let version = session.snapshot.object("context_state").number("revision")
                if !runs.isEmpty, version > 0 {
                    Text("Version \(version)").foregroundStyle(.secondary)
                }
                Image(systemName: "chevron.right").font(.caption.weight(.medium)).foregroundStyle(.secondary)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help("Open memory.md and its version history")
        Divider()
        LabeledContent("Local history", value: ByteCountFormatter.string(
            fromByteCount: session.snapshot.number("bytes"), countStyle: .file
        ))
        Text("Across all chats and projects. To delete saved records, open a chat or project’s shortcut menu.")
            .font(.callout).foregroundStyle(.secondary)
        Divider()
        ForEach(runs.reversed(), id: \.recordID) { run in
            VStack(alignment: .leading, spacing: 6) {
                HStack {
                    Text(run.string("parent").isEmpty ? "Task" : "Agent · " + run.recordID.prefix(8))
                        .fontWeight(.medium)
                    Spacer()
                    if ["ready", "running"].contains(run.string("status")) {
                        let work = run.string("parent").isEmpty ? HelixWorkingStatus.background(in: session) : ""
                        let progress = HelixRunProgress.live(run, history: session.snapshot.rows("events"), background: work)
                        Text(progress.label).foregroundStyle(.secondary)
                    } else {
                        Text(run.string("status").capitalized).foregroundStyle(.secondary)
                    }
                }
                Text(HelixFormat.date(run.number("started"))).font(.callout)
                Text(run.string("mode") == "persistent" ? "Persistent" : "Local continuation")
                if let account = run["gmail"] as? String { Text(account).textSelection(.enabled) }
                let counters = run.object("usage")
                if let last = counters["last_input"] as? NSNumber {
                    Text("Last model request · \(last.int64Value.formatted()) input tokens").font(.callout)
                }
                Text("\(counters.number("input")) in · \(counters.number("cached")) cached · \(counters.number("output")) out")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Divider()
        }
    }
}

/// A label with its value at the right edge, as in the Run section of Activity.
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
    let event: HelixObject
    var readOnly = false
    var attachmentsOnly = false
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
              session.runs.contains(where: { $0.recordID == run && $0.isActive }) else { return nil }
        return session.snapshot.rows("background_commands").first {
            $0.recordID == job && $0.string("run") == run && $0.string("status") == "running" && $0.flag("controllable")
        }
    }

    var body: some View {
        if !attachmentsOnly { content }
        if !readOnly, let liveJob { process(interactive: liveJob.flag("interactive")) }
        if !data.string("source_id").isEmpty { archive }
    }

    @ViewBuilder private var content: some View {
        let output = data.string("output").isEmpty ? data.string("preview") : data.string("output")
        let literal = !data.string("command").isEmpty || ["workspace", "bash", "code"].contains(data.string("tool"))
        if data["exit_code"] != nil || data["duration_ms"] != nil {
            HStack {
                if let duration = data["duration_ms"] as? NSNumber, duration.intValue > 0 {
                    Text(duration.intValue < 1000 ? "\(duration.intValue) ms" : HelixFormat.elapsed(duration.int64Value / 1000))
                }
                if let code = data["exit_code"] as? NSNumber { Text("Exit " + code.stringValue) }
            }
            .font(.callout.monospacedDigit()).foregroundStyle(Color.helixOutput)
        }
        if let url = HelixFormat.webURL(data.string("url")) {
            Link(data.string("title", url.absoluteString), destination: url)
                .textSelection(.enabled).help(url.absoluteString)
        }
        if let command = fullCommand ?? data["command"] as? String, !command.isEmpty {
            if fullCommand == nil && !data.string("command_source").isEmpty {
                commandPreview(command)
            } else {
                HelixOutputBlock(label: "Command", text: command)
            }
        } else if output.isEmpty && data.string("error").isEmpty {
            if !data.string("op").isEmpty {
                Text(verbatim: data.string("op")).textSelection(.enabled)
            } else if data.string("tool") == "help" {
                Text("This older entry has no saved documentation.").foregroundStyle(.secondary)
            } else {
                Text(verbatim: event.string("text")).textSelection(.enabled)
            }
        }
        if !output.isEmpty, output != data.string("error") {
            HelixOutputBlock(label: data.string("tool") == "help" ? "Documentation" : "Output preview",
                             text: output, documentation: data.string("tool") == "help", literal: literal)
                .defaultScrollAnchor(tail ? .bottom : .top)
        }
        if let error = data["error"] as? String { Text(verbatim: error).foregroundStyle(Color.helixBad).textSelection(.enabled) }
    }

    // A truncated shell command must never be offered as a copyable command.
    private func commandPreview(_ command: String) -> some View {
        let key = "command-" + run + "-" + data.string("command_source")
        return VStack(alignment: .leading, spacing: 8) {
            Text("Command preview").font(.callout.weight(.medium)).foregroundStyle(.secondary)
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

    private static func workspace(_ category: String, _ id: String) -> URL? {
        guard let uuid = UUID(uuidString: id), uuid.uuidString.lowercased() == id else { return nil }
        return existing(Transport.root.appending(path: "\(category)/\(id)/workspace").path)
    }
}

/// Share the same bounded disclosure in the chat and in a child transcript.
/// A selecting drag inside a detail must never toggle the enclosing row.
@MainActor struct HelixToolRow: View {
    @ObservedObject var session: HelixSession
    let event: HelixObject
    let title: String
    let expanded: Bool
    var readOnly = false
    let toggle: () -> Void

    private var effectiveStatus: String {
        let reported = event.object("data").string("status")
        guard reported == "running" else { return reported }
        guard let owner = session.runs.last(where: { $0.recordID == event.string("run") }) else { return "unknown" }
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
        VStack(alignment: .leading, spacing: 9) {
            HelixLogButton(icon: HelixFormat.icon(event), title: readOnly && running ? data.string("title", title) : title,
                           open: expanded, failed: status == "failed", active: running, toggle: toggle)
            if expanded {
                VStack(alignment: .leading, spacing: 10) {
                    HStack(spacing: 8) {
                        Text(HelixFormat.date(event.number("at")))
                        Spacer(minLength: 0)
                        if !status.isEmpty { Text(status.capitalized) }
                    }
                    .font(.callout.monospacedDigit())
                    .foregroundStyle(Color.helixOutput)
                    HelixStep(session: session, event: event, readOnly: readOnly)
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
    var documentation = false
    var literal = true
    @State private var raw = false
    @State private var copied = false

    var body: some View {
        let fields = documentation ? (try? JSONSerialization.jsonObject(with: Data(text.utf8))) as? HelixObject : nil
        VStack(alignment: .leading, spacing: 9) {
            HStack {
                Text(label)
                Spacer()
                if fields != nil {
                    Button(raw ? "Overview" : "JSON") { raw.toggle() }.buttonStyle(.plain)
                }
                let copyLabel = label == "Command" ? "Copy command" : documentation ? "Copy documentation" : "Copy output"
                HelixIconButton(copied ? "checkmark" : "doc.on.doc", copied ? "Copied" : copyLabel, size: 22) {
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
                content(fields).fixedSize(horizontal: false, vertical: true)
                ScrollView { content(fields).padding(.trailing, 10) }
                    .scrollBounceBehavior(.basedOnSize)
            }
            .frame(maxHeight: 218, alignment: .top)
            .fixedSize(horizontal: false, vertical: true)
        }
    }

    @ViewBuilder private func content(_ fields: HelixObject?) -> some View {
        if let fields, !raw {
            VStack(alignment: .leading, spacing: 10) {
                ForEach(fields.keys.sorted(), id: \.self) { key in
                    if let value = fields[key] {
                        VStack(alignment: .leading, spacing: 3) {
                            Text(verbatim: key).font(type.medium(12.5))
                                .foregroundStyle(Color.helixConversation)
                            Text(verbatim: description(value)).font(type.regular(13))
                                .foregroundStyle(Color.helixOutput)
                        }
                    }
                }
            }
            .textSelection(.enabled)
            .frame(maxWidth: .infinity, alignment: .leading)
        } else {
            Text(verbatim: text)
                .font(raw || literal ? .system(size: type.monoSize, design: .monospaced) : type.body)
                .lineSpacing(3).textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private func description(_ value: Any) -> String {
        guard let object = value as? HelixObject else { return HelixFormat.json(value) }
        return object.keys.sorted().filter { $0 != "op" }.compactMap { key in
            object[key].map { key + " · " + HelixFormat.json($0) }
        }.joined(separator: "\n")
    }
}
