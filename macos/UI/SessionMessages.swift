import AppKit
import SwiftUI

enum HelixDelivery: String {
    case nextSafe = "next_safe", afterTurn = "after_turn"

    static let preferenceKey = "HelixFollowUpDelivery"

    // Review notes can reach the same queue without going through the composer.
    static var preferred: Self {
        UserDefaults.standard.string(forKey: preferenceKey).flatMap(Self.init(rawValue:)) ?? .nextSafe
    }

    var title: String {
        switch self {
        case .nextSafe: "Send at Best Moment"
        case .afterTurn: "Queue After Current Task"
        }
    }
}

extension HelixSession {
    var selectedModel: HelixObject {
        let choice = active?.string("model") ?? threadID.flatMap { drafts[$0]?.model } ?? ""
        return catalogModel(choice)
    }

    func catalogModel(_ choice: String) -> HelixObject {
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
    func dropSpeed(_ draft: HelixDraft, for model: HelixObject) {
        guard !draft.speed.isEmpty, !HelixSpeed.offered(by: model).contains(where: { $0.id == draft.speed }) else { return }
        draft.speed = ""
        draft.speedReset = true
    }

    func selectModel(_ slug: String) {
        guard let id = threadID, current, active == nil, !otherAccount else { return }
        selectModel(slug, in: draft(id))
    }

    func selectModel(_ slug: String, in draft: HelixDraft) {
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
        guard current, connected, threadID == item.thread, item.kind == .subagent, item.active,
              let run = run(id: item.run), run.isActive, !run.string("parent").isEmpty,
              run.string("thread") == item.thread else { return }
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

    func collectPastes() {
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
            for file in files { self.pastes.trackRestored(URL(fileURLWithPath: file)) }
            self.addFollowup(message.string("text", item.string("text")), files: HelixSentFile.list(files, paths: files),
                             context: message["context"] == nil ? item : message, to: draft)
        }
    }

    func recoverFollowup(_ data: HelixObject, to draft: HelixDraft) {
        guard current, let id = threadID, drafts[id] === draft, !draft.sending, !restarting else { return }
        guard draft.messageEditor?.hasMarkedText() != true else {
            failure = "Finish composing the current word before adding this message."
            return
        }
        let files = HelixSentFile.list(data.strings("files"), paths: data.strings("paths"))
        addFollowup(data.string("text"), files: files, context: data, to: draft)
    }

    private func addFollowup(_ text: String, files: [HelixSentFile], context: HelixObject, to draft: HelixDraft) {
        let missing = draft.appendFollowup(text, files: files, places: Self.places(context))
        if !missing.isEmpty {
            failure = "Couldn’t attach " + missing.joined(separator: ", ") + ". Add the files again before sending."
        }
        HelixBrowserBroker.shared.workspace.refreshComments()
    }

    /// `places` sends draft comments on their own and leaves the typed message alone.
    @discardableResult
    func submit(_ id: String, to target: HelixObject? = nil, delivery: HelixDelivery = .preferred,
                places: [HelixContext]? = nil) async throws -> Bool {
        let draft = draft(id)
        let text = places == nil ? draft.text : ""
        let files = places == nil ? draft.files : []
        let context = places ?? draft.context
        guard !draft.sending, draft.pendingPaste == 0, !assigningProject,
              !files.isEmpty || !context.isEmpty || !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              current, threadID == id, connected else { return false }
        draft.sending = true
        defer { draft.sending = false }
        if let run = target ?? active {
            var args: HelixObject = [
                "run": run.recordID, "text": text, "files": files, "revision": run.number("revision"),
                "account": run.string("account"), "thread": id, "delivery": delivery.rawValue
            ]
            if !context.isEmpty { args["context"] = context.map(\.wire) }
            _ = try await transport.send("followup.queue", args)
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

    func answer(_ question: HelixObject, _ values: [String: HelixReply]) {
        request("answer", ["question": question.recordID, "answers": values.mapValues(\.wire)], key: question.recordID) { _ in
            self.answerDrafts.removeValue(forKey: question.recordID)
        }
    }
}
