import Foundation

@main struct SectionsCheck {
    @MainActor static func settle() async {
        await withCheckedContinuation { done in HelixPreferenceWrites.afterWrites { done.resume() } }
    }

    @MainActor static func main() async throws {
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
        await settle()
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

        // Requests temporarily take precedence without editing the saved pin or section.
        var waiting = threads
        waiting[0]["pinned"] = true
        func arranged(_ pending: Set<String>, search: String = "") -> HelixSidebarContent {
            HelixSidebarContent(projects: projects, threads: waiting, sections: store.all, filter: search, pending: pending)
        }
        let pending = arranged(["a", "b"])
        precondition(pending.needs.map(\.recordID) == ["a", "b"] && pending.pinned.isEmpty && pending.sections[0].threads.isEmpty)
        let search = arranged(["b"], search: "beta")
        precondition(search.needs.isEmpty && search.sections[0].threads.map(\.recordID) == ["b"])
        let back = arranged([])
        precondition(back.pinned.map(\.recordID) == ["a"] && back.sections[0].threads.map(\.recordID) == ["b"])

        // Back-to-back failures restore the last successful write.
        await settle()
        try FileManager.default.setAttributes([.posixPermissions: 0o500], ofItemAtPath: root.path)
        let before = store.all
        precondition(store.add("Lost") && store.add("Lost too"))
        await settle()
        precondition(store.all == before)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: root.path)

        // A file from a later version is set aside, never replaced.
        try Data("{\"version\":2}".utf8).write(to: file)
        let later = HelixSections(root: root)
        precondition(later.all.isEmpty && later.add("New"))
        let kept = try FileManager.default.contentsOfDirectory(atPath: root.path).filter { $0.contains("unreadable") }
        precondition(kept.count == 1)
        await settle()
        try await archive(root)
        try await layout(root)
        print("Passed chat sections: one place per chat, search, failed saves and an unreadable file")
        print("Passed the archive: a new task brings a chat back, undo, search and failed saves")
        print("Passed the layout of groups and tabs: order, hiding, new sections and the tab of each chat")
    }

    @MainActor static func archive(_ root: URL) async throws {
        let archive = HelixArchive(root: root)
        func chat(_ id: String, _ run: String, _ status: String = "completed") -> HelixObject {
            ["id": id, "title": "Chat " + id, "last_run": run, "status": status, "pinned": id == "a"]
        }
        let a = chat("a", "1"), b = chat("b", "2"), c = chat("c", "3", "waiting")
        precondition(archive.add(a, among: [a, b, c]) && archive.add(b, open: true, among: [a, b, c]))
        precondition(!archive.add(c, among: [a, b, c]) && !archive.contains(c), "A chat at work stays")
        precondition(archive.recent == .init(chats: ["a", "b"], title: "Chat b", open: "b"))
        let content = HelixSidebarContent(projects: [], threads: [a, b, c], sections: [], archived: archive.chats(in: [a, b, c]), filter: "")
        precondition(content.pinned.isEmpty && content.threads.map(\.recordID) == ["c"])
        precondition(content.archived.map(\.recordID) == ["b", "a"], "The last one put away comes first")
        let found = HelixSidebarContent(projects: [], threads: [a, b, c], sections: [], archived: archive.chats(in: [a, b, c]), filter: "chat a")
        precondition(found.archived.map(\.recordID) == ["a"] && found.threads.isEmpty)

        precondition(!archive.contains(chat("a", "9")) && !archive.contains(chat("a", "1", "running")), "News brings a chat back")
        await settle()
        precondition(HelixArchive(root: root).contains(a), "The archive survives a relaunch")
        precondition(archive.remove(["b"]) && !archive.contains(b) && archive.recent?.chats == ["a"])
        await settle()
        try FileManager.default.setAttributes([.posixPermissions: 0o500], ofItemAtPath: root.path)
        precondition(archive.remove(["a"]) && archive.add(b, among: [a, b]))
        await settle()
        precondition(archive.contains(a) && !archive.contains(b))
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: root.path)
        precondition(archive.remove(["a"]) && archive.recent == nil)

        let many = (0..<9).map { chat(String($0), "1") }
        precondition(HelixSidebarContent.brief(many) { $0.recordID == "8" }.map(\.recordID) == ["0", "1", "2", "3", "4", "8"])
        precondition(HelixSidebarContent.brief(Array(many.prefix(6))) { _ in false }.count == 6, "One more just shows")
    }

    @MainActor static func layout(_ root: URL) async throws {
        let oldLayout = #"{"tabs":["usage","activity","changes","memory"],"hiddenTabs":["activity","memory"],"visits":[{"chat":"x","tab":"usage"}]}"#
        try Data(oldLayout.utf8).write(to: root.appendingPathComponent("layout.json"))
        let layout = HelixLayout(root: root)
        precondition(layout.shownTabs == [.activity, .changes] && layout.tab(in: "x") == nil)
        precondition(layout.setHidden(.memory, false))
        precondition(layout.order(["a", "b"]) == ["a", "b", "needs", "running", "pinned", "projects", "chats"])
        precondition(layout.isHidden("running") && !layout.isHidden("needs") && !layout.compact)
        precondition(layout.move("projects", to: 0, sections: ["a", "b"]) && layout.move("a", to: 6, sections: ["a", "b"]))
        let order = ["projects", "b", "needs", "running", "pinned", "chats", "a"]
        precondition(layout.order(["a", "b"]) == order)
        precondition(layout.order(["a", "b", "c"]) == order + ["c"], "A new section follows the last one")
        precondition(layout.order(["b"]) == order.dropLast(), "A removed section leaves no gap")
        precondition(layout.neighbor(of: "pinned", by: -1, sections: ["a", "b"]) == 2, "A step passes a hidden group")
        precondition(layout.neighbor(of: "pinned", by: -1, sections: ["a", "b"], empty: ["needs"]) == 1, "A step passes an empty group")
        precondition(layout.neighbor(of: "projects", by: -1, sections: ["a", "b"]) == nil)
        precondition(layout.setHidden("chats", true) && layout.setCompact(true) && layout.mark("projects", color: "iris"))

        precondition(layout.tab(in: "x") == nil && layout.tabs == HelixPanelTab.allCases)
        layout.remember(.memory, in: "x")
        layout.remember(.changes, in: "y")
        precondition(layout.move(.memory, to: 0) && layout.setHidden(.changes, true))
        precondition(layout.shownTabs == [.memory, .activity] && layout.tab(in: "y") == nil)
        layout.remember(.changes, in: "x")
        precondition(layout.tab(in: "x") == .memory, "A hidden tab is not remembered")
        precondition(layout.setHidden(.activity, true) && layout.setHidden(.memory, true))
        precondition(layout.setHidden(.changes, false) && layout.setHidden(.memory, true) && layout.shownTabs == [.memory, .changes],
                     "One tab that every chat has stays")
        for index in 0..<HelixLayout.visitLimit { layout.remember(.memory, in: String(index)) }
        precondition(layout.tab(in: "x") == nil && layout.tab(in: "0") == .memory)

        await settle()
        let again = HelixLayout(root: root)
        precondition(again.order(["a", "b"]) == order && again.isHidden("chats") && again.compact && again.shownTabs == layout.shownTabs)
        precondition(again.marker("projects") == "iris")
        precondition(again.reset() && again.marker("projects") == nil && !again.isHidden("chats") && !again.compact && again.order(["a"])[0] == "a")
        precondition(again.shownTabs == layout.shownTabs, "Restoring the sidebar keeps the tabs")

        await settle()
        try FileManager.default.setAttributes([.posixPermissions: 0o500], ofItemAtPath: root.path)
        precondition(again.setCompact(true))
        await settle()
        precondition(!again.compact)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: root.path)
        try Data("[1]".utf8).write(to: root.appendingPathComponent("layout.json"))
        precondition(HelixLayout(root: root).order([]).count == 5)
        let names = try FileManager.default.contentsOfDirectory(atPath: root.path)
        precondition(names.contains { $0.hasPrefix("layout.unreadable") })
    }
}
