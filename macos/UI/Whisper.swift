import AVFoundation
import Darwin
import Foundation

/// The tap serializes 16 kHz mono PCM. A preview looks at the current
/// utterance. Settle it at a quiet gap within Whisper's 30-second window
/// so a long dictation never reprocesses the whole recording.
final class HelixWhisperAudio: @unchecked Sendable {
    struct Chunk {
        let bytes: Data
        let settled: Bool
    }

    private let converter: AVAudioConverter
    private let lock = NSLock()
    private static let bytesPerSecond = 16_000 * 2
    private var audio = Data()
    private var settled: [Data] = []
    private var previewed = 0

    init(_ input: AVAudioFormat) throws {
        guard input.sampleRate > 0, input.channelCount > 0,
              let output = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 16_000,
                                         channels: 1, interleaved: true),
              let converter = AVAudioConverter(from: input, to: output) else { throw HelixVoiceIssue.audio }
        self.converter = converter
    }

    /// Called only by the audio tap. Never wait for inference or touch the UI here.
    func append(_ input: AVAudioPCMBuffer) throws -> Bool {
        let capacity = ceil(Double(input.frameLength) * 16_000 / input.format.sampleRate)
        guard input.format == converter.inputFormat,
              let output = AVAudioPCMBuffer(pcmFormat: converter.outputFormat,
                                            frameCapacity: AVAudioFrameCount(capacity) + 64) else {
            throw HelixVoiceIssue.audio
        }
        var used = false
        var error: NSError?
        let status = converter.convert(to: output, error: &error) { _, read in
            if used { read.pointee = .noDataNow; return nil }
            used = true
            read.pointee = .haveData
            return input
        }
        guard status != .error, let samples = output.int16ChannelData?[0] else { throw HelixVoiceIssue.audio }
        let frames = Int(output.frameLength)
        guard frames > 0 else { return false }
        let buffer = UnsafeBufferPointer(start: samples, count: frames)
        let quiet = buffer.allSatisfy { $0.magnitude < 400 }
        return lock.withLock {
            audio.append(buffer)
            if audio.count >= 28 * Self.bytesPerSecond || quiet && audio.count >= 16 * Self.bytesPerSecond {
                settled.append(audio)
                audio = Data()
                previewed = 0
                return true
            }
            return audio.count - previewed >= 4 * Self.bytesPerSecond
        }
    }

    func next(finishing: Bool) -> Chunk? {
        lock.withLock {
            if !settled.isEmpty { return Chunk(bytes: settled.removeFirst(), settled: true) }
            if audio.isEmpty || !finishing && audio.count - previewed < 4 * Self.bytesPerSecond { return nil }
            previewed = audio.count
            let chunk = Chunk(bytes: audio, settled: finishing)
            if finishing { audio = Data() }
            return chunk
        }
    }

    static func wav(_ samples: Data) -> Data {
        var wav = Data()
        func tag(_ value: String) { wav.append(contentsOf: value.utf8) }
        func write<T: FixedWidthInteger>(_ value: T) {
            withUnsafeBytes(of: value.littleEndian) { wav.append(contentsOf: $0) }
        }
        tag("RIFF")
        write(UInt32(36 + samples.count))
        tag("WAVEfmt ")
        write(UInt32(16))
        write(UInt16(1)) // linear PCM
        write(UInt16(1))
        write(UInt32(16_000))
        write(UInt32(bytesPerSecond))
        write(UInt16(2))
        write(UInt16(16))
        tag("data")
        write(UInt32(samples.count))
        wav.append(samples)
        return wav
    }
}

/// Run only the executable chosen by the owner. Pass a WAV on standard
/// input and keep the CLI's default Metal / Core ML acceleration enabled.
@MainActor final class HelixWhisper {
    private let settings: HelixVoicePreferences
    private let response: HelixVoiceDriver.Response
    private nonisolated let audio: HelixWhisperAudio
    private var process: Process?
    private var stopped = false
    private var cancelled = false
    private var transcript = ""

    init(settings: HelixVoicePreferences, format: AVAudioFormat, response: @escaping HelixVoiceDriver.Response) throws {
        self.settings = settings
        self.response = response
        audio = try HelixWhisperAudio(format)
    }

    static func check(_ settings: HelixVoicePreferences) throws {
        let cli = (settings.executable as NSString).expandingTildeInPath
        let model = (settings.model as NSString).expandingTildeInPath
        let files = FileManager.default
        var directory: ObjCBool = false
        guard cli.hasPrefix("/"), model.hasPrefix("/"),
              files.fileExists(atPath: cli, isDirectory: &directory), !directory.boolValue,
              files.isExecutableFile(atPath: cli),
              files.fileExists(atPath: model, isDirectory: &directory), !directory.boolValue,
              files.isReadableFile(atPath: model) else { throw HelixVoiceIssue.whisperSetup }
    }

    nonisolated func tap() -> AVAudioNodeTapBlock {
        { [audio, weak self] buffer, _ in
            do {
                if try audio.append(buffer) { DispatchQueue.main.async { [weak self] in self?.transcribe() } }
            } catch {
                DispatchQueue.main.async { [weak self] in self?.response(.failure(.audio), true) }
            }
        }
    }

    func finish() {
        stopped = true
        transcribe()
    }

    func cancel() {
        cancelled = true
        if let process, process.isRunning {
            process.terminate()
            DispatchQueue.main.asyncAfter(deadline: .now() + 1) {
                if process.isRunning { kill(process.processIdentifier, SIGKILL) }
            }
        }
        process = nil
    }

    /// No recordings or transcripts with persistent names, including after
    /// an interrupted launch. Files avoid pipe backpressure on either stream.
    private static func scratch() throws -> FileHandle {
        guard let file = tmpfile() else { throw HelixVoiceIssue.whisper }
        defer { fclose(file) }
        let descriptor = dup(fileno(file))
        guard descriptor >= 0 else { throw HelixVoiceIssue.whisper }
        return FileHandle(fileDescriptor: descriptor, closeOnDealloc: true)
    }

    private func transcribe() {
        guard process == nil, !cancelled else { return }
        guard let chunk = audio.next(finishing: stopped) else {
            if stopped { response(.success(transcript), true) }
            return
        }
        do {
            let input = try Self.scratch(), output = try Self.scratch()
            try input.write(contentsOf: HelixWhisperAudio.wav(chunk.bytes))
            try input.seek(toOffset: 0)
            let task = Process()
            task.executableURL = URL(fileURLWithPath: (settings.executable as NSString).expandingTildeInPath)
            task.arguments = ["--model", (settings.model as NSString).expandingTildeInPath,
                              "--language", settings.language.rawValue, "--no-timestamps", "--no-prints", "--file", "-"]
            task.standardInput = input
            task.standardOutput = output
            task.standardError = FileHandle.nullDevice
            task.terminationHandler = { [weak self] completed in
                let text: String?
                do {
                    try output.seek(toOffset: 0)
                    let bytes = try output.readToEnd() ?? Data()
                    text = completed.terminationStatus == 0 ? String(data: bytes, encoding: .utf8) : nil
                } catch { text = nil }
                DispatchQueue.main.async { [weak self] in
                    guard let self, !self.cancelled else { return }
                    self.process = nil
                    guard let text else { self.response(.failure(.whisper), true); return }
                    let words = text.trimmingCharacters(in: .whitespacesAndNewlines)
                    let full = [self.transcript, words].filter { !$0.isEmpty }.joined(separator: " ")
                    if chunk.settled { self.transcript = full }
                    if !words.isEmpty { self.response(.success(full), false) }
                    self.transcribe()
                }
            }
            try task.run()
            process = task
        } catch { response(.failure(.whisper), true) }
    }
}
