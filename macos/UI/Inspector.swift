import AppKit
import SwiftUI

@MainActor struct HelixSidePanel: View {
    @ObservedObject var session: HelixSession
    let inspector: HelixInspector

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                switch inspector {
                case .usage: Text("Usage and activity").font(.headline)
                case .step: Text("Activity details").font(.headline)
                case .activity(let item): Text(item.kind.singular).font(.headline)
                }
                Spacer()
                HelixIconButton("xmark", "Close Details") { session.inspector = nil }
            }
            .padding(.horizontal, 16)
            .frame(height: 52)
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 15) {
                    switch inspector {
                    case .usage: usage
                    case .step(let event):
                        HelixStep(session: session, event: event).id(event.number("id"))
                    case .activity(let selected):
                        if let item = selected.latest(in: session) {
                            activity(item).id(item.id)
                        } else {
                            Text("This item is no longer in the recent list. Check the chat history for its result.")
                                .foregroundStyle(.secondary)
                        }
                    }
                }
                .padding(18)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
    }

    @ViewBuilder private func activity(_ item: HelixActivityItem) -> some View {
        let state = item.state
        HStack {
            Image(systemName: state.symbol).foregroundStyle(state.color)
            Text(state.text).fontWeight(.medium)
            Spacer(minLength: 4)
            Text(HelixFormat.date(item.record.number("started"))).font(.callout).foregroundStyle(.secondary)
        }
        switch item.kind {
        case .subagent:
            let assignment = item.event.string("text", item.title)
            let clipped = assignment.unicodeScalars.count > 2048
            Text(clipped ? "Assignment preview" : "Assignment").font(.headline)
            Text(verbatim: clipped ? String(assignment.unicodeScalars.prefix(2048)) + "…" : assignment)
                .textSelection(.enabled)
            let summary = item.record.string("summary")
            if !summary.isEmpty {
                let partial = summary.unicodeScalars.count > 1024
                Text(item.active ? "Latest update" : partial ? "Result preview" : "Result").font(.headline)
                if partial || item.active {
                    Text(verbatim: partial ? String(summary.unicodeScalars.prefix(1024)) + "…" : summary)
                        .textSelection(.enabled)
                } else {
                    HelixMarkdown(text: summary, citations: [])
                }
            }
            if let run = session.runs.first(where: { $0.recordID == item.run && !$0.string("parent").isEmpty }) {
                agentFiles(run)
            }
        case .command:
            HelixStep(session: session, event: item.event, activity: item)
        }
    }

    private func agentFiles(_ run: HelixObject) -> some View {
        Button("Show Agent Files") {
            guard session.runs.contains(where: { $0.recordID == run.recordID }),
                  let folder = HelixLocalFolder.agent(run) else {
                session.failure = "This agent’s folder is unavailable."
                return
            }
            NSWorkspace.shared.activateFileViewerSelecting([folder])
        }
        .help("Reveal this agent’s isolated working folder in Finder")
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
                    Text(run.string("status").capitalized).foregroundStyle(.secondary)
                }
                Text(HelixFormat.date(run.number("started"))).font(.callout)
                Text(run.string("mode") == "persistent" ? "Persistent" : "Local continuation")
                if let account = run["gmail"] as? String { Text(account).textSelection(.enabled) }
                if !run.strings("grants").isEmpty {
                    Text("Access · " + run.strings("grants").joined(separator: ", "))
                        .foregroundStyle(.secondary)
                }
                if !run.string("parent").isEmpty {
                    agentFiles(run)
                }
                let counters = run.object("usage")
                if let last = counters["last_input"] as? NSNumber {
                    Text("Last request · \(last.int64Value.formatted()) input tokens").font(.callout)
                }
                Text("\(counters.number("input")) in · \(counters.number("cached")) cached · \(counters.number("output")) out")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Divider()
        }
    }
}

@MainActor private struct HelixStep: View {
    @ObservedObject var session: HelixSession
    let event: HelixObject
    var activity: HelixActivityItem?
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
        if activity == nil {
            Label(event.string("text"), systemImage: HelixFormat.icon(event))
                .font(.headline).textSelection(.enabled)
            Text(HelixFormat.date(event.number("at"))).foregroundStyle(.secondary)
        }
        if let duration = data["duration_ms"] as? NSNumber {
            LabeledContent("Duration", value: "\(duration.intValue) ms")
        }
        if let code = data["exit_code"] as? NSNumber {
            LabeledContent("Exit code", value: code.stringValue)
        }
        if let url = HelixFormat.webURL(data.string("url")) {
            Link(data.string("title", url.absoluteString), destination: url)
                .textSelection(.enabled).help(url.absoluteString)
        }
        if let command = fullCommand ?? data["command"] as? String, !command.isEmpty {
            if activity != nil && fullCommand == nil && !data.string("command_source").isEmpty {
                commandPreview(command)
            } else {
                HelixCodeBlock(language: "Command", source: command)
            }
        } else if let activity {
            Text(verbatim: activity.title).textSelection(.enabled)
        }
        if let output = data["output"] as? String, !output.isEmpty {
            HelixCodeBlock(language: activity == nil ? "Output" : "Output preview", source: output)
        }
        if let error = data["error"] as? String { Text(verbatim: error).foregroundStyle(.red).textSelection(.enabled) }
        if let liveJob { process(interactive: liveJob.flag("interactive")) }
        if !data.string("source_id").isEmpty { archive }
    }

    // A truncated shell command must never be offered as a copyable command.
    private func commandPreview(_ command: String) -> some View {
        let key = "command-" + job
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
        .background(Color.helixTint, in: RoundedRectangle(cornerRadius: 12))
    }

    @ViewBuilder private var archive: some View {
        let id = data.string("source_id")
        Divider()
        Text("Saved source").font(.headline)
        Text(id).textSelection(.enabled).font(.caption.monospaced())
        if let text = source["text"] as? String {
            HelixCodeBlock(language: "Lines \(source.number("start"))–\(source.number("end"))", source: text)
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
            .disabled(loading)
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
                ForEach(["INT", "TERM", "KILL"], id: \.self) { signal in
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
    static func agent(_ run: HelixObject) -> URL? {
        guard !run.string("parent").isEmpty else { return nil }
        return folder(id: run.recordID, chat: false)
    }

    static func chat(_ thread: HelixObject) -> URL? {
        folder(id: thread.recordID, chat: true)
    }

    /// Neither a model-provided path nor a symlink inside the private data
    /// directory can choose the Finder target. Never create a workspace here.
    private static func folder(id: String, chat: Bool) -> URL? {
        guard let uuid = UUID(uuidString: id), uuid.uuidString.lowercased() == id else { return nil }
        var location = Transport.root
        let flags = O_DIRECTORY | O_NOFOLLOW | O_RDONLY | O_CLOEXEC
        var fd = open(location.path, flags)
        guard fd >= 0 else { return nil }
        defer { close(fd) }
        func owned() -> Bool {
            var info = stat()
            return fstat(fd, &info) == 0 && info.st_uid == geteuid() && info.st_mode & S_IFMT == S_IFDIR
        }
        guard owned() else { return nil }
        for component in chat ? ["chats", id, "workspace"] : ["children", id] {
            let child = openat(fd, component, flags)
            guard child >= 0 else { return nil }
            close(fd)
            fd = child
            guard owned() else { return nil }
            location.appendPathComponent(component, isDirectory: true)
        }
        return location
    }
}
