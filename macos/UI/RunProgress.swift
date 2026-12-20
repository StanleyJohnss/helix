import SwiftUI

/// A display label describes an observed service state. Tool input, raw event
/// text and model-internal events never become a live status.
struct HelixRunProgress {
    let label: String
    let icon: String

    init(_ label: String, _ icon: String) {
        self.label = label
        self.icon = icon
    }

    static func live(_ run: HelixObject, history: [HelixObject], question: HelixObject?) -> Self {
        let stage = run.string("stage")
        if run.string("status") == "paused" { return Self("Paused", "pause.circle") }
        if run.string("status") == "waiting" {
            switch stage {
            case "wait_answer": return Self("Waiting for your answer", "questionmark.bubble")
            case "wait_job": return Self("Waiting for a command", "terminal")
            case "wait_agent": return Self("Waiting for an agent", "person.2")
            case "wait_file": return Self("Waiting for a file", "doc")
            case "wait_interface": return Self("Waiting for the Helix window", "macwindow")
            case "wait_timer": return Self("Waiting for the timer", "timer")
            default:
                if question != nil {
                    return Self("Waiting for your answer", "questionmark.bubble")
                }
                return Self("Waiting for an event", "clock")
            }
        }
        if run.string("status") == "ready" || stage == "queued" { return Self("Queued", "clock") }
        if stage == "thinking" { return Self("Thinking", "sparkles") }
        let latest = history.last {
            $0.string("run") == run.recordID && ["assistant", "commentary", "tool", "activity"].contains($0.string("kind"))
        }
        let data = latest?.object("data") ?? [:]
        if stage == "streaming" || (data.flag("streaming") && ["model", "search", ""].contains(stage)) {
            return latest?.string("kind") == "commentary" ? Self("Writing an update", "text.bubble")
                                                         : Self("Writing a reply", "text.bubble")
        }
        if stage == "search" || data.string("tool") == "web_search" && data.string("status") == "running" {
            switch data.string("activity") {
            case "open_page": return Self("Opening a web page", "globe")
            case "find_in_page": return Self("Searching a web page", "magnifyingglass")
            default: return Self("Searching the web", "magnifyingglass")
            }
        }
        switch stage {
        case "model": return Self("Waiting for Astra", "ellipsis.bubble")
        case "preparing": return Self("Preparing the request", "doc.text")
        case "agent": return Self("Starting an agent", "person.2")
        default: break
        }
        if data.string("status") == "running" {
            switch data.string("tool") {
            case "workspace":
                switch data.string("activity") {
                case "read": return Self("Reading a file", "doc.text")
                case "edit": return Self("Editing a file", "pencil")
                case "image": return Self("Inspecting an image", "photo")
                case "search": return Self("Searching files", "magnifyingglass")
                case "wait": return Self("Waiting for a file", "clock")
                default: return Self("Running a command", "terminal")
                }
            case "gmail": return Self("Using Gmail", "envelope")
            case "screen": return Self("Using an app", "macwindow")
            case "memory": return Self("Using saved context", "doc.text")
            case "artifact": return Self("Creating an interactive view", "chart.xyaxis.line")
            case "extensions": return Self("Using an extension", "puzzlepiece.extension")
            case "jobs": return Self("Checking background work", "list.bullet")
            case "agent": return Self("Starting an agent", "person.2")
            case "schedule": return Self("Preparing a schedule", "calendar")
            case "help": return Self("Checking tool details", "doc.text")
            default: break
            }
        }
        if stage == "command" { return Self("Running a command", "terminal") }
        if stage == "tool" { return Self("Using a tool", "wrench") }
        return Self("Task in progress", "circle.dotted")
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
        if run.isActive {
            let phase = progress ?? HelixRunProgress.live(run, history: [], question: nil)
            if run.string("status") == "waiting" {
                let note = run.string("wait_note")
                HStack(alignment: .firstTextBaseline, spacing: 7) {
                    Image(systemName: note.isEmpty ? "list.bullet" : "clock")
                        .frame(width: 16).accessibilityHidden(true)
                    Text(note.isEmpty ? "Activity" : "Waiting")
                        .font(type.medium(13)).fixedSize()
                    if !note.isEmpty {
                        Text("·").accessibilityHidden(true)
                        Text(verbatim: note)
                            .multilineTextAlignment(.leading)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .foregroundStyle(Color.helixOutput)
                .accessibilityElement(children: .combine)
            } else {
                HStack(spacing: 7) {
                    if !["thinking", "model"].contains(run.string("stage")) {
                        Image(systemName: phase.icon).frame(width: 16).accessibilityHidden(true)
                    }
                    HelixLiveLabel(label: phase.label, active: run.string("status") == "running")
                    if run.string("mode") != "persistent" {
                        Text("·")
                        HelixElapsed(started: run.number("started"))
                    }
                }
                .accessibilityElement(children: .combine)
            }
        } else {
            let status = run.string("status")
            let label = status == "failed" ? "Failed after" : status == "cancelled" ? "Stopped after" : "Worked for"
            Text("\(label) \(HelixFormat.elapsed(run.number("ended") - run.number("started")))")
                .monospacedDigit()
        }
    }
}

/// Keep the animation in the label. In particular, elapsed time and streaming
/// updates shouldn't animate layout or the surrounding disclosure controls.
private struct HelixLiveLabel: View {
    let label: String
    let active: Bool
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.colorSchemeContrast) private var contrast
    @State private var sweep = false

    var body: some View {
        Text(label)
            .overlay {
                if active && !reduceMotion && contrast == .standard {
                    GeometryReader { size in
                        let width = min(size.size.width, 88)
                        LinearGradient(colors: [.clear, .helixConversation, .clear],
                                       startPoint: .leading, endPoint: .trailing)
                            .frame(width: width)
                            .offset(x: sweep ? size.size.width : -width)
                            .animation(.linear(duration: 2.25).repeatForever(autoreverses: false), value: sweep)
                            .onAppear { sweep = true }
                            .onDisappear { sweep = false }
                    }
                    .mask(Text(label))
                    .accessibilityHidden(true)
                    .allowsHitTesting(false)
                }
            }
    }
}
