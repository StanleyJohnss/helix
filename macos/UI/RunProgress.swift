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

/// Only the glyphs shimmer. Keep disclosure targets, elapsed time, selection
/// and layout independent of the animation, even during a streaming update.
extension View {
    func helixShimmer(_ active: Bool = true) -> some View {
        modifier(HelixShimmer(active: active))
    }
}

private struct HelixShimmer: ViewModifier {
    let active: Bool
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.colorScheme) private var scheme
    @State private var sweep = false

    func body(content: Content) -> some View {
        content.overlay {
            if active && !reduceMotion && contrast == .standard {
                GeometryReader { geometry in
                    let width = min(150, max(54, geometry.size.width * 0.66))
                    let shine = scheme == .dark ? Color.white : Color.black.opacity(0.72)
                    LinearGradient(colors: [.clear, shine.opacity(0.28), shine, shine.opacity(0.28), .clear],
                                   startPoint: .bottomLeading, endPoint: .topTrailing)
                        .frame(width: width)
                        .offset(x: sweep ? geometry.size.width : -width)
                        .animation(.linear(duration: 1.85).repeatForever(autoreverses: false), value: sweep)
                        .onAppear { sweep = true }
                        .onDisappear {
                            var transaction = Transaction()
                            transaction.disablesAnimations = true
                            withTransaction(transaction) { sweep = false }
                        }
                }
                .clipped()
                .mask(content.foregroundStyle(.white))
                .accessibilityHidden(true)
                .allowsHitTesting(false)
            }
        }
    }
}

struct HelixLiveLabel: View {
    let progress: HelixRunProgress
    var active = true

    var body: some View {
        HStack(spacing: 6) {
            Text(verbatim: progress.label).lineLimit(1).layoutPriority(1)
            if !progress.detail.isEmpty {
                Text(verbatim: "· " + progress.detail).lineLimit(1).help(progress.detail)
            }
        }
        .helixShimmer(active)
        .foregroundStyle(Color.helixOutput)
    }
}

struct HelixElapsed: View {
    let started: Int64

    var body: some View {
        TimelineView(.periodic(from: .now, by: 1)) { context in
            let seconds = Int64(context.date.timeIntervalSince1970) - started
            Text(HelixFormat.elapsed(seconds)).monospacedDigit().fixedSize()
        }
    }
}

struct HelixRunClock: View {
    @Environment(\.helixType) private var type
    let run: HelixObject
    var progress: HelixRunProgress?

    var body: some View {
        content.font(type.regular(13))
    }

    @ViewBuilder private var content: some View {
        if let progress {
            HStack(spacing: 7) {
                HelixLiveLabel(progress: progress)
                Text("·").accessibilityHidden(true)
                HelixElapsed(started: run.number("started"))
            }
            .accessibilityElement(children: .combine)
        } else if run.isActive {
            // Persistent runs and waits have a single clock in the composer.
            Label("Activity", systemImage: "list.bullet")
        } else {
            let status = run.string("status")
            let label = status == "failed" ? "Failed after" : status == "cancelled" ? "Stopped after" : "Worked for"
            Text("\(label) \(HelixFormat.elapsed(run.number("ended") - run.number("started")))")
                .monospacedDigit()
        }
    }
}
