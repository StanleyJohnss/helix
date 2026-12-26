import AppKit
import Combine
import AVFoundation
import Speech

struct HelixVoiceRequest: Sendable {
    let settings: HelixVoicePreferences
    let locale: String
    var localNames: [String] = []
    var folders: [String] = []

    /// Apple accepts up to 100 short phrases. Start with names the user
    /// can see, then look one level into the project only on a voice request.
    func phrases() -> [String] {
        var seen = Set<String>(), words: [String] = []
        func append(_ text: String) {
            let word = text.trimmingCharacters(in: .whitespacesAndNewlines)
            guard words.count < 100, word.count > 1, word.count <= 80, word.contains(where: \.isLetter),
                  seen.insert(word.lowercased()).inserted else { return }
            words.append(word)
        }
        func add(_ name: String) {
            let file = (name as NSString).lastPathComponent
            let stem = (file as NSString).deletingPathExtension
            append(stem)
            if file != stem { append(file) }
            for part in stem.split(whereSeparator: { !$0.isLetter && !$0.isNumber }) {
                append(String(part))
            }
        }
        for name in localNames + folders { add(name) }
        for term in ["Helix", "Astra", "SwiftUI", "AppKit", "Quick Entry", "worktree", "rusqlite"] { append(term) }
        for folder in folders where words.count < 100 {
            guard let files = FileManager.default.enumerator(at: URL(fileURLWithPath: folder),
                includingPropertiesForKeys: [], options: [.skipsHiddenFiles, .skipsSubdirectoryDescendants]) else { continue }
            for case let file as URL in files {
                if words.count == 100 || Task.isCancelled { break }
                add(file.lastPathComponent)
            }
        }
        return words
    }
}

enum HelixVoiceIssue: Error, Equatable {
    case microphone, speech, offline, audio, silence, interrupted, edited, whisperSetup, whisper

    var message: String {
        switch self {
        case .microphone: "Allow Helix to use the microphone in System Settings."
        case .speech: "Allow Helix to use Speech Recognition in System Settings."
        case .offline: "Enable Dictation for this language in Keyboard settings and wait for its download."
        case .audio: "Check the input device in Sound settings."
        case .silence: "No speech detected. Try again closer to the microphone."
        case .interrupted: "Dictation stopped. Your draft is still here."
        case .edited: "Dictation paused to keep your edits. Start again to continue."
        case .whisperSetup: "Choose a local whisper-cli and model in Background settings."
        case .whisper: "Whisper couldn’t transcribe this recording. Check the executable and model."
        }
    }
}

/// Track only the text owned by recognition. Edits before or after it are
/// preserved. If the user edits the provisional words, they take precedence.
@MainActor final class HelixDictationEdit {
    var inserting = false
    private var edited = false
    private var span: NSRange

    init(text: String, selection: NSRange) {
        let previous = text as NSString
        // Never remove a user's selection to make space for a transcription.
        let end = selection.location == NSNotFound ? previous.length : min(NSMaxRange(selection), previous.length)
        span = NSRange(location: end, length: 0)
    }

    struct Replacement {
        let range: NSRange
        let text: String
        let selection: NSRange
    }

    // Use the edit range, since typed text can share a prefix with speech.
    func changed(_ storage: NSTextStorage) {
        guard !inserting, storage.editedMask.contains(.editedCharacters) else { return }
        let range = storage.editedRange
        let oldEnd = NSMaxRange(range) - storage.changeInLength
        if oldEnd <= span.location {
            span.location += storage.changeInLength
        } else if range.location < NSMaxRange(span) {
            edited = true
        }
    }

    func receive(_ phrase: String, in draft: String, selection: NSRange) throws -> Replacement? {
        let spoken = phrase.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !spoken.isEmpty else { return nil }
        let current = draft as NSString
        guard !edited else { throw HelixVoiceIssue.edited }
        guard let typed = Range(span, in: draft) else { throw HelixVoiceIssue.edited }
        let left = draft[..<typed.lowerBound].last, right = draft[typed.upperBound...].first
        var insert = spoken
        if let left, !left.isWhitespace, !"([{/«“\"".contains(left),
           let first = spoken.first, !",.!?:;)]}»”".contains(first) { insert = " " + insert }
        if let right, !right.isWhitespace, !",.!?:;)]}»”".contains(right) { insert.append(" ") }
        let range = span
        span.length = insert.utf16.count
        if current.substring(with: range) == insert { return nil }
        var cursor = selection
        if cursor.location == NSNotFound || cursor.location == NSMaxRange(range) && cursor.length == 0 {
            cursor = NSRange(location: NSMaxRange(span), length: 0)
        } else if cursor.location >= NSMaxRange(range) {
            cursor.location += span.length - range.length
        } else if NSMaxRange(cursor) > range.location {
            throw HelixVoiceIssue.edited
        }
        return Replacement(range: range, text: insert, selection: cursor)
    }
}

@MainActor protocol HelixVoiceDriver: AnyObject {
    typealias Response = @MainActor (Result<String, HelixVoiceIssue>, Bool) -> Void
    func start(_ request: HelixVoiceRequest, eligible: @MainActor () -> Bool, response: @escaping Response) async throws
    func finish()
    func cancel()
}

/// One microphone can belong to one visible draft. A ticket invalidates every
/// late permission, partial result and transcription when the owner changes.
@MainActor final class HelixVoiceInput: ObservableObject {
    static let shared = HelixVoiceInput()
    enum Phase: Equatable {
        case idle, requesting, listening, transcribing, failed(HelixVoiceIssue), cancelled
        var busy: Bool { self == .requesting || self == .listening || self == .transcribing }
    }

    @Published private(set) var phase: Phase = .idle
    private weak var owner: AnyObject?
    private var recorder: HelixVoiceDriver?
    private var permission: Task<Void, Never>?
    private var ticket = 0
    private let make: @MainActor () -> HelixVoiceDriver
    private var observers: [NSObjectProtocol] = []
    private var escape: Any?

    init(make: @escaping @MainActor () -> HelixVoiceDriver = { HelixLocalRecorder() }) {
        self.make = make
    }

    func owns(_ draft: AnyObject) -> Bool { owner === draft }
    func busy(_ draft: AnyObject) -> Bool { owns(draft) && phase.busy }

    func handleEscape(_ event: NSEvent, in editor: NSTextView) -> Bool {
        guard phase.busy, event.keyCode == 53, event.window === editor.window,
              !editor.hasMarkedText() else { return false }
        cancel()
        return true
    }

    func begin(for draft: AnyObject, editor: NSTextView, request: HelixVoiceRequest,
               valid: @escaping @MainActor () -> Bool) {
        cancel()
        owner = draft
        guard !editor.hasMarkedText(), editor.isEditable, valid() else { phase = .failed(.edited); return }
        let edit = HelixDictationEdit(text: editor.string, selection: editor.selectedRange())
        if let storage = editor.textStorage {
            observers.append(NotificationCenter.default.addObserver(
                forName: NSTextStorage.willProcessEditingNotification, object: storage, queue: .main
            ) { note in
                MainActor.assumeIsolated {
                    if let storage = note.object as? NSTextStorage { edit.changed(storage) }
                }
            })
        }
        let active = ticket
        let driver = make()
        recorder = driver
        phase = .requesting
        if let window = editor.window {
            for name in [NSWindow.willCloseNotification, NSWindow.willMiniaturizeNotification,
                         NSWindow.didResignKeyNotification, NSWindow.didUpdateNotification] {
                observers.append(NotificationCenter.default.addObserver(forName: name, object: window, queue: .main) {
                    [weak self, weak window, weak editor] note in
                    MainActor.assumeIsolated {
                        guard let self, self.ticket == active else { return }
                        if note.name == NSWindow.didResignKeyNotification || note.name == NSWindow.didUpdateNotification {
                            // The microphone permission sheet itself can take the keyboard.
                            if self.phase == .requesting { return }
                            if note.name == NSWindow.didUpdateNotification && window?.firstResponder === editor { return }
                        }
                        self.cancel()
                    }
                })
            }
        }
        escape = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self, weak editor] event in
            MainActor.assumeIsolated {
                guard let self, let editor, self.ticket == active else { return false }
                return self.handleEscape(event, in: editor)
            } ? nil : event
        }
        permission = Task { [weak self, weak editor] in
            do {
                try Task.checkCancellation()
                try await driver.start(request, eligible: { [weak self, weak editor] in
                    guard let self, self.ticket == active, self.owner != nil, let editor else { return false }
                    return valid() && editor.window?.isKeyWindow != false
                }) { [weak self, weak editor] result, final in
                    guard let self, self.ticket == active else { return }
                    guard let editor, self.owner != nil, valid() else { self.cancel(); return }
                    do {
                        let phrase = try result.get()
                        guard editor.isEditable, !editor.hasMarkedText() else { throw HelixVoiceIssue.edited }
                        if let update = try edit.receive(phrase, in: editor.string, selection: editor.selectedRange()) {
                            // Use AppKit's edit path to keep selection, undo, slash commands and draft state in sync.
                            edit.inserting = true
                            defer { edit.inserting = false }
                            editor.insertText(update.text, replacementRange: update.range)
                            editor.setSelectedRange(update.selection)
                        }
                        if final {
                            self.end(phrase.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? .failed(.silence) : .idle)
                        }
                    } catch {
                        self.end(.failed(error as? HelixVoiceIssue ?? .interrupted))
                    }
                }
                guard let self, self.ticket == active else { return }
                guard valid(), editor != nil, editor?.window?.isKeyWindow != false else { self.cancel(); return }
                self.phase = .listening
            } catch {
                guard let self, self.ticket == active else { return }
                if error is CancellationError { self.cancel() }
                else { self.end(.failed(error as? HelixVoiceIssue ?? .interrupted)) }
            }
        }
    }

    func finish(for draft: AnyObject) {
        guard owns(draft) else { return }
        if phase == .listening { finish() }
        else if phase == .requesting { cancel() }
    }

    private func finish() {
        phase = .transcribing
        recorder?.finish()
    }

    func cancel(for draft: AnyObject) {
        if owns(draft) { cancel() }
    }

    func cancel() {
        end(phase.busy ? .cancelled : .idle)
    }

    private func end(_ next: Phase) {
        ticket += 1
        permission?.cancel()
        permission = nil
        recorder?.cancel()
        recorder = nil
        if let escape { NSEvent.removeMonitor(escape) }
        escape = nil
        for observer in observers { NotificationCenter.default.removeObserver(observer) }
        observers.removeAll()
        // Keep failures attached to the draft that displays the hint.
        if case .failed = next {
            phase = next
            return
        }
        owner = nil
        if phase != next { phase = next }
    }
}

/// The offline precondition is separate from the flag on the request. Apple
/// only honors the latter when the selected recognizer supports local speech.
struct HelixVoiceAccess {
    var speech: () async -> Bool = {
        switch SFSpeechRecognizer.authorizationStatus() {
        case .authorized: return true
        case .notDetermined:
            return await withCheckedContinuation { continuation in
                SFSpeechRecognizer.requestAuthorization { continuation.resume(returning: $0 == .authorized) }
            }
        default: return false
        }
    }
    var microphone: () async -> Bool = {
        switch AVCaptureDevice.authorizationStatus(for: .audio) {
        case .authorized: return true
        case .notDetermined: return await AVCaptureDevice.requestAccess(for: .audio)
        default: return false
        }
    }

    @MainActor func require(_ engine: HelixVoicePreferences.Engine,
                            localModel: () -> Bool) async throws {
        if engine == .apple {
            guard await speech() else { throw HelixVoiceIssue.speech }
            try Task.checkCancellation()
            guard localModel() else { throw HelixVoiceIssue.offline }
        }
        try Task.checkCancellation()
        guard await microphone() else { throw HelixVoiceIssue.microphone }
        try Task.checkCancellation()
    }
}

@MainActor final class HelixLocalRecorder: HelixVoiceDriver {
    private var engine: AVAudioEngine?
    private var configurationChanged: NSObjectProtocol?
    private var recognizer: SFSpeechRecognizer?
    private var recognition: SFSpeechRecognitionTask?
    private var speech: SFSpeechAudioBufferRecognitionRequest?
    private var whisper: HelixWhisper?

    func start(_ request: HelixVoiceRequest, eligible: @MainActor () -> Bool, response: @escaping Response) async throws {
        #if HELIX_UI_TESTING
        // Fixture clicks must never prompt for a device permission.
        if ProcessInfo.processInfo.environment["HELIX_UI_SMOKE"] != nil { throw HelixVoiceIssue.microphone }
        #endif
        let settings = request.settings
        if settings.engine == .whisper { try HelixWhisper.check(settings) }
        try await HelixVoiceAccess().require(settings.engine) {
            recognizer = SFSpeechRecognizer(locale: Locale(identifier: request.locale))
            return recognizer?.supportsOnDeviceRecognition == true && recognizer?.isAvailable == true
        }

        let phrases = settings.engine == .apple ? await request.localPhrases() : []
        try Task.checkCancellation()
        guard eligible() else { throw CancellationError() }
        let capture = AVAudioEngine()
        let input = capture.inputNode
        let format = input.outputFormat(forBus: 0)
        guard format.sampleRate > 0, format.channelCount > 0 else { throw HelixVoiceIssue.audio }
        if settings.engine == .apple {
            guard let recognizer, recognizer.supportsOnDeviceRecognition else { throw HelixVoiceIssue.offline }
            let task = Self.speechRequest(phrases)
            speech = task
            recognition = recognizer.recognitionTask(with: task) { result, error in
                let text = result?.bestTranscription.formattedString
                let final = result?.isFinal == true
                DispatchQueue.main.async {
                    if let text { response(.success(text), final) }
                    if let error, !final {
                        let noSpeech = (error as NSError).code == 1110
                        response(.failure(noSpeech ? .silence : .offline), true)
                    }
                }
            }
            input.installTap(onBus: 0, bufferSize: 1024, format: nil, block: Self.appleTap(task))
        } else {
            let local = try HelixWhisper(settings: settings, format: format, response: response)
            whisper = local
            input.installTap(onBus: 0, bufferSize: 2048, format: nil, block: local.tap())
        }
        engine = capture
        configurationChanged = NotificationCenter.default.addObserver(
            forName: .AVAudioEngineConfigurationChange, object: capture, queue: nil
        ) { [weak self] _ in
            // AVAudioEngine cannot be torn down on its own notification callback.
            DispatchQueue.main.async {
                if self?.engine != nil { response(.failure(.audio), true) }
            }
        }
        do {
            capture.prepare()
            try capture.start()
        } catch {
            releaseMicrophone()
            throw HelixVoiceIssue.audio
        }
    }

    private nonisolated static func appleTap(_ request: SFSpeechAudioBufferRecognitionRequest) -> AVAudioNodeTapBlock {
        { buffer, _ in request.append(buffer) }
    }

    static func speechRequest(_ phrases: [String]) -> SFSpeechAudioBufferRecognitionRequest {
        let request = SFSpeechAudioBufferRecognitionRequest()
        request.requiresOnDeviceRecognition = true
        request.shouldReportPartialResults = true
        request.addsPunctuation = true
        request.taskHint = .dictation
        request.contextualStrings = phrases
        return request
    }

    private func releaseMicrophone() {
        if let configurationChanged { NotificationCenter.default.removeObserver(configurationChanged) }
        configurationChanged = nil
        guard let engine else { return }
        engine.inputNode.removeTap(onBus: 0)
        engine.stop()
        self.engine = nil
    }

    func finish() {
        releaseMicrophone()
        speech?.endAudio()
        recognition?.finish()
        whisper?.finish()
    }

    func cancel() {
        releaseMicrophone()
        recognition?.cancel()
        whisper?.cancel()
        whisper = nil
        recognition = nil
        speech = nil
        recognizer = nil
    }
}

extension HelixVoiceRequest {
    nonisolated func localPhrases() async -> [String] { phrases() }
}
