import SwiftUI

extension HelixBrowserBroker {
    func openChanges(session: HelixSession, run: String? = nil, path: String? = nil) {
        guard !clearing else { return }
        let changes = HelixWorkspaceChanges(session: session, source: .init(session), run: run, path: path)
        // A new navigation can point at a different file in the same turn.
        workspace.showChanges(AnyView(changes.id(UUID())))
        showBrowser()
    }
}

/// The tab follows the active chat. A selection from the transcript belongs to
/// the original chat and checkout only, even when two chats share a project.
@MainActor private struct HelixWorkspaceChanges: View {
    struct Scope: Hashable {
        let thread: String?
        let project: String
        let worktree: String?

        @MainActor init(_ session: HelixSession) {
            thread = session.threadID
            project = session.project?.recordID ?? ""
            worktree = session.worktree?.id
        }
    }

    @ObservedObject var session: HelixSession
    let source: Scope
    let run: String?
    let path: String?

    var body: some View {
        let scope = Scope(session)
        if scope.thread == nil {
            ContentUnavailableView("Open a chat to see changes", systemImage: "plus.forwardslash.minus")
        } else {
            HelixChangesPanel(session: session, project: scope.project,
                              run: scope == source ? run : nil, path: scope == source ? path : nil)
                .id(scope)
        }
    }
}
