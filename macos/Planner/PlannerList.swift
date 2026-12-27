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

/// Keep the same scroll view while hidden, but supply no future ticks.
private struct PlannerClock: TimelineSchedule {
    let visible: Bool

    func entries(from startDate: Date, mode: Mode) -> AnySequence<Date> {
        guard visible else { return AnySequence([startDate]) }
        return AnySequence(EveryMinuteTimelineSchedule().entries(from: startDate, mode: mode))
    }
}

@MainActor
struct PlannerList<Create: View>: View {
    @Environment(\.helixWindowVisible) private var visible
    @Environment(\.helixType) private var type
    let tasks: [PlannerSchedule]
    let context: PlannerContext
    let width: CGFloat
    @Binding var query: PlannerQuery
    @Binding var selected: String?
    @Binding var returnTo: String?
    @FocusState private var focused: String?
    @AccessibilityFocusState private var spoken: String?
    @FocusState private var searching: Bool
    @AccessibilityFocusState private var searchSpoken: Bool
    @Binding var scrollPosition: String?
    let changing: Bool
    let runNow: (PlannerSchedule) -> Void
    let delete: (PlannerSchedule) -> Void
    let setActive: (PlannerSchedule, Bool) -> Void
    @ViewBuilder let create: () -> Create

    private var narrow: Bool { width < 650 }
    private var inset: CGFloat { max(min(42, max(16, width * 0.04)), (width - 744) / 2) }

    var body: some View {
        let matches = tasks.filter { query.matches($0, in: context) }.sorted(by: query.precedes)
        let active = matches.filter { !$0.ended }
        let past = matches.filter(\.ended)
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 12) {
                Text("Schedules")
                    .accessibilityIdentifier("helix.schedule.heading")
                    .font(type.medium(narrow ? 21 : 24))
                    .accessibilityAddTraits(.isHeader)
                Spacer(minLength: 0)
                if !narrow && !tasks.isEmpty { controls.frame(maxWidth: 280) }
                if !tasks.isEmpty { create() }
            }
            .padding(.horizontal, inset)
            .padding(.top, narrow ? 10 : 18)
            Text("The service runs these with the window closed. A missed run catches up once.")
                .font(type.regular(13))
                .foregroundStyle(Color.helixMuted)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal, inset)
                .padding(.top, 4)
            if narrow && !tasks.isEmpty {
                controls.padding(.horizontal, inset).padding(.top, 16)
            }
            if tasks.isEmpty {
                VStack(spacing: 6) {
                    Text("No scheduled tasks").font(type.medium(15)).foregroundStyle(Color.helixConversation)
                    Text("Schedule a one-time task or repeat it daily, on weekdays or weekly, or start it on new mail or a folder change.")
                        .font(type.regular(13)).foregroundStyle(Color.helixMuted)
                        .multilineTextAlignment(.center)
                    create().padding(.top, 10)
                }
                .padding(.horizontal, inset).padding(.bottom, 60)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if matches.isEmpty {
                ContentUnavailableView {
                    Label("No matching tasks", systemImage: "magnifyingglass")
                } actions: {
                    Button("Clear filters") { query = PlannerQuery() }
                        .accessibilityIdentifier("helix.schedule.reset")
                }
            } else {
                TimelineView(PlannerClock(visible: visible)) { tick in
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
        .onChange(of: returnTo, initial: true) { _, id in
            guard let id else { return }
            returnTo = nil
            if matches.contains(where: { $0.id == id }) {
                focused = id
                spoken = id
            } else {
                searching = true
                searchSpoken = true
            }
        }
    }

    private func rows(_ tasks: [PlannerSchedule], now: Date) -> some View {
        ForEach(tasks) { task in
            PlannerRow(task: task, context: context, narrow: narrow, now: now,
                       selected: selected == task.id, changing: changing,
                       focused: $focused, spoken: $spoken,
                       setActive: { setActive(task, $0) }) {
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
            .accessibilityIdentifier("helix.schedule.filters")
            .accessibilityHint("Shows filter and sort options for scheduled tasks.")
            HStack(spacing: 7) {
                Image(systemName: "magnifyingglass").accessibilityHidden(true)
                TextField("Search", text: $query.search, prompt: Text("Search").foregroundColor(.helixControl))
                    .textFieldStyle(.plain)
                    .font(type.regular(13))
                    .accessibilityLabel("Search tasks, instructions and projects")
                    .accessibilityIdentifier("helix.schedule.search")
                    .accessibilityHint("Filters the task list. Escape clears the search.")
                    .focused($searching)
                    .accessibilityFocused($searchSpoken)
                    .foregroundStyle(Color.helixConversation)
                    .onExitCommand {
                        if (NSApp.keyWindow?.firstResponder as? NSTextView)?.hasMarkedText() != true { query.search = "" }
                    }
                if !query.search.isEmpty {
                    HelixIconButton("xmark.circle.fill", "Clear search", id: "schedule.clearSearch",
                                    hint: "Removes the text filter from the task list.", size: 21) { query.search = "" }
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
    let narrow: Bool
    let now: Date
    let selected: Bool
    let changing: Bool
    let focused: FocusState<String?>.Binding
    let spoken: AccessibilityFocusState<String?>.Binding
    let setActive: (Bool) -> Void
    let open: () -> Void
    @State private var hover = false

    private var issue: String? { task.status == "active" ? context.planIssue(for: task) : nil }
    private var off: Bool { task.ended || task.status == "paused" }
    private var icon: HelixIcon {
        if let trigger = task.trigger { return trigger.isMail ? .inbox : .folder }
        return task.gmail != nil ? .inbox : task.wake ? .moon : .clock
    }

    private var next: String {
        if task.activeRun != nil { return task.last?.status.capitalized ?? "In progress" }
        if off { return task.status.capitalized }
        if issue != nil { return "Needs setup" }
        if task.blocked != nil { return "Waiting" }
        if task.pending != nil { return "Pending" }
        return task.nextLabel(at: now)
    }

    var body: some View {
        let warning = issue ?? task.blocked
        let timing = [task.timing + (task.trigger != nil || task.zone == TimeZone.current.identifier ? "" : ", " + task.zone),
                      task.wake ? "asks the Mac to wake" : nil,
                      context.projects.isEmpty ? nil : context.projectName(task.project)]
            .compactMap { $0 }.joined(separator: ", ")
        let failed = task.last?.status == "failed" && task.last?.revision == task.revision
        let status = [timing, next, warning, failed ? "Last run failed" : nil].compactMap { $0 }.joined(separator: ", ")
        let nextText = Text(next)
            .font(type.regular(12))
            .foregroundStyle(warning != nil ? Color.helixAmber : off ? .helixMuted : .helixOutput)
        HStack(spacing: 14) {
            Button(action: open) {
                HStack(spacing: 14) {
                    HelixGlyph(icon).foregroundStyle(Color.helixMuted)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(verbatim: task.title)
                            .font(type.medium(13))
                            .foregroundStyle(off ? Color.helixMuted : .helixConversation)
                            .lineLimit(2)
                        Text(verbatim: timing)
                            .font(type.regular(12))
                            .foregroundStyle(Color.helixMuted)
                            .lineLimit(2)
                        if narrow { nextText }
                        if failed {
                            Label("Last run failed", systemImage: "exclamationmark.circle")
                                .font(.callout).foregroundStyle(Color.helixAmber)
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    if !narrow { nextText }
                }
                .multilineTextAlignment(.leading)
                .padding(.vertical, 10)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityAddTraits(selected ? .isSelected : [])
            .help(warning ?? task.title)
            .focused(focused, equals: task.id)
            .accessibilityFocused(spoken, equals: task.id)
            .accessibilityIdentifier("helix.schedule.task." + task.id)
            .accessibilityLabel(Text(verbatim: task.title))
            .accessibilityValue(Text(verbatim: status))
            .accessibilityHint("Shows this task’s settings and run history.")
            Toggle(task.title, isOn: Binding(get: { task.status == "active" }, set: setActive))
                .toggleStyle(.switch)
                .controlSize(.small)
                .tint(Color.helixMint)
                .labelsHidden()
                // Pausing cancels a current run, so that stays in the details.
                .disabled(changing || !task.canEdit || task.activeRun != nil)
                .accessibilityLabel("Run " + task.title + " on schedule")
                .help(task.activeRun != nil ? "Open the task to change it while it runs"
                      : task.status == "paused" ? "Resume this schedule" : "Pause this schedule")
                .accessibilityIdentifier("helix.schedule.enabled." + task.id)
                .accessibilityHint(task.activeRun == nil ? "Pauses or resumes scheduled runs." : "Open the task to pause it while it runs.")
        }
        .padding(.horizontal, 12)
        .frame(minHeight: 56)
        .background(selected ? Color.helixSelection : hover ? Color.helixHover : .clear,
                    in: HelixShape(10, .continuous))
        .helixSelectionMark(selected)
        .onHover { hover = $0 }
        .padding(.vertical, 2)
        .overlay(alignment: .bottom) { Color.helixLine.frame(height: 0.5).accessibilityHidden(true) }
    }
}
