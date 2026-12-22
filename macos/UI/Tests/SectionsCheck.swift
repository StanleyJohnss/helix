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
        precondition(store.move(home, onto: work, visible: [work, home, "projects", "chats"]))
        precondition(store.move("chats", onto: work, visible: [home, work, "projects", "chats"]))
        precondition(store.mark(home, with: .rose) && store.mark("projects", with: .unmarked))
        let reopened = HelixSections(root: root)
        precondition(reopened.marker(home) == .rose && reopened.marker("projects") == .unmarked)
        precondition(reopened.layout.headings(reopened.all) == ["needs", "pinned", home, "chats", work, "projects"])
        precondition(store.rename(work, to: String(repeating: "x", count: 90)))
        precondition(store.all[0].name.count == HelixSections.nameLimit)
        precondition(HelixSections(root: root).all == store.all, "Sections survive a relaunch")

        // Search shows a whole section by its name, and a chat by its title.
        let threads: [HelixObject] = [["id": "a", "title": "Alpha"], ["id": "b", "title": "Beta", "project": "p"],
                                      ["id": "c", "title": "Gamma", "project": "p"]]
        let projects: [HelixObject] = [["id": "p", "name": "Repo"]]
        func content(_ filter: String) -> HelixSidebarContent {
            HelixSidebarContent(projects: projects, threads: threads, sections: store.all, filter: filter, layout: store.layout)
        }
        let all = content("")
        precondition(all.sections.map(\.id) == [home, work] && all.sections[1].threads.map(\.recordID) == ["b"])
        precondition(all.projects[0].threads.map(\.recordID) == ["c"] && all.chats.map(\.recordID) == ["a"])
        precondition(content("home").sections.map(\.id) == [home] && content("home").threads.isEmpty)
        precondition(content("beta").sections.map(\.id) == [work] && content("beta").projects.isEmpty)
        precondition(Set(content("repo").threads.map(\.recordID)) == ["b", "c"])

        precondition(store.archive("b", archived: true))
        let archived = HelixSections(root: root)
        precondition(archived.layout.archived == ["b"] && archived.section(of: "b") == work)
        precondition(content("beta").threads.isEmpty && content("beta").archived.first?.recordID == "b")
        precondition(store.archive("b", archived: false) && content("").sections[1].threads.first?.recordID == "b")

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
        print("Passed chat sections: one place per chat, search, failed saves and an unreadable file")
    }
}
