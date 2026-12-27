import SwiftUI

/// Where the tokens of the last month went. The service adds this up from its
/// own records, so it is read once, when Usage Details opens.
@MainActor struct HelixUsageBreakdown: View {
    let transport: Transport
    let review: () -> Void
    @ObservedObject private var workflow = HelixWorkflowModel.shared
    @State private var report: HelixObject?
    @State private var failure: String?
    @State private var full = Set<String>()

    private static let short = 5

    var body: some View {
        let days = report?.number("days_covered") ?? 30
        Text("Last \(days) days").font(.headline)
        if let report {
            if report.rows("days").isEmpty {
                note("No token usage recorded.")
            } else {
                list("By day", report.rows("days"), id: "day") { day in
                    LabeledContent(Self.name(day: day.string("day"))) { tokens(day) }
                }
                list("By project and chat", report.rows("places"), id: "id", rest: report.number("more_places")) { place in
                    if place.flag("project") {
                        let id = place.recordID, open = full.contains(id)
                        Button { full.formSymmetricDifference([id]) } label: {
                            LabeledContent { tokens(place) } label: {
                                HStack(spacing: 6) {
                                    title(place)
                                    Image(systemName: "chevron.right").font(.caption2.weight(.semibold))
                                        .rotationEffect(.degrees(open ? 90 : 0))
                                }
                            }
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityValue(open ? "Expanded" : "Collapsed")
                        .accessibilityIdentifier("helix.usage.breakdown")
                        if open {
                            VStack(alignment: .leading, spacing: 12) {
                                ForEach(place.rows("chats"), id: \.recordID) { chat in
                                    LabeledContent { tokens(chat) } label: { title(chat) }
                                }
                                if place.number("more_chats") > 0 { note("\(place.number("more_chats")) more with lower usage") }
                            }
                            .padding(.leading, 16)
                        }
                    } else {
                        LabeledContent { tokens(place) } label: { title(place) }
                    }
                }
                note("Input and output, in all saved chats. Input includes cached tokens.")
            }
            if report.number("missing") > 0 {
                note("Some usage data is missing. Totals may be incomplete.")
            }
            if !report.rows("tools").isEmpty {
                list("Largest tool results", report.rows("tools"), id: "name") { tool in
                    let images = tool.number("images")
                    LabeledContent {
                        Text("≈ \(Self.short(tool.number("estimated_tokens")))")
                            .help("\(tool.number("calls").formatted()) results" + (images > 0 ? ", \(images.formatted()) images not counted" : ""))
                    } label: {
                        Text(verbatim: Self.name(tool: tool.string("name"))).lineLimit(1)
                    }
                }
                note("Tokens estimated from the length of the text. Each result counts once, though it can stay in the context for several requests. Images and sound are not counted.")
            }
            routine
        } else if let failure {
            note("Could not read the usage history. \(failure)")
        } else {
            ProgressView().helixStatus("usage.loading", "Loading usage details").controlSize(.small)
                .task { await load() }
        }
    }

    /// A review can be started at any time, whether or not the card is due.
    private var routine: some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            if let state = workflow.state {
                note(state.reviewing ? "A routine review is in progress." : "\(state.newChats) \(state.period)")
            }
            Spacer(minLength: 0)
            Button(workflow.state?.reviewing == true ? "Open Review" : "Review Routine…", action: review)
                .disabled(workflow.starting)
                .help("Start a chat that looks for repeated commands. It uses your ChatGPT plan.")
        }
        .task { await workflow.refresh(transport) }
    }

    private func load() async {
        do {
            guard let reply = try await transport.send("usage.breakdown") as? HelixObject,
                  reply["days"] is [HelixObject], reply["places"] is [HelixObject], reply["tools"] is [HelixObject]
            else { throw CocoaError(.coderReadCorrupt) }
            report = reply
        } catch {
            if !Task.isCancelled { failure = error.localizedDescription }
        }
    }

    @ViewBuilder private func list(_ heading: String, _ rows: [HelixObject], id: String, rest: Int64 = 0,
                                   @ViewBuilder row: @escaping (HelixObject) -> some View) -> some View {
        let open = full.contains(heading)
        Text(heading).fontWeight(.medium).padding(.top, 4)
        ForEach(open ? rows : Array(rows.prefix(Self.short)), id: \.[string: id]) { row($0) }
        if open && rest > 0 { note("\(rest) more with lower usage") }
        if rows.count > Self.short {
            Button(open ? "Show Less" : "Show All") { full.formSymmetricDifference([heading]) }
                .buttonStyle(.link).font(.callout)
                .accessibilityLabel("\(open ? "Show Less" : "Show All"), \(heading)")
        }
    }

    private func tokens(_ row: HelixObject) -> some View {
        Text("\(Self.short(row.number("input"))) in · \(Self.short(row.number("output"))) out")
            .help("\(row.number("input").formatted()) input, \(row.number("cached").formatted()) of it cached, \(row.number("output").formatted()) output")
    }

    private func title(_ row: HelixObject) -> some View {
        Text(verbatim: row.string("name")).lineLimit(1).truncationMode(.tail)
    }

    private func note(_ text: String) -> some View {
        Text(text).font(.callout).foregroundStyle(.secondary)
    }

    private static func short(_ count: Int64) -> String {
        count.formatted(.number.notation(.compactName))
    }

    private static func name(day: String) -> String {
        let parts = day.split(separator: "-").compactMap { Int($0) }
        guard parts.count == 3, let date = Calendar(identifier: .gregorian).date(
            from: DateComponents(year: parts[0], month: parts[1], day: parts[2], hour: 12)) else { return day }
        return date.formatted(.dateTime.weekday(.abbreviated).month(.abbreviated).day())
    }

    private static func name(tool: String) -> String {
        switch tool {
        case "workspace": "Commands and files"
        case "screen": "Browser and Mac control"
        case "agent": "Agents"
        case "ask": "Questions"
        case "jobs": "Background commands"
        default: tool.replacingOccurrences(of: "_", with: " ").capitalized
        }
    }
}

private extension Dictionary where Key == String, Value == Any {
    subscript(string key: String) -> String { self[key] as? String ?? "" }
}
