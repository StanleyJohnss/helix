import AppKit
import SwiftUI

@MainActor struct HelixChat: View {
    @Environment(\.helixType) private var type
    @ObservedObject var session: HelixSession
    let threadID: String
    let draft: HelixDraft
    @ObservedObject private var daily = HelixDaily.shared
    /// The daily card of this empty chat has been on screen.
    @State private var dailySeen: String?
    // The button and its overlay are siblings. Rebuild both on a web reading.
    @ObservedObject private var usageWebsite = UsageWebsite.shared
    @State private var meter: (thread: String, meter: HelixUsageControl.Meter)?

    var body: some View {
        GeometryReader { area in
            let usage = HelixUsageControl(session: session, selected: Binding {
                meter?.thread == threadID ? meter?.meter : nil
            } set: { next in
                if let next { meter = (threadID, next) } else if meter?.thread == threadID { meter = nil }
            })
            VStack(spacing: 0) {
                HelixRewindBanner(session: session, threadID: threadID).id(threadID)
                ZStack {
                    if !HelixPerf.emptyTranscript {
                        HelixTranscriptList(session: session, threadID: threadID, draft: draft)
                    }
                    if !session.current {
                        HelixChatLoading().id(threadID)
                    } else if session.runs.isEmpty {
                        emptyChat.id(threadID)
                    }
                }
                .frame(minHeight: 0, maxHeight: .infinity)
                .clipped()
                HelixComposer(session: session, threadID: threadID, draft: draft, availableHeight: area.size.height, usage: usage)
                    .layoutPriority(1)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .overlayPreferenceValue(MeterAnchors.self) { anchors in usage.panel(anchors) }
            .onChange(of: threadID) { meter = nil }
            .onReceive(HelixQuickOpenState.shared.$presented) { if $0 { meter = nil } }
            .onChange(of: session.dialog?.id) { if session.dialog != nil { meter = nil } }
            .sheet(item: $session.rewindTarget) { HelixRewindSheet(session: session, target: $0) }
            .sheet(isPresented: Binding(get: { session.turnUndoProblem != nil },
                                        set: { if !$0 { session.turnUndoProblem = nil } })) {
                VStack(alignment: .leading, spacing: 12) {
                    Text("Some edits couldn’t be undone").font(type.heading(17))
                    ScrollView {
                        Text(verbatim: session.turnUndoProblem ?? "").textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .scrollBounceBehavior(.basedOnSize).frame(maxHeight: 320)
                    Button("Done") { session.turnUndoProblem = nil }.buttonStyle(.helixPrimary)
                        .keyboardShortcut(.defaultAction).frame(maxWidth: .infinity, alignment: .trailing)
                }
                .padding(20).frame(width: 460)
            }
        }
    }

    private var emptyChat: some View {
        // The composer and news from other chats come first. In a small window
        // the coil shrinks, then the daily card goes, then the coil, then the news.
        ViewThatFits(in: .vertical) {
            if daily.shown && (session.canStart || session.needsModelSelection) {
                greeting(mark: 112, card: true)
                greeting(mark: 57, card: true)
            }
            greeting(mark: 112)
            greeting(mark: 57)
            greeting(mark: 0)
            greeting(mark: 0, news: 2)
            greeting(mark: 0, news: 0)
        }
        .onAppear { daily.open() }
        // Settings cover the chat for a while. Its page is still the same after that.
        .onDisappear { if session.settingsOpen { daily.keep() } }
        .task(id: "\(daily.shown) \(daily.cover == nil) \(session.canStart) \(session.connected) \(session.provider.string("account"))") { await prepareTip() }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in Task { await prepareTip() } }
        .onReceive(NotificationCenter.default.publisher(for: .helixDailyTip)) { _ in Task { await prepareTip() } }
        .onChange(of: session.threads.count) { Task { await prepareTip() } }
        .multilineTextAlignment(.center)
        .padding(.horizontal, 20)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    /// A saved tip is always read. A new one waits until the user looks at the window.
    private func prepareTip() async {
        let account = session.provider.string("account")
        daily.use(account: account)
        guard daily.shown, session.connected, session.canStart || session.needsModelSelection else { return }
        // A routine offer replaces the daily card. Recheck the chat after
        // counting so a late response cannot request a tip for another account.
        let covered = await HelixWorkflowModel.due(session.transport)
        guard !Task.isCancelled, daily.shown, session.connected, session.threadID == threadID,
              session.current, session.runs.isEmpty, session.provider.string("account") == account else { return }
        let opening = dailySeen != threadID
        dailySeen = threadID
        let ask = !covered && daily.cover == nil && session.canStart && (NSApp.isActive || session.fixture)
        await daily.prepare(opening: opening, ask: ask) {
            try await session.transport.send($0)
        }
    }

    private func greeting(mark: CGFloat, card: Bool = false, news: Int = 4) -> some View {
        VStack(spacing: 12) {
            if mark > 0 { HelixMark(size: mark) }
            Text("What should Helix take on?").font(type.heading(22))
            if !session.canStart && !session.needsModelSelection {
                Button(session.provider.flag("connected") ? "Review ChatGPT plan…" : "Sign in with ChatGPT…") {
                    session.openSettings("chatgpt")
                }
                .controlSize(.large)
                .buttonStyle(.helixPrimary)
            }
            if news > 0 { HelixSinceLastVisit(session: session, limit: news) }
            if card { HelixDailyPad { session.openSettings("cards") }.padding(.top, 8).padding(.bottom, 12) }
        }
    }

    /// A queued message is recorded on delivery, but was sent earlier.
    static func sentAt(_ item: HelixObject) -> Int64 {
        let at = item.object("data").number("sent_at")
        return at > 0 ? at : item.number("at")
    }
}

/// The service answers within a frame or two, so only a longer wait shows.
private struct HelixChatLoading: View {
    @State private var late = false

    var body: some View {
        ZStack {
            if late {
                ProgressView().helixStatus("chat.loading", "Loading chat")
            }
        }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .task {
                try? await Task.sleep(for: .milliseconds(250))
                late = !Task.isCancelled
            }
    }
}

/// What other chats need, finished or still do, shown where the next task
/// starts. Nothing appears when there is nothing new.
@MainActor private struct HelixSinceLastVisit: View {
    @ObservedObject var session: HelixSession
    let limit: Int

    private func news(_ thread: HelixObject) -> (state: HelixState, note: String, rank: Int)? {
        if let question = session.preferredQuestion(in: thread.recordID) {
            return (.ask, question.rows("items").first?.string("title", "Needs an answer") ?? "Needs an answer", 0)
        }
        if session.hasUnreadResult(thread) {
            return (.done, "Finished " + HelixFormat.date(thread.number("updated")) + ", not read yet", 1)
        }
        guard thread.isActive else { return nil }
        let state = HelixState(thread.string("status")), wait = HelixWait(thread)
        return (state, state == .wait ? wait.wakeTime == nil ? "Waiting" : wait.title : state.label, 2)
    }

    var body: some View {
        let rows = session.threads.filter { !HelixArchive.shared.contains($0) }.compactMap { thread in news(thread).map { (thread: thread, news: $0) } }
            .sorted { $0.news.rank < $1.news.rank }
        if !rows.isEmpty {
            VStack(alignment: .leading, spacing: 1) {
                Text("Since you were last here")
                    .font(.system(size: 12, weight: .medium)).foregroundStyle(Color.helixMuted)
                    .padding(.horizontal, 12).frame(height: 26)
                ForEach(rows.prefix(limit), id: \.thread.recordID) { row in
                    HelixNewsRow(title: row.thread.string("title", "New Chat"), note: row.news.note, state: row.news.state,
                                 agents: (row.thread["agents"] as? [NSNumber])?.map { HelixHue.agent($0.intValue) } ?? []) {
                        if let question = session.preferredQuestion(in: row.thread.recordID) { session.showQuestion(question) }
                        else { session.show(.chat(row.thread.recordID)) }
                    }
                }
            }
            .frame(maxWidth: 460)
            .padding(.top, 12)
        }
    }
}

private struct HelixNewsRow: View {
    let title: String
    let note: String
    let state: HelixState
    let agents: [HelixHue]
    let action: () -> Void
    @State private var hover = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 12) {
                HelixStrand(state: state, animateRunning: true)
                VStack(alignment: .leading, spacing: 1) {
                    Text(verbatim: title).font(.system(size: 13, weight: .medium))
                    Text(verbatim: note).font(.system(size: 12)).foregroundStyle(Color.helixMuted)
                }
                .lineLimit(1).multilineTextAlignment(.leading)
                Spacer(minLength: 8)
                if !agents.isEmpty { HelixPips(hues: agents) }
                HelixGlyph(.chevr, size: 12).foregroundStyle(Color.helixMuted)
                    .opacity(hover ? 1 : 0).offset(x: hover ? 0 : -4)
            }
            .padding(.horizontal, 12).frame(height: 50)
            .background(hover ? Color.helixHover : .clear, in: HelixShape(12, .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .helixMotion(HelixMotion.quick, value: hover)
        .accessibilityElement(children: .combine)
    }
}
