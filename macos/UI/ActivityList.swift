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
    let identity: HelixAgentIdentity?
    let title: String
    private(set) var progress: HelixRunProgress?

    @MainActor init(kind: Kind, record: HelixObject, thread: String, in session: HelixSession) {
        self.kind = kind
        self.record = record
        self.thread = thread
        if kind == .subagent {
            let id = record.string("run", record.recordID)
            let name = record["name"] as? String ?? record.object("event").object("data")["name"] as? String
                ?? session.run(id: id)?.string("name") ?? ""
            identity = session.runIndex.agents.identity(for: id, name: name)
        } else {
            identity = nil
        }
        title = record.string("title").split(maxSplits: 1, whereSeparator: \.isNewline).first.map(String.init)
            ?? identity?.name ?? kind.singular
    }

    var id: String { record.recordID }
    var run: String { record.string("run", id) }
    var event: HelixObject { record.object("event") }
    var hue: HelixHue { identity?.hue ?? .machine }
    var status: String { record.string("status") }
    var running: Bool { status == "running" }
    var active: Bool { Self.isActive(record) }
    static func isActive(_ row: HelixObject) -> Bool { row.isActive || row.string("status") == "queued" }
    var name: String { identity?.name ?? title }
    var label: String { name == title ? name : name + " · " + title }

    /// A single line truncates the assignment before it truncates the callsign.
    var heading: Text {
        guard let identity else { return Text(verbatim: title) }
        let name = Text(verbatim: identity.name).fontWeight(.semibold).foregroundStyle(Color.helixConversation)
        return identity.name == title ? name : Text("\(name)  \(Text(verbatim: title))")
    }

    func accessibilityValue(detail: String) -> String {
        let text = progress?.detail ?? detail
        if text.isEmpty { return state }
        // A stopped card already names its state before explaining what happens to edits.
        if text == state || text.hasPrefix(state + " · ") { return text }
        return state + ", " + text
    }

    /// A question or command can outlive the agent's entry in recent activity.
    @MainActor static func agent(_ id: String, in session: HelixSession) -> Self? {
        guard let run = session.run(id: id), !run.string("parent").isEmpty,
              run.string("thread") == session.threadID else { return nil }
        let row = session.snapshot.rows("subagents").first { $0.string("run", $0.recordID) == id } ?? run
        return Self(kind: .subagent, record: row, thread: run.string("thread"), in: session)
    }

    @MainActor static func items(_ kind: Kind, in session: HelixSession) -> [Self] {
        guard session.current, !session.composingNewChat, let thread = session.threadID else { return [] }
        // The service returns active items first, then recent results.
        var items = session.snapshot.rows(kind.rawValue).map { Self(kind: kind, record: $0, thread: thread, in: session) }
        guard kind == .subagent else { return items }
        // Partition the page once, only when several live stages need it.
        let parallel = items.lazy.filter(\.running).prefix(2).count > 1
        lazy var history = Dictionary(grouping: session.events) { $0.string("run") }
        for index in items.indices {
            let id = items[index].run
            guard items[index].running, let run = session.run(id: id) else { continue }
            items[index].progress = .live(run, history: parallel ? history[id] ?? [] : session.events)
        }
        return items
    }

    @MainActor private func updated(in session: HelixSession) -> Self {
        guard kind == .subagent, running, let task = session.run(id: run) else { return self }
        var item = self
        item.progress = .live(task, history: session.events)
        return item
    }

    @MainActor func latest(in session: HelixSession) -> Self? {
        guard session.current, !session.composingNewChat, session.threadID == thread, !id.isEmpty else { return nil }
        if let current = session.snapshot.rows(kind.rawValue).first(where: {
            $0.recordID == id && $0.string("run", id) == run
        }) {
            return Self(kind: kind, record: current, thread: thread, in: session).updated(in: session)
        }
        // A reader may still be looking at an agent when newer completions
        // push it out of the recent list. Keep it only while the chat owns it.
        guard kind == .subagent, let row = session.run(id: run),
              row.string("thread") == thread, !row.string("parent").isEmpty else { return nil }
        // The run has fresh status and timing, but no assignment or result preview.
        var saved = record.merging(row) { _, current in current }
        if active, row.string("status") == "completed", let answer = session.events.last(where: {
            $0.string("run") == run && $0.string("kind") == "assistant"
        }) {
            saved["summary"] = String(answer.string("text").prefix(1025))
        }
        return Self(kind: kind, record: saved, thread: thread, in: session).updated(in: session)
    }

    var glyph: HelixState { progress?.glyph ?? HelixState(status) }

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
                    // Keep the count live without a second animation that expands
                    // the bounds of each frame’s changes from the row to the toolbar.
                    HelixStrand(state: .run)
                    Text(String(count)).font(.system(size: 12, weight: .medium)).monospacedDigit()
                }
                Image(systemName: "sidebar.right").accessibilityHidden(true)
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
        .accessibilityIdentifier("helix.inspector.toggle")
        .accessibilityValue((presented ? "Open" : "Closed") + ", \(count) active")
        .help(presented ? "Hide panel" : "Show activity, changes and memory")
        .accessibilityHint(presented ? "Closes the panel beside the chat." : "Opens Activity, Changes or Memory.")
    }
}

@MainActor struct HelixActivityList: View, Equatable {
    let session: HelixSession
    private let revision: UInt64?
    private let wakeDisabled: Bool
    @FocusState private var focus: String?
    @State private var highlight: String?

    init(session: HelixSession, hidden: Bool) {
        self.session = session
        revision = hidden ? nil : session.snapshotVersion
        wakeDisabled = hidden || !session.connected || (session.active ?? session.latestRoot).map {
            session.working.contains("control-" + $0.recordID)
        } == true
    }

    // Keep the mounted list's scroll position behind a transcript without
    // rebuilding the rows every time a sibling sends an update.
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
        let items = Self.ordered(in: session)
        let agents = items.filter { $0.active && $0.kind == .subagent }
        let commands = items.filter { $0.active && $0.kind == .command }
        let finished = items.filter { !$0.active }
        let entries: [Entry] = [("Agents", agents), ("Commands", commands), ("Finished", finished)].flatMap { title, rows in
            rows.isEmpty ? [] : [Entry.header(title, rows.count)] + rows.map { Entry.row($0) }
        }
        let root = session.active ?? session.latestRoot
        VStack(alignment: .leading, spacing: 0) {
            if let root, let braid = HelixBraid(root: root, items: items, in: session) {
                HelixActivityBraid(model: braid, visible: revision != nil, highlight: $highlight) {
                    Self.open($0, in: session)
                }
            }
            if let root, root.string("status") == "waiting" {
                let wait = HelixWait(root)
                if wait.canWake, let deadline = wait.wakeTime { timer(root, wait: wait, deadline: deadline) }
            }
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
        .background(highlight == item.id ? Color.helixHover : .clear, in: HelixShape(10, .continuous))
        .onHover { inside in
            if inside { highlight = item.id }
            else if highlight == item.id { highlight = nil }
        }
        .onDisappear { if highlight == item.id { highlight = nil } }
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

    private func timer(_ run: HelixObject, wait: HelixWait, deadline: String) -> some View {
        HStack(spacing: 8) {
            HelixStrand(state: .wait)
            Text(wait.title)
            Spacer(minLength: 0)
            Button("Wake") { session.wake(run) }
                .buttonStyle(HelixSoftButtonStyle(ink: .helixSidebarAccentText))
                .fixedSize()
                .disabled(wakeDisabled)
                .help("Continue now without stopping background work. Timer ends at \(deadline).")
                .accessibilityHint(wait.title)
        }
        .lineLimit(1).font(.system(size: 12).monospacedDigit())
        .foregroundStyle(Color.helixOutput)
        .frame(minHeight: 30)
        .padding(.bottom, 4)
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
        HelixIconButton("stop.fill", item.kind == .subagent ? "Stop " + item.name : "Stop command", id: "activity.stop.\(item.id)",
                        hint: "Stops this task. The chat stays open.", size: 26) {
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
    @FocusState private var stopFocused: Bool
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver
    private var showStop: Bool { hover || stopFocused || voiceOver }
    var awaited = false
    let action: () -> Void

    var body: some View {
        let stoppable = HelixStopButton.available(item, in: session)
        let detail = item.active ? item.state : item.outcome
        Button(action: action) {
            HStack(spacing: item.kind == .subagent ? 9 : 12) {
                if let identity = item.identity {
                    HelixAgentEmblem(agent: identity, badge: true)
                } else {
                    HelixStrand(state: item.glyph)
                }
                labels(detail)
                Spacer(minLength: 0)
                if item.kind == .subagent { HelixStrand(state: item.glyph) }
                times.frame(minWidth: stoppable ? 26 : nil, alignment: .trailing)
                    .opacity(stoppable && showStop ? 0 : 1)
            }
            .padding(.horizontal, 10).padding(.vertical, 5)
            .frame(minHeight: item.active ? 46 : 42)
            .background(hover ? Color.helixHover : .clear, in: HelixShape(10, .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("helix.activity.item." + item.id)
        .overlay(alignment: .trailing) {
            if stoppable {
                HelixStopButton(session: session, item: item)
                    .padding(.trailing, 8)
                    .focused($stopFocused)
                    .opacity(showStop ? 1 : 0)
                    .allowsHitTesting(showStop)
            }
        }
        .onHover { hover = $0 }
        .onDisappear { hover = false }
        .help(item.label)
        .contextMenu {
            if stoppable && item.kind == .subagent {
                Button("Stop Agent") { session.stopAgent(item) }
            }
        }
        .accessibilityLabel(item.label)
        .accessibilityValue(item.accessibilityValue(detail: detail))
        .accessibilityHint(item.kind == .subagent ? "Read this agent’s conversation" : "Show command details")
        .accessibilityActions {
            if stoppable {
                Button(item.kind == .subagent ? "Stop agent" : "Stop command") { HelixStopButton.stop(item, in: session) }
            }
        }
    }

    private func labels(_ detail: String) -> some View {
        let showsCommand = item.kind == .command &&
            item.event.object("data").string("command").contains(where: { !$0.isWhitespace })
        return VStack(alignment: .leading, spacing: 2) {
            item.heading
                .font(showsCommand ? .system(size: 12, design: .monospaced)
                      : .system(size: 13, weight: item.active && item.kind == .command ? .medium : .regular))
                .foregroundStyle(item.active ? Color.helixConversation : .helixOutput)
                .lineLimit(1)
                .helixLit(item.running)
            Group {
                if let progress = item.progress { HelixLiveLabel(progress: progress) }
                else { Text(verbatim: detail) }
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
                Text("Helix waits").font(.system(size: 11)).foregroundStyle(Color.helixSidebarAccentText).fixedSize()
            }
        }
        .font(.system(size: 12))
        .foregroundStyle(Color.helixMuted)
    }
}
