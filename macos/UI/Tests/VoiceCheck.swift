import AppKit
import AVFoundation
import Combine

@MainActor private final class Recording: HelixVoiceDriver {
    var response: Response?
    var finished = false
    var cancelled = false
    var beforeAcquisition: (() -> Void)?
    var activated = false

    func start(_ request: HelixVoiceRequest, eligible: @MainActor () -> Bool, response: @escaping Response) async throws {
        await Task.yield()
        beforeAcquisition?()
        guard eligible() else { throw CancellationError() }
        activated = true
        self.response = response
    }
    func finish() { finished = true }
    func cancel() { cancelled = true }
}

@main @MainActor private struct VoiceCheck {
    static func main() async throws {
        _ = NSApplication.shared
        let work = URL(fileURLWithPath: CommandLine.arguments[1])
        try phrases(work)
        try await permissions()
        try await draft()
        try await whisper(work)
        print("On-device voice, permissions, draft ownership, editing and local Whisper checks passed.")
    }

    private static func phrases(_ work: URL) throws {
        let file = work.appendingPathComponent("Проверка.swift")
        try Data().write(to: file)
        var request = HelixVoiceRequest(settings: .init(), locale: "ru-RU",
                                        localNames: ["QuickEntry.swift", "quickentry", "HelixStyle", "QuickEntry"],
                                        folders: [work.path])
        let names = request.phrases()
        precondition(names.filter { $0.lowercased() == "quickentry" }.count == 1)
        precondition(names.contains("Проверка") && names.contains("HelixStyle") && names.contains("SwiftUI"))
        request.localNames = (1...200).map { "Module\($0)" }
        let speech = HelixLocalRecorder.speechRequest(request.phrases())
        precondition(speech.contextualStrings.count == 100 && speech.requiresOnDeviceRecognition)
        precondition(speech.shouldReportPartialResults)
        typealias Language = HelixVoicePreferences.Language
        precondition(Language.auto.locale(keyboard: "ru") == "ru-RU")
        precondition(Language.auto.locale(keyboard: nil, preferred: ["en-GB"]) == "en-US")
        precondition(Language.en.locale(keyboard: "ru") == "en-US")
    }

    private static func permissions() async throws {
        let forbidden = HelixVoiceAccess(speech: { false }, microphone: { preconditionFailure("No microphone prompt") })
        do {
            try await forbidden.require(.apple) { true }
            preconditionFailure("Speech denial must stop recording")
        } catch HelixVoiceIssue.speech {}
        let offline = HelixVoiceAccess(speech: { true }, microphone: { preconditionFailure("No microphone prompt") })
        do {
            try await offline.require(.apple) { false }
            preconditionFailure("No fallback to online speech")
        } catch HelixVoiceIssue.offline {}
        let local = HelixVoiceAccess(speech: { preconditionFailure("No Apple Speech prompt") }, microphone: { false })
        do {
            try await local.require(.whisper) { preconditionFailure("No Apple model check") }
            preconditionFailure("Microphone denial must stop recording")
        } catch HelixVoiceIssue.microphone {}
    }

    private static func draft() async throws {
        let first = NSObject(), second = NSObject()
        let editor = NSTextView(frame: NSRect(x: 0, y: 0, width: 340, height: 112))
        editor.isEditable = true
        editor.isRichText = false
        editor.string = "Check 🧪"
        editor.setSelectedRange(NSRange(location: editor.string.utf16.count, length: 0))
        var recordings: [Recording] = []
        let voice = HelixVoiceInput { let next = Recording(); recordings.append(next); return next }
        let request = HelixVoiceRequest(settings: .init(), locale: "en-US")
        func listen(_ owner: NSObject) async -> Recording {
            voice.begin(for: owner, editor: editor, request: request) { true }
            precondition(voice.phase == .requesting)
            for await state in voice.$phase.values where state != .requesting {
                precondition(state == .listening)
                break
            }
            return recordings.last!
        }

        precondition(voice.phase == .idle)
        let recording = await listen(first)
        recording.response?(.success("код"), false)
        precondition(editor.string == "Check 🧪 код")
        editor.insertText(" please", replacementRange: editor.selectedRange())
        recording.response?(.success("код HelixStyle"), false)
        precondition(editor.string == "Check 🧪 код HelixStyle please")
        editor.insertText("A: ", replacementRange: NSRange(location: 0, length: 0))
        voice.finish(for: first)
        precondition(recording.finished && voice.phase == .transcribing)
        recording.response?(.success("код HelixStyle."), true)
        precondition(voice.phase == .idle && editor.string == "A: Check 🧪 код HelixStyle. please")
        let stale = await listen(first)
        let active = await listen(second)
        let previous = editor.string
        stale.response?(.success("Late answer"), true)
        precondition(stale.cancelled && voice.busy(second) && editor.string == previous)
        let escape = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0,
                                      windowNumber: 0, context: nil, characters: "\u{1b}",
                                      charactersIgnoringModifiers: "\u{1b}", isARepeat: false, keyCode: 53)!
        precondition(voice.handleEscape(escape, in: editor))
        active.response?(.success("After cancellation"), true)
        precondition(active.cancelled && voice.phase == .cancelled && editor.string == previous)
        let editing = await listen(second)
        editing.response?(.success("original"), false)
        editor.insertText("revised", replacementRange: (editor.string as NSString).range(of: "original"))
        let changed = editor.string
        editing.response?(.success("original recognition"), true)
        precondition(voice.phase == .failed(.edited) && editor.string == changed)

        let error = await listen(first)
        error.response?(.failure(.offline), true)
        precondition(voice.phase == .failed(.offline) && !voice.busy(first) && editor.string == changed)

        // A user's insertion can have exactly the same prefix as the
        // recognition. It must not become the next replacement target.
        editor.string = ""
        let overlap = await listen(first)
        overlap.response?(.success("cat"), false)
        editor.insertText("caterpillar ", replacementRange: NSRange(location: 0, length: 0))
        editor.setSelectedRange(NSRange(location: 12, length: 0))
        overlap.response?(.success("cats"), true)
        var issues: [String] = []
        if editor.string != "caterpillar cats" { issues.append("Replaced a typed prefix: \(editor.string)") }

        editor.string = ""
        let replaced = await listen(first)
        replaced.response?(.success("cat"), false)
        editor.insertText("catalog", replacementRange: NSRange(location: 0, length: 3))
        replaced.response?(.success("cats"), true)
        if editor.string != "catalog" { issues.append("Replaced a hand edit: \(editor.string)") }

        var eligible = true
        let delayed = Recording()
        delayed.beforeAcquisition = { eligible = false }
        let pending = HelixVoiceInput { delayed }
        pending.begin(for: first, editor: editor, request: request) { eligible }
        for await state in pending.$phase.values where state != .requesting {
            if delayed.activated || state != .cancelled { issues.append("Acquired the microphone after focus left") }
            break
        }
        if !issues.isEmpty {
            print(issues.joined(separator: "\n"))
            exit(1)
        }
    }

    private static func whisper(_ work: URL) async throws {
        let cli = work.appendingPathComponent("whisper test")
        let model = work.appendingPathComponent("модель test.bin")
        try Data().write(to: model)
        let script = """
        #!/usr/bin/python3 -I
        import io, sys, wave
        assert sys.argv[1] == '--model' and sys.argv[2].endswith('модель test.bin')
        assert sys.argv[3:] == ['--language', 'auto', '--no-timestamps', '--no-prints', '--file', '-']
        with wave.open(io.BytesIO(sys.stdin.buffer.read()), 'rb') as wav:
            assert (wav.getframerate(), wav.getsampwidth(), wav.getnchannels()) == (16000, 2, 1)
            assert 7800 <= wav.getnframes() <= 8000
        print('Проверка SwiftUI')
        """
        try script.write(to: cli, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: cli.path)
        let settings = HelixVoicePreferences(engine: .whisper, language: .auto, executable: cli.path, model: model.path)
        try HelixWhisper.check(settings)
        let format = AVAudioFormat(standardFormatWithSampleRate: 48_000, channels: 1)!
        let sample = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 24_000)!
        sample.frameLength = sample.frameCapacity
        sample.floatChannelData![0].initialize(repeating: 0, count: Int(sample.frameLength))
        var local: HelixWhisper?
        let text: String = try await withCheckedThrowingContinuation { continuation in
            do {
                local = try HelixWhisper(settings: settings, format: format) { result, final in
                    if final { continuation.resume(with: result) }
                }
                local?.tap()(sample, AVAudioTime(sampleTime: 0, atRate: 48_000))
                local?.finish()
            } catch { continuation.resume(throwing: error) }
        }
        precondition(text == "Проверка SwiftUI")
        local?.cancel()
    }
}
