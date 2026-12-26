import SwiftUI

/// Switch accounts between the click and the return of the local summary.
@main private struct WorkflowCheck {
    @MainActor static func main() async {
        let session = HelixSession()
        session.transport.reply = { command, _ in
            precondition(command == "usage.workflow_summary")
            session.provider["account"] = "second"
            return ["summary": "First account's history"]
        }
        await session.startRoutineReview()
        precondition(session.opened == nil && session.draft.text.isEmpty && session.sent == nil && session.failure != nil,
                     "A review reached the wrong account")

        session.transport.reply = { _, args in
            precondition(args.string("account") == "second")
            return ["summary": "Second account's history"]
        }
        await session.startRoutineReview()
        precondition(session.sent != nil && session.sent == session.opened)
        precondition(session.draft.text.contains("Second account's history"))

        var reads = 0
        session.transport.reply = { _, _ in
            reads += 1
            throw CocoaError(.fileReadUnknown)
        }
        HelixDaily.shared.cover = AnyView(EmptyView())
        let covered = await HelixWorkflowModel.due(session.transport)
        precondition(covered && reads == 0, "The visible offer triggered another history scan")
        HelixDaily.shared.cover = nil
        let visible = await HelixWorkflowModel.due(session.transport)
        precondition(!visible && reads == 1, "An interrupted count suppresses a visible daily tip")
        print("Passed workflow account switch and daily tip checks")
    }
}

@MainActor final class Transport {
    var reply: ((String, HelixObject) throws -> HelixObject)!
    func send(_ command: String, _ args: HelixObject = [:]) async throws -> Any { try reply(command, args) }
}

@MainActor final class HelixSession: ObservableObject {
    let transport = Transport()
    var provider: HelixObject = ["account": "first", "plan_enabled": true]
    let connected = true, needsModelSelection = false, composingNewChat = true
    var failure: String?, opened: String?, sent: String?, threadID: String?
    var thread: HelixObject?
    let threads: [HelixObject] = []
    enum Page { case chat(String) }
    func show(_ page: Page) { preconditionFailure() }
    func openWindow() { preconditionFailure() }
    func openSettings(_ id: String) { preconditionFailure() }
    func openBlankChat(_ id: String) { opened = id }
    final class Draft { var text = "" }
    let draft = Draft()
    func draft(_ id: String) -> Draft { draft }
    @discardableResult func submit(_ id: String) async throws -> Bool { sent = id; return true }
}
