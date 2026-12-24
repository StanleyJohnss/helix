import AppKit
import SwiftUI

/// What the owner wants and how to tell it is done. Kept in the draft until a
/// new chat is sent; an existing chat stores it in the service.
struct HelixGoalSpec: Codable, Equatable {
    struct Check: Codable, Equatable, Identifiable {
        var id = UUID()
        var kind = "criterion"
        var text = ""
    }
    var text = ""
    var checks: [Check] = []
    var attempts: Int?
    var minutes: Int?
    var tokens: Int?

    init() {}

    /// From a snapshot goal or a stored one. A goal without checks gets one
    /// criterion with its own text from the service, which the editor hides.
    init(_ goal: HelixObject) {
        text = goal.string("text")
        checks = goal.rows("checks").map { Check(kind: $0.string("kind"), text: $0.string("text")) }
        if checks.count == 1 && checks[0].kind == "criterion" && checks[0].text == text { checks = [] }
        let limits = goal.object("limits")
        attempts = (limits["attempts"] as? NSNumber)?.intValue
        minutes = (limits["minutes"] as? NSNumber)?.intValue
        tokens = (limits["tokens"] as? NSNumber)?.intValue
    }

    var args: HelixObject {
        var limits: HelixObject = [:]
        if let attempts { limits["attempts"] = attempts }
        if let minutes { limits["minutes"] = minutes }
        if let tokens { limits["tokens"] = tokens }
        return ["text": text, "checks": checks.map { ["kind": $0.kind, "text": $0.text] }, "limits": limits]
    }
}

extension HelixSession {
    /// The stored goal of the chat on screen.
    var goal: HelixObject? {
        current && !composingNewChat ? snapshot["goal"] as? HelixObject : nil
    }
}

/// How one check is shown. Only `passed` ever looks like success.
struct HelixCheckMark: View {
    let status: String

    static func label(_ status: String) -> String {
        switch status {
        case "passed": "Passed"
        case "failed": "Failed"
        case "running": "Running"
        case "unverified": "Unverified"
        default: "Not run"
        }
    }

    var body: some View {
        Group {
            switch status {
            case "passed": Image(systemName: "checkmark.circle.fill").foregroundStyle(Color.helixMint)
            case "failed": Image(systemName: "xmark.circle.fill").foregroundStyle(Color.helixBad)
            case "running": ProgressView().controlSize(.mini)
            case "unverified": Image(systemName: "questionmark.circle").foregroundStyle(Color.helixAmber)
            default: Image(systemName: "circle.dashed").foregroundStyle(Color.helixMuted)
            }
        }
        .frame(width: 14, height: 14)
        .help(Self.label(status))
        .accessibilityLabel(Self.label(status))
    }
}

/// One check with what the service recorded about it.
private struct HelixCheckDetail: View {
    @Environment(\.helixType) private var type
    let kind: String
    let text: String
    let result: HelixObject

    var body: some View {
        let status = result.string("status", "pending")
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .top, spacing: 7) {
                HelixCheckMark(status: status)
                VStack(alignment: .leading, spacing: 1) {
                    Text(verbatim: text)
                        .font(kind == "command" ? .callout.monospaced() : .callout)
                        .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                    let exit = (result["exit_code"] as? NSNumber).map { " · exit \($0.intValue)" } ?? ""
                    Text((kind == "command" ? "Command · " : "Criterion · ") + HelixCheckMark.label(status) + exit)
                        .font(type.regular(11)).foregroundStyle(Color.helixMuted)
                }
                Spacer(minLength: 0)
            }
            note("Output", result.string("output"), mono: kind == "command")
            note("Evidence", result.string("evidence"), mono: true)
        }
    }

    @ViewBuilder private func note(_ title: String, _ body: String, mono: Bool) -> some View {
        if !body.isEmpty {
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(type.regular(11)).foregroundStyle(Color.helixMuted)
                Text(verbatim: body.count > 1500 ? "…" + body.suffix(1500) : body)
                    .font(mono ? .system(size: 11, design: .monospaced) : .callout)
                    .foregroundStyle(Color.helixOutput).textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(6)
                    .background(Color.helixTint, in: HelixShape(7, .continuous))
            }
            .padding(.leading, 21)
        }
    }
}

/// The result of one verification in the transcript.
struct HelixGoalCard: View {
    @Environment(\.helixType) private var type
    let event: HelixObject
    @State private var open = false

    var body: some View {
        let data = event.object("data")
        let checks = data.rows("checks")
        let passed = checks.filter { $0.string("status") == "passed" }.count
        let reason = data.string("reason")
        VStack(alignment: .leading, spacing: 8) {
            Button { open.toggle() } label: {
                HStack(spacing: 8) {
                    HelixCheckMark(status: data.string("state") == "passed" ? "passed"
                                   : data.string("state") == "active" ? "failed" : "unverified")
                    Text(verbatim: event.string("text", "Goal check")).font(type.medium(13))
                    Text(verbatim: "Attempt \(data.number("attempt")) · \(passed) of \(checks.count) passed")
                        .font(type.regular(12)).foregroundStyle(Color.helixMuted)
                    Spacer(minLength: 4)
                    HelixGlyph(open ? .chevd : .chevr, size: 12).foregroundStyle(Color.helixMuted)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityHint(open ? "Hide checks" : "Show checks")
            if !reason.isEmpty {
                Text(verbatim: reason).font(.callout).foregroundStyle(Color.helixOutput)
            }
            if open {
                ForEach(checks, id: \.recordID) { check in
                    HelixCheckDetail(kind: check.string("kind"), text: check.string("check"), result: check)
                }
            } else {
                ForEach(checks, id: \.recordID) { check in
                    HStack(spacing: 7) {
                        HelixCheckMark(status: check.string("status", "pending"))
                        Text(verbatim: check.string("check")).font(.callout).lineLimit(1).truncationMode(.tail)
                    }
                }
            }
        }
        .foregroundStyle(Color.helixConversation)
        .padding(.horizontal, 12).padding(.vertical, 9)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.helixSurface, in: HelixShape(12, .continuous))
        .overlay(HelixShape(12, .continuous).strokeBorder(Color.helixLine))
    }
}

/// The goal's live state above the composer.
struct HelixGoalStrip: View {
    @Environment(\.helixType) private var type
    @ObservedObject var session: HelixSession
    @ObservedObject var draft: HelixDraft
    let availableHeight: CGFloat
    @State private var open = false
    @State private var editing = false

    var body: some View {
        if session.composingNewChat, let spec = draft.goal {
            frame {
                HStack(spacing: 8) {
                    HelixGlyph(.goal).foregroundStyle(Color.helixMuted)
                    Text(verbatim: spec.text).lineLimit(1)
                    Text("Starts with your first message").foregroundStyle(Color.helixMuted).fixedSize()
                    Spacer(minLength: 4)
                    editButton
                }
            }
        } else if let goal = session.goal {
            live(goal)
        }
    }

    private var editButton: some View {
        Button("Edit") { editing = true }
            .buttonStyle(.helixSoft)
            .popover(isPresented: $editing, arrowEdge: .top) {
                HelixGoalEditor(session: session, draft: draft, presented: $editing)
            }
    }

    private func frame<Content: View>(@ViewBuilder _ content: () -> Content) -> some View {
        content()
            .font(type.regular(12.5))
            .foregroundStyle(Color.helixConversation)
            .padding(.horizontal, 11).padding(.vertical, 5)
            .background(Color.helixSurface, in: HelixShape(12, .continuous))
            .overlay(HelixShape(12, .continuous).strokeBorder(Color.helixLine))
    }

    private func title(_ goal: HelixObject) -> String {
        let reason = goal.string("reason")
        switch goal.string("state") {
        case "verifying": return "Running checks"
        case "passed": return "Goal met"
        case "unmet": return reason.isEmpty ? "Goal not met" : "Goal not met: " + reason
        case "stalled": return reason.isEmpty ? "Goal paused" : "Goal paused: " + reason
        case "stopped": return "Not verified, the task stopped"
        default:
            guard let run = goal["run"] as? String else {
                return session.active == nil ? "Starts with your next message" : "Applies at the next step"
            }
            switch session.run(id: run)?.string("status") {
            case "paused": return "Paused, not verified yet"
            case "waiting": return "Waiting, not verified yet"
            default: return "Working, not verified yet"
            }
        }
    }

    private func attempt(_ goal: HelixObject) -> String {
        let number = goal.number("attempt") + (goal.string("state") == "verifying" ? 1 : 0)
        guard number > 0 else { return "" }
        let limit = goal.object("limits").number("attempts")
        return limit > 0 ? "Attempt \(number) of \(limit)" : "Attempt \(number)"
    }

    private func live(_ goal: HelixObject) -> some View {
        let checks = goal.rows("checks")
        let results = Dictionary(goal.rows("results").map { ($0.recordID, $0) }, uniquingKeysWith: { _, new in new })
        return frame {
            VStack(alignment: .leading, spacing: 7) {
                HStack(spacing: 8) {
                    Button { open.toggle() } label: {
                        HStack(spacing: 8) {
                            HelixGlyph(.goal).foregroundStyle(Color.helixMuted)
                            Text(verbatim: title(goal)).lineLimit(1).help(title(goal))
                            Text(verbatim: attempt(goal)).foregroundStyle(Color.helixMuted).fixedSize()
                            Spacer(minLength: 4)
                            HStack(spacing: 3) {
                                ForEach(checks, id: \.recordID) { check in
                                    HelixCheckMark(status: results[check.recordID]?.string("status") ?? "pending")
                                }
                            }
                            HelixGlyph(open ? .chevd : .chevu, size: 12).foregroundStyle(Color.helixMuted)
                        }
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityHint(open ? "Hide goal details" : "Show goal details")
                    editButton
                }
                if open {
                    ScrollView {
                        VStack(alignment: .leading, spacing: 9) {
                            Text(verbatim: goal.string("text")).font(.callout)
                                .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                            ForEach(checks, id: \.recordID) { check in
                                HelixCheckDetail(kind: check.string("kind"), text: check.string("text"),
                                                 result: results[check.recordID] ?? [:])
                            }
                            if goal.string("state") == "passed" {
                                Text("A met goal is not checked again. Save it again to check new work.")
                                    .font(type.regular(11)).foregroundStyle(Color.helixMuted)
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .scrollBounceBehavior(.basedOnSize)
                    .frame(height: max(80, min(220, availableHeight * 0.3)))
                }
            }
        }
    }
}

/// The composer's way into the goal editor.
struct HelixGoalButton: View {
    @Environment(\.helixType) private var type
    @ObservedObject var session: HelixSession
    @ObservedObject var draft: HelixDraft
    @State private var editing = false

    var body: some View {
        let set = session.composingNewChat ? draft.goal != nil : session.goal != nil
        // Scheduled tasks are not verified.
        if !session.runs.contains(where: { $0.flag("scheduled") }) {
            Button { editing = true } label: {
                HStack(spacing: 4) {
                    HelixGlyph(.goal)
                    Text("Goal")
                }
                .foregroundStyle(set ? Color.helixConversation : .helixMuted)
                .padding(.horizontal, 7).frame(height: 28)
                .contentShape(Rectangle())
            }
            .buttonStyle(HelixPressStyle())
            .disabled(!session.current || !session.connected)
            .help(set ? "Edit this chat’s goal" : "Set a goal with checks")
            .popover(isPresented: $editing, arrowEdge: .top) {
                HelixGoalEditor(session: session, draft: draft, presented: $editing)
            }
        }
    }
}

private struct HelixGoalEditor: View {
    @Environment(\.helixType) private var type
    @ObservedObject var session: HelixSession
    @ObservedObject var draft: HelixDraft
    @Binding var presented: Bool
    @State private var spec = HelixGoalSpec()
    @State private var attempts = ""
    @State private var minutes = ""
    @State private var tokens = ""
    @State private var exists = false
    @State private var working = false
    @State private var error: String?
    /// The chat this editor was opened in.
    @State private var thread: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Goal").font(type.medium(13))
            TextField("What should be true when this is done?", text: $spec.text, axis: .vertical)
                .lineLimit(2...6).textFieldStyle(.roundedBorder)
            Text("Checks").font(type.medium(12))
            if spec.checks.isEmpty {
                Text("Without checks, the goal itself is judged as a criterion.")
                    .font(.caption).foregroundStyle(.secondary)
            }
            ScrollView {
                VStack(spacing: 6) {
                    ForEach($spec.checks) { $check in
                        HStack(alignment: .top, spacing: 6) {
                            Picker("Check type", selection: $check.kind) {
                                Text("Command").tag("command")
                                Text("Criterion").tag("criterion")
                            }
                            .labelsHidden().frame(width: 105)
                            TextField(check.kind == "command" ? "cargo test" : "What must be true", text: $check.text, axis: .vertical)
                                .lineLimit(1...4).textFieldStyle(.roundedBorder)
                                .font(check.kind == "command" ? .callout.monospaced() : .callout)
                            HelixIconButton("minus.circle", "Remove check", size: 22) {
                                spec.checks.removeAll { $0.id == check.id }
                            }
                        }
                    }
                }
                // Keeps the first field's border inside the clip.
                .padding(.vertical, 2)
            }
            .scrollBounceBehavior(.basedOnSize)
            .frame(height: spec.checks.isEmpty ? 0 : min(180, CGFloat(spec.checks.count) * 30))
            Button("Add Check") { spec.checks.append(.init(kind: "command")) }
                .buttonStyle(.helixSoft)
                .disabled(spec.checks.count >= 12)
            Text("Commands run in the project folder on this Mac.")
                .font(.caption).foregroundStyle(.secondary)
            HStack(spacing: 8) {
                limit("Attempts", $attempts, prompt: "5")
                limit("Minutes", $minutes, prompt: "No limit")
                limit("Tokens", $tokens, prompt: "No limit")
            }
            if exists && !session.composingNewChat {
                Text("Saving restarts the checks and the attempt count.").font(.caption).foregroundStyle(.secondary)
            }
            if let error {
                Text(verbatim: error).font(.caption).foregroundStyle(Color.helixBad)
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack {
                if exists {
                    Button("Remove", role: .destructive) { remove() }.buttonStyle(.helixSoft)
                }
                Spacer()
                Button("Save") { save() }
                    .buttonStyle(.helixPrimary)
                    .disabled(spec.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
            .disabled(working || !session.connected)
        }
        .font(type.regular(13))
        .padding(14)
        .frame(width: 400)
        .onAppear(perform: load)
    }

    private func limit(_ title: String, _ value: Binding<String>, prompt: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title).font(.caption).foregroundStyle(.secondary)
            TextField(title, text: value, prompt: Text(prompt)).labelsHidden().textFieldStyle(.roundedBorder)
        }
    }

    private func load() {
        thread = session.threadID
        let stored = session.composingNewChat ? draft.goal : session.goal.map(HelixGoalSpec.init)
        exists = stored != nil
        spec = stored ?? HelixGoalSpec()
        attempts = spec.attempts.map(String.init) ?? ""
        minutes = spec.minutes.map(String.init) ?? ""
        tokens = spec.tokens.map(String.init) ?? ""
    }

    /// The trimmed goal, or nil after saying what is wrong.
    private func checked() -> HelixGoalSpec? {
        var result = spec
        result.text = spec.text.trimmingCharacters(in: .whitespacesAndNewlines)
        for index in result.checks.indices {
            result.checks[index].text = result.checks[index].text.trimmingCharacters(in: .whitespacesAndNewlines)
        }
        result.checks.removeAll { $0.text.isEmpty }
        func number(_ text: String, _ name: String, _ max: Int) -> Int?? {
            let text = text.trimmingCharacters(in: .whitespaces)
            if text.isEmpty { return .some(nil) }
            if let value = Int(text), (1...max).contains(value) { return value }
            error = "\(name) must be a number from 1 to \(max)."
            return nil
        }
        guard let a = number(attempts, "Attempts", 100), let m = number(minutes, "Minutes", 10_080),
              let t = number(tokens, "Tokens", 1_000_000_000) else { return nil }
        result.attempts = a
        result.minutes = m
        result.tokens = t
        // The service limits, checked here so a new chat cannot fail on send.
        if result.text.utf8.count > 8192 { error = "Describe the goal in up to 8 KiB."; return nil }
        if result.checks.contains(where: { $0.text.utf8.count > 4096 }) { error = "Each check needs up to 4 KiB of text."; return nil }
        return result
    }

    private func save() {
        guard let value = checked(), let thread, thread == session.threadID else { return }
        if session.composingNewChat {
            draft.goal = value
            presented = false
        } else {
            send("goal.set", value.args.merging(["thread": thread]) { old, _ in old })
        }
    }

    private func remove() {
        guard let thread, thread == session.threadID else { return }
        if session.composingNewChat {
            draft.goal = nil
            presented = false
        } else {
            send("goal.clear", ["thread": thread])
        }
    }

    private func send(_ command: String, _ args: HelixObject) {
        working = true
        error = nil
        Task {
            do {
                _ = try await session.transport.send(command, args)
                session.reload()
                presented = false
            } catch {
                self.error = error.localizedDescription
            }
            working = false
        }
    }
}
