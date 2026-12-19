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

    var id: String { record.recordID }
    var run: String { record.string("run", id) }
    var event: HelixObject { record.object("event") }
    var status: String { record.string("status") }
    var active: Bool { Self.isActive(record) }
    static func isActive(_ row: HelixObject) -> Bool { row.isActive || row.string("status") == "queued" }
    var title: String {
        let name = record.string("title").split(whereSeparator: \.isNewline).first.map(String.init)
        return name ?? kind.singular
    }

    @MainActor static func items(_ kind: Kind, in session: HelixSession) -> [Self] {
        guard session.current, let thread = session.threadID else { return [] }
        // The service returns active items first, then recent results.
        return session.snapshot.rows(kind.rawValue).map { Self(kind: kind, record: $0, thread: thread) }
    }

    @MainActor func latest(in session: HelixSession) -> Self? {
        guard session.current, session.threadID == thread, !id.isEmpty,
              let current = session.snapshot.rows(kind.rawValue).first(where: {
                  $0.recordID == id && $0.string("run", id) == run
              }) else { return nil }
        return Self(kind: kind, record: current, thread: thread)
    }

    var state: (text: String, symbol: String, color: Color) {
        switch status {
        case "ready", "queued": ("Queued", "clock", .helixOutput)
        case "running": ("Running", "circle.dotted", .accentColor)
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
    @State private var presented = false
    @State private var hover = false

    var body: some View {
        let count = [HelixActivityItem.Kind.subagent, .command].reduce(0) { total, kind in
            total + session.snapshot.rows(kind.rawValue).lazy.filter(HelixActivityItem.isActive).count
        }
        Button {
            presented.toggle()
        } label: {
            HStack(spacing: 5) {
                Image(systemName: "list.bullet").font(.system(size: 14, weight: .medium))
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
        .accessibilityLabel("Subagents and background commands")
        .accessibilityValue("\(count) active")
        .help("Subagents and background commands")
        .popover(isPresented: $presented, arrowEdge: .bottom) {
            HelixActivityPopover(session: session) { presented = false }
        }
        .onChange(of: session.threadID) { presented = false }
    }
}

@MainActor struct HelixActivityPopover: View {
    @ObservedObject var session: HelixSession
    var close: () -> Void = {}
    // Disclosure state survives the switch to a scrolling layout.
    @State private var agents = HelixActivitySection.Disclosure()
    @State private var commands = HelixActivitySection.Disclosure()

    var body: some View {
        ViewThatFits(in: .vertical) {
            sections.fixedSize(horizontal: false, vertical: true)
            ScrollView { sections }.frame(height: 396)
        }
        .frame(width: 360)
        .frame(maxHeight: 396)
        .fixedSize(horizontal: false, vertical: true)
        .background(Color.helixSurface)
    }

    private var sections: some View {
        VStack(alignment: .leading, spacing: 8) {
            section(.subagent, disclosure: $agents)
            Divider().padding(.horizontal, 8)
            section(.command, disclosure: $commands)
        }
        .padding(9)
    }

    private func section(_ kind: HelixActivityItem.Kind, disclosure: Binding<HelixActivitySection.Disclosure>) -> some View {
        HelixActivitySection(kind: kind, items: HelixActivityItem.items(kind, in: session), disclosure: disclosure) { item in
            close()
            if let current = item.latest(in: session) { session.inspector = .activity(current) }
        }
    }
}

private struct HelixActivitySection: View {
    struct Disclosure {
        var expanded = true
        var showAll = false
    }

    let kind: HelixActivityItem.Kind
    let items: [HelixActivityItem]
    @Binding var disclosure: Disclosure
    let select: (HelixActivityItem) -> Void
    private let limit = 4

    var body: some View {
        VStack(alignment: .leading, spacing: 1) {
            if items.isEmpty {
                header
            } else {
                Button { disclosure.expanded.toggle() } label: { header }
                    .buttonStyle(.plain)
                    .accessibilityValue(disclosure.expanded ? "Expanded" : "Collapsed")
                    .help("Active and recent work in this chat")
            }
            if disclosure.expanded {
                ForEach(items.prefix(disclosure.showAll ? items.count : limit)) { item in
                    HelixActivityRow(item: item) { select(item) }
                }
                if items.count > limit {
                    Button(disclosure.showAll ? "Show fewer" : "Show \(items.count - limit) more") {
                        disclosure.showAll.toggle()
                    }
                    .buttonStyle(.link)
                    .font(.callout)
                    .padding(.leading, 31)
                    .frame(height: 24)
                }
            }
        }
    }

    private var header: some View {
        HStack(spacing: 6) {
            Text(kind.title).font(.system(size: 13, weight: .semibold))
                .foregroundStyle(Color.helixConversation)
            Spacer()
            Text(items.isEmpty ? "None yet" : String(items.count))
                .font(.callout.monospacedDigit())
            if !items.isEmpty {
                Image(systemName: disclosure.expanded ? "chevron.down" : "chevron.right")
                    .font(.system(size: 10, weight: .medium))
                    .frame(width: 13)
            }
        }
        .foregroundStyle(Color.helixOutput)
        .padding(.horizontal, 8)
        .frame(height: 27)
        .contentShape(Rectangle())
    }
}

private struct HelixActivityRow: View {
    let item: HelixActivityItem
    let action: () -> Void
    @State private var hover = false

    var body: some View {
        let state = item.state
        Button(action: action) {
            HStack(spacing: 8) {
                Image(systemName: state.symbol)
                    .foregroundStyle(state.color)
                    .frame(width: 15)
                    .accessibilityHidden(true)
                Text(verbatim: item.title)
                    .font(item.kind == .command ? .system(size: 12, design: .monospaced) : .body)
                    .foregroundStyle(Color.helixConversation)
                    .lineLimit(1)
                Spacer(minLength: 0)
                Text(state.text)
                    .font(.callout)
                    .foregroundStyle(Color.helixOutput)
                    .fixedSize()
            }
            .padding(.horizontal, 8)
            .frame(height: 31)
            .background(hover ? Color.helixTint : .clear, in: RoundedRectangle(cornerRadius: 7))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .help(item.title)
        .accessibilityHint("Show details")
    }
}
