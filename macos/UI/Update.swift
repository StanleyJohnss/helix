import AppKit
import SwiftUI

/// A one-use checkpoint for a user-requested restart. It never contains
/// account credentials or executable actions.
struct HelixRestartState: Codable {
    struct Draft: Codable {
        let text: String
        let files: [String]
        let mode: String
        let row: String?
        let expanded: [String: Bool]
        let question: String?
        let effort: String?
        let unsent: Bool?
        let project: String?
        var model: String? = nil
        /// Saved by versions that knew only Fast.
        var fast: Bool? = nil
        var speed: String? = nil
        var context: [HelixContext]? = nil
        /// For an unsent project chat. The service checks its identity before use.
        var worktree: [String: String]? = nil
        // An older interface saved search details outside the draft text.
        // Preserve the owner's unsent words in the editor during an upgrade.
        var topic: String? = nil
        var restoredText: String {
            guard let topic, !topic.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                  !text.contains(topic) else { return text }
            return text.isEmpty ? topic : text + "\n\n" + topic
        }
    }
    let page: String
    let thread: String?
    let sidebar: Bool
    let activityVisible: Bool?
    let drafts: [String: Draft]
    let answers: [String: [String: HelixReply]]
    var notes: [String: HelixNoteDraft.Saved]? = nil

    private static func file(_ root: URL) -> URL { root.appendingPathComponent("ui-restart.json") }

    func save(_ root: URL, preflight: Bool) throws {
        let data = try JSONEncoder().encode(self)
        let temp = root.appendingPathComponent(".ui-" + UUID().uuidString)
        let fd = open(temp.path, O_CREAT | O_EXCL | O_CLOEXEC | O_NOFOLLOW | O_WRONLY, 0o600)
        guard fd >= 0 else { throw CocoaError(.fileWriteNoPermission) }
        let handle = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        defer { unlink(temp.path) }
        try handle.write(contentsOf: data)
        try handle.synchronize()
        try handle.close()
        if !preflight && rename(temp.path, Self.file(root).path) != 0 {
            throw CocoaError(.fileWriteUnknown)
        }
    }

    static func load(_ root: URL) throws -> Self? {
        let fd = open(file(root).path, O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC)
        guard fd >= 0 else {
            if errno == ENOENT { return nil }
            throw CocoaError(.fileReadNoPermission)
        }
        let handle = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        var info = stat()
        guard fstat(fd, &info) == 0, info.st_uid == geteuid(), info.st_mode & S_IFMT == S_IFREG,
              info.st_mode & 0o077 == 0, info.st_nlink == 1 else { throw CocoaError(.fileReadNoPermission) }
        return try JSONDecoder().decode(Self.self, from: handle.readToEnd() ?? Data())
    }

    static func clear(_ root: URL) throws {
        if unlink(file(root).path) != 0 && errno != ENOENT { throw CocoaError(.fileWriteNoPermission) }
    }
}

@MainActor struct HelixUpdateButton: View {
    @ObservedObject var session: HelixSession
    var size: CGFloat = 29
    var glyphSize: CGFloat = 16

    var body: some View {
        if session.connected && session.update.string("status") == "ready" {
            let label = session.hasActiveWork ? "Update When Ready" : "Update & Restart"
            HelixIconButton("arrow.up.circle.fill", label, id: "update.start",
                            hint: "Restarts Helix when active work can pause safely.", size: size, glyphSize: glyphSize) {
                session.startUpdate()
            }
            .foregroundStyle(Color.helixMint)
            .disabled(session.working.contains("update"))
        }
    }
}

@MainActor struct HelixUpdateStatus: View {
    @ObservedObject var session: HelixSession
    private var status: String { session.update.string("status") }

    var body: some View {
        switch status {
        case "deferred":
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Label("Update queued", systemImage: "clock.arrow.circlepath")
                    // With no task at work, an unanswered macOS prompt is the usual cause.
                    if !session.hasActiveWork {
                        Text("If macOS asks for Keychain access, answer it to continue.")
                            .font(.system(size: 11)).foregroundStyle(Color.helixMuted)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                Spacer(minLength: 4)
                HelixIconButton("xmark", "Cancel queued update", id: "update.cancel",
                                hint: "Keeps this version running.", size: 24) { session.cancelUpdate() }
            }
            .help("Helix will restart when active work can pause safely.")
            .padding(.leading, 9)
        case "downloading", "installing":
            HStack(spacing: 8) {
                ProgressView().controlSize(.small).accessibilityHidden(true)
                Text(status == "installing" ? "Restarting Helix…" : "Downloading update…")
            }
            .foregroundStyle(.secondary)
            .padding(.vertical, 4)
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("helix.update.progress")
        case "error":
            Button { session.checkUpdates() } label: {
                Label("Review update issue", systemImage: "exclamationmark.circle")
            }
            .buttonStyle(.plain)
            .foregroundStyle(.secondary)
            .padding(.vertical, 5)
            .accessibilityIdentifier("helix.update.issue")
        default: EmptyView()
        }
    }
}

@MainActor struct HelixUpdateDetails: View {
    @ObservedObject var session: HelixSession
    private var update: HelixObject { session.update }
    private var status: String { update.string("status") }
    private var heading: String {
        switch status {
        case "ready": return "Ready to update"
        case "deferred": return "Update queued"
        case "installing": return "Restarting Helix…"
        case "checking": return "Checking for updates…"
        case "downloading": return "Downloading update…"
        case "error": return "Couldn’t update Helix"
        case "current" where update.string("source") == "local": return "No local update found"
        case "current" where update.string("message").isEmpty: return "Helix is up to date"
        default: return "Helix updates"
        }
    }

    var body: some View {
        HStack(alignment: .top, spacing: 16) {
            HelixMark(size: 54)
            VStack(alignment: .leading, spacing: 9) {
                Text(heading).font(.title3.weight(.semibold))
                    .accessibilityAddTraits(.isHeader)
                    .accessibilityIdentifier("helix.update.heading")
                    .onChange(of: status) { AccessibilityNotification.Announcement(heading).post() }
                if let version = update["version"] as? String {
                    let build = max(update.number("build"), update.number("available"))
                    Text(build > 0 ? "Helix " + version + " · Build " + String(build) : "Helix " + version)
                        .fontWeight(.medium)
                }
                if update.string("source") == "local" && status == "current" {
                    Text("This copy checks for signed builds prepared on this Mac. No online channel is configured.")
                        .fixedSize(horizontal: false, vertical: true)
                }
                if let message = update["message"] as? String, !message.isEmpty {
                    Text(verbatim: message).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                }
                if status == "ready" || status == "deferred" {
                    Text("Helix will restart when active work can pause safely. Your drafts will reopen.")
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if status == "downloading", let progress = update["progress"] as? Double {
                    ProgressView(value: min(1, max(0, progress))).accessibilityLabel("Update download")
                } else if ["checking", "downloading", "installing"].contains(status) {
                    ProgressView().controlSize(.small).accessibilityHidden(true)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        HStack {
            Spacer()
            Button("Done") { session.dialog = nil }.keyboardShortcut(.cancelAction)
                .accessibilityIdentifier("helix.update.done")
            switch status {
            case "ready":
                Button(session.hasActiveWork ? "Update When Ready" : "Update & Restart") {
                    session.startUpdate()
                }
                .accessibilityIdentifier("helix.update.confirm")
                .accessibilityHint("Restarts Helix when active work can pause safely.")
                .keyboardShortcut(.defaultAction)
                .disabled(session.working.contains("update"))
            case "deferred":
                Button("Cancel Update") { session.cancelUpdate() }
            case "error", "idle":
                Button("Check Again") { session.checkUpdates(retry: true) }
            default: EmptyView()
            }
        }
    }
}
