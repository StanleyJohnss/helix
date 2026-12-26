import AppKit

/// Exercise the real session without a keyboard, a plan or an installed app.
@main @MainActor private struct QuickChoice {
    static func main() async throws {
        NSApplication.shared.setActivationPolicy(.prohibited)
        precondition(Transport.validFixture)
        let session = HelixSession()
        await session.refresh(force: true)
        precondition(session.fixture)

        let state = session.quick, draft = state.draft
        draft.text = "Проверка · Quick Entry"
        draft.model = "fixture-mini"
        draft.effort = "minimal"
        let thread = state.thread, original = session.quickEntryTarget, message = draft.text
        try session.checkpoint(preflight: false)
        let saved = try HelixRestartState.load(Transport.root)?.drafts[thread]
        let sent = await session.startQuickEntry()
        precondition(sent, state.error ?? "Quick Entry did not send the message")
        let snapshot = try await session.transport.send("snapshot", ["thread": thread]) as? HelixObject
        let run = snapshot?.rows("runs").first
        guard saved?.model == "fixture-mini", saved?.effort == "minimal",
              run?.string("model") == saved?.model, run?.string("effort") == saved?.effort,
              draft.model.isEmpty, draft.effort.isEmpty else {
            print("The model or effort changed between draft, restart and send, or stayed on the next draft.")
            exit(1)
        }
        // The first chat exists, but the panel never heard back. The user
        // switched models and sent the same text again.
        draft.text = message
        state.thread = thread
        state.attempted = state.message
        state.attemptedTarget = original
        let accepted = await session.startQuickEntry()
        let now = try await session.transport.send("snapshot") as? HelixObject
        let next = state.thread
        guard !accepted, state.error != nil, next != thread, draft.text == message,
              now?.rows("threads").count == 1 else {
            print("A lost reply cleared the changed draft or sent a second request.")
            exit(1)
        }
        let again = await session.startQuickEntry()
        let after = try await session.transport.send("snapshot", ["thread": next]) as? HelixObject
        precondition(again && after?.rows("threads").count == 2)
        precondition(after?.rows("runs").first?.string("model") == "gpt-6.3-astra")
        print("Quick Entry preserved the draft and required a deliberate resend after a change.")

        // Simulate a shortcut that began copying files under another account.
        var earlier = session.shortcutTarget
        earlier.account += "-previous"
        do {
            _ = try await session.startChat(message, project: nil, files: [], target: earlier)
            preconditionFailure("A shortcut followed an account switch.")
        } catch HelixIntentError.changedTarget {}
        let final = try await session.transport.send("snapshot") as? HelixObject
        precondition(final?.rows("threads").count == 2)
        print("A shortcut kept its message out of the newly selected account.")
    }
}
