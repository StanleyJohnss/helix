import SwiftUI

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
        return session.snapshot.rows(kind.rawValue).map { Self(kind: kind, record: $0, thread: thread).updated(in: session) }
    }

    @MainActor private func updated(in session: HelixSession) -> Self {
        guard kind == .subagent else { return self }
        var item = self
        item.hue = session.agentHues[run] ?? .azure
        guard running, let task = session.runs.last(where: { $0.recordID == run }) else { return item }
        item.progress = .live(task, history: session.snapshot.rows("events"))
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
        guard kind == .subagent, let row = session.runs.first(where: {
            $0.recordID == run && $0.string("thread") == thread && !$0.string("parent").isEmpty
        }) else { return nil }
        return Self(kind: kind, record: row, thread: thread).updated(in: session)
    }

    var glyph: HelixState { HelixState(status) }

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
                        in: RoundedRectangle(cornerRadius: 8, style: .continuous))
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

@MainActor struct HelixActivityList: View {
    @ObservedObject var session: HelixSession
    @State private var recentVisible = false

    var body: some View {
        let agents = HelixActivityItem.items(.subagent, in: session)
        let jobs = HelixActivityItem.items(.command, in: session)
        let active = (agents + jobs).filter(\.active)
        let recent = (agents + jobs).filter { !$0.active }.sorted {
            $0.record.number("ended") > $1.record.number("ended")
        }
        VStack(alignment: .leading, spacing: 10) {
            if agents.isEmpty && jobs.isEmpty {
                VStack(spacing: 8) {
                    HelixStrand(state: .queue, hue: .machine)
                    Text("No background work yet").foregroundStyle(Color.helixOutput)
                    Text("Agents and long commands appear here.").font(.callout).foregroundStyle(Color.helixMuted)
                }
                .frame(maxWidth: .infinity)
                .padding(.top, 34)
            } else {
                if let map = HelixRunMap(session: session) { map.padding(.horizontal, 6).padding(.bottom, 2) }
                section("Agents", agents.filter(\.active))
                section("Commands", jobs.filter(\.active))
                if !recent.isEmpty {
                    if active.isEmpty {
                        section("Recent", recent)
                    } else {
                        Button { recentVisible.toggle() } label: {
                            HStack(spacing: 5) {
                                Text("Recent")
                                Image(systemName: recentVisible ? "chevron.down" : "chevron.right")
                                    .font(.system(size: 8, weight: .semibold))
                                Spacer()
                                Text(String(recent.count)).monospacedDigit()
                            }
                            .font(.system(size: 11, weight: .medium))
                            .foregroundStyle(Color.helixMuted)
                            .padding(.horizontal, 9).frame(height: 24)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityValue(recentVisible ? "Expanded" : "Collapsed")
                        if recentVisible { items(recent) }
                    }
                }
            }
        }
        .padding(8)
    }

    @ViewBuilder private func section(_ title: String, _ rows: [HelixActivityItem]) -> some View {
        if !rows.isEmpty {
            VStack(alignment: .leading, spacing: 1) {
                HStack {
                    Text(title)
                    Spacer()
                    Text(String(rows.count)).monospacedDigit()
                }
                .font(.system(size: 11, weight: .medium))
                .foregroundStyle(Color.helixMuted)
                .accessibilityAddTraits(.isHeader)
                .padding(.horizontal, 9)
                .frame(height: 24)
                items(rows)
            }
        }
    }

    private func items(_ rows: [HelixActivityItem]) -> some View {
        ForEach(rows) { item in
            HelixActivityRow(session: session, item: item) {
                if let current = item.latest(in: session) { session.showActivity(current) }
            }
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

@MainActor private struct HelixActivityRow: View {
    @ObservedObject var session: HelixSession
    let item: HelixActivityItem
    let action: () -> Void
    @State private var hover = false

    var body: some View {
        let stoppable = HelixStopButton.available(item, in: session)
        let showsCommand = item.kind == .command &&
            item.event.object("data").string("command").contains(where: { !$0.isWhitespace })
        Button {
            hover = false
            action()
        } label: {
            HStack(spacing: 10) {
                HelixStrand(state: item.glyph, hue: item.hue)
                VStack(alignment: .leading, spacing: 2) {
                    Text(verbatim: item.title)
                        .font(showsCommand ? .system(size: 12, design: .monospaced) : .system(size: 13))
                        .foregroundStyle(Color.helixConversation)
                        .lineLimit(1)
                    HStack(spacing: 5) {
                        if let progress = item.progress {
                            HelixLiveLabel(progress: progress)
                        } else {
                            Text(item.state)
                        }
                        if item.active && item.record.number("started") > 0 {
                            Text("·").accessibilityHidden(true)
                            HelixElapsed(started: item.record.number("started"))
                        } else if item.record.number("ended") > 0 {
                            Text("·").accessibilityHidden(true)
                            let ended = Date(timeIntervalSince1970: Double(item.record.number("ended")))
                            Text(ended.formatted(date: Calendar.current.isDateInToday(ended) ? .omitted : .abbreviated, time: .shortened))
                                .lineLimit(1)
                        }
                    }
                    .font(.system(size: 11.5))
                    .foregroundStyle(Color.helixMuted)
                }
                Spacer(minLength: 0)
            }
            .padding(.leading, 9).padding(.trailing, stoppable ? 38 : 9)
            .frame(minHeight: 46)
            .background(hover ? Color.helixHover : .clear, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .overlay(alignment: .trailing) {
            if stoppable { HelixStopButton(session: session, item: item).padding(.trailing, 8).opacity(hover ? 1 : 0) }
        }
        .onHover { hover = $0 }
        .onDisappear { hover = false }
        .help(item.title)
        .accessibilityHint(item.kind == .subagent ? "Read this agent’s conversation" : "Show command details")
        .accessibilityActions {
            if stoppable {
                Button(item.kind == .subagent ? "Stop agent" : "Stop command") { HelixStopButton.stop(item, in: session) }
            }
        }
    }
}
