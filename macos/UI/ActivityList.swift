import SwiftUI

extension HelixSession {
    var latestRoot: HelixObject? {
        guard current, !composingNewChat, let index = rootPositions.last else { return nil }
        return runs[index]
    }
}

/// Activity comes from the thread snapshot, including work that began before
/// the visible page of messages. Resolve the ID again before showing controls.
struct HelixActivityItem: Identifiable {
    enum Kind: String {
        case subagent = "subagents"
        case command = "background_commands"

        var singular: String { self == .subagent ? "Agent" : "Command" }
    }

    let kind: Kind
    let record: HelixObject
    let thread: String
    var hue = HelixHue.machine
    private(set) var progress: HelixRunProgress?

    var id: String { record.recordID }
    var run: String { record.string("run", id) }
    var event: HelixObject { record.object("event") }
    var status: String { record.string("status") }
    var running: Bool { status == "running" }
    var active: Bool { Self.isActive(record) }
    static func isActive(_ row: HelixObject) -> Bool { row.isActive || row.string("status") == "queued" }
    var title: String {
        let name = record.string("title").split(whereSeparator: \.isNewline).first.map(String.init)
        return name ?? kind.singular
    }

    @MainActor static func items(_ kind: Kind, in session: HelixSession) -> [Self] {
        guard session.current, !session.composingNewChat, let thread = session.threadID else { return [] }
        // The service returns active items first, then recent results.
        var items = session.snapshot.rows(kind.rawValue).map { Self(kind: kind, record: $0, thread: thread) }
        guard kind == .subagent else { return items }
        // Partition the page once, only when several live stages need it.
        let parallel = items.lazy.filter(\.running).prefix(2).count > 1
        lazy var history = Dictionary(grouping: session.events) { $0.string("run") }
        for index in items.indices {
            let id = items[index].run
            items[index].hue = session.agentHues[id] ?? .azure
            guard items[index].running, let run = session.run(id: id) else { continue }
            items[index].progress = .live(run, history: parallel ? history[id] ?? [] : session.events)
        }
        return items
    }

    @MainActor private func updated(in session: HelixSession) -> Self {
        guard kind == .subagent else { return self }
        var item = self
        item.hue = session.agentHues[run] ?? .azure
        guard running, let task = session.run(id: run) else { return item }
        item.progress = .live(task, history: session.events)
        return item
    }

    @MainActor func latest(in session: HelixSession) -> Self? {
        guard session.current, !session.composingNewChat, session.threadID == thread, !id.isEmpty else { return nil }
        if let current = session.snapshot.rows(kind.rawValue).first(where: {
            $0.recordID == id && $0.string("run", id) == run
        }) {
            return Self(kind: kind, record: current, thread: thread).updated(in: session)
        }
        // A reader may still be looking at an agent when newer completions
        // push it out of the recent list. Keep it only while the chat owns it.
        guard kind == .subagent, let row = session.run(id: run),
              row.string("thread") == thread, !row.string("parent").isEmpty else { return nil }
        return Self(kind: kind, record: row, thread: thread).updated(in: session)
    }

    var glyph: HelixState { HelixState(status) }

    /// Seconds from start to finish, when the snapshot has both.
    var duration: Int64? {
        let started = record.number("started"), ended = record.number("ended")
        return started > 0 && ended >= started ? ended - started : nil
    }

    /// The run waits for exactly this agent or command.
    func isAwaited(by run: HelixObject?) -> Bool {
        guard active, let run, run.string("status") == "waiting" else { return false }
        return run.string("wait_for") == (kind == .subagent ? "child:" : "job:") + id
    }

    var exitCode: Int? { (event.object("data")["exit_code"] as? NSNumber)?.intValue }

    /// A line of Markdown as plain text, for places that show one line.
    static func plain(_ line: Substring) -> String {
        let text = String(line.drop { "#*-> ".contains($0) && !line.hasPrefix("**") })
        let options = AttributedString.MarkdownParsingOptions(interpretedSyntax: .inlineOnlyPreservingWhitespace)
        guard let parsed = try? AttributedString(markdown: text, options: options) else { return text }
        return String(parsed.characters)
    }

    /// What a finished row says in one line.
    var outcome: String {
        if status == "cancelled" { return "Stopped" }
        if kind == .subagent {
            let line = record.string("summary").split(whereSeparator: \.isNewline).first
            return line.map(Self.plain) ?? state
        }
        let data = event.object("data")
        let text = data.string("error").isEmpty ? data.string("output") : data.string("error")
        let line = text.split(whereSeparator: \.isNewline).last.map { $0.trimmingCharacters(in: .whitespaces) }
        if let code = exitCode, code != 0 { return "Exit \(code): " + (line ?? "No output") }
        return line ?? "No output"
    }

    var state: String {
        switch status {
        case "ready", "queued": "Queued"
        case "running": progress?.label ?? "Running"
        case "waiting": "Waiting"
        case "paused": "Paused"
        case "completed": "Done"
        case "cancelled": "Stopped"
        case "interrupted": "Interrupted"
        case "failed": "Failed"
        default: "Unknown"
        }
    }
}

@MainActor struct HelixActivityButton: View {
    @ObservedObject var session: HelixSession
    @State private var hover = false

    var body: some View {
        let presented = session.activityPresented
        let count = session.current && !session.composingNewChat ? [HelixActivityItem.Kind.subagent, .command].reduce(0) { total, kind in
            total + session.snapshot.rows(kind.rawValue).lazy.filter(HelixActivityItem.isActive).count
        } : 0
        Button {
            if presented { session.closeActivity() } else { session.showActivity() }
        } label: {
            HStack(spacing: 7) {
                if count > 0 {
                    let agents = session.snapshot.rows("subagents").contains(where: HelixActivityItem.isActive)
                    HelixStrand(state: .run, hue: agents ? .mint : .machine)
                    Text(String(count)).font(.system(size: 12, weight: .medium)).monospacedDigit()
                }
                Image(systemName: "sidebar.right")
            }
            .padding(.horizontal, 7)
            .frame(minWidth: 30, minHeight: 30)
            .background(presented ? Color.helixSelection : hover ? .helixHover : .clear,
                        in: HelixShape(8, .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .onChange(of: presented) { _, open in if !open { hover = false } }
        .onDisappear { hover = false }
        .accessibilityLabel(presented ? "Hide activity" : "Show agents and commands")
        .accessibilityValue("\(count) active")
        .help(presented ? "Hide activity" : "Show agents and commands")
    }
}

@MainActor struct HelixActivityList: View, Equatable {
    let session: HelixSession
    private let revision: UInt64?
    private let wakeDisabled: Bool
    @State private var hot: String?
    @FocusState private var focus: String?

    init(session: HelixSession, hidden: Bool) {
        self.session = session
        revision = hidden ? nil : session.snapshotVersion
        wakeDisabled = hidden || !session.connected || session.latestRoot.map {
            session.working.contains("control-" + $0.recordID)
        } == true
    }

    // Keep the mounted list's scroll position behind a transcript without
    // rebuilding its map and rows every time a sibling sends an update.
    nonisolated static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.session === rhs.session && lhs.revision == rhs.revision && lhs.wakeDisabled == rhs.wakeDisabled
    }

    /// Running agents and commands, then finished ones, newest first. Rows and
    /// the detail page step through the same order.
    static func ordered(in session: HelixSession) -> [HelixActivityItem] {
        ordered(HelixActivityItem.items(.subagent, in: session) + HelixActivityItem.items(.command, in: session))
    }

    private static func ordered(_ all: [HelixActivityItem]) -> [HelixActivityItem] {
        all.filter(\.active) + all.filter { !$0.active }.sorted {
            $0.record.number("ended") > $1.record.number("ended")
        }
    }

    static func open(_ item: HelixActivityItem, in session: HelixSession) {
        if let current = item.latest(in: session) { session.showActivity(current) }
    }

    /// Headers and rows share one list, so a finished row travels to its new place.
    private enum Entry: Identifiable {
        case header(String, Int)
        case row(HelixActivityItem)

        var id: String {
            switch self {
            case .header(let title, _): "header-" + title
            case .row(let item): item.id
            }
        }
    }

    var body: some View {
        let all = HelixActivityItem.items(.subagent, in: session) + HelixActivityItem.items(.command, in: session)
        let items = Self.ordered(all)
        let agents = items.filter { $0.active && $0.kind == .subagent }
        let commands = items.filter { $0.active && $0.kind == .command }
        let finished = items.filter { !$0.active }
        let entries: [Entry] = [("Agents", agents), ("Commands", commands), ("Finished", finished)].flatMap { title, rows in
            rows.isEmpty ? [] : [Entry.header(title, rows.count)] + rows.map { Entry.row($0) }
        }
        let root = session.latestRoot
        let family = root.map { session.family(of: $0.recordID) } ?? []
        VStack(alignment: .leading, spacing: 0) {
            if let root, let map = HelixRunMap(session: session, run: root, family: family, items: all, hot: $hot, pick: { id in
                if let item = items.first(where: { $0.id == id }) { Self.open(item, in: session) }
            }) {
                map.padding(.top, 6).padding(.bottom, 10)
            }
            if let root { timer(root) }
            VStack(alignment: .leading, spacing: 1) {
                ForEach(entries) { entry in
                    switch entry {
                    case .header(let title, let count):
                        header(title, count: count).padding(.top, 8)
                    case .row(let item):
                        row(item, root: root)
                    }
                }
            }
            .helixMotion(HelixMotion.slide, value: entries.map(\.id))
            .onKeyPress(.downArrow) { move(1, in: items) }
            .onKeyPress(.upArrow) { move(-1, in: items) }
            if items.isEmpty { empty }
            if let root {
                goal(root)
                facts(root, family: family)
            }
        }
        .padding(.horizontal, 16).padding(.top, 4).padding(.bottom, 24)
    }

    private func row(_ item: HelixActivityItem, root: HelixObject?) -> some View {
        HelixActivityRow(session: session, item: item, hot: $hot, awaited: item.isAwaited(by: root)) {
            Self.open(item, in: session)
        }
        .focusable()
        .focused($focus, equals: item.id)
        .onKeyPress(.return) {
            Self.open(item, in: session)
            return .handled
        }
        .padding(.horizontal, -10)
        .transition(HelixMotion.row)
    }

    private var empty: some View {
        VStack(spacing: 6) {
            Text("No agents or commands").font(.system(size: 13, weight: .medium))
                .foregroundStyle(Color.helixOutput)
            Text("When Helix splits work or starts something long, it shows up here and keeps going without the window.")
                .font(.system(size: 12)).foregroundStyle(Color.helixMuted)
        }
        .multilineTextAlignment(.center)
        .frame(maxWidth: .infinity)
        .padding(.vertical, 28)
    }

    private func move(_ step: Int, in items: [HelixActivityItem]) -> KeyPress.Result {
        guard let index = items.firstIndex(where: { $0.id == focus }) else { return .ignored }
        focus = items[max(0, min(items.count - 1, index + step))].id
        return .handled
    }

    private func header(_ title: String, count: Int? = nil) -> some View {
        HStack(spacing: 6) {
            Text(title).font(.system(size: 12, weight: .semibold)).foregroundStyle(Color.helixConversation)
            if let count {
                Text(String(count)).font(.system(size: 12)).monospacedDigit().foregroundStyle(Color.helixMuted)
            }
        }
        .frame(maxWidth: .infinity, minHeight: 20, alignment: .leading)
        .padding(.bottom, 5)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
    }

    /// The deadline of a wait, with the one action that ends it early.
    @ViewBuilder private func timer(_ run: HelixObject) -> some View {
        let wait = HelixWait(run)
        if run.string("status") == "waiting", wait.canWake, let time = wait.wakeTime {
            let reason = wait.timerOnly ? "Helix resumes on this timer." : wait.reason + ", at the latest until then."
            HStack(spacing: 12) {
                VStack(alignment: .leading, spacing: 1) {
                    Text(time).font(.system(size: 28, weight: .semibold)).monospacedDigit()
                        .lineLimit(1).minimumScaleFactor(0.6)
                    Text(reason + " If the Mac is asleep, Helix continues when it’s available.")
                        .font(.system(size: 12)).foregroundStyle(Color.helixMuted)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                Button("Wake") { session.wake(run) }
                    .buttonStyle(HelixSoftButtonStyle(ink: .helixAccentText))
                    .fixedSize()
                    .disabled(wakeDisabled)
                    .help("Continue now without stopping background work")
            }
            .padding(.vertical, 10)
        }
    }

    /// The user's own words, from the events the chat has loaded.
    @ViewBuilder private func goal(_ run: HelixObject) -> some View {
        let messages = session.events.filter {
            $0.string("run") == run.recordID && $0.string("kind") == "user"
        }
        if !messages.isEmpty {
            VStack(alignment: .leading, spacing: 10) {
                header("Goal").padding(.bottom, -5)
                ForEach(messages.indices, id: \.self) { index in
                    let message = messages[index]
                    let added = index > 0 || message.object("data").flag("correction")
                    HStack(alignment: .top, spacing: 10) {
                        HelixGlyph(.goal).foregroundStyle(Color.helixMint)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(verbatim: message.string("text")).font(.system(size: 13)).lineSpacing(2)
                                .lineLimit(8).textSelection(.enabled).help(message.string("text"))
                            Text((added ? "Added while it ran, " : "Your request, ") + HelixFormat.moment(message.number("at")))
                                .font(.system(size: 11.5)).foregroundStyle(Color.helixMuted)
                        }
                    }
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.top, 14)
        }
    }

    private func facts(_ run: HelixObject, family: [HelixObject]) -> some View {
        let usage = family.map { $0.object("usage") }
        let requests: Int64? = usage.contains { $0["requests"] != nil }
            ? usage.reduce(0) { $0 + $1.number("requests") } : nil
        let started = run.number("started"), ended = run.number("ended")
        return VStack(alignment: .leading, spacing: 6) {
            header("Run").padding(.bottom, -1)
            if !run.string("mode").isEmpty {
                fact("Mode") { Text(run.string("mode") == "persistent" ? "Persistent" : "Local continuation") }
            }
            if started > 0 {
                if run.isActive {
                    fact("Elapsed") { HelixElapsed(started: started) }
                } else if ended >= started {
                    fact("Elapsed") { Text(HelixFormat.elapsed(ended - started)) }
                }
            }
            if let requests { fact("Model requests") { Text(requests.formatted()) } }
        }
        .padding(.top, 18)
    }

    private func fact<Value: View>(_ label: String, @ViewBuilder value: () -> Value) -> some View {
        HStack {
            Text(label).foregroundStyle(Color.helixMuted)
            Spacer(minLength: 12)
            value().monospacedDigit().multilineTextAlignment(.trailing)
        }
        .font(.system(size: 13))
        .accessibilityElement(children: .combine)
    }
}

/// Stops one agent or command. Everything else keeps going.
@MainActor struct HelixStopButton: View {
    @ObservedObject var session: HelixSession
    let item: HelixActivityItem

    static func stop(_ item: HelixActivityItem, in session: HelixSession) {
        if item.kind == .subagent { session.stopAgent(item) } else { session.stopCommand(item) }
    }

    static func available(_ item: HelixActivityItem, in session: HelixSession) -> Bool {
        guard item.active, session.connected else { return false }
        return item.kind == .subagent || item.record.flag("controllable")
    }

    var body: some View {
        HelixIconButton("stop.fill", item.kind == .subagent ? "Stop agent" : "Stop command", size: 26) {
            Self.stop(item, in: session)
        }
        .imageScale(.small)
        .foregroundStyle(Color.helixOutput)
        .disabled(session.working.contains("control-" + item.id))
        .help(item.kind == .subagent ? "Stop this agent. Its edits stay in the project." : "Stop this command")
    }
}

@MainActor struct HelixActivityRow: View {
    @ObservedObject var session: HelixSession
    let item: HelixActivityItem
    @Binding var hot: String?
    var awaited = false
    let action: () -> Void

    var body: some View {
        let stoppable = HelixStopButton.available(item, in: session)
        let hover = hot == item.id
        Button(action: action) {
            HStack(spacing: 12) {
                HelixStrand(state: item.glyph, hue: item.hue)
                labels
                Spacer(minLength: 0)
                times.opacity(stoppable && hover ? 0 : 1)
            }
            .padding(.horizontal, 10).padding(.vertical, 5)
            .frame(minHeight: item.active ? 46 : 42)
            .background(hover ? Color.helixHover : .clear, in: HelixShape(10, .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .overlay(alignment: .trailing) {
            if stoppable { HelixStopButton(session: session, item: item).padding(.trailing, 8).opacity(hover ? 1 : 0) }
        }
        .onHover { inside in
            if inside { hot = item.id }
            else if hot == item.id { hot = nil }
        }
        .onDisappear { if hot == item.id { hot = nil } }
        .help(item.title)
        .accessibilityValue(item.state)
        .accessibilityHint(item.kind == .subagent ? "Read this agent’s conversation" : "Show command details")
        .accessibilityActions {
            if stoppable {
                Button(item.kind == .subagent ? "Stop agent" : "Stop command") { HelixStopButton.stop(item, in: session) }
            }
        }
    }

    private var labels: some View {
        let showsCommand = item.kind == .command &&
            item.event.object("data").string("command").contains(where: { !$0.isWhitespace })
        return VStack(alignment: .leading, spacing: 2) {
            Text(verbatim: item.title)
                .font(showsCommand ? .system(size: 12, design: .monospaced)
                      : .system(size: 13, weight: item.active ? .medium : .regular))
                .foregroundStyle(item.active ? Color.helixConversation : .helixOutput)
                .lineLimit(1)
                .helixLit(item.running)
            Group {
                if let progress = item.progress { HelixLiveLabel(progress: progress) }
                else { Text(verbatim: item.active ? item.state : item.outcome) }
            }
            .font(.system(size: 12))
            .foregroundStyle(Color.helixMuted)
            .lineLimit(1)
        }
    }

    private var times: some View {
        VStack(alignment: .trailing, spacing: 2) {
            if item.active && item.record.number("started") > 0 {
                HelixElapsed(started: item.record.number("started"))
            } else if let duration = item.duration {
                Text(HelixFormat.elapsed(duration)).monospacedDigit().fixedSize()
            }
            if awaited {
                Text("Helix waits").font(.system(size: 11)).foregroundStyle(Color.helixAccentText).fixedSize()
            }
        }
        .font(.system(size: 12))
        .foregroundStyle(Color.helixMuted)
    }
}
