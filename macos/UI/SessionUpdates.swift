import AppKit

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
                showUpdateError(error)
            }
        }
    }

    func showUpdateError(_ error: Error) {
        update = ["status": "error", "message": error.localizedDescription]
        // The check may finish after the user has moved to a different form.
        // Its error stays available under Review update issue in the sidebar.
        if dialog == nil, mainWindow?.attachedSheet == nil { dialog = .update }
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
        suspendForRestart()
    }

    func checkpoint(preflight: Bool) throws {
        guard !openDrafts.contains(where: { $0.pendingPaste > 0 || $0.sending }) else {
            throw HelixRestartError.busy
        }
        var saved: [String: HelixRestartState.Draft] = [:]
        for (id, draft) in drafts {
            saved[id] = HelixRestartState.Draft(
                text: draft.text, files: draft.files, mode: draft.savedMode,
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
                text: quick.draft.text, files: quick.draft.files, mode: quick.draft.savedMode, row: nil, expanded: [:], question: nil,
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

    func restoreAfterUpdate() {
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
                draft(id).restore(item)
            }
            let pending = Set(questions.map(\.recordID))
            answerDrafts = state.answers.filter { pending.contains($0.key) }
            for (id, note) in state.notes ?? [:] where valid.contains(id) {
                HelixNoteDrafts.shared.open[id] = HelixNoteDraft(note.base, text: note.text)
            }
            restoreNavigation(state, valid: valid)
        } catch {
            failure = "Helix couldn’t finish restoring drafts. The restart file has been kept in Application Support."
        }
    }
}
