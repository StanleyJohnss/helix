import Foundation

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

extension HelixSession {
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

    var projectID: String { thread?.string("project") ?? "" }

    /// Changes appears only where there is a project to change.
    var panelTabs: [HelixPanelTab] { HelixLayout.shared.shownTabs.filter { $0 != .changes || !projectID.isEmpty } }
    var panelTab: HelixPanelTab? { threadID == nil ? nil : shownPanel?.tab(in: projectID) }

    func remember(_ tab: HelixPanelTab) {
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
}
