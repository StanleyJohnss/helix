import SwiftUI

/// Service stages decide whether work is in flight. A model-supplied title
/// can describe an action without displaying its command or output here.
struct HelixRunProgress {
    let label: String
    var detail = ""

    static func live(_ run: HelixObject, history: @autoclosure () -> [HelixObject], background: String = "") -> Self {
        let stage = run.string("stage")
        if ["command", "tool", "agent", "search"].contains(stage) {
            return Self(label: "Working", detail: action(run, history: history()))
        }
        if !background.isEmpty { return Self(label: "Working", detail: background) }
        if stage == "streaming" {
            let message = history().last {
                $0.string("run") == run.recordID && ["assistant", "commentary"].contains($0.string("kind"))
                    && $0.object("data").flag("streaming")
            }
            return Self(label: message?.string("kind") == "commentary" ? "Writing an update" : "Writing a reply")
        }
        // Includes queueing, request preparation and the first-token gap.
        return Self(label: "Thinking")
    }

    // Code Mode can call more tools. A nested receipt returns the display
    // to the enclosing action. Unrelated activity must not replace its title.
    private static func action(_ run: HelixObject, history: [HelixObject]) -> String {
        let stage = run.string("stage")
        var finished = Set<String>()
        var search: String?
        for event in history.reversed() where event.string("run") == run.recordID {
            let data = event.object("data")
            let operation = data.string("operation_id")
            switch event.string("kind") {
            case "result": finished.insert(operation)
            case "activity" where stage == "search" && data.string("tool") == "web_search":
                if search == nil && data.string("status") == "running" { search = data.string("activity") }
            case "tool" where data.string("status") == "running" && !finished.contains(operation):
                let tool = data.string("tool")
                if stage == "search" && tool != "research" { continue }
                let title = data.string("title").trimmingCharacters(in: .whitespacesAndNewlines)
                if !title.isEmpty { return title }
                switch tool {
                case "workspace":
                    switch data.string("activity") {
                    case "read": return "Reading a file"
                    case "search": return "Searching files"
                    default: return event.string("text", "Running a command")
                    }
                case "screen": return event.string("text") == "Mac app" ? "Using a Mac app" : "Using the browser"
                case "memory": return "Using saved context"
                case "gmail": return "Using Gmail"
                case "research": break
                default: return event.string("text", "Using a tool")
                }
            default: break
            }
        }
        switch stage {
        case "search":
            switch search {
            case "open_page": return "Opening a web page"
            case "find_in_page": return "Searching a web page"
            default: return "Searching the web"
            }
        case "agent": return "Starting an agent"
        case "command": return "Running a command"
        default: return "Using a tool"
        }
    }
}

struct HelixLiveLabel: View {
    let progress: HelixRunProgress

    var body: some View {
        HStack(spacing: 6) {
            // While work runs, the action itself is the news.
            let action = progress.label == "Working" && !progress.detail.isEmpty
            Text(verbatim: action ? progress.detail : progress.label).lineLimit(1).layoutPriority(1)
            if !action && !progress.detail.isEmpty {
                Text(verbatim: "· " + progress.detail).lineLimit(1).help(progress.detail)
            }
        }
        .foregroundStyle(Color.helixOutput)
    }
}

/// Schedule only boundaries that can change HelixFormat.elapsed. The
/// minute and hour boundaries are relative to the run, not the wall clock.
private struct ElapsedSchedule: TimelineSchedule {
    let started: Int64

    func entries(from startDate: Date, mode: Mode) -> some Sequence<Date> {
        sequence(first: startDate) { date in
            let seconds = Int64(date.timeIntervalSince1970) - started
            let interval: Int64 = seconds >= 86400 ? 3600 : seconds >= 3600 ? 60 : 1
            return Date(timeIntervalSince1970: Double(started + (seconds / interval + 1) * interval))
        }
    }
}

struct HelixElapsed: View {
    let started: Int64

    var body: some View {
        HelixVisibleMotion { visible in
            if visible {
                TimelineView(ElapsedSchedule(started: started)) { context in
                    label(at: context.date)
                }
            } else {
                label(at: .now)
            }
        }
    }

    private func label(at date: Date) -> some View {
        Text(HelixFormat.elapsed(Int64(date.timeIntervalSince1970) - started)).monospacedDigit().fixedSize()
    }
}

/// The one line that names a run in the conversation.
struct HelixRunHeader: View {
    @Environment(\.helixType) private var type
    let run: HelixObject
    let summary: String
    let status: HelixRunStatus
    var open: Bool?
    @State private var hover = false

    private var label: String {
        let elapsed = HelixFormat.elapsed(run.number("ended") - run.number("started"))
        switch run.string("status") {
        case "running": return "Working"
        case "waiting": return status.state == .ask ? "Needs your answer" : status.wait.timerOnly ? status.wait.title : "Waiting"
        case "paused": return "Paused"
        case "ready": return "Queued"
        case "failed": return "Failed after " + elapsed
        case "cancelled": return "Stopped after " + elapsed
        default: return "Worked for " + elapsed
        }
    }

    var body: some View {
        HStack(spacing: 9) {
            HelixStrand(state: run.isActive ? status.state : HelixState(run.string("status")))
            Text(label).font(type.medium(13)).foregroundStyle(Color.helixConversation).monospacedDigit().lineLimit(1)
            Group {
                if status.quiet { Text("no model requests") }
                else if run.isActive { HelixElapsed(started: run.number("started")) }
                if !summary.isEmpty { Text(summary).lineLimit(1) }
            }
            .font(type.regular(12))
            if let open {
                HelixGlyph(.chevr, size: 12)
                    .rotationEffect(.degrees(open ? 90 : 0))
                    .helixMotion(HelixMotion.quick, value: open)
            }
        }
        .foregroundStyle(Color.helixMuted)
        .frame(height: 30)
        .padding(.trailing, 10).padding(.leading, 6)
        .background(hover && open != nil ? Color.helixHover : .clear, in: HelixShape(9, .continuous))
        .padding(.leading, -6)
        .contentShape(Rectangle())
        .onHover { hover = $0 }
        .accessibilityElement(children: .combine)
    }
}
