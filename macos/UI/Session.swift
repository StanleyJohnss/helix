import AppKit
import Combine
import SwiftUI

/// The service remains authoritative for all run state. Only navigation,
/// drafts and view preferences are local to the interface.
@MainActor final class HelixSession: ObservableObject {
    let transport = Transport()
    /// The last snapshot changed nothing but events.
    private var streamed = false
    /// What a reply says has not changed, so that nothing compares it, and the only
    /// records that did. For the next snapshot.
    private var carried: Set<String> = [], revised: [HelixObject]?
    private(set) var snapshot: HelixObject = [:] {
        willSet {
            streamed = Self.onlyEvents(change: snapshot, to: newValue, besides: carried)
            if streamed { HelixStream.shared.objectWillChange.send() } else { objectWillChange.send() }
        }
        didSet {
            let began = HelixPerf.mark()
            defer {
                HelixPerf.end("derive", began)
                let revised = revised
                (carried, self.revised) = ([], nil)
                if streamed { HelixStream.shared.changed.send(revised) }
            }
            if streamed {
                // Everything else below follows from what is still the same.
                events = snapshot.rows("events")
                snapshotVersion &+= 1
                return
            }
            if !keepingLists { library.replace(snapshot) }
            questionIndex.receive(snapshot)
            if !keepingRuns { runIndex.receive(snapshot) }
            if page == .scheduled { scheduleState.receive(snapshot) }
            events = snapshot.rows("events")
            snapshotVersion &+= 1
        }
    }
    private var keepingLists = false, keepingRuns = false
    let library = HelixLibrary()
    let questionIndex = HelixQuestionIndex()
    let runIndex = HelixRunIndex()
    var projects: [HelixObject] { library.projects }
    var threads: [HelixObject] { library.threads }
    var questions: [HelixObject] { questionIndex.questions }
    var pendingThreadIDs: Set<String> { questionIndex.pendingThreadIDs }
    private var currentRuns: [HelixObject] { runIndex.currentRuns }
    private var runPositions: [String: Int] { runIndex.runPositions }
    var rootPositions: [Int] { runIndex.rootPositions }
    private(set) var events: [HelixObject] = []
    private(set) var snapshotVersion: UInt64 = 0
    /// An agent keeps its color after it leaves the recent activity list.
    var agentHues: [String: HelixHue] { runIndex.agentHues }
    @Published private(set) var page: HelixPage = .home {
        didSet {
            if page == .scheduled { scheduleState.receive(snapshot) }
            else if oldValue == .scheduled { scheduleState = PlannerViewState() }
        }
    }
    private(set) var scheduleState = PlannerViewState()
    @Published var lastThread: String?
    @Published private(set) var offline: String?
    @Published private(set) var stopped = false
    @Published var loadingEarlier = false
    @Published var loadingLater = false
    @Published var passage: HelixPassage? {
        didSet {
            snapshotVersion &+= 1
            // The place in a passage means nothing among the latest activity.
            if let old = oldValue?.thread, old != passage?.thread { drafts[old]?.pinned = true }
        }
    }
    @Published var failure: String?
    /// Counts every choice of a page, including the one already open.
    @Published private(set) var visits = 0
    /// Everything that opens a panel beside a chat also leaves Settings.
    @Published var inspector: HelixInspector? {
        didSet {
            guard let inspector else { return }
            closeSettings()
            if let tab = inspector.tab(in: projectID) { remember(tab) }
        }
    }
    @Published var activityPanel: HelixInspector?
    /// Beside the chat the panel costs nothing. In a narrow window it covers
    /// the chat, so there it opens only on request and closes on navigation.
    @Published var narrow = false
    @Published var activityRequested = false

    /// A tab that a visit to a chat restores is not a choice.
    var restoringTab = false

    /// The tab that the browser took the place of.
    var coveredPanel: HelixPanelTab?

    @Published var dialog: HelixDialog?
    @Published var rewindTarget: HelixRewindTarget?
    @Published var rewindReport: HelixRewindReport?
    @Published var sidebar = true
    @Published var browserExpanded = false
    enum SidebarRequest { case search, archive, toggleArchive }
    @Published var sidebarRequest: SidebarRequest?
    @Published var controlsInset: CGFloat = 0
    let pastes = HelixPastedFiles()
    let appearance = HelixAppearance()
    var typography: HelixTypography {
        get { appearance.typography }
        set { appearance.typography = newValue }
    }
    @Published var locating: String?
    @Published var working = Set<String>()

    @Published var update: HelixObject = [:]
    private(set) var updateHealthy = false
    #if HELIX_UI_TESTING
    private(set) var healthyAt: Int64 = 0
    #endif
    private(set) var restarting = false
    /// Set by the panel, which must be closed before a restart.
    var closeQuickEntry: () -> Void = {}
    private var restoredCheckpoint = false
    var exitForUpdate: () -> Void = { NSApp.terminate(nil) }
    var hasActiveWork: Bool { threads.contains(where: \.isActive) }

    @Published private(set) var settingsOpen = false
    private(set) lazy var settings = HelixSettingsModel(
        transport: transport, snapshot: snapshot, appearance: appearance, serviceStopped: $stopped,
        onStart: { [weak self] in self?.start() },
        onChange: { [weak self] in self?.reload() },
        onStop: { [weak self] in self?.confirmStop() })

    /// Settings cover the current page without changing it. An empty name
    /// opens the pane from last time.
    func openSettings(_ pane: String = "") {
        settings.open(pane)
        settingsOpen = true
        openWindow()
    }

    func closeSettings() {
        guard settingsOpen else { return }
        uncover()
        markViewed()
    }

    /// Leaves Settings without marking the chat under them as read, because
    /// another page may open next.
    private func uncover() {
        settingsOpen = false
        // The chat is built again, so return to the row that was in view.
        if let draft = threadID.flatMap({ drafts[$0] }), !draft.pinned { locating = draft.visibleRow }
    }

    weak var mainWindow: NSWindow?
    var openWindow: () -> Void = {}
    var refreshMenu: () -> Void = {}
    var readingWindow: () -> Bool = { false }
    private let viewedFile = Transport.root.appendingPathComponent("viewed-results.json")
    @Published private var viewedResults: [String: String] = [:]
    var notify: (_ question: HelixObject) -> Void = { _ in }
    var notifyEnded: (_ thread: HelixObject) -> Void = { _ in }
    /// When the current chat list arrived.
    private var listed = Date.distantPast
    var answerDrafts: [String: [String: HelixReply]] = [:]
    private(set) var drafts: [String: HelixDraft] = [:]
    var diffNotes: [HelixDiffScope: HelixDiffNotes] = [:]
    let quick = HelixQuickEntryState()
    var openDrafts: [HelixDraft] { Array(drafts.values) + [quick.draft] }
    @Published var pendingChats: [String: HelixObject] = [:]
    var pendingStates: [String: HelixObject] = [:]
    var savingStates = Set<String>()
    private var poller: Task<Void, Never>?
    /// Ends when the service has something new. Cancel it to poll sooner.
    private var snapshotWait: Task<Void, Error>?
    private var generation = 0
    private var fetched = false
    private var pollInFlight = false
    private var needsReload = false
    private var knownQuestions: Set<String> = []
    private var cursor: Int64?
    /// The snapshot that `projects` and `threads` reflect. Unlike `cursor`, it
    /// stays valid when another chat is opened.
    private var listCursor: Int64?
    var selectionFile: URL { Transport.root.appendingPathComponent("selected-thread") }

    var provider: HelixObject { snapshot.object("provider") }
    var gmail: HelixObject { snapshot.object("gmail") }
    var connectedMailbox: String? {
        let address = gmail.string("account")
        return gmail.flag("connected") && !address.isEmpty ? address : nil
    }
    var fixture: Bool { snapshot.flag("fixture") }
    var pendingQuestions: [HelixObject] { threadID.flatMap { questionIndex.questionsByThread[$0] } ?? [] }
    var selectedQuestion: HelixObject? { threadID.flatMap(preferredQuestion) }
    func preferredQuestion(in id: String) -> HelixObject? {
        guard let pending = questionIndex.questionsByThread[id] else { return nil }
        return pending.first { $0.recordID == drafts[id]?.questionID } ?? pending.first
    }
    var threadID: String? {
        if case .chat(let id) = page { return id }
        return nil
    }
    var composingNewChat: Bool { threadID.flatMap { pendingChats[$0] } != nil }
    var thread: HelixObject? {
        guard let id = threadID else { return nil }
        return pendingChats[id] ?? threads.first { $0.recordID == id }
    }
    var project: HelixObject? { projects.first { $0.recordID == thread?.string("project") } }
    var standalone: Bool { thread?.flag("standalone") == true }
    var assigningProject: Bool { threadID.map { working.contains("assign-" + $0) } ?? false }
    var canAssignProject: Bool {
        current && connected && !assigningProject && active == nil && thread?.flag("can_assign") == true && worktree == nil
    }
    var worktree: HelixWorktree? {
        guard let thread, let row = thread["worktree"] as? HelixObject,
              let tree = HelixWorktree(row), tree.thread == thread.recordID, tree.project == thread.string("project")
        else { return nil }
        return tree
    }
    var current: Bool { composingNewChat || threadID != nil && snapshot.string("thread") == threadID }
    var hasEarlier: Bool { current && !composingNewChat && snapshot.flag("has_earlier") }
    var runs: [HelixObject] { current && !composingNewChat ? currentRuns : [] }

    var followups: [HelixObject] { current && !composingNewChat ? snapshot.rows("followups") : [] }
    var active: HelixObject? {
        guard current, !composingNewChat, let index = rootPositions.last(where: { currentRuns[$0].isActive }) else { return nil }
        return currentRuns[index]
    }

    func run(id: String) -> HelixObject? {
        guard current, !composingNewChat, let index = runPositions[id] else { return nil }
        return currentRuns[index]
    }

    var connected: Bool { !snapshot.isEmpty && !stopped && offline == nil }

    var starting: Bool { snapshot.isEmpty && offline == nil && !stopped }

    func draft(_ id: String) -> HelixDraft {
        if let saved = drafts[id] { return saved }
        let draft = HelixDraft()
        if id == threadID, current { draft.loadSelection(from: runs) }
        drafts[id] = draft
        return draft
    }

    /// The cursor and the delta marks differ in every reply and are read by no view.
    private static func onlyEvents(change old: HelixObject, to new: HelixObject, besides carried: Set<String>) -> Bool {
        let unread: Set<String> = ["events", "cursor", "bytes", "events_after", "runs_after", "lists_after"]
        return !HelixPerf.publishAll && !old.isEmpty && Set(old.keys).union(new.keys).subtracting(unread).subtracting(carried)
            .allSatisfy { old[$0] as? NSObject == new[$0] as? NSObject }
    }

    func start() {
        connectWorkspace()
        cursor = nil
        listCursor = nil
        updateHealthy = false
        stopped = false
        offline = nil
        // The first snapshot may bring nothing but events.
        refreshMenu()
        transport.start()
        poller?.cancel()
        snapshotWait?.cancel()
        poller = Task { [weak self] in
            while let self, !Task.isCancelled && !self.stopped {
                let started = ContinuousClock.now
                await self.refresh()
                let updating = ["checking", "downloading", "deferred"].contains(self.update.string("status"))
                let searching = self.active?.string("stage") == "search"
                if self.offline != nil {
                    try? await Task.sleep(for: .seconds(2))
                } else if searching || (!self.hasActiveWork && !updating), let cursor = self.cursor {
                    // Wake on sources instead of sleeping through the result. Keep
                    // the usual active refresh deadline for time-based changes.
                    let wait = Task { [transport = self.transport] in
                        _ = try await transport.send("snapshot.wait", ["cursor": cursor, "hold_ms": searching ? 300 : 3_600_000])
                    }
                    self.snapshotWait = wait
                    do {
                        try await wait.value
                        // Bound refreshes even when unrelated jobs write constantly.
                        if !searching { try? await Task.sleep(for: .milliseconds(50)) }
                        try? await Task.sleep(until: started.advanced(by: .milliseconds(searching ? 33 : 300)))
                    } catch {
                        try? await Task.sleep(for: .milliseconds(searching ? 300 : 2_000))
                    }
                } else {
                    try? await Task.sleep(for: .milliseconds(300))
                }
            }
        }
    }

    func reload() {
        cursor = nil
        generation += 1
        Task { await refresh() }
    }

    /// The service answers in a few milliseconds. Asking before the window
    /// updates shows the chat in that update, with none for an empty page first.
    private func reloadNow() {
        cursor = nil
        generation += 1
        let args = snapshotArguments(force: false)
        // A reply can tell the window to quit for an update, so none may be dropped then.
        let updating = ["checking", "downloading", "deferred", "installing"].contains(update.string("status"))
        if !stopped, !restarting, !updating, offline == nil, fetched,
           let next = transport.sendNow("snapshot", args, within: .milliseconds(12)) as? HelixObject,
           (try? take(next, args: args, force: false)) == true {
            if let info = next["update"] as? HelixObject { receiveUpdate(info) }
            return
        }
        Task { await refresh() }
    }

    /// Never apply a reply to a thread selected after the request was sent.
    func refresh(force: Bool = false) async {
        guard !stopped && !restarting else { return }
        guard !pollInFlight else { needsReload = true; return }
        pollInFlight = true
        defer {
            pollInFlight = false
            if needsReload {
                needsReload = false
                Task { await refresh() }
            }
        }
        let requestGeneration = generation
        let args = snapshotArguments(force: force)
        do {
            let value = try await transport.send("snapshot", args)
            guard requestGeneration == generation, !stopped, let next = value as? HelixObject,
                  try take(next, args: args, force: force) else { return }
            if !updateHealthy, next["update"] != nil {
                _ = try await transport.send("update.healthy")
                updateHealthy = true
                #if HELIX_UI_TESTING
                healthyAt = Int64(Date.now.timeIntervalSince1970 * 1000)
                #endif
            }
            if restoredCheckpoint && (updateHealthy || next["update"] == nil) {
                do {
                    try HelixRestartState.clear(Transport.root)
                    restoredCheckpoint = false
                } catch {
                    failure = "Helix restored the drafts but couldn’t remove its temporary restart file."
                }
            }
            if let info = next["update"] as? HelixObject { receiveUpdate(info) }
        } catch {
            guard requestGeneration == generation, !stopped, !Task.isCancelled else { return }
            cursor = nil
            listCursor = nil
            // Another request failed while the poller was idle. Retry soon.
            snapshotWait?.cancel()
            offline = error.localizedDescription
            refreshMenu()
        }
    }

    private func snapshotArguments(force: Bool) -> HelixObject {
        var args: HelixObject = ["windowed": true]
        if let id = threadID { args["thread"] = id }
        if composingNewChat { args["draft"] = true }
        if !fetched, args["thread"] == nil,
           let saved = try? String(contentsOf: selectionFile, encoding: .utf8) {
            // Launch opens the last chat, so ask for it at once.
            args["thread"] = saved
        }
        if !force, let listCursor { args["lists_after"] = listCursor }
        if !force, let cursor {
            args["cursor"] = cursor
            if current, !composingNewChat, let last = events.last {
                args["after_event"] = last.number("id")
                args["run_deltas"] = true
            }
        }
        return args
    }

    /// Applies a reply to `snapshot`. False if it brings nothing, or if only a
    /// new request can tell what changed.
    private func take(_ reply: HelixObject, args: HelixObject, force: Bool) throws -> Bool {
        var next = reply
        if offline != nil { offline = nil }
        cursor = next.number("cursor")
        if next.flag("unchanged") { return false }
        guard next["projects"] is [HelixObject], next["threads"] is [HelixObject],
              next["runs"] is [HelixObject], next["events"] is [HelixObject] else {
            cursor = nil
            throw CocoaError(.coderReadCorrupt)
        }
        let merging = HelixPerf.mark()
        (carried, revised) = ([], nil)
        // The window below leaves out changes to events it does not hold.
        revisePassage(next)
        if let since = (next["lists_after"] as? NSNumber)?.int64Value {
            guard since == listCursor else {
                listCursor = nil
                reload()
                return false
            }
            if ["projects", "projects_removed", "threads", "threads_removed"].allSatisfy({ (next[$0] as? [Any])?.isEmpty ?? true }) {
                carried.formUnion(["projects", "threads"])
                next["projects"] = snapshot["projects"]
                next["threads"] = snapshot["threads"]
            } else {
                next["projects"] = HelixListMerge.projects(
                    projects, changed: next.rows("projects"), removed: next.strings("projects_removed"))
                next["threads"] = HelixListMerge.threads(
                    threads, changed: next.rows("threads"), removed: next.strings("threads_removed"))
            }
        }
        if let boundary = (next["events_after"] as? NSNumber)?.int64Value {
            guard current, threadID == next.string("thread"), !force,
                  let merged = HelixSnapshotMerge.events(events, hasEarlier: hasEarlier,
                                                         delta: next.rows("events"), after: boundary) else {
                reload()
                return false
            }
            let edits = Dictionary(next.rows("events").map { ($0.number("id"), $0) }) { $1 }
            revised = next.rows("events")
            let kept = snapshot.rows("kept")
            if kept.contains(where: { edits[$0.number("id")] != nil }) {
                next["kept"] = kept.map { edits[$0.number("id")] ?? $0 }
            } else {
                next["kept"] = snapshot["kept"]
                carried.insert("kept")
            }
            next["events"] = merged
            next["has_earlier"] = hasEarlier
            if next.rows("artifacts").isEmpty {
                next["artifacts"] = snapshot["artifacts"]
                carried.insert("artifacts")
            } else {
                let visible = Set((next.rows("kept") + merged).lazy.filter { $0.string("kind") == "artifact" }
                    .map { $0.object("data").string("artifact_id") })
                next["artifacts"] = HelixSnapshotMerge.artifacts(snapshot, adding: next)
                    .filter { visible.contains($0.string("artifact_id")) }
            }
        } else if current, threadID == next.string("thread"), next.flag("has_earlier"),
                  let first = next.rows("events").first?.number("id") {
            // Only retain a prefix if the pages have a known shared event.
            // A connection gap larger than a page must not hide a hole.
            let previous = events
            if let overlap = previous.firstIndex(where: { $0.number("id") == first }) {
                next["events"] = Array(previous.prefix(overlap)) + next.rows("events")
                next["kept"] = snapshot.rows("kept")
                next["artifacts"] = HelixSnapshotMerge.artifacts(snapshot, adding: next)
                next["has_earlier"] = hasEarlier
            }
        }
        if let since = (next["runs_after"] as? NSNumber)?.int64Value {
            guard current, threadID == next.string("thread"),
                  since == (args["cursor"] as? Int64), next["events_after"] is NSNumber else {
                reload()
                return false
            }
            if next.rows("runs").isEmpty {
                carried.insert("runs")
                next["runs"] = snapshot["runs"]
            } else {
                next["runs"] = runIndex.merging(next.rows("runs"))
            }
        }
        // While following a long run, move cold pages back behind Show
        // earlier activity. Never drop a reader's anchor or an interactive
        // document whose live page can contain unsaved state.
        let pageSize = Int(next.number("page_events"))
        if let id = threadID, current, next.string("thread") == id,
           !loadingEarlier, locating == nil, drafts[id]?.pinned == true,
           pageSize > 0, let merged = next["events"] as? [HelixObject],
           merged.count / 2 >= pageSize, merged.last?.number("id") != events.last?.number("id"),
           !merged.contains(where: { $0.string("kind") == "artifact" }) {
            carried.subtract(["kept", "artifacts"])
            revised = nil
            let window = Array(merged.suffix(pageSize))
            next["kept"] = HelixSnapshotMerge.kept(next.rows("kept") + merged.dropLast(pageSize), of: next.rows("runs"),
                                in: window)
            // Views of turns that left the window go with their records.
            let views = Set(next.rows("kept").lazy.filter { $0.string("kind") == "artifact" }
                .map { $0.object("data").string("artifact_id") })
            next["artifacts"] = next.rows("artifacts").filter { views.contains($0.string("artifact_id")) }
            next["events"] = window
            next["has_earlier"] = true
        }
        listCursor = next.number("cursor")
        apply(next, sameLists: carried.contains("projects"), sameRuns: carried.contains("runs"))
        HelixPerf.end("merge+apply", merging)
        HelixPerf.snapshotApplied(next.string("thread"))
        return true
    }

    #if HELIX_UI_TESTING
    /// Output that arrives at the exact moment a check needs it.
    func append(_ event: HelixObject) { snapshot["events"] = events + [event] }
    func replace(_ event: HelixObject) {
        snapshot["events"] = events.map { $0.number("id") == event.number("id") ? event : $0 }
    }
    #endif

    // Compare immutable root run IDs. Title changes, pinning and a second
    // completion in the same second must not create or erase a notification.
    func hasUnreadResult(_ thread: HelixObject) -> Bool {
        guard thread.string("status") == "completed", let run = thread["last_run"] as? String else { return false }
        return viewedResults[thread.recordID] != run
    }

    func markViewed() {
        // An old page does not show the latest result.
        guard readingWindow(), !settingsOpen, !browserExpanded, current, reading == nil,
              let thread, hasUnreadResult(thread) else { return }
        viewedResults[thread.recordID] = thread.string("last_run")
        saveViewedResults()
    }

    private func saveViewedResults() {
        HelixPreferenceWrites.write(viewedResults, to: viewedFile) { [weak self] saved in
            if !saved { self?.failure = "Helix couldn’t save which results you’ve read. They may appear as new next time." }
        }
    }

    private func restoreViewedResults() {
        if let saved = try? JSONDecoder().decode([String: String].self, from: Data(contentsOf: viewedFile)) {
            viewedResults = saved
        } else {
            // Installing an update shouldn't mark the existing library as new.
            for thread in threads where thread.string("status") == "completed" {
                viewedResults[thread.recordID] = thread["last_run"] as? String
            }
            saveViewedResults()
        }
    }

    private func apply(_ new: HelixObject, sameLists: Bool, sameRuns: Bool) {
        let ended = fetched && !sameLists ? HelixNotices.ended(threads, new.rows("threads"), since: listed) : []
        listed = .now
        keepingLists = sameLists
        keepingRuns = sameRuns
        snapshot = new
        keepingLists = false
        keepingRuns = false
        joinPassage()
        // Only the open chat's events have changed.
        if streamed, fetched, current { return markViewed() }
        let active = provider.flag("connected") && !provider.flag("pending_removal") && provider.flag("plan_enabled")
        UsageWebsite.shared.select(active ? provider["account"] as? String : nil)
        let stored = library.ids
        if !fetched { restoreViewedResults() }
        if !sameLists {
            if !viewedResults.keys.allSatisfy(stored.contains) {
                viewedResults = viewedResults.filter { stored.contains($0.key) }
                saveViewedResults()
            }
            for id in pendingChats.keys where stored.contains(id) { pendingChats[id] = nil }
            for (id, chat) in pendingChats where !chat.flag("standalone") &&
                !projects.contains(where: { $0.recordID == chat.string("project") }) {
                pendingChats[id] = Self.localChat(id: id, project: nil)
            }
            drafts = drafts.filter { stored.contains($0.key) || pendingChats[$0.key] != nil }
        }
        func valid(_ id: String) -> Bool { stored.contains(id) || pendingChats[id] != nil }
        diffNotes = diffNotes.filter { scope, _ in
            scope.thread.map(valid) ?? projects.contains { $0.recordID == scope.project }
        }
        let pending = Set(questions.map(\.recordID))
        answerDrafts = answerDrafts.filter { pending.contains($0.key) }
        if fetched {
            for question in questions where !knownQuestions.contains(question.recordID) { notify(question) }
        }
        knownQuestions = pending
        ended.forEach(notifyEnded)
        if !fetched {
            fetched = true
            restoreAfterUpdate()
            let saved = try? String(contentsOf: selectionFile, encoding: .utf8)
            // The new chat that followed an archived one is not saved until it is sent.
            if lastThread == nil, let saved, valid(saved),
               !threads.contains(where: { $0.recordID == saved && HelixArchive.shared.contains($0) }) { lastThread = saved }
        }
        if let lastThread, !valid(lastThread) { self.lastThread = nil }
        if page == .home || threadID.map({ !valid($0) }) == true {
            let offered = (new["thread"] as? String).flatMap { id in threads.first { $0.recordID == id } }
            let nextID = lastThread ?? offered.flatMap { HelixArchive.shared.contains($0) ? nil : $0.recordID } ?? latestChat
            if let nextID, valid(nextID) {
                let open = !narrow && !HelixBrowserBroker.shared.isPresented && (activityPanel != nil || inspector != nil)
                inspector = nil
                page = .chat(nextID)
                lastThread = nextID
                if open { openPanel() }
                if composingNewChat { clearTranscript() }
                if new.string("thread") != nextID { reload() }
            } else {
                page = .home
            }
        }
        if current, let id = threadID, let draft = drafts[id] {
            draft.loadSelection(from: runs)
            if !draft.speed.isEmpty, !otherAccount, hasModel { dropSpeed(draft, for: selectedModel) }
        }
        if !quick.draft.speed.isEmpty, !quickEntryModel.flag("unavailable") {
            dropSpeed(quick.draft, for: quickEntryModel)
        }
        collectPastes()
        markViewed()
        refreshMenu()
    }

    func show(_ target: HelixPage, row: String? = nil) {
        visits += 1
        let covered = settingsOpen
        if covered { uncover() }
        // The panel stays open from chat to chat. In a narrow window it covers
        // the chat, and a browser takes its place, so there it closes.
        let tab = inspector?.tab(in: projectID)
        let open = !narrow && !HelixBrowserBroker.shared.isPresented && (activityPanel != nil || tab != nil)
        if !open || target != page || tab == nil { inspector = nil }
        if target != page {
            if open { activityPanel = .activityList }
            HelixLayout.shared.editing = false
            // Reading archived chats keeps their list open. Anything else leaves it.
            if !threads.contains(where: { target == .chat($0.recordID) && HelixArchive.shared.contains($0) }) {
                HelixArchive.shared.browsing = false
            }
            activityRequested = false
            if activityPanel != nil { activityPanel = .activityList }
        }
        // Opening a chat means its latest activity, unless it is for a message.
        if let passage, target != .chat(passage.thread) || row?.hasPrefix("message-") != true { self.passage = nil }
        locating = row
        if case .chat(let id) = target {
            if let draft = drafts[id], target != page || covered, row == nil, !draft.pinned {
                locating = draft.visibleRow
            }
            lastThread = id
            if UUID(uuidString: id) != nil, pendingChats[id] == nil {
                HelixPreferenceWrites.select(id, in: selectionFile)
            }
        }
        if target != page {
            if case .chat(let id) = target, pendingChats[id] != nil {
                clearTranscript()
            }
            page = target
            if open, threadID != nil { openPanel() }
            reloadNow()
        }
        openWindow()
        markViewed()
    }

    func request(
        _ command: String, _ args: HelixObject = [:], key: String? = nil,
        then: @escaping (Any) -> Void = { _ in }
    ) {
        if let key, !working.insert(key).inserted { return }
        Task {
            defer { if let key { working.remove(key) } }
            do {
                let result = try await transport.send(command, args)
                then(result)
                reload()
            } catch {
                failure = error.localizedDescription
            }
        }
    }

    private func clearTranscript() {
        var empty = snapshot
        for key in ["events", "kept", "runs", "artifacts", "subagents", "background_commands", "followups"] {
            empty[key] = [HelixObject]()
        }
        empty.removeValue(forKey: "thread")
        empty["has_earlier"] = false
        snapshot = empty
    }

    /// Merge a history page at the current head without replacing newer events.
    func prependHistory(_ older: [HelixObject], kept: [HelixObject], artifacts: [HelixObject], hasEarlier: Bool) {
        var next = snapshot
        let joined = older + events
        next["kept"] = HelixSnapshotMerge.kept(kept + snapshot.rows("kept"), below: joined)
        next["events"] = joined
        next["artifacts"] = HelixSnapshotMerge.artifacts(["artifacts": artifacts], adding: snapshot)
        next["has_earlier"] = hasEarlier
        snapshot = next
    }

    func reloadLists() {
        listCursor = nil
        reload()
    }

    func replaceThreads(_ threads: [HelixObject]) {
        // A project assignment reply can be older than the row it replaces.
        listCursor = nil
        snapshot["threads"] = threads
    }

    func restoreNavigation(_ state: HelixRestartState, valid: Set<String>) {
        if let id = state.thread, valid.contains(id) { lastThread = id }
        if state.page == "scheduled" { page = .scheduled }
        sidebar = state.sidebar
        if state.activityVisible == true { activityPanel = .activityList }
        restoredCheckpoint = true
    }

    func suspendForRestart() {
        restarting = true
        generation += 1
        poller?.cancel()
        snapshotWait?.cancel()
    }

    func resumeAfterFailedRestart() -> Bool {
        guard transport.recoverInterface() else { return false }
        try? HelixRestartState.clear(Transport.root)
        restarting = false
        start()
        return true
    }

    func confirmStop() {
        guard !stopped, !working.contains("stop") else { return }
        let alert = NSAlert()
        alert.messageText = "Stop Helix Service?"
        alert.informativeText = """
        Active work will be interrupted. Scheduled tasks won’t run until you restart the service. This also turns off Helix’s background and wake services. Your chats and schedules stay on this Mac.
        """
        alert.addButton(withTitle: "Stop Service").hasDestructiveAction = true
        alert.addButton(withTitle: "Cancel").keyEquivalent = "\u{1b}"
        guard alert.runModal() == .alertFirstButtonReturn else { return }
        working.insert("stop")
        Task {
            defer { working.remove("stop"); refreshMenu() }
            poller?.cancel()
            snapshotWait?.cancel()
            generation += 1
            transport.suspend()
            do {
                if !fixture {
                    let status = await HelixServices.registrations()
                    if status.wake.registered {
                        try await HelixServices.setWake(false)
                    }
                    if status.login.registered {
                        try await HelixServices.setAgent(false)
                    }
                }
                stopped = true
                inspector = nil
                closeActivity()
                _ = try await transport.send("stop")
            } catch {
                failure = error.localizedDescription
                if !stopped { start() }
                openWindow()
            }
        }
    }
}

#if HELIX_UI_TESTING
extension HelixSession {
    /// As after Stop Helix Service, which asks first.
    func pretendStopped() {
        poller?.cancel()
        generation += 1
        stopped = true
        refreshMenu()
    }
}
#endif
