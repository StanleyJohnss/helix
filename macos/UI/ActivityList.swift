import SwiftUI

/// Activity comes from the thread snapshot, including work that began before
/// the visible page of messages. Resolve the ID again before showing controls.
struct HelixActivityItem: Identifiable {
    enum Kind: String {
        case subagent = "subagents"
        case command = "background_commands"

        var title: String { self == .subagent ? "Subagents" : "Background commands" }
        var singular: String { self == .subagent ? "Subagent" : "Background command" }
    }

    let kind: Kind
    let record: HelixObject
    let thread: String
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
        guard kind == .subagent, running, let task = session.runs.last(where: { $0.recordID == run }) else { return self }
        var item = self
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
        return Self(kind: kind, record: row, thread: thread)
    }

    var state: (text: String, symbol: String, color: Color) {
        switch status {
        case "ready", "queued": ("Queued", "clock", .helixOutput)
        case "running": (progress?.label ?? "Running", "circle.dotted", .accentColor)
        case "waiting": ("Waiting", "hourglass", .orange)
        case "paused": ("Paused", "pause.circle", .orange)
        case "completed": ("Done", "checkmark.circle", .green)
        case "cancelled": ("Cancelled", "minus.circle", .helixOutput)
        case "interrupted": ("Interrupted", "exclamationmark.circle", .orange)
        case "failed": ("Failed", "xmark.circle", .red)
        default: ("Unknown", "questionmark.circle", .helixOutput)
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
            HStack(spacing: 5) {
                Image(systemName: "list.bullet.circle").font(.system(size: 14, weight: .medium))
                if count > 0 {
                    Text(String(count))
                        .font(.system(size: 11, weight: .semibold).monospacedDigit())
                        .foregroundStyle(Color.helixConversation)
                        .padding(.horizontal, 4)
                        .frame(minWidth: 17, minHeight: 17)
                        .background(Color.accentColor.opacity(0.18), in: Capsule())
                }
            }
            .padding(.horizontal, 6)
            .frame(minWidth: 29, minHeight: 29)
            .background(presented || hover ? Color.helixTint : .clear, in: RoundedRectangle(cornerRadius: 7))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .onChange(of: presented) { _, open in if !open { hover = false } }
        .onDisappear { hover = false }
        .accessibilityLabel(presented ? "Hide activity" : "Show subagents and background commands")
        .accessibilityValue("\(count) active")
        .help(presented ? "Hide activity" : "Show subagents and background commands")
        .popover(isPresented: Binding(
            get: { session.activityPresented && !session.activityPinned },
            set: { if !$0 && !session.activityPinned { session.closeActivity() } }
        ), arrowEdge: .bottom) {
            HelixActivityPopover(session: session)
        }
    }
}

/// An open question and the editor stay usable even in a 540 × 460 window.
@MainActor struct HelixActivityStrip: View {
    @ObservedObject var session: HelixSession

    var body: some View {
        HStack(spacing: 14) {
            section(.subagent)
            section(.command)
            Spacer()
            HelixIconButton("xmark", "Hide activity", size: 23) { session.closeActivity() }
        }
        .padding(.horizontal, 18)
        .frame(height: 30)
        .background(Color.helixSidebar)
    }

    private func section(_ kind: HelixActivityItem.Kind) -> some View {
        let items = HelixActivityItem.items(kind, in: session)
        return Menu {
            ForEach(items) { item in
                Button {
                    if let current = item.latest(in: session) { session.showActivity(current) }
                } label: {
                    Label(item.state.text + " · " + String(item.title.prefix(48)), systemImage: item.state.symbol)
                }
            }
        } label: {
            Text(kind.title + " · " + String(items.count)).monospacedDigit()
        }
        .disabled(items.isEmpty)
        .menuStyle(.borderlessButton)
        .fixedSize()
        .font(.callout)
    }
}

private extension HelixInspector {
    var isCommand: Bool {
        if case .activity(let item) = self { return item.kind == .command }
        return false
    }
}

/// Choosing a row keeps the same popover alive. Pinning it is the only
/// action that can change the reading column or persist across a restart.
@MainActor struct HelixActivityPopover: View {
    @ObservedObject var session: HelixSession

    var body: some View {
        let panel = session.activityPanel ?? .activityList
        let agents = HelixActivityItem.items(.subagent, in: session)
        let jobs = HelixActivityItem.items(.command, in: session)
        let count = agents.count + jobs.count
        let sections = [agents.filter(\.active), jobs.filter(\.active)].filter { !$0.isEmpty }
        let live = sections.reduce(0) { $0 + $1.count }
        let visible = live == 0 ? count : live
        let height = count == 0 ? 145 : min(465, 80 + max(1, sections.count) * 34 + visible * 49 + (live > 0 && count > live ? 45 : 0))
        HelixSidePanel(session: session, inspector: panel)
            .frame(width: 404, height: panel.isActivityDetail ? (panel.isCommand ? 335 : 465) : CGFloat(height))
            .background(Color.helixSidebar)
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
                Label("No background work yet", systemImage: "moon")
                    .foregroundStyle(Color.helixOutput)
                    .frame(maxWidth: .infinity)
                    .padding(.top, 26)
            } else {
                section("Subagents", agents.filter(\.active))
                section("Background commands", jobs.filter(\.active))
                if !recent.isEmpty {
                    if !active.isEmpty { Divider().padding(.horizontal, 8) }
                    if active.isEmpty {
                        section("Recent", recent)
                    } else {
                        DisclosureGroup(isExpanded: $recentVisible) {
                            items(recent)
                        } label: {
                            Text("Recent · \(recent.count)")
                                .font(.system(size: 12, weight: .medium).monospacedDigit())
                                .foregroundStyle(Color.helixOutput)
                        }
                        .padding(.leading, 8)
                    }
                }
            }
        }
        .padding(10)
    }

    @ViewBuilder private func section(_ title: String, _ rows: [HelixActivityItem]) -> some View {
        if !rows.isEmpty {
            VStack(alignment: .leading, spacing: 2) {
                HStack {
                    Text(title)
                    Spacer()
                    Text(String(rows.count)).monospacedDigit()
                }
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(Color.helixOutput)
                .accessibilityAddTraits(.isHeader)
                .padding(.horizontal, 9)
                .frame(height: 23)
                items(rows)
            }
        }
    }

    private func items(_ rows: [HelixActivityItem]) -> some View {
        ForEach(rows) { item in
            HelixActivityRow(item: item) {
                if let current = item.latest(in: session) { session.showActivity(current) }
            }
        }
    }
}

/// Derive a stable mark from the run instead of exposing its storage key.
struct HelixAgentMark: View {
    let id: String
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let index = id.utf8.reduce(0) { ($0 * 31 + Int($1)) % 4093 }
        let symbols = ["diamond.fill", "fanblades.fill", "seal.fill", "suit.club.fill", "hexagon.fill", "sparkle"]
        let colors: [Color] = [.purple, .cyan, .orange, .indigo, .teal, .pink]
        Image(systemName: symbols[index % symbols.count])
            .font(.system(size: 13))
            .foregroundStyle(colors[(index / symbols.count) % colors.count])
            .brightness(scheme == .dark ? 0.12 : -0.08)
            .frame(width: 16, height: 16)
            .accessibilityHidden(true)
    }
}

private struct HelixActivityRow: View {
    let item: HelixActivityItem
    let action: () -> Void
    @State private var hover = false

    var body: some View {
        let state = item.state
        let showsCommand = item.kind == .command &&
            item.event.object("data").string("command").contains(where: { !$0.isWhitespace })
        Button {
            hover = false
            action()
        } label: {
            HStack(spacing: 10) {
                if item.kind == .subagent {
                    HelixAgentMark(id: item.id)
                } else {
                    Image(systemName: "terminal").foregroundStyle(Color.helixOutput).frame(width: 16)
                }
                VStack(alignment: .leading, spacing: 4) {
                    Text(verbatim: item.title)
                        .font(showsCommand ? .system(size: 12.5, design: .monospaced) : .body)
                        .foregroundStyle(Color.helixConversation)
                        .lineLimit(1)
                    HStack(spacing: 5) {
                        Image(systemName: state.symbol).foregroundStyle(state.color)
                        if let progress = item.progress {
                            HelixLiveLabel(progress: progress)
                        } else {
                            Text(state.text).helixShimmer(item.running)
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
                    .foregroundStyle(Color.helixOutput)
                }
                Spacer(minLength: 0)
                Image(systemName: "chevron.right").font(.caption).foregroundStyle(.tertiary)
            }
            .padding(.horizontal, 9).padding(.vertical, 7)
            .background(hover ? Color.helixTint : .clear, in: RoundedRectangle(cornerRadius: 8))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .onDisappear { hover = false }
        .help(item.title)
        .accessibilityHint(item.kind == .subagent ? "Read this subagent’s conversation" : "Show command details")
    }
}
