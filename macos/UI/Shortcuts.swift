import AppIntents
import AppKit

/// Actions for the Shortcuts app. They run inside Helix and go through the
/// same service commands as its window. The build extracts their description
/// from this file, so titles and summaries must stay literals.
struct HelixStartChatIntent: AppIntent {
    static let title: LocalizedStringResource = "Start Helix Chat"
    static let description = IntentDescription(
        "Starts a chat with your default model and returns it without waiting for the reply.")
    static let openAppWhenRun = false

    @Parameter(title: "Message", inputOptions: .init(multiline: true)) var message: String
    @Parameter(title: "Project") var project: HelixProjectEntity?
    @Parameter(title: "Files") var files: [IntentFile]?

    static var parameterSummary: some ParameterSummary {
        Summary("Start a Helix chat with \(\.$message)") {
            \.$project
            \.$files
        }
    }

    @MainActor func perform() async throws -> some IntentResult & ReturnsValue<HelixChatEntity> {
        let session = try await HelixIntents.session()
        // An earlier step can pass content that was never saved. The service
        // copies attachments before it answers, so the folder can go after that.
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let paths = try (files ?? []).enumerated().map { index, file in
            if let url = file.fileURL { return url.path }
            let place = folder.appendingPathComponent(String(index), isDirectory: true)
            try FileManager.default.createDirectory(at: place, withIntermediateDirectories: true,
                                                    attributes: [.posixPermissions: 0o700])
            let name = (file.filename as NSString).lastPathComponent
            let url = place.appendingPathComponent(["", "/", ".", ".."].contains(name) ? "File" : name)
            try file.data.write(to: url)
            return url.path
        }
        let id = try await session.startChat(message, project: project?.id, files: paths)
        return .result(value: HelixChatEntity(id: id, name: "New Chat"))
    }
}

struct HelixChatResultIntent: AppIntent {
    static let title: LocalizedStringResource = "Get Helix Chat Reply"
    static let description = IntentDescription(
        "Returns the last finished reply of a chat. It fails when the task has failed, was stopped or waits for you.")
    static let openAppWhenRun = false

    @Parameter(title: "Chat") var chat: HelixChatEntity
    @Parameter(title: "Wait for the Task to Finish", default: true) var wait: Bool

    static var parameterSummary: some ParameterSummary {
        Summary("Get the reply from \(\.$chat)") { \.$wait }
    }

    @MainActor func perform() async throws -> some IntentResult & ReturnsValue<String> {
        let session = try await HelixIntents.session()
        while true {
            guard let result = try await session.transport.send("thread.result", ["thread": chat.id]) as? HelixObject else {
                throw HelixIntentError.offline
            }
            if !result.strings("questions").isEmpty || result.number("approvals") > 0 { throw HelixIntentError.waiting }
            switch result.string("status") {
            case "completed": return .result(value: result.string("text"))
            case "failed", "cancelled":
                throw HelixIntentError.ended(result.string("error", "The task was stopped."))
            case "paused": throw HelixIntentError.ended("The task is paused.")
            case "idle": throw HelixIntentError.ended("This chat has no task yet.")
            default:
                guard wait else { throw HelixIntentError.running }
                try await Task.sleep(for: .seconds(1))
            }
        }
    }
}

struct HelixOpenChatIntent: AppIntent {
    static let title: LocalizedStringResource = "Open Helix Chat"
    static let description = IntentDescription("Shows a chat in the Helix window.")
    static let openAppWhenRun = true

    @Parameter(title: "Chat") var chat: HelixChatEntity

    static var parameterSummary: some ParameterSummary { Summary("Open \(\.$chat)") }

    @MainActor func perform() async throws -> some IntentResult {
        let session = try await HelixIntents.session()
        session.openWindow()
        session.show(.chat(chat.id))
        return .result()
    }
}

struct HelixProjectEntity: AppEntity {
    static let typeDisplayRepresentation: TypeDisplayRepresentation = "Helix Project"
    static let defaultQuery = HelixProjectQuery()
    let id: String
    let name: String
    var displayRepresentation: DisplayRepresentation { DisplayRepresentation(title: "\(name)") }
}

struct HelixProjectQuery: EntityStringQuery {
    @MainActor private func all() async throws -> [HelixProjectEntity] {
        try await HelixIntents.session().projects.map { HelixProjectEntity(id: $0.recordID, name: $0.string("name")) }
    }
    func entities(for ids: [String]) async throws -> [HelixProjectEntity] { try await all().filter { ids.contains($0.id) } }
    func entities(matching text: String) async throws -> [HelixProjectEntity] {
        try await all().filter { $0.name.localizedStandardContains(text) }
    }
    func suggestedEntities() async throws -> [HelixProjectEntity] { try await all() }
}

struct HelixChatEntity: AppEntity {
    static let typeDisplayRepresentation: TypeDisplayRepresentation = "Helix Chat"
    static let defaultQuery = HelixChatQuery()
    let id: String
    let name: String
    var displayRepresentation: DisplayRepresentation { DisplayRepresentation(title: "\(name)") }
}

struct HelixChatQuery: EntityStringQuery {
    @MainActor private func all() async throws -> [HelixChatEntity] {
        let session = try await HelixIntents.session()
        // A chat started a moment ago may be missing from the last snapshot.
        await session.refresh(force: true)
        return session.threads.map { HelixChatEntity(id: $0.recordID, name: $0.string("title", "New Chat")) }
    }
    func entities(for ids: [String]) async throws -> [HelixChatEntity] {
        let known = try await all().filter { ids.contains($0.id) }
        // Keep an ID the snapshot doesn't show yet. The service decides.
        return known + ids.filter { id in !known.contains { $0.id == id } }.map { HelixChatEntity(id: $0, name: "Chat") }
    }
    func entities(matching text: String) async throws -> [HelixChatEntity] {
        try await all().filter { $0.name.localizedStandardContains(text) }
    }
    func suggestedEntities() async throws -> [HelixChatEntity] { Array(try await all().prefix(50)) }
}

enum HelixIntentError: Error, CustomLocalizedStringResourceConvertible {
    case offline, waiting, running
    case ended(String)

    var localizedStringResource: LocalizedStringResource {
        switch self {
        case .offline: "Helix can’t reach its service. Open Helix and try again."
        case .waiting: "Helix needs your answer. Open the chat to continue."
        case .running: "The task is still running."
        case .ended(let reason): "\(reason)"
        }
    }
}

@MainActor enum HelixIntents {
    /// Shortcuts can launch Helix just for this action, before its first snapshot.
    static func session() async throws -> HelixSession {
        for _ in 0..<100 {
            if let session = (NSApp?.delegate as? HelixDelegate)?.session {
                if session.connected { return session }
                if session.stopped { throw HelixIntentError.offline }
            }
            try await Task.sleep(for: .milliseconds(150))
        }
        throw HelixIntentError.offline
    }
}
