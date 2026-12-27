import AppKit
import SwiftUI

/// One row of the chat.
@MainActor struct HelixRowView: View {
    @Environment(\.helixType) private var type
    let session: HelixSession
    let draft: HelixDraft
    let row: HelixRow
    let open: Bool
    let toggle: () -> Void

    private func prefix(_ child: Bool, _ item: HelixObject) -> String {
        guard child, let agent = HelixActivityItem.agent(item.string("run"), in: session) else { return "" }
        return agent.name + " · "
    }

    private func stepTitle(_ item: HelixObject) -> String {
        let data = item.object("data")
        if item.string("kind") == "tool", data.string("status") == "success" {
            switch data.string("tool") {
            case "memory": return "Saved context"
            case "jobs": return "Background work"
            case "extensions": return "Extension"
            case "schedule": return "Schedule"
            default: break
            }
        }
        return item.string("text", item.string("kind").capitalized)
    }

    var body: some View {
        let item = row.record
        let child = item.string("run") != row.owner
        switch row.kind {
        case .user:
            HelixUserMessage(item: item, transport: session.transport, at: HelixChat.sentAt(item),
                             rewind: HelixRewindAction.handler(session: session, row: row))
        case .edits(let turn):
            HelixEditCard(session: session, turn: turn)
        case .header(let disclosure):
            if disclosure {
                Button {
                    toggle()
                } label: {
                    HelixRunHeader(run: item, open: open)
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("helix.run.disclosure." + row.id)
                .accessibilityValue(open ? "Expanded" : "Collapsed")
                .accessibilityHint(open ? "Hide activity" : "Show activity")
            } else {
                HelixRunHeader(run: item)
            }
        case .tail(let disclosure):
            HelixWorkingStatus(session: session, run: item,
                               open: disclosure ? open : nil) { toggle() }
        case .halt:
            let cut = session.runs.lazy.filter { $0.string("parent") == item.recordID && $0.string("status") == "cancelled" }.count
            HelixStepLine(icon: .stop, title: "Run stopped",
                          detail: cut == 0 ? "" : cut == 1 ? "1 agent stopped with it" : "\(cut) agents stopped with it")
        case .said:
            HelixUserMessage(item: item, transport: session.transport, at: HelixChat.sentAt(item), joined: true)
        case .continued(let agent):
            Button {
                session.showActivity(agent)
            } label: {
                HStack(spacing: 9) {
                    if let identity = agent.identity { HelixAgentEmblem(agent: identity) }
                    Text(verbatim: agent.name + " continued").fontWeight(.medium)
                    Text(verbatim: item.string("text")).foregroundStyle(Color.helixMuted)
                    Spacer(minLength: 0)
                    HelixGlyph(.chevr, size: 12)
                }
                .lineLimit(1).font(type.regular(13)).foregroundStyle(Color.helixOutput)
                .frame(minHeight: 22).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityHint("Read this agent’s conversation")
        case .returned(let agent):
            HelixReturnRow(agent: agent, result: item.object("data")) {
                draft.expanded[row.turnKey] = true
                session.showActivity(agent)
            }
        case .wake:
            HelixWakeEvent(event: item)
        case .agent(let agent):
            HelixAgentRow(session: session, agent: agent) {
                draft.expanded[row.turnKey] = true
                session.showActivity(agent)
            }
        case .group(let group):
            group.button(prefix: prefix(child, item)) { toggle() }
        case .command(let operation):
            HelixCommandRow(session: session, operation: operation, open: open) {
                toggle()
            }
        case .step:
            HelixToolRow(session: session, event: item, title: prefix(child, item) + stepTitle(item),
                         expanded: open) {
                toggle()
            }
        case .summary:
            HelixReasoningSummary(event: item, expanded: open, toggle: toggle)
        case .note, .answer:
            let data = item.object("data")
            HelixMarkdown(text: item.string("text"), citations: data.rows("citations"),
                          commentary: item.string("kind") == "commentary", streaming: data.flag("streaming"),
                          answeredAt: item.answeredAt)
                .padding(.top, item.string("kind") == "commentary" ? 0 : 4)
        case .research:
            let links = item.object("data").rows("citations")
            DisclosureGroup {
                HelixMarkdown(text: item.string("text"), citations: links).padding(.top, 8)
            } label: {
                Label("Web research", systemImage: "globe")
                    .foregroundStyle(.secondary)
            }
        case .question:
            HelixQuestionReceipt(session: session, question: item, child: child)
        case .artifact:
            let follow: (String) -> Void = { [draft] text in
                draft.text += draft.text.isEmpty ? text : "\n" + text
                draft.focus += 1
            }
            ArtifactView(artifact: item, onState: { session.saveArtifact(item, state: $0) }, onFollowUp: follow,
                         onDock: { [session] current in
                HelixBrowserBroker.shared.openArtifact(
                    key: "\(item.string("artifact_id"))-\(item.number("revision"))",
                    title: (current["manifest"] as? HelixObject)?.string("title") ?? "Artifact") {
                        ArtifactView.panel(artifact: current, onState: { session.saveArtifact(item, state: $0) },
                                           onFollowUp: follow)
                    }
            })
            .id(item.string("artifact_id") + "-\(item.number("revision"))")
        case .error:
            let data = item.object("data")
            VStack(alignment: .leading, spacing: 8) {
                Label {
                    Text(verbatim: prefix(child && !item.string("run").isEmpty, item) + item.string("text")).textSelection(.enabled)
                } icon: {
                    Image(systemName: "exclamationmark.triangle").accessibilityHidden(true)
                }
                .foregroundStyle(Color.helixBad)
                .accessibilityIdentifier("helix.chat.error." + row.id)
                if !data.string("followup_id").isEmpty, ["undelivered", "superseded"].contains(data.string("status")) {
                    Button("Add to Draft") { session.recoverFollowup(data, to: draft) }
                        .buttonStyle(.helixSoft)
                        .accessibilityIdentifier("helix.chat.redraft." + row.id)
                        .accessibilityHint("Appends this message without sending it.")
                    if !data.strings("files").isEmpty {
                        Text("Attachments use the current files on your Mac. Check them before sending.")
                            .font(type.regular(12)).foregroundStyle(Color.helixMuted)
                    }
                }
            }
        }
    }
}

/// One plain step: what happened, a quieter detail and its time.
struct HelixStepLine: View {
    @Environment(\.helixType) private var type
    let icon: HelixIcon
    let title: String
    var detail = ""
    var ink = Color.helixOutput
    var at: Int64 = 0

    var body: some View {
        HStack(spacing: 9) {
            HelixGlyph(icon).foregroundStyle(Color.helixMuted)
            Text(verbatim: title).foregroundStyle(ink).lineLimit(1)
            if !detail.isEmpty { Text(verbatim: detail).foregroundStyle(Color.helixMuted).lineLimit(1) }
            Spacer(minLength: 8)
            if at > 0 {
                Text(Date(timeIntervalSince1970: Double(at)), style: .time)
                    .font(type.regular(12)).monospacedDigit().foregroundStyle(Color.helixMuted).fixedSize()
            }
        }
        .font(type.regular(13))
        .frame(minHeight: 22)
        .accessibilityElement(children: .combine)
    }
}

/// The assignment opens the transcript. Stop is a separate target over the second line.
private struct HelixAgentRow: View {
    @Environment(\.helixType) private var type
    let session: HelixSession
    let agent: HelixActivityItem
    let action: () -> Void
    @State private var hover = false
    @FocusState private var stopFocused: Bool
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver

    private var detail: String {
        switch agent.status {
        case "cancelled": return "Stopped · edits stay in project"
        case "failed", "interrupted":
            let error = agent.record.string("error")
            return error.isEmpty ? agent.state : agent.state + " · " + error
        default: return agent.active ? agent.state : agent.outcome
        }
    }

    var body: some View {
        let role = agent.event.object("data").string("type").trimmingCharacters(in: .whitespacesAndNewlines)
        let stoppable = HelixStopButton.available(agent, in: session)
        let shape = HelixShape(11, .continuous)
        let detail = self.detail
        Button(action: action) {
            HStack(spacing: 10) {
                if let identity = agent.identity { HelixAgentEmblem(agent: identity, badge: true) }
                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 7) {
                        agent.heading.font(type.regular(13)).foregroundStyle(Color.helixOutput)
                        if !role.isEmpty {
                            Text(verbatim: role).font(type.regular(11))
                                .padding(.horizontal, 6).padding(.vertical, 2)
                                .background(Color.helixLine, in: HelixShape(5))
                        }
                        Spacer(minLength: 0)
                        HelixStrand(state: agent.glyph)
                        if agent.active && agent.record.number("started") > 0 {
                            HelixElapsed(started: agent.record.number("started"))
                        } else if let duration = agent.duration {
                            Text(HelixFormat.elapsed(duration)).monospacedDigit().fixedSize()
                        }
                        HelixGlyph(.chevr, size: 12)
                    }
                    .frame(minHeight: 18)
                    Group {
                        if let progress = agent.progress { HelixLiveLabel(progress: progress) }
                        else { Text(verbatim: detail) }
                    }
                    .padding(.trailing, stoppable ? 26 : 0)
                    .frame(maxWidth: .infinity, minHeight: 16, alignment: .leading)
                }
            }
            .lineLimit(1).font(type.regular(12)).foregroundStyle(Color.helixMuted)
            .padding(.horizontal, 12).padding(.vertical, 9)
            .background(Color.helixSurface, in: shape)
            .overlay(shape.strokeBorder(hover ? Color.helixComposerLine : .helixLine))
            .contentShape(shape)
        }
        .buttonStyle(.plain)
        .help(agent.label)
        .contextMenu {
            if stoppable { Button("Stop Agent") { session.stopAgent(agent) } }
        }
        .accessibilityIdentifier("helix.chat.agent." + agent.id)
        .accessibilityLabel("Agent " + agent.label + (role.isEmpty ? "" : ", " + role))
        .accessibilityValue(agent.accessibilityValue(detail: detail))
        .accessibilityHint("Read this agent’s conversation")
        .accessibilityActions {
            if stoppable { Button("Stop agent") { session.stopAgent(agent) } }
        }
        .overlay(alignment: .bottomTrailing) {
            if stoppable {
                HelixStopButton(session: session, item: agent)
                    .focused($stopFocused)
                    .opacity(hover || stopFocused || voiceOver ? 1 : 0)
                    .allowsHitTesting(hover || stopFocused || voiceOver)
                    .padding(.trailing, 5).padding(.bottom, 4)
            }
        }
        .onHover { hover = $0 }
        .onDisappear { hover = false }
        .helixMotion(HelixMotion.quick, value: hover)
    }
}

/// The result returned by an agent, linked to its transcript.
private struct HelixReturnRow: View {
    @Environment(\.helixType) private var type
    let agent: HelixActivityItem
    let result: HelixObject
    let action: () -> Void
    @State private var hover = false

    private var preview: String {
        switch result.string("status") {
        case "cancelled": return "Stopped. Edits stay in the project."
        case "failed", "interrupted":
            let state = HelixState(result.string("status")).label
            let reason = result.string("error")
            return reason.isEmpty ? state : state + " · " + reason
        default:
            let summary = result.string("summary").trimmingCharacters(in: .whitespacesAndNewlines)
            guard !summary.isEmpty else { return "Returned without a summary" }
            let lead = String(summary.prefix(600)).components(separatedBy: "\n\n")
                .first { !$0.hasPrefix("#") } ?? String(summary.prefix(600))
            let text = try? AttributedString(markdown: lead, options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace))
            // Keep links and full commit IDs in the report the row opens.
            let plain = text.map { String($0.characters) } ?? lead
            return plain.split(whereSeparator: \.isWhitespace).joined(separator: " ")
                .replacingOccurrences(of: #"\b([a-fA-F0-9]{8})[a-fA-F0-9]{32}\b"#, with: "$1", options: .regularExpression)
        }
    }

    var body: some View {
        let status = result.string("status")
        let preview = self.preview
        Button(action: action) {
            HStack(spacing: 9) {
                if let identity = agent.identity { HelixAgentEmblem(agent: identity) }
                ViewThatFits(in: .horizontal) {
                    agent.heading.fixedSize()
                    Text(verbatim: agent.name).fontWeight(.semibold)
                }
                .foregroundStyle(Color.helixOutput)
                HelixStrand(state: HelixState(status))
                Text(verbatim: preview).foregroundStyle(Color.helixMuted)
                    .frame(maxWidth: .infinity, alignment: .leading)
                HelixGlyph(.chevr, size: 12).foregroundStyle(Color.helixMuted)
            }
            .lineLimit(1)
            .font(type.regular(13))
            .frame(minHeight: 22)
            .helixRowHover(hover)
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .helixMotion(HelixMotion.quick, value: hover)
        .help(agent.label)
        .accessibilityIdentifier("helix.chat.agentResult." + agent.id)
        .accessibilityLabel("Result from " + agent.label)
        .accessibilityValue(Text(verbatim: preview))
        .accessibilityHint("Read this agent’s conversation")
    }
}

extension View {
    /// Step rows light up a little wider than their text.
    func helixRowHover(_ hover: Bool) -> some View {
        contentShape(Rectangle())
            .background {
                HelixShape(8, .continuous).fill(hover ? Color.helixHover : .clear)
                    .padding(.horizontal, -8).padding(.vertical, -4)
            }
    }
}

private struct HelixUserMessage: View {
    let item: HelixObject
    let transport: Transport
    private var text: String { item.string("text") }
    let at: Int64
    var joined = false
    var rewind: (() -> Void)?
    @State private var hover = false
    @FocusState private var menuFocused: Bool
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver

    var body: some View {
        VStack(alignment: .trailing, spacing: 3) {
            HelixSentContent(item: item, transport: transport, joined: joined)
                .contextMenu { actions }
            meta
        }
        .foregroundStyle(Color.helixConversation)
        .contentShape(Rectangle())
        .onHover { hover = $0 }
        .accessibilityActions { if let rewind { Button("Rewind…", action: rewind) } }
        .frame(maxWidth: 548, alignment: .trailing)
        .padding(.leading, 10)
        .frame(maxWidth: .infinity, alignment: .trailing)
        .padding(.top, joined ? 2 : 12).padding(.bottom, joined ? 0 : 4)
    }

    @ViewBuilder private var actions: some View {
        if !text.isEmpty { Button("Copy Message") { HelixFormat.copy(text) } }
        if let rewind {
            Button("Rewind…", action: rewind)
                .accessibilityIdentifier("helix.chat.rewind")
                .accessibilityHint("Opens a preview before you rewind.")
        }
    }

    /// The actions keep their places while hidden, so nothing moves on hover.
    /// The time stays flush with the bubble's edge.
    private var meta: some View {
        HStack(spacing: 8) {
            if rewind != nil {
                Menu { actions } label: {
                    HelixGlyph("ellipsis", size: 14).frame(width: 20, height: 20).contentShape(Rectangle())
                }
                .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
                .focused($menuFocused)
                .opacity(hover || menuFocused || voiceOver ? 1 : 0)
                .help("Message actions")
                .accessibilityLabel("Message actions")
                .accessibilityIdentifier("helix.chat.messageActions")
            }
            if !text.isEmpty {
                HelixCopyButton(text: text, label: "Copy message", visible: hover, size: 20)
            }
            if at > 0 {
                Text(Date(timeIntervalSince1970: Double(at)), style: .time)
                    .font(.system(size: 11.5)).monospacedDigit()
                    .foregroundStyle(Color.helixMuted)
                    .help(HelixFormat.date(at))
            }
        }
        .frame(minHeight: 20)
        .padding(.trailing, 4)
    }
}

/// A provider's public summary may open with a bold heading or just prose.
/// The disclosure follows the original event as its streaming text grows.
struct HelixReasoningSummary: View {
    let event: HelixObject
    let expanded: Bool
    let toggle: () -> Void

    static func heading(_ event: HelixObject) -> String {
        let line = event.string("text").split(maxSplits: 1, whereSeparator: \.isNewline).first?
            .trimmingCharacters(in: .whitespaces) ?? ""
        let blocks = event.object("data").flag("streaming")
            ? HelixMarkdown.parse(line, streaming: true) : MarkdownParsed.of(line, sources: []).blocks
        let heading = blocks.first?.text ?? line
        return heading.isEmpty ? "Reasoning summary" : heading
    }

    var body: some View {
        let text = event.string("text")
        let data = event.object("data")
        let streaming = data.flag("streaming")
        VStack(alignment: .leading, spacing: 7) {
            HelixLogButton(id: "summary.\(event.number("id"))", kind: .reasoning, title: expanded ? "Reasoning summary" : Self.heading(event),
                           open: expanded, failed: data.flag("interrupted"), active: streaming, toggle: toggle)
            if expanded {
                HelixMarkdown(text: text, citations: [], streaming: streaming, showsCopyButton: false)
                    .padding(.leading, 24)
            }
        }
    }
}

struct HelixWakeEvent: View {
    @Environment(\.helixType) private var type
    let event: HelixObject

    var body: some View {
        let data = event.object("data")
        let waiting = data.string("phase") == "waiting"
        let note = data.string("wait_note")
        let late = data.number("late_by")
        let offline = data.string("phase") == "offline"
        if waiting && !note.isEmpty {
            HStack(alignment: .top, spacing: 9) {
                Image(systemName: "arrow.turn.up.right").frame(height: 21).accessibilityHidden(true)
                Text(verbatim: note).lineSpacing(3).fixedSize(horizontal: false, vertical: true)
                    .textSelection(.enabled)
            }
            .font(type.regular(13)).foregroundStyle(Color.helixMuted)
            .help(HelixFormat.date(event.number("at")))
        } else {
            HelixStepLine(icon: waiting || offline ? .wait : .resume, title: event.string("text"),
                          detail: late >= 60 ? HelixFormat.elapsed(late) + " late" : "",
                          at: event.number("at"))
                .help(offline && !data.string("error").isEmpty ? data.string("error") : HelixFormat.date(event.number("at")))
        }
    }
}
