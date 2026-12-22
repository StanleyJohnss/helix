import Foundation

@main struct SectionsCheck {
    @MainActor static func main() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("helix-sections-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let file = root.appendingPathComponent("sections.json")

        let store = HelixSections(root: root)
        precondition(store.add("  \n ") && store.all.isEmpty, "An empty name makes no section")
        precondition(store.add(" Work\nand more ", chat: "a") && store.add("Home", chat: "a"))
        precondition(store.all.map(\.name) == ["Work and more", "Home"])
        let work = store.all[0].id, home = store.all[1].id
        precondition(store.section(of: "a") == home && store.all[0].chats.isEmpty, "A chat has one section")
        precondition(store.assign("b", to: work) && store.assign("a", to: nil) && store.section(of: "a") == nil)
        precondition(store.rename(work, to: String(repeating: "x", count: 90)))
        precondition(store.all[0].name.count == HelixSections.nameLimit)
        precondition(store.style(home, icon: "moon", color: "iris"))
        precondition(HelixSections(root: root).all == store.all && store.all[1].icon == "moon", "Sections survive a relaunch")
        // A file from before icons still opens.
        let old = root.appendingPathComponent("old")
        try FileManager.default.createDirectory(at: old, withIntermediateDirectories: true)
        try Data(#"[{"id":"s","name":"Old","chats":["a"]}]"#.utf8).write(to: old.appendingPathComponent("sections.json"))
        precondition(HelixSections(root: old).all == [HelixChatSection(id: "s", name: "Old", chats: ["a"])])

        // Search shows a whole section by its name, and a chat by its title.
        let threads: [HelixObject] = [["id": "a", "title": "Alpha"], ["id": "b", "title": "Beta", "project": "p"],
                                      ["id": "c", "title": "Gamma", "project": "p"]]
        let projects: [HelixObject] = [["id": "p", "name": "Repo"]]
        func content(_ filter: String) -> HelixSidebarContent {
            HelixSidebarContent(projects: projects, threads: threads, sections: store.all, filter: filter)
        }
        let all = content("")
        precondition(all.sections.map(\.id) == [work, home] && all.sections[0].threads.map(\.recordID) == ["b"])
        precondition(all.projects[0].threads.map(\.recordID) == ["c"] && all.chats.map(\.recordID) == ["a"])
        precondition(content("home").sections.map(\.id) == [home] && content("home").threads.isEmpty)
        precondition(content("beta").sections.map(\.id) == [work] && content("beta").projects.isEmpty)
        precondition(Set(content("repo").threads.map(\.recordID)) == ["b", "c"])

        // A failed save changes nothing on screen.
        try FileManager.default.setAttributes([.posixPermissions: 0o500], ofItemAtPath: root.path)
        let before = store.all
        precondition(!store.add("Lost") && store.all == before)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: root.path)

        // A file from a later version is set aside, never replaced.
        try Data("{\"version\":2}".utf8).write(to: file)
        let later = HelixSections(root: root)
        precondition(later.all.isEmpty && later.add("New"))
        let kept = try FileManager.default.contentsOfDirectory(atPath: root.path).filter { $0.contains("unreadable") }
        precondition(kept.count == 1)
        try layout(root)
        print("Passed chat sections: one place per chat, search, failed saves and an unreadable file")
        print("Passed the layout of groups and tabs: order, hiding, new sections and the tab of each chat")
    }

    @MainActor static func layout(_ root: URL) throws {
        let layout = HelixLayout(root: root)
        precondition(layout.order(["a", "b"]) == ["needs", "running", "pinned", "a", "b", "chats", "projects"])
        precondition(layout.isHidden("running") && !layout.isHidden("needs") && !layout.compact)
        precondition(layout.move("projects", to: 0, sections: ["a", "b"]) && layout.move("a", to: 6, sections: ["a", "b"]))
        let order = ["projects", "needs", "running", "pinned", "b", "chats", "a"]
        precondition(layout.order(["a", "b"]) == order)
        precondition(layout.order(["a", "b", "c"]) == order + ["c"], "A new section follows the last one")
        precondition(layout.order(["b"]) == order.dropLast(), "A removed section leaves no gap")
        precondition(layout.neighbor(of: "pinned", by: -1, sections: ["a", "b"]) == 1, "A step passes a hidden group")
        precondition(layout.neighbor(of: "pinned", by: -1, sections: ["a", "b"], empty: ["needs"]) == 0, "A step passes an empty group")
        precondition(layout.neighbor(of: "projects", by: -1, sections: ["a", "b"]) == nil)
        precondition(layout.setHidden("chats", true) && layout.setCompact(true))

        precondition(layout.tab(in: "x") == nil && layout.tabs == HelixPanelTab.allCases)
        layout.remember(.memory, in: "x")
        layout.remember(.changes, in: "y")
        precondition(layout.move(.usage, to: 0) && layout.setHidden(.changes, true))
        precondition(layout.shownTabs == [.usage, .activity, .memory] && layout.tab(in: "y") == nil)
        layout.remember(.changes, in: "x")
        precondition(layout.tab(in: "x") == .memory, "A hidden tab is not remembered")
        precondition(layout.setHidden(.usage, true) && layout.setHidden(.activity, true) && layout.setHidden(.memory, true))
        precondition(layout.setHidden(.changes, false) && layout.setHidden(.memory, true) && layout.shownTabs == [.changes, .memory],
                     "One tab that every chat has stays")
        for index in 0..<HelixLayout.visitLimit { layout.remember(.memory, in: String(index)) }
        precondition(layout.tab(in: "x") == nil && layout.tab(in: "0") == .memory)

        let again = HelixLayout(root: root)
        precondition(again.order(["a", "b"]) == order && again.isHidden("chats") && again.compact && again.shownTabs == layout.shownTabs)
        precondition(again.reset() && !again.isHidden("chats") && !again.compact && again.order(["a"])[0] == "needs")
        precondition(again.shownTabs == layout.shownTabs, "Restoring the sidebar keeps the tabs")

        try FileManager.default.setAttributes([.posixPermissions: 0o500], ofItemAtPath: root.path)
        precondition(!again.setCompact(true) && !again.compact)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: root.path)
        try Data("[1]".utf8).write(to: root.appendingPathComponent("layout.json"))
        precondition(HelixLayout(root: root).order([]).count == 5)
        let names = try FileManager.default.contentsOfDirectory(atPath: root.path)
        precondition(names.contains { $0.hasPrefix("layout.unreadable") })
    }
}
