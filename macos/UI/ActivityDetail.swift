import AppKit
import SwiftUI

/// One agent or command: what it is, what came back and what can end it.
@MainActor struct HelixActivityDetail: View {
    @ObservedObject var session: HelixSession
    @ObservedObject private var stream = HelixStream.shared
    let item: HelixActivityItem
    var compact = false
    @State private var hasMoreBelow = false
    @State private var jump = 0
    @State private var following: Bool

    init(session: HelixSession, item: HelixActivityItem, compact: Bool = false) {
        self.session = session
        self.item = item
        self.compact = compact
        _following = State(initialValue: item.active)
    }

    private var root: HelixObject? { session.latestRoot }

    /// The agent that started this work, or nil when Helix did.
    private var owner: HelixActivityItem? {
        let id = item.kind == .command ? item.run : item.record.string("parent")
        guard session.threadID == item.thread, id != item.id else { return nil }
        return HelixActivityItem.agent(id, in: session)
    }

    var body: some View {
        VStack(spacing: 0) {
            switch item.kind {
            case .subagent:
                HelixAgentTranscript(session: session, item: item,
                                     head: AnyView(agentHead), tail: AnyView(agentCommands),
                                     hasMoreBelow: $hasMoreBelow, jump: jump)
            case .command:
                command
            }
            Color.helixLine.frame(height: 1)
            footer
        }
    }

    private var what: String {
        switch item.status {
        case "completed":
            if item.kind == .subagent { return "Returned" }
            return item.exitCode.map { "Exit \($0)" } ?? "Done"
        case "failed": return item.exitCode.map { "Exit \($0)" } ?? "Failed"
        default: return item.state
        }
    }

    private var head: some View {
        VStack(alignment: .leading, spacing: 0) {
            if let identity = item.identity {
                HStack(spacing: 9) {
                    HelixAgentEmblem(agent: identity, size: 20, badge: true)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(verbatim: item.name).font(.system(size: 17, weight: .semibold))
                            .foregroundStyle(Color.helixConversation)
                        if item.title != item.name {
                            Text(verbatim: item.title).font(.system(size: 13))
                                .foregroundStyle(Color.helixOutput).lineLimit(3)
                        }
                    }
                }
                .padding(.bottom, 9)
                .help(item.label)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(item.label)
                .accessibilityAddTraits(.isHeader)
            } else {
                HelixStrand(state: item.glyph, hue: item.hue, large: true)
                Text(verbatim: item.title)
                    .font(.system(size: 15, weight: .semibold, design: .monospaced))
                    .foregroundStyle(Color.helixConversation)
                    .lineLimit(3).help(item.title)
                    .padding(.top, 12).padding(.bottom, 2)
                    .accessibilityAddTraits(.isHeader)
            }
            status
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var status: some View {
        HStack(spacing: 6) {
            if item.kind == .subagent { HelixStrand(state: item.glyph, hue: item.hue) }
            if let progress = item.progress {
                HelixLiveLabel(progress: progress)
            } else {
                Text(what).fontWeight(.medium).foregroundStyle(Color.helixOutput)
            }
            if item.active && item.record.number("started") > 0 {
                HelixElapsed(started: item.record.number("started"))
            } else if let duration = item.duration {
                Text(HelixFormat.elapsed(duration)).monospacedDigit()
            }
            Spacer(minLength: 0)
            if item.isAwaited(by: root) {
                Text("Helix waits for this").font(.system(size: 11)).foregroundStyle(Color.helixSidebarAccentText)
                    .lineLimit(1)
            }
        }
        .font(.system(size: 13))
        .foregroundStyle(Color.helixMuted)
    }

    private func section(_ title: String) -> some View {
        Text(title).font(.system(size: 12, weight: .semibold)).foregroundStyle(Color.helixConversation)
            .accessibilityAddTraits(.isHeader)
    }

    private var agentHead: some View {
        let task = item.event.string("text")
        let summary = item.record.string("summary")
        return VStack(alignment: .leading, spacing: 16) {
            head
            if !task.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    section(owner == nil ? "Task from Helix" : "Task")
                    Text(verbatim: task).font(.system(size: 13)).lineSpacing(3)
                        .foregroundStyle(Color.helixOutput).textSelection(.enabled)
                }
            }
            if item.status == "completed" && !summary.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    section(owner == nil ? "Returned to Helix" : "Result")
                    // The service sends the start of a long answer. The transcript has it all.
                    HelixMarkdown(text: summary.count < 1025 ? summary : summary.dropLast() + "…", citations: [],
                                  showsCopyButton: false, answeredAt: item.record.number("ended"))
                        .padding(.horizontal, 12).padding(.vertical, 10)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(item.hue.color.opacity(0.11), in: HelixShape(10, .continuous))
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.bottom, 4)
    }

    private var agentCommands: some View {
        let mine = HelixActivityItem.items(.command, in: session).filter { $0.run == item.run }
        return VStack(alignment: .leading, spacing: 1) {
            if !mine.isEmpty {
                section("Its commands").padding(.top, 8).padding(.bottom, 5)
                ForEach(mine) { command in
                    HelixActivityRow(session: session, item: command) {
                        HelixActivityList.open(command, in: session)
                    }
                    .padding(.horizontal, -10)
                }
            }
        }
    }

    /// Output follows the tail of a running command until the user scrolls up.
    private var command: some View {
        let data = item.event.object("data")
        return ScrollViewReader { proxy in
            HelixFadingScroll {
                VStack(alignment: .leading, spacing: 14) {
                    head
                    if let owner {
                        HStack(spacing: 6) {
                            if let identity = owner.identity { HelixAgentEmblem(agent: identity, size: 14) }
                            Text("From \(owner.label)").lineLimit(1)
                        }
                        .font(.system(size: 12)).foregroundStyle(Color.helixMuted)
                        .help(owner.label)
                    }
                    HelixStep(session: session, event: item.event, signals: ["KILL"], tail: item.active)
                    Color.clear.frame(height: 1).id("end")
                }
                .padding(.horizontal, 16).padding(.top, 8).padding(.bottom, 16)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(HelixScrollMonitor(bottomMargin: 8) { following = $0 })
            }
            .onChange(of: data.string("output")) {
                if following { proxy.scrollTo("end", anchor: .bottom) }
            }
        }
    }

    private var origin: String {
        if let owner { return "Started by " + owner.name }
        let type = item.event.object("data").string("type")
        if !type.isEmpty { return "Type: \(type)" }
        if item.kind == .subagent, let model = root?.string("model"), !model.isEmpty,
           session.run(id: item.run)?.string("model") == model {
            return "Same model as Helix"
        }
        return "Started by Helix"
    }

    private var footer: some View {
        HStack(spacing: 6) {
            HStack(spacing: 7) {
                if let identity = item.identity { HelixAgentEmblem(agent: identity, size: 14) }
                else { HelixGlyph(.term, size: 14) }
                Text(origin).lineLimit(1).help(origin)
            }
            .font(.system(size: 11.5))
            .foregroundStyle(Color.helixMuted)
            .frame(maxWidth: .infinity, alignment: .leading)
            // Keep the jump control off the result, even midway through a long report.
            if item.kind == .subagent, hasMoreBelow {
                HelixIconButton("arrow.down", "Jump to latest message", id: "activity.latest",
                                hint: "Scrolls to the newest message in this task.", size: 26) { jump += 1 }
            }
            if item.kind == .subagent, !compact,
               let child = session.run(id: item.run), !child.string("cwd").isEmpty {
                HelixIconButton("folder", "Show Working Folder", id: "activity.revealFolder",
                                hint: "Opens the task’s working folder in Finder.", size: 26) { reveal(child) }
                    .help(child.string("cwd"))
            }
            if HelixStopButton.available(item, in: session) { actions }
        }
        .padding(.leading, 16).padding(.trailing, 10)
        .frame(height: compact ? 34 : 48)
    }

    @ViewBuilder private var actions: some View {
        let busy = session.working.contains("control-" + item.id)
        if item.kind == .subagent {
            Button("Stop Agent") { session.stopAgent(item) }
                .buttonStyle(HelixSoftButtonStyle(ink: .helixBad))
                .fixedSize().disabled(busy)
                .help("Stop this agent. Its edits stay in the project.")
        } else {
            Button("Interrupt") { interrupt() }
                .buttonStyle(HelixSoftButtonStyle())
                .fixedSize().disabled(busy)
                .help("Asks it to finish (SIGINT)")
            Button("Terminate") { session.stopCommand(item) }
                .buttonStyle(HelixSoftButtonStyle(ink: .helixBad))
                .fixedSize().disabled(busy)
                .help("Ends it now (SIGTERM)")
        }
    }

    private func interrupt() {
        guard session.connected, let live = session.snapshot.rows("background_commands").first(where: {
            $0.recordID == item.id && $0.flag("controllable")
        }) else { return }
        session.request("job.control", ["run": live.string("run"), "job": live.recordID, "signal": "INT"],
                        key: "control-" + live.recordID)
    }

    private func reveal(_ child: HelixObject) {
        // A chat may have moved to another project since this run.
        guard let current = session.run(id: child.recordID),
              let folder = HelixLocalFolder.existing(current.string("cwd")) else {
            session.failure = "This working folder is unavailable."
            return
        }
        NSWorkspace.shared.activateFileViewerSelecting([folder])
    }
}
