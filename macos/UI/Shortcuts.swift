import AppIntents
import AppKit
import Combine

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
        let target = session.shortcutTarget
        let files = files ?? []
        let attached = try await Task.detached { try HelixIntentFiles(files) }.value
        do {
            let id = try await session.startChat(message, project: project?.id, files: attached.paths, target: target)
            return .result(value: HelixChatEntity(id: id, name: "New Chat"))
        } catch HelixIntentError.uncertain {
            // The chat may be running with these files.
            throw HelixIntentError.uncertain
        } catch {
            attached.discard()
            throw HelixIntentError(error)
        }
    }
}

/// Shortcuts passes unsaved content, or its own copy that it deletes after the
/// action. A task may read and edit a document later, so it gets a copy that stays.
private struct HelixIntentFiles: Sendable {
    let paths: [String]
    private let folder: URL

    init(_ files: [IntentFile]) throws {
        let folder = FileManager.default.temporaryDirectory
            .appendingPathComponent("Shortcuts-" + UUID().uuidString, isDirectory: true)
        self.folder = folder
        do {
            paths = try files.enumerated().map { index, file in
                if let url = file.fileURL, !Self.temporary(url) { return url.path }
                let place = folder.appendingPathComponent(String(index), isDirectory: true)
                try FileManager.default.createDirectory(at: place, withIntermediateDirectories: true,
                                                        attributes: [.posixPermissions: 0o700])
                let name = (file.filename as NSString).lastPathComponent
                let copy = place.appendingPathComponent(["", "/", ".", ".."].contains(name) ? "File" : name)
                if let url = file.fileURL { try FileManager.default.copyItem(at: url, to: copy) }
                else { try file.data.write(to: copy) }
                return copy.path
            }
        } catch {
            try? FileManager.default.removeItem(at: folder)
            throw error
        }
    }

    /// Only for a chat that didn't start. macOS clears the rest in time.
    func discard() { try? FileManager.default.removeItem(at: folder) }

    private static func temporary(_ url: URL) -> Bool {
        let path = url.resolvingSymlinksInPath().path
        return path.hasPrefix("/private/var/folders/") || path.hasPrefix("/var/folders/") ||
            path.hasPrefix(NSHomeDirectory() + "/Library/Containers/") ||
            path.hasPrefix(NSHomeDirectory() + "/Library/Group Containers/")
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
        var lost: ContinuousClock.Instant?
        while true {
            // The interface ends for an update. The task goes on after it.
            if session.restarting { throw HelixIntentError.restarting }
            let result: HelixObject
            do {
                // A recovered wait can remain open for hours. Reset the
                // outage deadline on contact, before waiting again.
                if lost != nil {
                    _ = try await session.transport.send("service.status")
                    lost = nil
                }
                result = try await session.transport.send(wait ? "thread.wait" : "thread.result",
                                                          ["thread": chat.id]) as? HelixObject ?? [:]
            } catch where wait && Transport.lostContact(error) && !session.stopped {
                // The task survives a restart of its service.
                let since = lost ?? .now
                lost = since
                guard since.duration(to: .now) < .seconds(60) else { throw HelixIntentError(error) }
                try await Task.sleep(for: .seconds(1))
                continue
            } catch { throw session.restarting ? .restarting : HelixIntentError(error) }
            let asks = !result.strings("questions").isEmpty
            switch result.string("status") {
            case "completed": return .result(value: result.string("text"))
            case "failed", "cancelled":
                throw HelixIntentError.ended(result.string("error", "The task was stopped."))
            // A running task may go on while a question is open.
            case "waiting" where asks, "paused" where asks: throw HelixIntentError.waiting
            case "paused": throw HelixIntentError.ended("The task is paused.")
            case "idle": throw HelixIntentError.ended("This chat has no task yet.")
            default: throw HelixIntentError.running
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
        do { _ = try await session.transport.send("thread.result", ["thread": chat.id]) }
        catch { throw HelixIntentError(error) }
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
    func entities(for ids: [String]) async throws -> [HelixProjectEntity] {
        let known = try await all().filter { ids.contains($0.id) }
        // Without the missing one, the chat would start outside any project.
        return known + ids.filter { id in !known.contains { $0.id == id } }.map { HelixProjectEntity(id: $0, name: "Project") }
    }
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
    case offline, waiting, running, restarting, uncertain, changedTarget
    case ended(String)

    /// Shortcuts shows the text of this type only.
    init(_ error: Error) { self = error as? HelixIntentError ?? .ended(error.localizedDescription) }

    var localizedStringResource: LocalizedStringResource {
        switch self {
        case .offline: "Helix can’t reach its service. Open Helix and try again."
        case .changedTarget: "Your account, model or mailbox changed. Check your settings in Helix and run the shortcut again."
        case .waiting: "Helix needs your answer. Open the chat to continue."
        case .running: "The task is still running."
        case .restarting: "Helix is restarting. The task goes on. Get its reply again in a moment."
        case .uncertain: "Helix lost contact with its service. The chat may have started. Check Helix before you try again."
        case .ended(let reason): "\(reason)"
        }
    }
}

@MainActor enum HelixIntents {
    static let sessionChanged = PassthroughSubject<Void, Never>()

    /// Shortcuts can launch Helix just for this action, before its first snapshot.
    static func session() async throws -> HelixSession {
        let (changes, signal) = AsyncStream<Void>.makeStream(bufferingPolicy: .bufferingNewest(1))
        let observer = sessionChanged.sink { signal.yield(()) }
        let timeout = Task {
            try await Task.sleep(for: .seconds(15))
            signal.finish()
        }
        defer { observer.cancel(); timeout.cancel() }
        signal.yield(())
        for await _ in changes {
            if let session = (NSApp?.delegate as? HelixDelegate)?.session {
                if session.connected { return session }
                if session.stopped { throw HelixIntentError.offline }
            }
        }
        try Task.checkCancellation()
        throw HelixIntentError.offline
    }
}

extension HelixSession {
    typealias ShortcutTarget = (account: String, model: String, mailbox: String?)

    var shortcutTarget: ShortcutTarget {
        (provider.string("account"), provider.string("model", "gpt-6.3-astra"), connectedMailbox)
    }

    /// Starts a chat for an action without selecting it.
    func startChat(_ text: String, project: String?, files: [String], target: ShortcutTarget) async throws -> String {
        // While Shortcuts was copying the files the user may have switched accounts.
        try Task.checkCancellation()
        guard target == shortcutTarget else { throw HelixIntentError.changedTarget }
        let id = UUID().uuidString.lowercased()
        var args: HelixObject = [
            "thread": id, "project": project as Any? ?? NSNull(), "text": text, "mode": "local",
            "model": target.model, "files": files, "auto_title": true
        ]
        if !target.account.isEmpty { args["account"] = target.account }
        if let mailbox = target.mailbox { args["gmail"] = mailbox }
        do { _ = try await transport.send("chat.start", args) } catch {
            // Only the reply may be lost. A chat that exists must not be started again.
            if Transport.refused(error) { throw error }
            guard try await started(id) else { throw error }
        }
        reload()
        return id
    }

    /// Whether the service knows this chat. It may be restarting, which takes a while.
    private func started(_ id: String) async throws -> Bool {
        let end = ContinuousClock.now.advanced(by: .seconds(60))
        while !restarting, !stopped, ContinuousClock.now < end {
            do {
                _ = try await transport.send("thread.result", ["thread": id])
                return true
            } catch where Transport.lostContact(error) {
                try? await Task.sleep(for: .seconds(1))
            } catch where Transport.refused(error) {
                return false
            } catch { break }
        }
        throw HelixIntentError.uncertain
    }
}
