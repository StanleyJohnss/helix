import AppKit
import Combine

@MainActor final class HelixDraft: ObservableObject {
    @Published var text = "" {
        didSet { themeSelection = nil }
    }
    /// The selection in the editor being replaced by a theme change.
    var themeSelection: NSRange?
    /// Reserve the position before encoding a pasted image. Later pastes can
    /// finish first, and the original editor need not still be mounted.
    struct Attachment: Identifiable {
        let id = UUID()
        var path: String?
        let isScreen: Bool

        init(path: String?) {
            self.path = path
            // An in-flight paste always becomes a PNG. Classify picked files
            // once, in the same order and by the same signatures as media::mime.
            isScreen = path.map(Self.isImage) ?? true
        }

        static func imageName(_ path: String) -> Bool {
            ["png", "jpg", "jpeg", "jfif", "gif", "webp"].contains((path as NSString).pathExtension.lowercased())
        }

        private static func isImage(_ path: String) -> Bool {
            let url = URL(fileURLWithPath: path)
            guard let values = try? url.resourceValues(forKeys: [.isRegularFileKey]) else { return imageName(path) }
            guard values.isRegularFile == true else { return false }
            guard let file = try? FileHandle(forReadingFrom: url) else { return imageName(path) }
            defer { try? file.close() }
            guard let head = try? file.read(upToCount: 12) else { return false }
            return head.starts(with: [0x89, 0x50, 0x4e, 0x47, 13, 10, 26, 10])
                || head.starts(with: [0xff, 0xd8, 0xff])
                || head.starts(with: "GIF87a".utf8) || head.starts(with: "GIF89a".utf8)
                || (head.starts(with: "RIFF".utf8) && head.dropFirst(8).starts(with: "WEBP".utf8))
        }
    }
    @Published private(set) var attachments: [Attachment] = []
    var files: [String] {
        get { attachments.compactMap(\.path) }
        set { attachments = newValue.map { Attachment(path: $0) } }
    }
    weak var messageEditor: NSTextView?
    // The input method owns the text until it commits or cancels. Keep the
    // numbering at each operation, including removals after a failed paste.
    private enum ScreenEdit {
        case insert(Range<Int>)
        case remove(Int, count: Int)
    }
    private var screenEdits: [ScreenEdit] = []
    var screens: [Attachment] { attachments.filter(\.isScreen) }

    /// Places the message points at.
    @Published var context: [HelixContext] = []
    @Published var pendingPaste = 0
    @Published var foldedRequests = Set<String>()
    @Published var model = ""
    @Published var effort = ""
    @Published var speed = ""
    @Published var speedReset = false
    private(set) var selectionLoaded = false
    // Keep a retired selection across restarts until the owner replaces it.
    var needsEffortChoice: Bool { effort == "persistent" }
    var savedMode: String { needsEffortChoice ? "persistent" : "local" }
    var hasMessage: Bool {
        !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !files.isEmpty || !context.isEmpty
    }
    @Published var sending = false
    @Published var focus = 0
    /// Zero means no explicit request, even if a question replaced the editor at launch.
    var focusSeen = 0
    /// A saved prompt that Quick Open sent to the composer.
    @Published var prompt: HelixPrompt?
    /// Kept here so the fields survive leaving the chat.
    @Published var step: HelixPromptStep?
    @Published var stepValues: [String: String] = [:]
    @Published var questionID: String?
    @Published var questionFocus: UUID?
    var expanded: [String: Bool] = [:]
    var visibleRow: String?
    /// The place inside that row, if the reader has been there.
    var place: TranscriptPlace?
    var pinned = true

    func attach(_ urls: [URL], referencing: Bool = false) {
        let first = screens.count + 1
        for url in urls where url.isFileURL && !attachments.contains(where: { $0.path == url.path }) {
            attachments.append(Attachment(path: url.path))
        }
        if referencing { insertScreens(first..<(screens.count + 1)) }
    }

    func reservePaste() -> UUID {
        let item = Attachment(path: nil)
        attachments.append(item)
        let number = screens.count
        insertScreens(number..<(number + 1))
        return item.id
    }

    func finishPaste(_ id: UUID, url: URL) {
        guard let index = attachments.firstIndex(where: { $0.id == id }) else { return }
        attachments[index].path = url.path
    }

    func removeAttachment(_ id: UUID) {
        let before = screens
        attachments.removeAll { $0.id == id }
        if let index = before.firstIndex(where: { $0.id == id }) {
            removeScreen(index + 1, count: before.count)
        }
    }

    // The title bar or a pending question can create the draft before this
    // chat's first snapshot. Later snapshots must preserve deliberate edits.
    func loadSelection(from runs: [HelixObject]) {
        guard !selectionLoaded else { return }
        selectionLoaded = true
        if let last = runs.last(where: { $0.string("parent").isEmpty }) {
            model = last.string("model")
            effort = last.string("mode") == "persistent" ? "persistent" : last.string("effort")
            speed = last.string("speed")
        }
    }

    func restore(_ item: HelixRestartState.Draft) {
        text = item.restoredText
        files = item.files
        context = item.context ?? []
        model = item.model ?? ""
        effort = item.mode == "persistent" ? "persistent" : item.effort ?? ""
        selectionLoaded = item.model != nil || item.unsent == true || !effort.isEmpty
        speed = item.speed ?? (item.fast == true ? "priority" : "")
        expanded = item.expanded
        questionID = item.question
        visibleRow = item.row
        pinned = item.row == nil
    }
}

extension HelixDraft {
    func finishScreenEdits() {
        guard !screenEdits.isEmpty, messageEditor?.hasMarkedText() != true else { return }
        let pending = screenEdits
        screenEdits.removeAll()
        for edit in pending {
            switch edit {
            case .insert(let numbers): insertScreens(numbers)
            case .remove(let number, let count): removeScreen(number, count: count)
            }
        }
    }

    func insertScreens(_ numbers: Range<Int>) {
        guard !numbers.isEmpty else { return }
        if messageEditor?.hasMarkedText() == true || !screenEdits.isEmpty {
            screenEdits.append(.insert(numbers))
            return
        }
        let tags = numbers.map { "[Screen \($0)]" }.joined(separator: " ")
        guard let editor = messageEditor, editor.string == text, editor.isEditable else {
            text += tags
            return
        }
        // Attaching a file must never overwrite the selected part of a draft.
        let insertion = NSRange(location: NSMaxRange(editor.selectedRange()), length: 0)
        editor.breakUndoCoalescing()
        editor.setSelectedRange(insertion)
        editor.insertText(tags, replacementRange: insertion)
        editor.breakUndoCoalescing()
    }

    func removeScreen(_ removed: Int, count: Int) {
        if messageEditor?.hasMarkedText() == true || !screenEdits.isEmpty {
            screenEdits.append(.remove(removed, count: count))
            return
        }
        let updated = HelixScreenTags.removing(removed, from: text, count: count)
        if text != updated { text = updated }
    }

    /// Both withdrawn and undelivered messages may join a nonempty draft.
    func appendFollowup(_ message: String, files: [HelixSentFile], places: [HelixContext]) -> [String] {
        var missing: [String] = []
        var numbers: [Int?] = []
        for file in files {
            guard let path = file.path, FileManager.default.isReadableFile(atPath: path) else {
                missing.append(file.name)
                if Attachment.imageName(file.name) { numbers.append(nil) }
                continue
            }
            let url = URL(fileURLWithPath: path)
            attach([url])
            if let index = screens.firstIndex(where: { $0.path == url.path }) { numbers.append(index + 1) }
        }
        let addition = HelixScreenTags.retracted(message, numbers: numbers)
        if !text.isEmpty && !addition.isEmpty { text += "\n" }
        text += addition
        // Keep every selection even when combining drafts exceeds the send limit.
        context += places
        focus += 1
        return missing
    }
}
