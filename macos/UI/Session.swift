import AppKit
import Combine
import SwiftUI

enum HelixPage: Equatable {
    case home, scheduled, chat(String)
}

enum HelixDelivery: String {
    case nextSafe = "next_safe", afterTurn = "after_turn", interrupt
}

enum HelixMemoryPage: Equatable {
    case current, history, version(Int64)
}

enum HelixInspector {
    case activity(HelixActivityItem)
    case activityList
    case memory(HelixMemoryPage)
    case shell(HelixOperation)
    case changes(String)

    var isActivityDetail: Bool {
        if case .activity = self { return true }
        return false
    }

    var isActivity: Bool {
        switch self {
        case .activityList, .activity: true
        case .memory, .shell, .changes: false
        }
    }

    /// The tab this belongs to in a chat of `project`. A command and the
    /// changes of another project have a page of their own.
    func tab(in project: String) -> HelixPanelTab? {
        switch self {
        case .activityList, .activity: .activity
        case .memory: .memory
        case .changes(let id): !project.isEmpty && id == project ? .changes : nil
        case .shell: nil
        }
    }
}

enum HelixDialog: Identifiable {
    case usage
    case worktrees(HelixObject, draft: String?)
    case newProject, linkProject(String), projectFolders(HelixObject), update, deleteProject(HelixObject), deleteThread(HelixObject)
    var id: String {
        switch self {
        case .usage: return "usage"
        case .newProject: return "new"
        case .linkProject(let id): return "link-" + id
        case .projectFolders(let record): return "folders-" + record.recordID
        case .worktrees(let project, let draft): return "worktrees-" + (draft ?? project.recordID)
        case .update: return "update"
        case .deleteProject(let record), .deleteThread(let record): return record.recordID
        }
    }
}

@MainActor final class HelixDraft: ObservableObject {
    @Published var text = "" {
        didSet { themeSelection = nil }
    }
    /// The selection in the editor being replaced by a theme change.
    var themeSelection: NSRange?
    /// Reserve the position before encoding a pasted image. Later pastes can
    /// finish first, and the original editor need not still be mounted.
    struct Attachment: Identifiable {
        let id = UUID()
        var path: String?
        let isScreen: Bool

        init(path: String?) {
            self.path = path
            // An in-flight paste always becomes a PNG. Classify picked files
            // once, in the same order and by the same signatures as media::mime.
            isScreen = path.map(Self.isImage) ?? true
        }

        static func imageName(_ path: String) -> Bool {
            ["png", "jpg", "jpeg", "jfif", "gif", "webp"].contains((path as NSString).pathExtension.lowercased())
        }

        private static func isImage(_ path: String) -> Bool {
            let url = URL(fileURLWithPath: path)
            guard let values = try? url.resourceValues(forKeys: [.isRegularFileKey]) else { return imageName(path) }
            guard values.isRegularFile == true else { return false }
            guard let file = try? FileHandle(forReadingFrom: url) else { return imageName(path) }
            defer { try? file.close() }
            guard let head = try? file.read(upToCount: 12) else { return false }
            return head.starts(with: [0x89, 0x50, 0x4e, 0x47, 13, 10, 26, 10])
                || head.starts(with: [0xff, 0xd8, 0xff])
                || head.starts(with: "GIF87a".utf8) || head.starts(with: "GIF89a".utf8)
                || (head.starts(with: "RIFF".utf8) && head.dropFirst(8).starts(with: "WEBP".utf8))
        }
    }
    @Published private(set) var attachments: [Attachment] = []
    var files: [String] {
        get { attachments.compactMap(\.path) }
        set { attachments = newValue.map { Attachment(path: $0) } }
    }
    weak var messageEditor: NSTextView?
    var screens: [Attachment] { attachments.filter(\.isScreen) }

    /// Places the message points at.
    @Published var context: [HelixContext] = []
    @Published var pendingPaste = 0
    @Published var foldedRequests = Set<String>()
    @Published var model = ""
    @Published var effort = ""
    @Published var speed = ""
    @Published var speedReset = false
    fileprivate var selectionLoaded = false
    var mode: String { effort == "persistent" ? "persistent" : "local" }
    var hasMessage: Bool {
        !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !files.isEmpty || !context.isEmpty
    }
    @Published var sending = false
    @Published var focus = 0
    /// Zero means no explicit request, even if a question replaced the editor at launch.
    var focusSeen = 0
    /// A saved prompt that Quick Open sent to the composer.
    @Published var prompt: HelixPrompt?
    /// Kept here so the fields survive leaving the chat.
    @Published var step: HelixPromptStep?
    @Published var stepValues: [String: String] = [:]
    @Published var questionID: String?
    @Published var questionFocus: UUID?
    var expanded: [String: Bool] = [:]
    var visibleRow: String?
    /// The place inside that row, if the reader has been there.
    var place: TranscriptPlace?
    var pinned = true

    func attach(_ urls: [URL], referencing: Bool = false) {
        let first = screens.count + 1
        for url in urls where url.isFileURL && !attachments.contains(where: { $0.path == url.path }) {
            attachments.append(Attachment(path: url.path))
        }
        if referencing { insertScreens(first..<(screens.count + 1)) }
    }

    func reservePaste() -> UUID {
        let item = Attachment(path: nil)
        attachments.append(item)
        let number = screens.count
        insertScreens(number..<(number + 1))
        return item.id
    }

    func finishPaste(_ id: UUID, url: URL) {
        guard let index = attachments.firstIndex(where: { $0.id == id }) else { return }
        attachments[index].path = url.path
    }

    func removeAttachment(_ id: UUID) {
        let before = screens
        attachments.removeAll { $0.id == id }
        if let index = before.firstIndex(where: { $0.id == id }) {
            removeScreen(index + 1, count: before.count)
        }
    }
}

extension Transport: HelixDocumentService {}

/// Keep stable indexes across event-only updates. Each projection can be
/// observed independently. Session still publishes the complete snapshot.
@MainActor final class HelixLibrary: ObservableObject {
    @Published private(set) var projects: [HelixObject] = []
    private(set) var threads: [HelixObject] = []
    private(set) var ids: Set<String> = []

    func replace(_ snapshot: HelixObject) {
        projects = snapshot.rows("projects")
        threads = snapshot.rows("threads")
        ids = Set(threads.map(\.recordID))
    }
}

@MainActor final class HelixQuestionIndex: ObservableObject {
    @Published private(set) var questions: [HelixObject] = []
    private(set) var questionsByThread: [String: [HelixObject]] = [:]
    private(set) var pendingThreadIDs: Set<String> = []

    func receive(_ snapshot: HelixObject) {
        let open = snapshot.rows("questions").filter { $0.string("status") == "open" }
        guard !(open.isEmpty && questions.isEmpty) else { return }
        guard !(open as NSArray).isEqual(to: questions) else { return }
        questions = open
        questionsByThread = Dictionary(grouping: questions) { $0.string("thread") }
        pendingThreadIDs = Set(questionsByThread.keys)
    }
}

@MainActor final class HelixRunIndex: ObservableObject {
    @Published private(set) var currentRuns: [HelixObject] = []
    private(set) var runPositions: [String: Int] = [:]
    private(set) var rootPositions: [Int] = []
    private(set) var agents = HelixAgentIndex()

    func receive(_ snapshot: HelixObject) {
        let priorCount = currentRuns.count
        currentRuns = snapshot.rows("runs")
        if snapshot["runs_after"] as? NSNumber == nil || currentRuns.count < priorCount {
            runPositions.removeAll()
            rootPositions.removeAll()
            agents = HelixAgentIndex()
        }
        // Run IDs, parents and insertion order are immutable within a chat.
        for index in runPositions.count..<currentRuns.count {
            let run = currentRuns[index]
            runPositions[run.recordID] = index
            if run.string("parent").isEmpty {
                rootPositions.append(index)
            } else {
                agents.append(run.recordID)
            }
        }
    }
}

/// The service remains authoritative for all run state. Navigation and
/// drafts are local to the interface.
@MainActor final class HelixSession: ObservableObject {
    let transport = Transport()
    /// The last snapshot changed nothing but events.
    private var streamed = false
    /// A preview only appends text to rows the transcript already has.
    private var appendingText = false
    /// What a reply says has not changed, so that nothing compares it, and the only
    /// records that did. For the next snapshot.
    private var carried: Set<String> = [], revised: [HelixObject]?
    private(set) var snapshot: HelixObject = [:] {
        willSet {
            // Inspectors and status labels observe event metadata. Only the
            // transcript needs an update while the same row grows.
            if appendingText && !HelixPerf.publishAll {
                streamed = true
                return
            }
            streamed = Self.onlyEvents(change: snapshot, to: newValue, besides: carried)
            if streamed { HelixStream.shared.objectWillChange.send() } else { objectWillChange.send() }
        }
        didSet {
            let began = HelixPerf.mark()
            defer {
                HelixPerf.end("derive", began)
                let revised = revised
                (carried, self.revised, appendingText) = ([], nil, false)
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
    @Published private(set) var page: HelixPage = .home {
        didSet {
            if page == .scheduled { scheduleState.receive(snapshot) }
            else if oldValue == .scheduled { scheduleState = PlannerViewState() }
        }
    }
    private(set) var scheduleState = PlannerViewState()
    @Published private(set) var lastThread: String?
    @Published private(set) var offline: String?
    @Published private(set) var stopped = false {
        didSet { if stopped { HelixIntents.sessionChanged.send() } }
    }
    @Published private(set) var loadingEarlier = false
    @Published private(set) var loadingLater = false
    @Published private var passage: HelixPassage? {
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
    private var activityVisible: Bool { !settingsOpen && current && activityPanel != nil && (!narrow || activityRequested) }
    var shownPanel: HelixInspector? { settingsOpen ? nil : inspector ?? (activityVisible ? activityPanel : nil) }
    var activityPresented: Bool { activityVisible && inspector == nil }

    func closeActivity() {
        activityRequested = false
        activityPanel = nil
    }

    func showActivity(_ item: HelixActivityItem? = nil) {
        closeSettings()
        inspector = nil
        activityRequested = true
        activityPanel = item.map(HelixInspector.activity) ?? .activityList
        remember(.activity)
    }

    // MARK: The panel's tabs

    private var projectID: String { thread?.string("project") ?? "" }
    /// A tab that a visit to a chat restores is not a choice.
    private var restoringTab = false

    /// Changes appears only where there is a project to change.
    var panelTabs: [HelixPanelTab] { HelixLayout.shared.shownTabs.filter { $0 != .changes || !projectID.isEmpty } }
    var panelTab: HelixPanelTab? { threadID == nil ? nil : shownPanel?.tab(in: projectID) }

    private func remember(_ tab: HelixPanelTab) {
        guard !restoringTab, let threadID else { return }
        HelixLayout.shared.remember(tab, in: threadID)
    }

    func openTab(_ tab: HelixPanelTab) {
        switch tab {
        case .activity: showActivity()
        case .changes: inspector = .changes(projectID)
        case .memory: inspector = .memory(.current)
        }
    }

    /// The tab this chat showed last, or the first one.
    private var usualTab: HelixPanelTab {
        let tabs = panelTabs
        if let id = threadID, let tab = HelixLayout.shared.tab(in: id), tabs.contains(tab) { return tab }
        return tabs.first ?? .activity
    }

    func openPanel() {
        restoringTab = true
        defer { restoringTab = false }
        // Under an open browser there is room for Activity only.
        openTab(HelixBrowserBroker.shared.isPresented ? .activity : usualTab)
        // Nothing waits below, or it would appear when this tab closes.
        if inspector != nil { activityPanel = nil }
    }

    /// The tab that the browser took the place of.
    var coveredPanel: HelixPanelTab?

    /// Opening the browser can report itself twice; the first report still
    /// sees the tab.
    func coverPanel() {
        if coveredPanel == nil { coveredPanel = panelTab }
        inspector = nil
    }

    /// The panel returns when the browser closes. Activity may have stood in
    /// for another tab below it.
    func uncoverPanel(wide: Bool) {
        defer { coveredPanel = nil }
        // Without a chat there is nothing to show, and an agent opened below
        // the browser is newer than the covered tab.
        guard let coveredPanel, wide, threadID != nil, !settingsOpen, inspector == nil,
              activityPanel?.isActivityDetail != true,
              shownPanel == nil || coveredPanel != .activity else { return }
        openPanel()
    }

    /// The changes on show belonged to the project this chat has just left.
    func leftProject(_ old: String) {
        guard case .changes(let id) = inspector, id == old else { return }
        inspector = nil
        openPanel()
    }

    func closePanel() {
        inspector = nil
        closeActivity()
    }

    func showUsage() {
        guard current, dialog == nil else { return }
        closeSettings()
        dialog = .usage
    }

    @Published var dialog: HelixDialog?
    @Published var rewindTarget: HelixRewindTarget?
    @Published var rewindReport: HelixRewindReport?
    @Published var turnUndoProblem: String?
    @Published var sidebar = true
    @Published var browserExpanded = false
    enum SidebarRequest { case search, archive, toggleArchive }
    @Published var sidebarRequest: SidebarRequest?
    @Published var controlsInset: CGFloat = 0
    private let pastes = HelixPastedFiles()
    let appearance = HelixAppearance()
    private var appearanceSync: HelixAppearanceSync?
    private var savingAppearance = false

    func observeAppearance(defaults: UserDefaults?) {
        let sync = HelixAppearanceSync(appearance, defaults: defaults)
        sync.changed = { [weak self] in self?.saveAppearance() }
        appearanceSync = sync
    }

    // Serialize rapid selections. A concurrent config edit returns its new
    // revision so only the outstanding local fields need another write.
    private func saveAppearance() {
        guard !savingAppearance, connected, !restarting, let sync = appearanceSync else { return }
        savingAppearance = true
        Task {
            defer { savingAppearance = false }
            do {
                while connected, !restarting, let patch = sync.nextUpdate() {
                    let base = patch.number("revision")
                    guard let result = try await transport.send("appearance.set", patch) as? HelixObject,
                          result["revision"] is NSNumber, result.number("revision") != base
                    else { throw CocoaError(.coderReadCorrupt) }
                    sync.receive(result, replyTo: base)
                }
            } catch {
                if connected, !restarting, !working.contains("stop") {
                    failure = "Helix couldn’t sync your appearance settings. " + error.localizedDescription
                }
            }
        }
    }

    var typography: HelixTypography {
        get { appearance.typography }
        set { appearance.typography = newValue }
    }
    @Published var locating: String?
    @Published var working = Set<String>()

    @Published private(set) var update: HelixObject = [:]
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
    private var drafts: [String: HelixDraft] = [:]
    var diffNotes: [HelixDiffScope: HelixDiffNotes] = [:]
    let quick = HelixQuickEntryState()
    private var openDrafts: [HelixDraft] { Array(drafts.values) + [quick.draft] }
    @Published private var pendingChats: [String: HelixObject] = [:]
    private var pendingStates: [String: HelixObject] = [:]
    private var savingStates = Set<String>()
    private var following = false
    private var subscribedThread: String?
    private var subscription: Task<Void, Never>?
    private var retry: Task<Void, Never>?
    private var retryDelay = 40
    private var generation = 0
    private var fetched = false
    private var refreshing = false
    /// While a read is in flight, remember the strongest pending request.
    private var refreshAgain: Bool?
    private var knownQuestions: Set<String> = []
    private var cursor: Int64?
    /// The snapshot that `projects` and `threads` reflect. Unlike `cursor`, it
    /// stays valid when another chat is opened.
    private var listCursor: Int64?
    private var selectionFile: URL { Transport.root.appendingPathComponent("selected-thread") }

    deinit {
        subscription?.cancel()
        retry?.cancel()
    }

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
    /// Relative links, file search and the terminal share the chat’s working folder.
    /// Only the primary folder follows a chat worktree.
    var workspaceRoots: [String] {
        if let project {
            let primary: String
            if let worktree {
                primary = worktree.cwd
            } else if project.flag("copy") {
                primary = (active?["cwd"] as? String) ?? HelixLocalFolder.project(project.recordID)?.path ?? project.string("path")
            } else {
                primary = project.string("path")
            }
            return ([primary] + project.strings("folders")).filter { $0.hasPrefix("/") }
        }
        guard let thread, standalone, let local = HelixLocalFolder.chat(thread) else { return [] }
        return [local.path]
    }

    var current: Bool { composingNewChat || threadID != nil && snapshot.string("thread") == threadID }
    var hasEarlier: Bool { current && !composingNewChat && snapshot.flag("has_earlier") }
    var runs: [HelixObject] { current && !composingNewChat ? currentRuns : [] }
    /// What the transcript shows: a passage while one is open, else the latest activity.
    var reading: HelixPassage? { current && passage?.thread == threadID ? passage : nil }
    var shownEvents: [HelixObject] { reading?.events ?? events }
    /// Messages of a partly loaded turn that are older than `events`.
    var keptEvents: [HelixObject] {
        if let reading { return reading.earlier ? reading.kept : [] }
        return hasEarlier ? snapshot.rows("kept") : []
    }
    var shownArtifacts: [HelixObject] { reading?.artifacts ?? snapshot.rows("artifacts") }
    var showsEarlier: Bool { reading?.earlier ?? hasEarlier }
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
    var selectedModel: HelixObject {
        let choice = active?.string("model") ?? threadID.flatMap { drafts[$0]?.model } ?? ""
        return catalogModel(choice)
    }

    private func catalogModel(_ choice: String) -> HelixObject {
        let slug = choice.isEmpty ? provider.string("model", "gpt-6.3-astra") : choice
        if let row = provider.rows("models").first(where: { $0.string("slug") == slug }) {
            return row
        }
        // Keep the original selection visible if a catalog refresh removed it.
        // Only the user can switch to another model.
        return ["slug": slug, "display_name": HelixFormat.modelName(slug == "gpt-6.3-astra" ? "GPT-6.3 Astra" : slug),
                "effort_levels": [String](), "persistent_available": false, "unavailable": true]
    }

    /// The plan decides what the picker offers. Without an answer it keeps the
    /// last known models, so a failure needs no message.
    func refreshModels() {
        guard connected, provider.flag("connected"), let account = provider["account"] as? String else { return }
        Task { if (try? await transport.send("provider.refresh", ["account": account])) != nil { reload() } }
    }

    /// A speed costs more, so one that left the picker never returns by itself.
    private func dropSpeed(_ draft: HelixDraft, for model: HelixObject) {
        guard !draft.speed.isEmpty, !HelixSpeed.offered(by: model).contains(where: { $0.id == draft.speed }) else { return }
        draft.speed = ""
        draft.speedReset = true
    }

    func selectModel(_ slug: String) {
        guard let id = threadID, current, active == nil, !otherAccount else { return }
        selectModel(slug, in: draft(id))
    }

    private func selectModel(_ slug: String, in draft: HelixDraft) {
        guard !draft.sending, slug != catalogModel(draft.model).string("slug"),
              let model = provider.rows("models").first(where: { $0.string("slug") == slug }) else { return }
        let supported = draft.mode == "persistent"
            ? model["persistent_available"] as? Bool != false
            : model.strings("effort_levels").contains(draft.effort)
        if !supported { draft.effort = "" }
        draft.speedReset = false
        dropSpeed(draft, for: model)
        draft.model = slug
    }

    var hasModel: Bool { provider.flag("connected") && !selectedModel.flag("unavailable") }
    var needsModelSelection: Bool {
        !otherAccount && !hasModel && provider.flag("connected") && provider.flag("plan_enabled")
            && !provider.flag("usage_limited") && !provider.rows("models").isEmpty
    }
    var boundAccount: String? {
        runs.first { $0.string("parent").isEmpty }?["account"] as? String
    }
    var otherAccount: Bool { boundAccount.map { $0 != provider.string("account") } ?? false }
    var canStart: Bool {
        !otherAccount && hasModel && provider.flag("plan_enabled") && !provider.flag("usage_limited")
    }
    var starting: Bool { snapshot.isEmpty && offline == nil && !stopped }

    func draft(_ id: String) -> HelixDraft {
        if let saved = drafts[id] { return saved }
        let draft = HelixDraft()
        if id == threadID, current { loadSelection(draft) }
        drafts[id] = draft
        return draft
    }

    // The title bar or a pending question can create the draft before this
    // chat's first snapshot. Later snapshots must preserve deliberate edits.
    private func loadSelection(_ draft: HelixDraft) {
        guard !draft.selectionLoaded else { return }
        draft.selectionLoaded = true
        if let last = runs.last(where: { $0.string("parent").isEmpty }) {
            draft.model = last.string("model")
            draft.effort = last.string("mode") == "persistent" ? "persistent" : last.string("effort")
            draft.speed = last.string("speed")
        }
    }

    /// The cursor and the delta marks differ in every reply and are read by no view.
    private static func onlyEvents(change old: HelixObject, to new: HelixObject, besides carried: Set<String>) -> Bool {
        let unread: Set<String> = ["events", "cursor", "bytes", "events_after", "runs_after", "lists_after"]
        return !HelixPerf.publishAll && !old.isEmpty && Set(old.keys).union(new.keys).subtracting(unread).subtracting(carried)
            .allSatisfy { old[$0] as? NSObject == new[$0] as? NSObject }
    }

    func start() {
        connectWorkspace()
        stopListening()
        following = true
        generation += 1
        cursor = nil
        listCursor = nil
        updateHealthy = false
        stopped = false
        offline = nil
        refreshMenu()
        transport.start()
        Task { await refresh(force: true) }
    }

    private func stopListening() {
        subscription?.cancel()
        subscription = nil
        retry?.cancel()
        retry = nil
        following = false
    }

    /// Open after the first snapshot and update health handshake. A change
    /// during connection setup is detected by the initial cursor comparison.
    private func listen() {
        guard following, !stopped, !restarting, connected, cursor != nil,
              subscription == nil || subscribedThread != threadID else { return }
        retry?.cancel()
        retry = nil
        subscription?.cancel()
        subscribedThread = threadID
        let instance = snapshot.number("instance")
        subscription = Task { [weak self, transport, threadID] in
            do {
                try await transport.subscribe(thread: threadID) { [weak self] frames in
                    guard let self, self.threadID == threadID else { throw CancellationError() }
                    await self.receive(frames, for: threadID, from: instance)
                }
            } catch {
                guard !Task.isCancelled else { return }
                self?.reconnect()
            }
        }
    }

    private func reconnect() {
        guard following, !stopped, !restarting else { return }
        subscription?.cancel()
        subscription = nil
        generation += 1
        updateHealthy = false
        cursor = nil
        listCursor = nil
        retry?.cancel()
        // Only a lost connection backs off. A healthy idle socket never wakes.
        let delay = retryDelay
        retryDelay = min(2000, delay * 2)
        retry = Task { [weak self] in
            do { try await Task.sleep(for: .milliseconds(delay)) } catch { return }
            await self?.refresh(force: true)
        }
    }

    private func receive(_ frames: [HelixPush], for thread: String?, from instance: Int64) async {
        guard snapshot.number("instance") == instance else { return reconnect() }
        var refreshWindow = false, full = false
        for frame in frames {
            switch frame {
            case let .ready(service, at):
                guard service == instance else { return reconnect() }
                retryDelay = 40
                full = cursor != at
            case let .changed(at):
                if at > (cursor ?? 0) { refreshWindow = true }
            case let .checkpoint(at, _, run, _) where at > (cursor ?? 0):
                // An agent has a separately paged transcript. Only an open
                // detail view needs its timeline, including events off this page.
                if activityPresented, case let .activity(item) = activityPanel,
                   item.kind == .subagent, item.run == run { refreshWindow = true }
            case .clock: full = true
            default: break
            }
        }
        if full || refreshWindow { await refresh(force: full) }
        let edits = await HelixStream.preview(frames) {
            guard !Task.isCancelled, let cursor, threadID == thread, current, !composingNewChat,
                  snapshot.number("instance") == instance else { return nil }
            return (events, cursor)
        } resync: {
            await refresh(force: true)
        }
        guard let edits, !edits.revised.isEmpty else { return }
        appendingText = true
        revised = edits.revised
        snapshot["events"] = edits.events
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
            listen()
            return
        }
        Task { await refresh() }
    }

    /// Never apply a reply to a thread selected after the request was sent.
    func refresh(force: Bool = false) async {
        guard !stopped && !restarting else { return }
        guard !refreshing else { refreshAgain = force || refreshAgain == true; return }
        refreshing = true
        defer {
            refreshing = false
            if let force = refreshAgain {
                refreshAgain = nil
                Task { await refresh(force: force) }
            } else {
                listen()
            }
        }
        let requestGeneration = generation
        let args = snapshotArguments(force: force)
        do {
            // A thread switch cancels its subscription, but this reply can
            // carry the only install handoff. Finish the read independently.
            let value = try await Task { try await transport.send("snapshot", args) }.value
            guard !stopped, let next = value as? HelixObject else { return }
            // A concurrent page switch can invalidate the transcript, but the
            // verified installer hands off to this process exactly once.
            if next.object("update").string("status") == "installing" {
                receiveUpdate(next.object("update"))
                return
            }
            let wasConnected = connected
            guard requestGeneration == generation,
                  try take(next, args: args, force: force) else { return }
            if !wasConnected || !updateHealthy { HelixIntents.sessionChanged.send() }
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
            offline = error.localizedDescription
            refreshMenu()
            reconnect()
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
        // A command can also request a full window while the subscription
        // stays open. Preserve only previews from this exact service and chat.
        if subscription != nil, current, threadID == next.string("thread"),
           next.number("instance") == snapshot.number("instance") {
            var rows = next.rows("events")
            for index in rows.indices where rows[index].object("data").flag("streaming") {
                let event = rows[index]
                if let preview = events.last(where: { $0.number("id") == event.number("id") }) {
                    rows[index] = HelixStream.reconcile(event, with: preview)
                }
            }
            next["events"] = rows
        }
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
                  let merged = merge(next.rows("events"), after: boundary) else {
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
                next["artifacts"] = artifacts(snapshot, adding: next)
                    .filter { visible.contains($0.string("artifact_id")) }
            }
        } else if current, threadID == next.string("thread"), next.flag("has_earlier"),
                  next.number("instance") == snapshot.number("instance"),
                  let first = next.rows("events").first?.number("id") {
            // Only retain a prefix if the pages have a known shared event.
            // A connection gap larger than a page must not hide a hole.
            let previous = events
            if let overlap = previous.firstIndex(where: { $0.number("id") == first }) {
                next["events"] = Array(previous.prefix(overlap)) + next.rows("events")
                next["kept"] = snapshot.rows("kept")
                next["artifacts"] = artifacts(snapshot, adding: next)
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
                next["runs"] = mergeRuns(next.rows("runs"))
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
            next["kept"] = kept(next.rows("kept") + merged.dropLast(pageSize), of: next.rows("runs"),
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

    // Service rows are in insertion order. An existing run keeps its slot,
    // including late usage updates after completion. Index each ID once.
    private func mergeRuns(_ delta: [HelixObject]) -> [HelixObject] {
        guard !delta.isEmpty else { return currentRuns }
        var result = currentRuns
        for run in delta {
            if let index = runPositions[run.recordID] {
                result[index] = run
            } else {
                result.append(run)
            }
        }
        return result
    }

    /// Streams can revise earlier events as well as append events. A delta
    /// with the wrong boundary must never be applied to a different history.
    private func merge(_ delta: [HelixObject], after boundary: Int64) -> [HelixObject]? {
        var events = self.events
        guard events.last?.number("id") == boundary else { return nil }
        for event in delta {
            let id = event.number("id")
            // An edit to an unloaded event will arrive in its own page.
            if hasEarlier, let first = events.first, id < first.number("id") { continue }
            if id > boundary {
                guard id > (events.last?.number("id") ?? 0) else { return nil }
                events.append(event)
            } else {
                guard let index = events.lastIndex(where: { $0.number("id") == id }) else { return nil }
                events[index] = event
            }
        }
        return events
    }

    /// What a turn keeps when its steps are paged out: the records the service
    /// sends with a later page of it. Late job receipts can interleave turns.
    private func kept(_ records: [HelixObject], of runs: [HelixObject], in window: [HelixObject]) -> [HelixObject] {
        let byID = Dictionary(runs.map { ($0.recordID, $0) }) { $1 }
        func turn(_ run: String) -> String {
            guard let record = byID[run], !record.string("parent").isEmpty else { return run }
            return record.string("root_run", record.string("parent"))
        }
        var turns = Set(window.map { turn($0.string("run")) })
        if let latest = runs.last(where: { $0.string("parent").isEmpty }) { turns.insert(latest.recordID) }
        return records.filter { event in
            let run = event.string("run")
            guard turns.contains(turn(run)) else { return false }
            switch event.string("kind") {
            case "ask", "artifact", "error": return true
            case "user", "answer", "assistant": return turn(run) == run
            default: return false
            }
        }
    }

    /// Keep each record once, and only while it is older than the window.
    private func kept(_ records: [HelixObject], below events: [HelixObject]) -> [HelixObject] {
        let first = events.first?.number("id") ?? 0
        let unique = Dictionary(records.map { ($0.number("id"), $0) }) { $1 }
        return unique.keys.filter { $0 < first }.sorted().compactMap { unique[$0] }
    }

    /// A changed view keeps its place. Its order is the order it was shown in.
    private func artifacts(_ old: HelixObject, adding fresh: HelixObject) -> [HelixObject] {
        var result: [HelixObject] = []
        var places: [String: Int] = [:]
        for view in old.rows("artifacts") + fresh.rows("artifacts") {
            let id = view.string("artifact_id")
            if let place = places[id] {
                result[place] = view
            } else {
                places[id] = result.count
                result.append(view)
            }
        }
        return result
    }

    #if HELIX_UI_TESTING
    /// Output that arrives at the exact moment a check needs it.
    func append(_ event: HelixObject) { snapshot["events"] = events + [event] }
    func replace(_ event: HelixObject) {
        snapshot["events"] = events.map { $0.number("id") == event.number("id") ? event : $0 }
    }
    #endif

    func prependActivity() async {
        guard let id = threadID else { return }
        let draft = draft(id)
        draft.pinned = false
        let shown = Set(HelixRow.make(self, expanded: draft.expanded).map(\.id))
        guard let previous = shownEvents.first?.number("id") else { return }
        // A page can hold nothing but steps of a closed turn. Go on until one
        // has something older to show, though not through a whole huge turn at
        // one click. Following the end again or leaving the chat stops it.
        var pages = 0
        while pages < 10, await loadEarlier(), !draft.pinned, threadID == id {
            pages += 1
            let rows = HelixRow.make(self, expanded: draft.expanded)
            // New output can arrive meanwhile. Only rows above what was here count.
            let end = rows.lastIndex { shown.contains($0.id) } ?? rows.endIndex
            let older = rows[..<end].contains { !shown.contains($0.id) && $0.record.number("id") < previous }
            if showsEarlier && !older && pages < 10 { continue }
            // The list holds what the reader sees while the page comes in above it.
            return
        }
    }

    /// A snapshot may have advanced the tail while this page was loading.
    /// Always join against the current head, never a saved snapshot.
    @discardableResult
    func loadEarlier() async -> Bool {
        guard let id = threadID, connected, showsEarlier, !loadingEarlier, !restarting,
              let before = shownEvents.first?.number("id") else { return false }
        loadingEarlier = true
        defer { loadingEarlier = false }
        do {
            let response = try await transport.send("history.before", ["thread": id, "before": before])
            guard !Task.isCancelled, current, threadID == id, !stopped, !restarting,
                  shownEvents.first?.number("id") == before else { return false }
            let page = try HelixPassage.page(response, of: id, before: before, flag: "has_earlier")
            let older = (response as? HelixObject)?.rows("kept") ?? []
            if var part = reading {
                part.events = page.events + part.events
                part.artifacts = artifacts(["artifacts": page.artifacts], adding: ["artifacts": part.artifacts])
                part.kept = kept(older + part.kept, below: part.events)
                part.earlier = page.more
                passage = part
                return true
            }
            var next = snapshot
            let events = page.events + self.events
            next["kept"] = kept(older + snapshot.rows("kept"), below: events)
            next["events"] = events
            next["artifacts"] = artifacts(["artifacts": page.artifacts], adding: snapshot)
            next["has_earlier"] = page.more
            snapshot = next
            return true
        } catch {
            if !Task.isCancelled, threadID == id, !stopped, !restarting { failure = error.localizedDescription }
            return false
        }
    }

    /// Open a message found by a search, however far back it is.
    func openMessage(_ event: Int64, in thread: String) async {
        let row = "message-\(event)"
        let from = page
        func holds(_ events: [HelixObject]) -> Bool { events.contains { $0.number("id") == event } }
        if threadID != thread || !current || !holds(shownEvents) {
            if threadID == thread, current, holds(events) {
                passage = nil
            } else {
                do {
                    let response = try await transport.send("history.around", ["thread": thread, "event": event])
                    // The user may have gone elsewhere in the meantime.
                    guard page == from, !stopped, !restarting else { return }
                    let part = try HelixPassage.page(response, of: thread, flag: "has_earlier")
                    guard holds(part.events) else { throw CocoaError(.coderReadCorrupt) }
                    passage = HelixPassage(thread: thread, events: part.events, artifacts: part.artifacts,
                                           kept: (response as? HelixObject)?.rows("kept") ?? [], earlier: part.more)
                    joinPassage()
                } catch {
                    if page == from { failure = error.localizedDescription }
                    return
                }
            }
        }
        draft(thread).pinned = false
        show(.chat(thread), row: row)
    }

    func loadLater() async {
        guard let part = reading, connected, !loadingLater, !restarting,
              let after = part.events.last?.number("id") else { return }
        loadingLater = true
        defer { loadingLater = false }
        do {
            let response = try await transport.send("history.after", ["thread": part.thread, "after": after])
            guard !Task.isCancelled, !stopped, !restarting, var part = reading,
                  part.events.last?.number("id") == after else { return }
            let page = try HelixPassage.page(response, of: part.thread, after: after, flag: "has_later")
            part.events += page.events
            part.artifacts += page.artifacts
            passage = part
            joinPassage()
            // The live chat lays its rows out anew, so return to the place read.
            if passage == nil, threadID == part.thread, let draft = drafts[part.thread], !draft.pinned {
                locating = draft.visibleRow
            }
            markViewed()
        } catch {
            if !Task.isCancelled, threadID == part.thread, !stopped, !restarting { failure = error.localizedDescription }
        }
    }

    func leavePassage() {
        passage = nil
        markViewed()
    }

    /// Take over changes to loaded events and views. New events stay out: they
    /// may not follow the last one here.
    private func revisePassage(_ fresh: HelixObject) {
        guard var part = passage, part.thread == fresh.string("thread") else { return }
        let events = Dictionary(fresh.rows("events").map { ($0.number("id"), $0) }) { $1 }
        let views = Dictionary(fresh.rows("artifacts").map { ($0.string("artifact_id"), $0) }) { $1 }
        var changed = false
        for index in part.events.indices {
            guard let event = events[part.events[index].number("id")] else { continue }
            part.events[index] = event
            changed = true
        }
        for index in part.kept.indices {
            guard let event = events[part.kept[index].number("id")] else { continue }
            part.kept[index] = event
            changed = true
        }
        for index in part.artifacts.indices {
            guard let view = views[part.artifacts[index].string("artifact_id")] else { continue }
            part.artifacts[index] = view
            changed = true
        }
        if changed { passage = part }
    }

    /// Pages are continuous, so a shared event leaves no hole between them.
    private func joinPassage() {
        guard let part = reading else { return }
        // Its turns may have been moved out of the chat by a rewind.
        guard part.events.contains(where: { runPositions[$0.string("run")] != nil }) else {
            passage = nil
            return
        }
        guard let first = events.first?.number("id"), let last = part.events.last?.number("id"), last >= first else { return }
        let older = part.events.filter { $0.number("id") < first }
        if !older.isEmpty {
            var next = snapshot
            next["kept"] = kept(part.kept + snapshot.rows("kept"), below: older)
            next["events"] = older + events
            next["artifacts"] = artifacts(["artifacts": part.artifacts], adding: snapshot)
            next["has_earlier"] = part.earlier
            snapshot = next
        }
        let pinned = drafts[part.thread]?.pinned ?? true
        passage = nil
        drafts[part.thread]?.pinned = pinned
    }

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
        if let preferences = new["appearance"] as? HelixObject { appearanceSync?.receive(preferences) }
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
            loadSelection(draft)
            if !draft.speed.isEmpty, !otherAccount, hasModel { dropSpeed(draft, for: selectedModel) }
        }
        if !quick.draft.speed.isEmpty, !quickEntryModel.flag("unavailable") {
            dropSpeed(quick.draft, for: quickEntryModel)
        }
        collectPastes()
        markViewed()
        refreshMenu()
    }

    /// An archived chat opens only when it is asked for.
    private var latestChat: String? {
        threads.first { !HelixArchive.shared.contains($0) }?.recordID
    }

    /// Puts a chat away. The open one gives way to a new chat, as nothing in
    /// the list would show where the user is.
    @discardableResult
    func archive(_ thread: HelixObject) -> Bool {
        let id = thread.recordID, open = page == .chat(id)
        // A row can hold an older copy, without the chat's last task.
        guard let thread = threads.first(where: { $0.recordID == id }), !thread.isActive else { return false }
        guard HelixArchive.shared.add(thread, open: open, among: threads) else {
            failure = "Helix couldn’t save the archive. Nothing was changed."
            return false
        }
        if lastThread == id, !open || connected { lastThread = nil }
        if open, connected { newChat() }
        return true
    }

    func unarchive(_ chats: [String], open: String? = nil) {
        guard HelixArchive.shared.remove(chats) else {
            failure = "Helix couldn’t save the archive. Nothing was changed."
            return
        }
        if let open, threads.contains(where: { $0.recordID == open }) { show(.chat(open)) }
    }

    func showChat() {
        if let id = lastThread ?? latestChat {
            // Coming back from Settings returns to the page they covered.
            if settingsOpen, reading?.thread == id {
                closeSettings()
                openWindow()
                return
            }
            show(.chat(id))
        } else {
            show(.home)
        }
    }

    func showSidebar(_ request: SidebarRequest) {
        // Quick Open restores focus before the sidebar can take it.
        if HelixQuickOpenState.shared.presented {
            HelixQuickOpenState.shared.close { self.showSidebar(request) }
            return
        }
        let showingChats = sidebar && !settingsOpen
        closeSettings()
        openWindow()
        sidebar = true
        sidebarRequest = request == .toggleArchive && !showingChats ? .archive : request
    }

    func customizeSidebar() {
        closeSettings()
        openWindow()
        sidebar = true
        HelixLayout.shared.editing = true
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
            subscription?.cancel()
            subscription = nil
            listCursor = nil
            page = target
            if open, threadID != nil { openPanel() }
            reloadNow()
        }
        openWindow()
        markViewed()
    }

    func showRun(_ id: String) {
        request("run.thread", ["run": id]) { result in
            if let thread = (result as? HelixObject)?["thread"] as? String {
                self.show(.chat(thread), row: "run-" + id)
            }
        }
    }

    func showNextPendingChat() {
        // Follow the sidebar order even when the Needs You section is hidden.
        let pending = threads.lazy.map(\.recordID).filter(pendingThreadIDs.contains)
        guard let first = pending.first else { return }
        let next = pending.drop(while: { [threadID] in $0 != threadID }).dropFirst().first ?? first
        if let question = preferredQuestion(in: next) { showQuestion(question) }
        else { show(.chat(next)) }
    }

    func showQuestion(_ question: HelixObject) {
        showQuestion(question.recordID, in: question.string("thread"))
    }

    func showQuestion(_ id: String, in thread: String) {
        let draft = draft(thread)
        draft.questionID = id
        draft.foldedRequests.remove(id)
        draft.questionFocus = UUID()
        show(.chat(thread))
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

    private static func localChat(id: String, project: String?) -> HelixObject {
        ["id": id, "title": "New Chat", "project": project as Any? ?? NSNull(),
         "standalone": project == nil, "can_assign": true, "status": "idle"]
    }

    /// An unsent chat without a project under a chosen ID, leaving other drafts alone.
    func openBlankChat(_ id: String) {
        pendingChats[id] = Self.localChat(id: id, project: nil)
        show(.chat(id))
    }

    /// A draft can own a checkout before the service has a conversation for it.
    /// Never let a delayed create or remove response retarget the current chat.
    func setWorktree(_ tree: HelixWorktree?, for id: String, project: String, replacing previous: String?) {
        if var draft = pendingChats[id], draft.string("project") == project,
           (draft["worktree"] as? HelixObject)?.recordID == previous {
            draft["worktree"] = tree?.record
            pendingChats[id] = draft
        }
        // Saved chats get the binding from the service's next list response.
        listCursor = nil
        reload()
    }

    /// A checkout survives even if the app quit before the first message.
    func showWorktree(_ tree: HelixWorktree, draft: Bool) {
        guard let id = tree.thread, projects.contains(where: { $0.recordID == tree.project }) else { return }
        if let saved = threads.first(where: { $0.recordID == id }) {
            guard saved.object("worktree").recordID == tree.id else { reload(); return }
        } else {
            guard draft, UUID(uuidString: id)?.uuidString.lowercased() == id else { reload(); return }
            var record = pendingChats[id] ?? Self.localChat(id: id, project: tree.project)
            guard record.string("project") == tree.project,
                  record["worktree"] == nil || record.object("worktree").recordID == tree.id else { return }
            record["worktree"] = tree.record
            pendingChats[id] = record
        }
        dialog = nil
        show(.chat(id))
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

    func newChat(in project: String? = nil, section: String? = nil) {
        guard connected else { openWindow(); return }
        // Reopen the unsent draft for this destination. A Git worktree is
        // an explicit choice, never the implied target of a new project chat.
        // A named section still reopens its own draft.
        let drafts = pendingChats.filter { section != nil || $0.value["worktree"] == nil }.map { id, chat in
            (id: id, project: chat["project"] as? String, section: HelixSections.shared.section(of: id))
        }
        let match = section != nil ? drafts.first { $0.section == section }
            : drafts.first { $0.project == project && $0.section == nil }
                ?? drafts.first { project != nil && $0.project == project }
        if let id = match?.id {
            show(.chat(id))
            draft(id).focus += 1
            return
        }
        let id = UUID().uuidString.lowercased()
        if section != nil, !HelixSections.shared.assign(id, to: section) {
            failure = "Helix couldn’t save your sections. The new chat will appear in Chats."
        }
        pendingChats[id] = Self.localChat(id: id, project: project)
        show(.chat(id))
    }

    func assignProject(_ id: String?, to threadID: String) {
        guard self.threadID == threadID, canAssignProject, !draft(threadID).sending, let thread else { return }
        let old = thread["project"] as? String
        guard old != id else { return }
        if composingNewChat {
            pendingChats[threadID] = Self.localChat(id: threadID, project: id)
            return
        }
        let args: HelixObject = [
            "thread": threadID, "project": id as Any? ?? NSNull(), "from_project": old as Any? ?? NSNull()
        ]
        request("thread.assign", args, key: "assign-" + threadID) { result in
            if let updated = result as? HelixObject, updated["project"] != nil,
               updated.recordID == threadID, let index = self.threads.firstIndex(where: { $0.recordID == threadID }) {
                var threads = self.threads
                threads[index].merge(updated) { _, fresh in fresh }
                // This reply can be older than the row it replaces.
                self.listCursor = nil
                self.snapshot["threads"] = threads
            }
        }
    }

    func newProject(name: String, path: String?, folders: [String] = [], forChat thread: String? = nil) {
        var args: HelixObject = ["name": name, "folders": folders]
        if let path { args["path"] = path }
        request("project.create", args, key: "newProject") { value in
            if let id = (value as? HelixObject)?["id"] as? String {
                self.dialog = nil
                if let thread {
                    self.assignProject(id, to: thread)
                } else {
                    self.newChat(in: id)
                }
            }
        }
    }

    func runAction(_ command: String, id: String) {
        request(command, ["run": id], key: "control-" + id)
    }

    func stopTask(_ run: HelixObject) {
        guard current, active?.recordID == run.recordID else { return }
        runAction("cancel", id: run.recordID)
        let broker = HelixBrowserBroker.shared
        if let owner = broker.controlOwner, runs.contains(where: { $0.recordID == owner }) {
            broker.cancel(owner: owner)
        }
    }

    /// Stops one agent and anything it started. Its edits stay in the project.
    func stopAgent(_ item: HelixActivityItem) {
        guard item.kind == .subagent, item.active, let run = runs.first(where: {
            $0.recordID == item.run && !$0.string("parent").isEmpty && $0.isActive
        }) else { return }
        runAction("cancel", id: run.recordID)
    }

    func stopCommand(_ item: HelixActivityItem) {
        guard item.kind == .command, connected, let live = snapshot.rows("background_commands").first(where: {
            $0.recordID == item.id && $0.flag("controllable")
        }) else { return }
        request("job.control", ["run": live.string("run"), "job": live.recordID, "signal": "TERM"],
                key: "control-" + live.recordID)
    }

    func wake(_ run: HelixObject) {
        if run.string("status") == "paused" { runAction("resume", id: run.recordID); return }
        request("wake", ["run": run.recordID, "account": run.string("account"),
                         "revision": run.number("revision"), "wait_id": run.number("wait_id")],
                key: "control-" + run.recordID)
    }

    func attachPaste(_ data: Data, to draft: HelixDraft, failed: ((String) -> Void)? = nil) {
        let failed = failed ?? { self.failure = $0 }
        guard !draft.sending, !restarting else { return }
        draft.pendingPaste += 1
        let id = draft.reservePaste()
        Task {
            defer { draft.pendingPaste -= 1 }
            do {
                let url = try await pastes.save(data)
                draft.finishPaste(id, url: url)
                return
            } catch let error as CocoaError where error.code == .fileReadTooLarge {
                failed("Paste an image up to 12 MB.")
            } catch {
                failed("Couldn’t paste the image. " + error.localizedDescription)
            }
            draft.removeAttachment(id)
        }
    }

    private func collectPastes() {
        guard let queued = snapshot["pending_pastes"] as? [String],
              working.isEmpty, !openDrafts.contains(where: { $0.pendingPaste > 0 || $0.sending }) else { return }
        pastes.collect(keeping: Set(queued).union(openDrafts.flatMap(\.files)))
    }

    func removeAttachment(_ path: String, from draft: HelixDraft) {
        guard !draft.sending, let file = draft.attachments.first(where: { $0.path == path }) else { return }
        draft.removeAttachment(file.id)
        reload()
    }

    private func pendingMessage(_ item: HelixObject) -> HelixObject? {
        guard let run = active, run.recordID == item.string("run"),
              run.number("revision") == item.number("revision"), run.string("account") == item.string("account"),
              item.string("status") != "accepted" else { return nil }
        return ["id": item.recordID, "run": run.recordID, "revision": run.number("revision"), "account": run.string("account")]
    }

    func sendNow(_ item: HelixObject) {
        guard var args = pendingMessage(item) else { return }
        args["delivery"] = HelixDelivery.nextSafe.rawValue
        request("followup.edit", args, key: item.recordID)
    }

    func retract(_ item: HelixObject) {
        guard let id = threadID, let args = pendingMessage(item) else { return }
        request("followup.retract", args, key: item.recordID) { reply in
            let draft = self.draft(id)
            // Prefer the latest edit. A repeated receipt can contain just the ID.
            let message = (reply as? HelixObject) ?? [:]
            let files = message["files"] as? [String] ?? item.strings("files")
            let urls = files.map { URL(fileURLWithPath: $0) }
            for url in urls { self.pastes.trackRestored(url) }
            draft.attach(urls)
            let text = draft.retractedText(message.string("text", item.string("text")), from: files)
            if !draft.text.isEmpty && !text.isEmpty { draft.text += "\n" }
            draft.text += text
            // Keep every selection even when combining drafts exceeds the send limit.
            draft.context += Self.places(message["context"] == nil ? item : message)
            HelixBrowserBroker.shared.workspace.refreshComments()
            draft.focus += 1
        }
    }

    /// `places` sends draft comments on their own and leaves the typed message alone.
    @discardableResult
    func submit(_ id: String, to target: HelixObject? = nil, delivery: HelixDelivery = .nextSafe,
                places: [HelixContext]? = nil) async throws -> Bool {
        let draft = draft(id)
        let text = places == nil ? draft.text : ""
        let files = places == nil ? draft.files : []
        let context = places ?? draft.context
        guard !draft.sending, draft.pendingPaste == 0, !assigningProject,
              !files.isEmpty || !context.isEmpty || !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              current, threadID == id, connected else { return false }
        // The task can finish or change while its shortcut menu is open.
        if delivery == .interrupt {
            guard let target, let active, active.recordID == target.recordID,
                  active.number("revision") == target.number("revision"),
                  active.string("account") == target.string("account") else {
                failure = "The task changed or ended. Your message is still in the editor."
                return false
            }
        }
        draft.sending = true
        defer { draft.sending = false }
        if let run = target ?? active {
            var args: HelixObject = [
                "run": run.recordID, "text": text, "files": files, "revision": run.number("revision"),
                "account": run.string("account")
            ]
            if !context.isEmpty { args["context"] = context.map(\.wire) }
            if delivery == .interrupt {
                _ = try await transport.send("steer", args)
            } else {
                args["thread"] = id
                args["delivery"] = delivery.rawValue
                _ = try await transport.send("followup.queue", args)
            }
        } else {
            guard canStart else {
                if needsModelSelection { failure = "Choose an available model next to the message field." }
                else { openSettings("chatgpt") }
                return false
            }
            guard let thread else { return false }
            let model = selectedModel.string("slug")
            var args: HelixObject = [
                "thread": id, "project": thread["project"] ?? NSNull(), "text": text, "mode": draft.mode,
                "model": model, "files": files
            ]
            if !context.isEmpty { args["context"] = context.map(\.wire) }
            if draft.mode == "local" && !draft.effort.isEmpty { args["effort"] = draft.effort }
            dropSpeed(draft, for: selectedModel)
            if draft.mode == "local", !draft.speed.isEmpty { args["speed"] = draft.speed }
            let initial = composingNewChat
            if !thread.string("project").isEmpty { args["worktree"] = worktree?.id as Any? ?? NSNull() }
            if initial || thread.flag("empty") { args["auto_title"] = true }
            if !provider.string("account").isEmpty { args["account"] = provider.string("account") }
            if let connectedMailbox { args["gmail"] = connectedMailbox }
            _ = try await transport.send(initial ? "chat.start" : "send", args)
            draft.model = model
            draft.speedReset = false
            if initial, threadID == id { HelixPreferenceWrites.select(id, in: selectionFile) }
        }
        if places == nil {
            // What is typed next belongs to another message.
            if case .save = draft.step, !text.isEmpty { draft.step = .save(body: text, sent: true) }
            if draft.text == text { draft.text = "" }
            if draft.files == files { draft.files.removeAll() }
            draft.context.removeAll(where: context.contains)
            draft.focus += 1
        }
        draft.pinned = true
        if passage?.thread == id { passage = nil }
        reload()
        return true
    }

    // MARK: Quick entry

    /// Quick Entry has its own draft, even when the current chat is running.
    var quickEntryModel: HelixObject { catalogModel(quick.draft.model) }

    func selectQuickEntryModel(_ slug: String) {
        selectModel(slug, in: quick.draft)
    }

    /// Compare the effective choices, including the model behind the default.
    var quickEntryTarget: HelixQuickEntryState.Target {
        let model = quickEntryModel, draft = quick.draft
        return .init(project: quick.project, account: provider.string("account"), model: model.string("slug"),
                     effort: draft.effort.isEmpty ? model.string("default_effort") : draft.effort,
                     speed: draft.mode == "local" ? draft.speed : "", mailbox: connectedMailbox)
    }

    /// Why a quick message can’t start now, in words for the panel.
    var quickEntryBlocker: String? {
        if stopped { return "The Helix service is stopped. Start it from the menu bar." }
        if restarting || !connected { return "Helix is connecting…" }
        if !provider.flag("connected") || !provider.flag("plan_enabled") { return "Connect ChatGPT in Settings to start a chat." }
        if provider.flag("usage_limited") { return "Plan limit reached" }
        let model = quickEntryModel
        if model.flag("unavailable") { return "Choose an available model below." }
        let effort = quick.draft.effort
        if effort == "persistent" ? model["persistent_available"] as? Bool == false
            : !effort.isEmpty && !model.strings("effort_levels").contains(effort) {
            return "Choose an available reasoning effort below."
        }
        return nil
    }

    /// Starts a chat without showing it. False keeps the message and explains why.
    func startQuickEntry() async -> Bool {
        let draft = quick.draft
        guard !draft.sending, !quick.isEmpty, draft.pendingPaste == 0, quickEntryBlocker == nil else { return false }
        if let id = quick.project, !projects.contains(where: { $0.recordID == id }) {
            quick.project = nil
            quick.error = "That project is gone. Choose where to start this chat."
            return false
        }
        draft.sending = true
        defer { draft.sending = false }
        if draft.mode == "local" { dropSpeed(draft, for: quickEntryModel) }
        let message = quick.message, target = quickEntryTarget
        if quick.attempted != nil {
            // The reply to the last try was lost. The chat may exist already.
            guard let now = try? await transport.send("snapshot", ["draft": true, "windowed": true]) as? HelixObject else {
                quick.error = "Helix couldn’t reach its service. Your message is still here."
                return false
            }
            // The service hands an update over in whichever snapshot comes first.
            if let info = now["update"] as? HelixObject, info.string("status") == "installing" {
                draft.sending = false
                receiveUpdate(info)
                return false
            }
            if now.rows("threads").contains(where: { $0.recordID == quick.thread }) {
                let same = quick.attempted == message
                let delivered = quick.attemptedTarget
                quick.attempted = nil
                quick.attemptedTarget = nil
                quick.thread = UUID().uuidString.lowercased()
                if let delivered, delivered != target || delivered != quickEntryTarget {
                    // Never report success for the new choices or start a second
                    // paid task until the user knows the first one did start.
                    quick.error = "The earlier chat started with different settings. Send again to start another chat."
                    reload()
                    return false
                }
                if same {
                    quick.clear()
                    reload()
                    return true
                }
            }
        }
        // A retry can wait on a snapshot. Never redirect the message to an
        // account or model selected while the service was answering.
        guard target == quickEntryTarget, quickEntryBlocker == nil else {
            quick.error = "Your settings changed. Check your selection and send again."
            return false
        }
        var args: HelixObject = [
            "thread": quick.thread, "project": target.project as Any? ?? NSNull(), "text": draft.text, "mode": draft.mode,
            "model": target.model, "files": draft.files, "auto_title": true
        ]
        if draft.mode == "local" && !draft.effort.isEmpty { args["effort"] = draft.effort }
        if !target.speed.isEmpty { args["speed"] = target.speed }
        if !target.account.isEmpty { args["account"] = target.account }
        if let mailbox = target.mailbox { args["gmail"] = mailbox }
        quick.attempted = message
        quick.attemptedTarget = target
        do {
            _ = try await transport.send("chat.start", args)
        } catch {
            quick.error = error.localizedDescription
            return false
        }
        quick.clear()
        reload()
        return true
    }

    // MARK: Workspace

    static func places(_ item: HelixObject) -> [HelixContext] {
        let rows = item["context"] as? [HelixObject] ?? item.object("data").rows("context")
        return rows.compactMap(HelixContext.init)
    }

    func connectWorkspace() {
        let workspace = HelixBrowserBroker.shared.workspace
        guard workspace.service == nil else { return }
        workspace.service = transport
        workspace.thread = { [weak self] in self?.threadID }
        workspace.composing = { [weak self] in
            guard let self, let id = self.threadID, self.drafts[id]?.text.isEmpty == false,
                  let window = NSApp.mainWindow, (window.firstResponder as? NSTextView)?.isEditable == true else { return false }
            return !workspace.hasFocus(in: window)
        }
        workspace.ask = { [weak self] place, image in Task { await self?.ask(place, image: image) } }
        workspace.send = { [weak self] places in await self?.send(places) ?? false }
        workspace.restore(from: Transport.root)
    }

    /// The draft that receives places from the panel: the open chat, or a new one.
    private func placeDraft() -> HelixDraft? {
        closeSettings()
        if threadID == nil { showChat() }
        if threadID == nil { newChat() }
        guard let id = threadID else {
            failure = "Start Helix Service to ask about this."
            return nil
        }
        let draft = draft(id)
        return draft.sending ? nil : draft
    }

    @discardableResult
    private func add(_ place: HelixContext, to draft: HelixDraft) -> Bool {
        guard let next = HelixContext.adding(place, to: draft.context) else {
            failure = "A message can point at up to 32 places. Send or remove some first."
            return false
        }
        draft.context = next
        return true
    }

    /// Puts a place in the message field and focuses it.
    func ask(_ place: HelixContext, image: HelixPicture?) async {
        guard let draft = placeDraft() else { return }
        var place = place
        if let image {
            draft.pendingPaste += 1
            defer { draft.pendingPaste -= 1 }
            do {
                let data = try await image()
                let url = try await pastes.save(data)
                place.image = url.path
                draft.attach([url])
            } catch {
                failure = "Couldn’t attach the picture of that area. " + error.localizedDescription
            }
        }
        add(place, to: draft)
        draft.focus += 1
        if narrow { HelixBrowserBroker.shared.hideBrowser() }
    }

    /// Sends comments from the panel. Without a chat to send to, they wait in the editor.
    func send(_ places: [HelixContext]) async -> Bool {
        guard current, let id = threadID, connected else {
            if let draft = placeDraft() { places.forEach { add($0, to: draft) } }
            return false
        }
        do {
            return try await submit(id, places: places)
        } catch {
            failure = error.localizedDescription
            return false
        }
    }

    func removeContext(_ place: HelixContext, from draft: HelixDraft) {
        guard !draft.sending else { return }
        draft.context.removeAll { $0.key == place.key }
        if let image = place.image { removeAttachment(image, from: draft) }
    }

    func answer(_ question: HelixObject, _ values: [String: HelixReply]) {
        request("answer", ["question": question.recordID, "answers": values.mapValues(\.wire)], key: question.recordID) { _ in
            self.answerDrafts.removeValue(forKey: question.recordID)
        }
    }

    /// Slider interactions can outpace the socket. Keep one writer per revision,
    /// merging successive view-only updates before they reach the service.
    func saveArtifact(_ record: HelixObject, state: HelixObject) {
        let id = record.string("artifact_id")
        let revision = record.number("revision")
        let key = "\(id)-\(revision)"
        pendingStates[key] = state
        guard savingStates.insert(key).inserted else { return }
        Task {
            defer { savingStates.remove(key) }
            while let next = pendingStates.removeValue(forKey: key) {
                do {
                    _ = try await transport.send("artifact_state", [
                        "artifact_id": id, "revision": revision, "state": next
                    ])
                    if let index = passage?.artifacts.firstIndex(where: {
                        $0.string("artifact_id") == id && $0.number("revision") == revision
                    }) { passage?.artifacts[index]["state"] = next }
                } catch {
                    failure = error.localizedDescription
                    break
                }
            }
            await refresh()
        }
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
            stopListening()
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
        stopListening()
        generation += 1
        stopped = true
        refreshMenu()
    }
}
#endif

extension HelixSession {
    func checkUpdates(retry: Bool = false) {
        guard connected else {
            failure = "Start Helix Service to check for updates."
            return
        }
        dialog = .update
        if !retry && ["checking", "downloading", "ready", "deferred", "installing", "error"].contains(update.string("status")) {
            return
        }
        update = ["status": "checking"]
        changeUpdate("update.check")
    }

    func startUpdate() {
        guard update.string("status") == "ready" else { return }
        changeUpdate("update.install")
    }

    func cancelUpdate() {
        guard update.string("status") == "deferred" else { return }
        changeUpdate("update.cancel")
    }

    private func changeUpdate(_ operation: String) {
        guard working.insert("update").inserted else { return }
        Task {
            defer { working.remove("update") }
            do {
                let result = try await updateRequest(operation)
                receiveUpdate(result)
                if !restarting { reload() }
            } catch {
                guard !restarting else { return }
                update = ["status": "error", "message": error.localizedDescription]
                dialog = .update
            }
        }
    }

    func updateRequest(_ operation: String) async throws -> HelixObject {
        if operation == "update.install" {
            // Check the full write path before asking the service to prepare a restart.
            try checkpoint(preflight: true)
        }
        let response = try await transport.send(operation)
        guard let result = response as? HelixObject, result["status"] is String else {
            throw CocoaError(.coderValueNotFound)
        }
        return result
    }

    func receiveUpdate(_ info: HelixObject) {
        guard !restarting else { return }
        if !(update as NSDictionary).isEqual(to: info) { update = info }
        guard info.string("status") == "installing" else { return }
        do {
            // Deferred installs may be much later than the original click.
            try prepareRestart(forUpdate: true)
            exitForUpdate()
        } catch {
            failure = "Helix couldn’t save your drafts for the update. The window will stay open. Check free space and folder permissions."
        }
    }

    func prepareRestart(forUpdate: Bool) throws {
        if !forUpdate {
            guard connected, !restarting, working.isEmpty, savingStates.isEmpty,
                  !openDrafts.contains(where: { $0.sending }), transport.canRelaunch,
                  !["deferred", "installing"].contains(update.string("status")) else {
                throw HelixRestartError.busy
            }
        }
        NSApp.mainWindow?.makeFirstResponder(nil)
        // Text typed after the checkpoint would be lost.
        closeQuickEntry()
        try checkpoint(preflight: false)
        HelixBrowserBroker.shared.workspace.flush()
        if forUpdate {
            transport.suspend()
        } else {
            do { try transport.yieldInterface() }
            catch {
                try? HelixRestartState.clear(Transport.root)
                throw error
            }
        }
        restarting = true
        generation += 1
        stopListening()
    }

    func resumeAfterFailedRestart() -> Bool {
        guard transport.recoverInterface() else { return false }
        try? HelixRestartState.clear(Transport.root)
        restarting = false
        start()
        return true
    }

    func checkpoint(preflight: Bool) throws {
        guard !openDrafts.contains(where: { $0.pendingPaste > 0 || $0.sending }) else {
            throw HelixRestartError.busy
        }
        var saved: [String: HelixRestartState.Draft] = [:]
        for (id, draft) in drafts {
            saved[id] = HelixRestartState.Draft(
                text: draft.text, files: draft.files, mode: draft.mode,
                row: draft.pinned || passage?.thread == id ? nil : draft.visibleRow, expanded: draft.expanded, question: draft.questionID,
                effort: draft.effort, unsent: pendingChats[id] != nil, project: pendingChats[id]?["project"] as? String,
                model: draft.selectionLoaded ? draft.model : nil, speed: draft.speed,
                context: draft.context.isEmpty ? nil : draft.context,
                worktree: pendingChats[id]?["worktree"] as? [String: String]
            )
        }
        if !quick.isEmpty {
            // After the restart the text waits in a new chat. A send whose reply was
            // lost may have used this ID already, and that chat has its own draft.
            let taken = drafts[quick.thread] != nil || threads.contains { $0.recordID == quick.thread }
            saved[taken ? UUID().uuidString.lowercased() : quick.thread] = HelixRestartState.Draft(
                text: quick.draft.text, files: quick.draft.files, mode: quick.draft.mode, row: nil, expanded: [:], question: nil,
                effort: quick.draft.effort, unsent: true, project: quick.project, model: quick.draft.model,
                speed: quick.draft.speed, context: nil
            )
        }
        let pending = Set(questions.map(\.recordID))
        let state = HelixRestartState(
            page: page == .scheduled ? "scheduled" : "chat",
            thread: threadID ?? lastThread, sidebar: sidebar, activityVisible: activityPanel != nil || inspector?.tab(in: projectID) != nil, drafts: saved,
            answers: answerDrafts.filter { pending.contains($0.key) },
            notes: HelixNoteDrafts.shared.unsaved
        )
        try state.save(Transport.root, preflight: preflight)
    }

    private func restoreAfterUpdate() {
        do {
            let checkpoint = try HelixRestartState.load(Transport.root)
            pastes.restore()
            guard let state = checkpoint else { return }
            var valid = Set(threads.map(\.recordID))
            for (id, item) in state.drafts where item.unsent == true && !valid.contains(id) &&
                UUID(uuidString: id)?.uuidString.lowercased() == id {
                let project = projects.first { $0.recordID == item.project }?.recordID
                pendingChats[id] = Self.localChat(id: id, project: project)
                if let saved = item.worktree, let tree = HelixWorktree(saved), tree.project == project, tree.thread == id {
                    pendingChats[id]?["worktree"] = tree.record
                }
                valid.insert(id)
            }
            for (id, item) in state.drafts where valid.contains(id) {
                let draft = draft(id)
                draft.text = item.restoredText
                draft.files = item.files
                draft.context = item.context ?? []
                draft.model = item.model ?? ""
                draft.selectionLoaded = item.model != nil || item.unsent == true || !(item.effort ?? "").isEmpty
                draft.effort = item.effort ?? (item.mode == "persistent" ? "persistent" : "")
                draft.speed = item.speed ?? (item.fast == true ? "priority" : "")
                draft.expanded = item.expanded
                draft.questionID = item.question
                draft.visibleRow = item.row
                draft.pinned = item.row == nil
            }
            let pending = Set(questions.map(\.recordID))
            answerDrafts = state.answers.filter { pending.contains($0.key) }
            for (id, note) in state.notes ?? [:] where valid.contains(id) {
                HelixNoteDrafts.shared.open[id] = HelixNoteDraft(note.base, text: note.text)
            }
            if let id = state.thread, valid.contains(id) { lastThread = id }
            if state.page == "scheduled" { page = .scheduled }
            sidebar = state.sidebar
            if state.activityVisible == true {
                activityPanel = .activityList
            }
            restoredCheckpoint = true
        } catch {
            failure = "Helix couldn’t finish restoring drafts. The restart file has been kept in Application Support."
        }
    }
}
