import Combine
import Foundation

/// A streamed reply changes only the events of the open chat. Such a snapshot
/// reaches the views that observe this and leaves the rest of the window alone.
/// A view that reads events has to observe it.
@MainActor final class HelixStream: ObservableObject {
    static let shared = HelixStream()
    /// After such a snapshot was taken in, with the records that differ if they are
    /// known. The chat's list draws it without SwiftUI.
    let changed = PassthroughSubject<[HelixObject]?, Never>()
}

/// Keep stable indexes across event-only updates. Each projection can be
/// observed independently. Session still publishes the complete snapshot.
@MainActor final class HelixLibrary: ObservableObject {
    @Published private(set) var projects: [HelixObject] = []
    private(set) var threads: [HelixObject] = []
    private(set) var ids: Set<String> = []

    func replace(_ snapshot: HelixObject) {
        projects = snapshot.rows("projects")
        threads = snapshot.rows("threads")
        ids = Set(threads.map(\.recordID))
    }
}

@MainActor final class HelixQuestionIndex: ObservableObject {
    @Published private(set) var questions: [HelixObject] = []
    private(set) var questionsByThread: [String: [HelixObject]] = [:]
    private(set) var pendingThreadIDs: Set<String> = []

    func receive(_ snapshot: HelixObject) {
        let open = snapshot.rows("questions").filter { $0.string("status") == "open" }
        guard !(open.isEmpty && questions.isEmpty) else { return }
        guard !(open as NSArray).isEqual(to: questions) else { return }
        questions = open
        questionsByThread = Dictionary(grouping: questions) { $0.string("thread") }
        pendingThreadIDs = Set(questionsByThread.keys)
    }
}

@MainActor final class HelixRunIndex: ObservableObject {
    @Published private(set) var currentRuns: [HelixObject] = []
    private(set) var runPositions: [String: Int] = [:]
    private(set) var rootPositions: [Int] = []
    private(set) var agentHues: [String: HelixHue] = [:]

    func receive(_ snapshot: HelixObject) {
        let priorCount = currentRuns.count
        currentRuns = snapshot.rows("runs")
        if snapshot["runs_after"] as? NSNumber == nil || currentRuns.count < priorCount {
            runPositions.removeAll()
            rootPositions.removeAll()
            agentHues.removeAll()
        }
        // Run IDs, parents and insertion order are immutable within a chat.
        for index in runPositions.count..<currentRuns.count {
            let run = currentRuns[index]
            runPositions[run.recordID] = index
            if run.string("parent").isEmpty {
                rootPositions.append(index)
            } else {
                agentHues[run.recordID] = HelixHue.agent(agentHues.count)
            }
        }
    }

    // Service rows are in insertion order. An existing run keeps its slot,
    // including late usage updates after completion. Index each ID once.
    func merging(_ delta: [HelixObject]) -> [HelixObject] {
        guard !delta.isEmpty else { return currentRuns }
        var result = currentRuns
        for run in delta {
            if let index = runPositions[run.recordID] {
                result[index] = run
            } else {
                result.append(run)
            }
        }
        return result
    }
}
