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
                    }
                }
                .padding(18)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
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
        Divider()
        LabeledContent("Local history", value: ByteCountFormatter.string(
            fromByteCount: session.snapshot.number("bytes"), countStyle: .file
        ))
        Text("Across all projects. To delete saved records, open a chat or project’s shortcut menu.")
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
                    Button("Show Agent Files") {
                        guard session.runs.contains(where: { $0.recordID == run.recordID }),
                              let folder = HelixAgentFolder.url(root: Transport.root, run: run) else {
                            session.failure = "This agent’s folder is unavailable."
                            return
                        }
                        NSWorkspace.shared.activateFileViewerSelecting([folder])
                    }
                    .help("Reveal this agent’s isolated working folder in Finder")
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
    @State private var source: HelixObject = [:]
    @State private var loading = false
    @State private var input = ""

    private var data: HelixObject { event.object("data") }
    private var run: String { event.string("run") }
    private var job: String { data.string("job") }

    var body: some View {
        Label(event.string("text"), systemImage: HelixFormat.icon(event))
            .font(.headline).textSelection(.enabled)
        Text(HelixFormat.date(event.number("at"))).foregroundStyle(.secondary)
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
        if let command = data["command"] as? String { HelixCodeBlock(language: "Command", source: command) }
        if let output = data["output"] as? String, !output.isEmpty { HelixCodeBlock(language: "Output", source: output) }
        if let error = data["error"] as? String { Text(verbatim: error).foregroundStyle(.red).textSelection(.enabled) }
        if !job.isEmpty && session.runs.first(where: { $0.recordID == run })?.isActive == true {
            process
        }
        if !data.string("source_id").isEmpty { archive }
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

    @ViewBuilder private var process: some View {
        Divider()
        Text("Background process").font(.headline)
        Text(job).textSelection(.enabled).font(.caption.monospaced())
        TextField("Standard input", text: $input, axis: .vertical).lineLimit(1...5)
        HStack {
            Button("Send") {
                session.request("job.control", ["run": run, "job": job, "stdin": input + "\n"]) { _ in input = "" }
            }
            Button("Close Input") {
                session.request("job.control", ["run": run, "job": job, "stdin": "", "eof": true])
            }
            Menu("Signal") {
                ForEach(["INT", "TERM", "KILL"], id: \.self) { signal in
                    Button("SIG" + signal) {
                        session.request("job.control", ["run": run, "job": job, "signal": signal])
                    }
                }
            }
            .fixedSize()
        }
    }
}


enum HelixAgentFolder {
    /// Resolve only the service-owned child ID. Neither a model-provided path
    /// nor a symlink inside the private data directory can choose the target.
    static func url(root: URL, run: HelixObject) -> URL? {
        let id = run.recordID
        guard root.isFileURL, !run.string("parent").isEmpty,
              let uuid = UUID(uuidString: id), uuid.uuidString.lowercased() == id else { return nil }
        let flags = O_DIRECTORY | O_NOFOLLOW | O_RDONLY | O_CLOEXEC
        let base = open(root.path, flags)
        guard base >= 0 else { return nil }
        defer { close(base) }
        let children = openat(base, "children", flags)
        guard children >= 0 else { return nil }
        defer { close(children) }
        let child = openat(children, id, flags)
        guard child >= 0 else { return nil }
        defer { close(child) }
        for fd in [base, children, child] {
            var info = stat()
            guard fstat(fd, &info) == 0, info.st_uid == geteuid(), info.st_mode & S_IFMT == S_IFDIR else { return nil }
        }
        return root.appendingPathComponent("children", isDirectory: true).appendingPathComponent(id, isDirectory: true)
    }
}
