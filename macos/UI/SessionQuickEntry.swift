import Foundation

extension HelixSession {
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
}
