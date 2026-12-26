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
        let thread = state.thread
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
        print("Quick Entry preserved the model and effort for one message.")
    }
}
