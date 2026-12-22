import SwiftUI

/// Work in rendered characters, after Markdown has removed delimiters and URLs.
/// One update can finish a paragraph and start the next one.
struct MarkdownReveal: Equatable {
    let start: Date
    let count: Int
    let offset: Int
    let total: Int

    private var stride: TimeInterval { min(0.024, 0.285 / Double(total)) }
    private let fade: TimeInterval = 0.135

    func opacity(_ index: Int, at date: Date) -> Double {
        let elapsed = date.timeIntervalSince(start) - Double(offset + index) * stride
        let t = min(1, max(0, elapsed / fade))
        return t * t * (3 - 2 * t)
    }

    var frames: [Date] {
        let duration = Double(offset + count - 1) * stride + fade
        return (0...Int(ceil(duration * 60))).map { start.addingTimeInterval(Double($0) / 60) }
    }
}

final class MarkdownFlow {
    private var previousCount = 0
    private var previousTail = ""
    private var live = false
    private var reveals: [Int: MarkdownReveal] = [:]

    func update(_ blocks: [MarkdownBlock], streaming: Bool, now: Date = .now) -> [Int: MarkdownReveal] {
        guard streaming || live else { return [:] }
        let tail = blocks.last?.text ?? ""
        defer {
            previousCount = blocks.count
            previousTail = streaming ? tail : ""
            live = streaming
        }
        if previousCount == blocks.count && previousTail == tail { return reveals }
        reveals.removeAll(keepingCapacity: true)
        guard previousCount <= blocks.count else { return [:] }
        var added: [(Int, Int)] = []
        var total = 0
        for i in max(0, previousCount - 1)..<blocks.count {
            let prefix = i == previousCount - 1 ? previousTail : ""
            let text = blocks[i].text
            guard text.hasPrefix(prefix) else { continue }
            let count = text.count - prefix.count
            guard count > 0 else { continue }
            added.append((i, count))
            total += count
        }
        var offset = 0
        for (index, count) in added {
            reveals[index] = MarkdownReveal(start: now, count: count, offset: offset, total: total)
            offset += count
        }
        return reveals
    }
}

/// Keep one selectable Text with the full layout from the first frame. Only
/// the new ink changes, and the finite timeline stops when it is opaque.
struct MarkdownInk: View {
    let content: AttributedString
    let ink: Color
    let reveal: MarkdownReveal?

    var body: some View {
        if let reveal {
            TimelineView(.explicit(reveal.frames)) { frame in
                Text(paint(reveal, at: frame.date))
            }
        } else {
            Text(content)
        }
    }

    private func paint(_ reveal: MarkdownReveal, at date: Date) -> AttributedString {
        var result = content
        var end = content.endIndex
        for i in (0..<reveal.count).reversed() {
            let opacity = reveal.opacity(i, at: date)
            if opacity >= 1 || end == content.startIndex { break }
            let start = content.characters.index(before: end)
            let range = start..<end
            result[range].foregroundColor = (content[range].foregroundColor ?? ink).opacity(opacity)
            if let background = content[range].backgroundColor {
                result[range].backgroundColor = background.opacity(opacity)
            }
            end = start
        }
        return result
    }
}
