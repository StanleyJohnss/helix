// Decode one client-side video call from an archived attachment. Only the
// requested media or a public diagnostic goes back to the model.
import AVFoundation
import Foundation
import ImageIO
import UniformTypeIdentifiers

private struct Call: Decodable {
    struct Sampling: Decodable {
        struct Size: Decodable { let width, height: UInt32 }
        struct Crop: Decodable { let x, y, width, height: UInt32 }
        let fps: Double
        let size: Size?
        let crop: Crop?
    }
    let type: String
    let start_seconds, end_seconds: Double?
    let modalities: [String]?
    let frames: Sampling?
}

private enum Diagnostic: String, Error {
    case unavailable = "The video could not be decoded on this Mac."
    case interval = "Request a time range within the video."
    case frames = "Request a positive frame rate and valid frame dimensions."
    case crop = "The crop must fit inside the displayed frame."
    case audio = "No audio is available in this interval."
    case shortAudio = "Request at least 12.5 milliseconds of available audio."
    case tooLarge = "This read exceeds the inline media limits. Request a shorter interval or smaller frames."
}

private let mib = 1024 * 1024

private func jpeg(_ frame: CGImage, options: Call.Sampling) throws -> String {
    var image = frame
    if let crop = options.crop {
        let rect = CGRect(x: Int(crop.x), y: Int(crop.y), width: Int(crop.width), height: Int(crop.height))
        guard !rect.isEmpty, rect.maxX <= CGFloat(image.width), rect.maxY <= CGFloat(image.height),
              let cropped = image.cropping(to: rect) else { throw Diagnostic.crop }
        image = cropped
    }
    if let size = options.size {
        let width = Int(size.width), height = Int(size.height)
        // JPEG encodes each dimension in 16 bits.
        guard (1...65535).contains(width), (1...65535).contains(height),
              let context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8,
                                      bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(),
                                      bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue) else { throw Diagnostic.frames }
        context.interpolationQuality = .high
        context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
        guard let resized = context.makeImage() else { throw Diagnostic.frames }
        image = resized
    }
    let data = NSMutableData()
    guard let encoder = CGImageDestinationCreateWithData(data, UTType.jpeg.identifier as CFString, 1, nil)
    else { throw Diagnostic.unavailable }
    CGImageDestinationAddImage(encoder, image, [kCGImageDestinationLossyCompressionQuality: 0.9] as CFDictionary)
    guard CGImageDestinationFinalize(encoder) else { throw Diagnostic.unavailable }
    guard data.length <= 50 * mib else { throw Diagnostic.tooLarge }
    return "data:image/jpeg;base64," + data.base64EncodedString()
}

private func sample(_ asset: AVAsset, video: AVAssetTrack, options: Call.Sampling,
                    start: Double, end: Double, bytes: inout Int) async throws -> [[String: Any]] {
    guard options.fps > 0 else { throw Diagnostic.frames }
    let generator = AVAssetImageGenerator(asset: asset)
    generator.appliesPreferredTrackTransform = true
    generator.requestedTimeToleranceBefore = .zero
    generator.requestedTimeToleranceAfter = .zero
    var frames = [[String: Any]]()
    var last = -Double.infinity
    // The Responses API accepts at most 16,384 frames per read.
    guard (end - start) * options.fps <= 16384 else { throw Diagnostic.tooLarge }
    for index in 0..<16384 {
        let seconds = start + Double(index) / options.fps
        guard seconds < end else { break }
        let target = CMTime(seconds: seconds, preferredTimescale: 600_000)
        var (frame, time) = try await generator.image(at: target)
        // A seek between samples yields the preceding frame. At the left
        // edge, advance to the first sample inside the requested interval.
        if index == 0, time.seconds < start {
            let fps = try await video.load(.nominalFrameRate)
            guard fps > 0 else { throw Diagnostic.unavailable }
            let next = min(start + 1 / Double(fps), end - 1 / 600_000)
            guard next > start else { throw Diagnostic.interval }
            (frame, time) = try await generator.image(at: CMTime(seconds: next, preferredTimescale: 600_000))
        }
        let timestamp = time.seconds
        guard timestamp >= start, timestamp < end, timestamp > last else { continue }
        let url = try autoreleasepool { try jpeg(frame, options: options) }
        bytes += url.utf8.count
        guard bytes < 512 * mib else { throw Diagnostic.tooLarge }
        frames.append(["timestamp_seconds": timestamp, "image_url": url])
        last = timestamp
    }
    guard !frames.isEmpty else { throw Diagnostic.interval }
    return frames
}

private func wav(_ asset: AVAsset, tracks: [AVAssetTrack], start: Double, end: Double) throws -> String {
    let rate = 24_000
    let reader = try AVAssetReader(asset: asset)
    reader.timeRange = CMTimeRange(start: CMTime(seconds: start, preferredTimescale: 600_000),
                                   end: CMTime(seconds: end, preferredTimescale: 600_000))
    let output = AVAssetReaderAudioMixOutput(audioTracks: tracks, audioSettings: [
        AVFormatIDKey: kAudioFormatLinearPCM, AVSampleRateKey: rate, AVNumberOfChannelsKey: 1,
        AVLinearPCMBitDepthKey: 16, AVLinearPCMIsFloatKey: false, AVLinearPCMIsBigEndianKey: false,
        AVLinearPCMIsNonInterleaved: false,
    ])
    guard reader.canAdd(output) else { throw Diagnostic.audio }
    reader.add(output)
    guard reader.startReading() else { throw Diagnostic.audio }
    var pcm = Data()
    while let sample = output.copyNextSampleBuffer() {
        guard let buffer = CMSampleBufferGetDataBuffer(sample) else { throw Diagnostic.audio }
        let count = CMBlockBufferGetDataLength(buffer)
        guard count > 0 else { continue }
        guard pcm.count + count <= 50 * mib * 3 / 4 else { throw Diagnostic.tooLarge }
        let offset = pcm.count
        pcm.count += count
        let status = pcm.withUnsafeMutableBytes { bytes in
            CMBlockBufferCopyDataBytes(buffer, atOffset: 0, dataLength: count,
                                       destination: bytes.baseAddress! + offset)
        }
        guard status == noErr else { throw Diagnostic.audio }
    }
    guard reader.status == .completed, !pcm.isEmpty else { throw Diagnostic.audio }
    guard pcm.count >= rate * 2 / 80 else { throw Diagnostic.shortAudio }

    // RIFF/WAVE, mono little-endian PCM16. Keep decoded clips in memory.
    var data = Data("RIFF".utf8)
    func append<T: FixedWidthInteger>(_ value: T) {
        withUnsafeBytes(of: value.littleEndian) { data.append(contentsOf: $0) }
    }
    append(UInt32(36 + pcm.count))
    data.append(contentsOf: "WAVEfmt ".utf8)
    append(UInt32(16))
    append(UInt16(1))
    append(UInt16(1))
    append(UInt32(rate))
    append(UInt32(rate * 2))
    append(UInt16(2))
    append(UInt16(16))
    data.append(contentsOf: "data".utf8)
    append(UInt32(pcm.count))
    data.append(pcm)
    let url = "data:audio/wav;base64," + data.base64EncodedString()
    guard url.utf8.count <= 50 * mib else { throw Diagnostic.tooLarge }
    return url
}

private func decode(_ call: Call, path: String) async throws -> [String: Any] {
    // Archive names have no extension. MP4, M4V and MOV share the QuickTime
    // parser. Read only the captured container, never a linked, live file.
    let asset = AVURLAsset(url: URL(fileURLWithPath: path), options: [
        AVURLAssetOverrideMIMETypeKey: "video/mp4",
        AVURLAssetPreferPreciseDurationAndTimingKey: true,
        AVURLAssetReferenceRestrictionsKey: AVAssetReferenceRestrictions.forbidAll.rawValue,
    ])
    let duration = try await asset.load(.duration).seconds
    guard duration.isFinite, duration > 0,
          let video = try await asset.loadTracks(withMediaType: .video).first else { throw Diagnostic.unavailable }
    let audio = try await asset.loadTracks(withMediaType: .audio)
    if call.type == "video_metadata_call" {
        let (size, transform, fps) = try await video.load(.naturalSize, .preferredTransform, .nominalFrameRate)
        let display = CGRect(origin: .zero, size: size).applying(transform)
        guard display.width > 0, display.height > 0, fps > 0 else { throw Diagnostic.unavailable }
        return ["duration_seconds": duration, "width": Int(display.width.rounded()),
                "height": Int(display.height.rounded()), "source_fps": fps, "has_audio": !audio.isEmpty]
    }
    guard call.type == "video_read_call", let start = call.start_seconds, let requestedEnd = call.end_seconds,
          let modalities = call.modalities, start >= 0, start < min(duration, requestedEnd)
    else { throw Diagnostic.interval }
    let end = min(duration, requestedEnd)
    var result = [String: Any]()
    var bytes = 0
    if modalities.contains("audio") && !audio.isEmpty {
        let url = try wav(asset, tracks: audio, start: start, end: end)
        result["audio"] = ["audio_url": url, "start_seconds": start]
        bytes = url.utf8.count
    }
    if modalities.contains("frames") {
        guard let options = call.frames else { throw Diagnostic.frames }
        result["frames"] = try await sample(asset, video: video, options: options, start: start, end: end, bytes: &bytes)
    }
    guard !result.isEmpty else { throw Diagnostic.audio }
    return result
}

@main
private struct Video {
    static func main() async throws {
        let output: Any
        do {
            guard CommandLine.arguments.count == 2 else { throw Diagnostic.unavailable }
            let data = FileHandle.standardInput.readDataToEndOfFile()
            let call = try JSONDecoder().decode(Call.self, from: data)
            output = try await decode(call, path: CommandLine.arguments[1])
        } catch {
            output = ((error as? Diagnostic) ?? .unavailable).rawValue
        }
        let json = try JSONSerialization.data(withJSONObject: output, options: [.fragmentsAllowed, .withoutEscapingSlashes])
        FileHandle.standardOutput.write(json)
    }
}
