import Foundation

enum HelixPage: Equatable {
    case home, scheduled, chat(String)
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

extension HelixSession {
    /// An archived chat opens only when it is asked for.
    var latestChat: String? {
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

    static func localChat(id: String, project: String?) -> HelixObject {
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
        reloadLists()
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
                self.replaceThreads(threads)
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
}
