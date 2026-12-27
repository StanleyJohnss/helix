import AppKit

extension Transport: HelixDocumentService {}

extension HelixSession {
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
}
