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

    /// Omit the timing label until a full second has elapsed.
    var duration: Int64? {
        let started = record.number("started"), ended = record.number("ended")
        return started > 0 && ended > started ? ended - started : nil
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
        let presented = session.panelTab != nil
        let count = session.current && !session.composingNewChat ? [HelixActivityItem.Kind.subagent, .command].reduce(0) { total, kind in
            total + session.snapshot.rows(kind.rawValue).lazy.filter(HelixActivityItem.isActive).count
        } : 0
        Button {
            if presented { session.closePanel() } else { session.openPanel() }
        } label: {
            HStack(spacing: 7) {
                if count > 0 {
                    let agents = session.snapshot.rows("subagents").contains(where: HelixActivityItem.isActive)
                    // Keep the count live without a second animation that expands
                    // the bounds of each frame’s changes from the row to the toolbar.
                    HelixStrand(state: .run, hue: agents ? .mint : .machine, animateRunning: false)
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
        .accessibilityLabel(presented ? "Hide panel" : "Show panel")
        .accessibilityValue("\(count) active")
        .help(presented ? "Hide panel" : "Show activity, changes and memory")
    }
}

@MainActor struct HelixActivityList: View, Equatable {
    let session: HelixSession
    private let revision: UInt64?
    private let wakeDisabled: Bool
    @FocusState private var focus: String?

    init(session: HelixSession, hidden: Bool) {
        self.session = session
        revision = hidden ? nil : session.snapshotVersion
        wakeDisabled = hidden || !session.connected || (session.active ?? session.latestRoot).map {
            session.working.contains("control-" + $0.recordID)
        } == true
    }

    // Keep the mounted list's scroll position behind a transcript without
    // rebuilding the summary and rows every time a sibling sends an update.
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
        let root = session.active ?? session.latestRoot
        VStack(alignment: .leading, spacing: 0) {
            if let root { summary(root, items: all) }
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
        }
        .padding(.horizontal, 16).padding(.top, 4).padding(.bottom, 24)
    }

    private func row(_ item: HelixActivityItem, root: HelixObject?) -> some View {
        HelixActivityRow(session: session, item: item, awaited: item.isAwaited(by: root)) {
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
            Text("Nothing in the background").font(.system(size: 13, weight: .medium))
                .foregroundStyle(Color.helixOutput)
            Text("Agents and long commands show up here and keep going without the window.")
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

    private func header(_ title: String, count: Int) -> some View {
        HStack(spacing: 6) {
            Text(title).font(.system(size: 12, weight: .semibold)).foregroundStyle(Color.helixConversation)
            Text(String(count)).font(.system(size: 12)).monospacedDigit().foregroundStyle(Color.helixMuted)
        }
        .frame(maxWidth: .infinity, minHeight: 20, alignment: .leading)
        .padding(.bottom, 5)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
    }

    /// The activity snapshot includes background jobs outside the event page.
    /// Match them to their launch events so a command contributes just once.
    private func counts(_ run: HelixObject, items: [HelixActivityItem]) -> String {
        let members = Set(session.family(of: run.recordID).map(\.recordID))
        let agents = members.count - 1
        var commands = Set(items.filter { $0.kind == .command && members.contains($0.run) }.map(\.id))
        for event in session.events where event.string("kind") == "tool" && members.contains(event.string("run")) {
            let data = event.object("data")
            guard data.string("tool") == "workspace", ["bash", "code"].contains(data.string("op")) else { continue }
            commands.insert(data.string("operation_id", "event-\(event.number("id"))"))
        }
        var labels: [String] = []
        if agents > 0 { labels.append(agents == 1 ? "1 agent" : "\(agents) agents") }
        if !commands.isEmpty {
            // Older foreground commands may have left the loaded history.
            let partial = session.hasEarlier && session.snapshot.rows("kept").contains { $0.string("run") == run.recordID }
            let count = String(commands.count) + (partial ? "+" : "")
            labels.append(count == "1" ? "1 command" : "\(count) commands")
        }
        return labels.joined(separator: " · ")
    }

    @ViewBuilder private func summary(_ run: HelixObject, items: [HelixActivityItem]) -> some View {
        let labels = counts(run, items: items)
        let wait = HelixWait(run)
        let deadline = run.string("status") == "waiting" && wait.canWake ? wait.wakeTime : nil
        if !labels.isEmpty || deadline != nil {
            let state = wait.forAnswer ? HelixState.ask : HelixState(run.string("status"))
            HStack(spacing: 8) {
                HStack(spacing: 8) {
                    HelixStrand(state: state)
                    if labels.isEmpty {
                        Text(wait.title)
                    } else {
                        if run.isActive {
                            HelixElapsed(started: run.number("started"))
                        } else if run.number("ended") > run.number("started") {
                            Text(HelixFormat.elapsed(run.number("ended") - run.number("started")))
                        }
                        Text(verbatim: labels).foregroundStyle(Color.helixMuted).minimumScaleFactor(0.85)
                    }
                }
                .accessibilityElement(children: .combine)
                .accessibilityValue(state.label)
                .accessibilityIdentifier("activity-summary")
                #if HELIX_UI_TESTING
                .background(HelixControlProbe(id: "activity-summary"))
                #endif
                Spacer(minLength: 0)
                if let deadline {
                    Button("Wake") { session.wake(run) }
                        .buttonStyle(HelixSoftButtonStyle(ink: .helixAccentText))
                        .fixedSize()
                        .disabled(wakeDisabled)
                        .help("Continue now without stopping background work. Timer ends at \(deadline).")
                        .accessibilityHint(wait.title)
                }
            }
            .lineLimit(1).font(.system(size: 12).monospacedDigit())
            .foregroundStyle(Color.helixOutput)
            .frame(minHeight: 30)
            .padding(.bottom, 4)
        }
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
    @State private var hover = false
    var awaited = false
    let action: () -> Void

    var body: some View {
        let stoppable = HelixStopButton.available(item, in: session)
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
        .onHover { hover = $0 }
        .onDisappear { hover = false }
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
