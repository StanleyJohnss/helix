import SwiftUI

struct PlannerQuery {
    enum Filter: String, CaseIterable {
        case all = "All tasks", active = "Active", paused = "Paused", ended = "Past tasks"
    }

    enum Order: String, CaseIterable {
        case due = "Next run", title = "Task name"
    }

    var search = ""
    var filter = Filter.all
    var order = Order.due

    func matches(_ task: PlannerSchedule, in context: PlannerContext) -> Bool {
        switch filter {
        case .active where task.status != "active", .paused where task.status != "paused",
             .ended where !task.ended: return false
        default: break
        }
        let text = search.trimmingCharacters(in: .whitespacesAndNewlines)
        return text.isEmpty || task.title.localizedStandardContains(text)
            || context.projectName(task.project).localizedStandardContains(text)
            || task.prompt.localizedStandardContains(text)
    }

    func precedes(_ a: PlannerSchedule, _ b: PlannerSchedule) -> Bool {
        if order == .title { return a.title.localizedStandardCompare(b.title) == .orderedAscending }
        return (a.pending?.latestDue ?? a.nextDue ?? .max) < (b.pending?.latestDue ?? b.nextDue ?? .max)
    }
}

@MainActor
struct PlannerList<Create: View>: View {
    @Environment(\.helixType) private var type
    let tasks: [PlannerSchedule]
    let context: PlannerContext
    let width: CGFloat
    @Binding var query: PlannerQuery
    @Binding var selected: String?
    @Binding var scrollPosition: String?
    let changing: Bool
    let runNow: (PlannerSchedule) -> Void
    let delete: (PlannerSchedule) -> Void
    @ViewBuilder let create: () -> Create

    private var narrow: Bool { width < 650 }
    private var inset: CGFloat { min(42, max(16, width * 0.04)) }
    private var column: CGFloat { min(225, (width - 2 * inset) * 0.25) }

    var body: some View {
        let matches = tasks.filter { query.matches($0, in: context) }.sorted(by: query.precedes)
        let active = matches.filter { !$0.ended }
        let past = matches.filter(\.ended)
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 12) {
                Text("Scheduled")
                    .font(type.medium(narrow ? 21 : 24))
                    .accessibilityAddTraits(.isHeader)
                Spacer(minLength: 0)
                if !narrow && !tasks.isEmpty { controls.frame(maxWidth: 280) }
                if !tasks.isEmpty { create() }
            }
            .padding(.horizontal, inset)
            .padding(.top, narrow ? 10 : 18)
            if narrow && !tasks.isEmpty {
                controls.padding(.horizontal, inset).padding(.top, 16)
            }
            if tasks.isEmpty {
                ContentUnavailableView {
                    Label("No scheduled tasks", systemImage: "calendar.badge.clock")
                } description: {
                    Text("Schedule a one-time task or repeat it daily, on weekdays or weekly.")
                } actions: {
                    create()
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if matches.isEmpty {
                ContentUnavailableView {
                    Label("No matching tasks", systemImage: "magnifyingglass")
                } actions: {
                    Button("Clear filters") { query = PlannerQuery() }
                }
            } else {
                if !narrow {
                    HStack(spacing: 16) {
                        Text("Task").frame(maxWidth: .infinity, alignment: .leading)
                        Text("Next run").frame(width: column, alignment: .leading)
                        Text("Schedule").frame(width: column, alignment: .leading)
                    }
                    .foregroundStyle(Color.helixOutput)
                    .font(type.medium(13))
                    .padding(.horizontal, inset + 12)
                    .padding(.top, 22)
                }
                TimelineView(.everyMinute) { tick in
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: 0) {
                            rows(active, now: tick.date)
                            if !past.isEmpty {
                                Text("Past tasks")
                                    .font(.callout.weight(.medium))
                                    .foregroundStyle(Color.helixOutput)
                                    .accessibilityAddTraits(.isHeader)
                                    .padding(.top, active.isEmpty ? 6 : 22)
                                    .padding(.leading, 12)
                            }
                            rows(past, now: tick.date)
                        }
                        .scrollTargetLayout()
                        .padding(.horizontal, inset)
                        .padding(.bottom, 24)
                    }
                    .scrollPosition(id: $scrollPosition)
                }
                .padding(.top, 10)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .foregroundStyle(Color.helixConversation)
    }

    private func rows(_ tasks: [PlannerSchedule], now: Date) -> some View {
        ForEach(tasks) { task in
            PlannerRow(task: task, context: context, column: narrow ? nil : column,
                       now: now, selected: selected == task.id) {
                selected = task.id
            }
            .contextMenu {
                if task.canRunNow {
                    Button("Run Now", systemImage: "play.fill") { runNow(task) }
                        .disabled(changing)
                }
                if task.canDelete {
                    Button("Delete task…", systemImage: "trash", role: .destructive) { delete(task) }
                        .disabled(changing)
                }
            }
        }
    }

    private var controls: some View {
        let filtered = query.filter != .all || query.order != .due
        return HStack(spacing: 10) {
            Menu {
                Picker("Show", selection: $query.filter) {
                    ForEach(PlannerQuery.Filter.allCases, id: \.self) { Text($0.rawValue) }
                }
                Divider()
                Picker("Sort by", selection: $query.order) {
                    ForEach(PlannerQuery.Order.allCases, id: \.self) { Text($0.rawValue) }
                }
            } label: {
                Label("Filter and sort tasks", systemImage: filtered ? "line.3.horizontal.decrease.circle.fill" : "line.3.horizontal.decrease")
                    .labelStyle(.iconOnly)
                    .font(.system(size: 15))
                    .frame(width: 28, height: 30)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .menuStyle(.borderlessButton)
            .menuIndicator(.hidden)
            .fixedSize()
            .accessibilityLabel("Filter and sort tasks")
            .accessibilityValue("\(query.filter.rawValue), sorted by \(query.order.rawValue)")
            .help("\(query.filter.rawValue) · Sort by \(query.order.rawValue.lowercased())")
            HStack(spacing: 7) {
                Image(systemName: "magnifyingglass").accessibilityHidden(true)
                TextField("Search", text: $query.search, prompt: Text("Search").foregroundColor(.helixControl))
                    .textFieldStyle(.plain)
                    .font(type.regular(13))
                    .accessibilityLabel("Search tasks, instructions and projects")
                    .foregroundStyle(Color.helixConversation)
                    .onExitCommand { query.search = "" }
                if !query.search.isEmpty {
                    HelixIconButton("xmark.circle.fill", "Clear search", size: 21) { query.search = "" }
                }
            }
            .frame(height: 31)
            .padding(.horizontal, 11)
            .overlay(Capsule(style: .circular).strokeBorder(Color.helixPanelLine, lineWidth: 1))
        }
        .foregroundStyle(filtered ? Color.helixConversation : Color.helixOutput)
    }
}

private struct PlannerRow: View {
    @Environment(\.helixType) private var type
    let task: PlannerSchedule
    let context: PlannerContext
    let column: CGFloat?
    let now: Date
    let selected: Bool
    let open: () -> Void
    @State private var hover = false

    private var issue: String? { task.status == "active" ? context.planIssue(for: task) : nil }

    private var next: String {
        if task.activeRun != nil { return task.last?.status.capitalized ?? "In progress" }
        if task.ended || task.status == "paused" { return task.status.capitalized }
        if issue != nil { return "Needs setup" }
        if task.blocked != nil { return "Waiting" }
        if task.pending != nil { return "Pending" }
        return task.nextLabel(at: now)
    }

    var body: some View {
        let warning = issue ?? task.blocked
        let timing = task.timing + (task.zone == TimeZone.current.identifier ? "" : " · " + task.zone)
        Button(action: open) {
            HStack(alignment: .firstTextBaseline, spacing: 16) {
                VStack(alignment: .leading, spacing: 5) {
                    Text(verbatim: task.title)
                        .font(type.regular(14))
                        .foregroundStyle(Color.helixConversation)
                        .lineLimit(2)
                    if column == nil {
                        Text(next + " · " + timing)
                            .foregroundStyle(warning == nil ? Color.helixOutput : Color.helixAmber)
                            .lineLimit(2)
                    }
                    if !context.projects.isEmpty {
                        Text(verbatim: context.projectName(task.project))
                            .font(type.regular(12))
                            .lineLimit(1)
                    }
                    if task.last?.status == "failed", task.last?.revision == task.revision {
                        Label("Last run failed", systemImage: "exclamationmark.circle")
                            .font(.callout).foregroundStyle(Color.helixAmber)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                if let column {
                    Text(next)
                        .foregroundStyle(warning == nil ? Color.helixOutput : Color.helixAmber)
                        .frame(width: column, alignment: .leading)
                    Text(timing).frame(width: column, alignment: .leading)
                }
            }
            .foregroundStyle(Color.helixOutput)
            .multilineTextAlignment(.leading)
            .font(type.regular(13))
            .padding(.horizontal, 12)
            .padding(.vertical, column == nil ? 10 : 16)
            .frame(minHeight: 54)
            .background(selected ? Color.helixPanel : hover ? Color.helixTint : .clear,
                        in: RoundedRectangle(cornerRadius: 11))
            .overlay {
                if selected {
                    RoundedRectangle(cornerRadius: 11).strokeBorder(Color.helixOutput.opacity(0.6), lineWidth: 1)
                }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .help(warning ?? task.title)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .padding(.vertical, 3)
        .overlay(alignment: .bottom) { Color.helixLine.frame(height: 0.5) }
    }
}
