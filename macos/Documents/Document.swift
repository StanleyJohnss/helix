// Read PDFs and images for the service. Files are untrusted: every call has
// bounded pages, output and time, and the service can kill it at any point.
import Foundation
import ImageIO
import PDFKit
import UniformTypeIdentifiers
import Vision

private struct Failure: Error { let message: String }

private let pageBatch = 50
private let pageCharacters = 100_000
private let outputBytes = 8 * 1024 * 1024
private let longestSide: CGFloat = 2000
private let matchLimit = 500
private let seconds = 170

private func open(_ path: String) throws -> PDFDocument {
    guard let document = PDFDocument(url: URL(fileURLWithPath: path)) else {
        throw Failure(message: "This file could not be read as a PDF.")
    }
    // Owner-password-only files open with an empty password.
    if document.isLocked && !document.unlock(withPassword: "") {
        throw Failure(message: "This PDF is password protected. Save an unlocked copy and try again.")
    }
    return document
}

/// The page as displayed, after its rotation.
private func displaySize(_ page: PDFPage) -> CGSize {
    let box = page.bounds(for: .cropBox).size
    return page.rotation % 180 == 0 ? box : CGSize(width: box.height, height: box.width)
}

private func canvas(_ width: Int, _ height: Int) throws -> CGContext {
    guard width > 0, height > 0,
          let context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8,
                                  bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(),
                                  bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)
    else { throw Failure(message: "The page could not be drawn.") }
    context.setFillColor(CGColor(gray: 1, alpha: 1))
    context.fill(CGRect(x: 0, y: 0, width: width, height: height))
    context.interpolationQuality = .high
    return context
}

/// `area` is in fractions of the displayed page with the origin at the top left.
private func render(_ page: PDFPage, area: CGRect) throws -> CGImage {
    let size = displaySize(page)
    let wanted = CGSize(width: size.width * area.width, height: size.height * area.height)
    guard wanted.width >= 1, wanted.height >= 1 else { throw Failure(message: "This area is too small to draw.") }
    let scale = min(longestSide / max(wanted.width, wanted.height), 8)
    let context = try canvas(Int((wanted.width * scale).rounded()), Int((wanted.height * scale).rounded()))
    context.scaleBy(x: scale, y: scale)
    context.translateBy(x: -size.width * area.minX, y: -size.height * (1 - area.maxY))
    page.draw(with: .cropBox, to: context)
    guard let image = context.makeImage() else { throw Failure(message: "The page could not be drawn.") }
    return image
}

private struct Line { let text: String; let rect: [Double] }

private func recognize(_ image: CGImage) throws -> [Line] {
    let request = VNRecognizeTextRequest()
    request.recognitionLevel = .accurate
    request.usesLanguageCorrection = true
    request.automaticallyDetectsLanguage = true
    let supported = try request.supportedRecognitionLanguages()
    request.recognitionLanguages = ["ru-RU", "uk-UA", "pl-PL", "en-US"].filter(supported.contains)
    try VNImageRequestHandler(cgImage: image).perform([request])
    return (request.results ?? []).compactMap { observation in
        guard let best = observation.topCandidates(1).first else { return nil }
        let box = observation.boundingBox
        return Line(text: best.string, rect: fraction(box.minX, 1 - box.maxY, box.width, box.height))
    }
}

private func fraction(_ x: CGFloat, _ y: CGFloat, _ width: CGFloat, _ height: CGFloat) -> [Double] {
    let clamp = { (value: CGFloat) in (Double(min(max(value, 0), 1)) * 10_000).rounded() / 10_000 }
    return [clamp(x), clamp(y), clamp(width), clamp(height)]
}

private func hasText(_ text: String) -> Bool {
    var count = 0
    for character in text where character.isLetter || character.isNumber {
        count += 1
        if count >= 8 { return true }
    }
    return false
}

/// The embedded text, or what Vision reads when a page has none of its own.
private func content(_ page: PDFPage) throws -> (text: String, lines: [Line]?) {
    let embedded = page.string ?? ""
    if hasText(embedded) { return (embedded, nil) }
    let lines = try recognize(render(page, area: CGRect(x: 0, y: 0, width: 1, height: 1)))
    let recognized = lines.map(\.text).joined(separator: "\n")
    return recognized.count > embedded.count ? (recognized, lines) : (embedded, nil)
}

nonisolated(unsafe) private var written = 0

private func emit(_ value: [String: Any]) throws {
    var data = try JSONSerialization.data(withJSONObject: value, options: [.withoutEscapingSlashes])
    data.append(0x0a)
    written += data.count
    guard written <= outputBytes else { throw Failure(message: "The text of these pages is too large.") }
    FileHandle.standardOutput.write(data)
}

private func text(_ path: String, from: Int, count: Int) throws {
    let document = try open(path)
    let total = document.pageCount
    guard total > 0 else { throw Failure(message: "This PDF has no pages.") }
    guard from >= 1, from <= total else { throw Failure(message: "The PDF has \(total) pages.") }
    for number in from..<min(total + 1, from + min(max(count, 1), pageBatch)) {
        try autoreleasepool {
            guard let page = document.page(at: number - 1) else { return }
            let found = try content(page)
            let size = displaySize(page)
            var line: [String: Any] = [
                "page": number, "pages": total, "text": String(found.text.prefix(pageCharacters)),
                "ocr": found.lines != nil, "width": Double(size.width), "height": Double(size.height),
            ]
            if let lines = found.lines {
                line["lines"] = lines.map { ["text": $0.text, "rect": $0.rect] as [String: Any] }
            }
            try emit(line)
        }
    }
}

private func find(_ path: String, query: String, pages: [Int]?) throws {
    let document = try open(path)
    let wanted = pages ?? Array(1...max(document.pageCount, 1)).prefix(2000).map { $0 }
    let selected = Set(wanted)
    var matches = 0
    let found = document.findString(query, withOptions: [.caseInsensitive, .diacriticInsensitive])
    for selection in found {
        guard matches < matchLimit, let page = selection.pages.first else { break }
        let number = document.index(for: page) + 1
        guard selected.contains(number) else { continue }
        let size = displaySize(page)
        let box = selection.bounds(for: page).applying(page.transform(for: .cropBox))
        guard size.width > 0, size.height > 0, !box.isEmpty else { continue }
        matches += 1
        try emit(["page": number, "text": selection.string ?? query,
                  "rect": fraction(box.minX / size.width, 1 - box.maxY / size.height,
                                   box.width / size.width, box.height / size.height)])
    }
    // Scanned pages have no text for PDFKit to search.
    for number in wanted where matches < matchLimit {
        try autoreleasepool {
            guard let page = document.page(at: number - 1), !hasText(page.string ?? "") else { return }
            for line in try content(page).lines ?? []
            where matches < matchLimit && line.text.range(of: query, options: [.caseInsensitive, .diacriticInsensitive]) != nil {
                matches += 1
                try emit(["page": number, "text": line.text, "rect": line.rect])
            }
        }
    }
}

private func picture(_ path: String, page number: Int, area: CGRect) throws -> CGImage {
    let header = (try? FileHandle(forReadingFrom: URL(fileURLWithPath: path)))?.readData(ofLength: 5)
    if header == Data("%PDF-".utf8) {
        let document = try open(path)
        guard number >= 1, let page = document.page(at: number - 1) else {
            throw Failure(message: "The PDF has \(document.pageCount) pages.")
        }
        return try render(page, area: area)
    }
    let unreadable = Failure(message: "This image could not be read.")
    guard number == 1 else { throw Failure(message: "An image has one page.") }
    guard let source = CGImageSourceCreateWithURL(URL(fileURLWithPath: path) as CFURL, nil),
          let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
          let width = properties[kCGImagePropertyPixelWidth] as? Int,
          let height = properties[kCGImagePropertyPixelHeight] as? Int,
          width > 0, height > 0 else { throw unreadable }
    // Orientations 5 to 8 lie on their side, and `area` is as displayed.
    let turned = (properties[kCGImagePropertyOrientation] as? Int ?? 1) > 4
    let shown = CGSize(width: turned ? height : width, height: turned ? width : height)
    guard width <= 300_000_000 / height else { throw Failure(message: "This image is too large.") }
    // Decode at the size that leaves the requested area up to `longestSide`.
    let part = max(area.width * shown.width, area.height * shown.height)
    let decode = min(longestSide / max(part, 1), 1) * CGFloat(max(width, height))
    guard var image = CGImageSourceCreateThumbnailAtIndex(source, 0, [
        kCGImageSourceCreateThumbnailFromImageAlways: true,
        kCGImageSourceCreateThumbnailWithTransform: true,
        kCGImageSourceThumbnailMaxPixelSize: Int(decode.rounded(.up)),
    ] as CFDictionary) else { throw unreadable }
    let pixels = CGRect(x: area.minX * CGFloat(image.width), y: area.minY * CGFloat(image.height),
                        width: area.width * CGFloat(image.width), height: area.height * CGFloat(image.height)).integral
    guard let cropped = image.cropping(to: pixels) else { throw Failure(message: "This area is too small to draw.") }
    image = cropped
    return image
}

private func save(_ image: CGImage, to path: String) throws {
    let type = path.hasSuffix(".jpg") ? UTType.jpeg : UTType.png
    let url = URL(fileURLWithPath: path) as CFURL
    guard let destination = CGImageDestinationCreateWithURL(url, type.identifier as CFString, 1, nil)
    else { throw Failure(message: "The picture could not be saved.") }
    CGImageDestinationAddImage(destination, image, [kCGImageDestinationLossyCompressionQuality: 0.85] as CFDictionary)
    guard CGImageDestinationFinalize(destination) else { throw Failure(message: "The picture could not be saved.") }
}

private func run(_ arguments: [String]) throws {
    let usage = Failure(message: "Usage: helix-document text|image|find")
    guard arguments.count >= 2 else { throw usage }
    let path = arguments[1]
    switch arguments[0] {
    case "text":
        let from = arguments.count > 2 ? Int(arguments[2]) ?? 0 : 1
        let count = arguments.count > 3 ? Int(arguments[3]) ?? 0 : pageBatch
        try text(path, from: from, count: count)
    case "find":
        guard arguments.count >= 3, !arguments[2].isEmpty else { throw usage }
        let pages = arguments.count > 3
            ? arguments[3].split(separator: ",").compactMap { Int($0) }.filter { $0 > 0 }.prefix(pageBatch).map { $0 }
            : nil
        try find(path, query: arguments[2], pages: pages)
    case "image":
        guard arguments.count >= 4, let number = Int(arguments[2]) else { throw usage }
        var area = CGRect(x: 0, y: 0, width: 1, height: 1)
        if arguments.count > 4 {
            let values = arguments[4].split(separator: ",").compactMap { Double($0) }
            guard values.count == 4 else { throw usage }
            area = CGRect(x: values[0], y: values[1], width: values[2], height: values[3])
                .intersection(area)
            guard !area.isEmpty else { throw Failure(message: "This area is outside the page.") }
        }
        try save(picture(path, page: number, area: area), to: arguments[3])
    default:
        throw usage
    }
}

@main
private struct Document {
    static func main() {
        // A service that was killed cannot stop its helper, so the helper watches it.
        let parent = getppid()
        let orphaned = DispatchSource.makeProcessSource(identifier: parent, eventMask: .exit, queue: .global())
        orphaned.setEventHandler { _exit(3) }
        orphaned.resume()
        // It may have gone before the watch began, or before this read its id.
        if parent == 1 || getppid() != parent { _exit(3) }
        // The service also enforces this, but the helper must not outlive it.
        DispatchQueue.global().asyncAfter(deadline: .now() + .seconds(seconds)) {
            FileHandle.standardError.write(Data("Reading this file took too long.\n".utf8))
            exit(3)
        }
        do {
            try run(Array(CommandLine.arguments.dropFirst()))
        } catch {
            let message = (error as? Failure)?.message ?? "This file could not be read."
            FileHandle.standardError.write(Data((message + "\n").utf8))
            exit(2)
        }
    }
}
