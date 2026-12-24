import SwiftUI

/// A short fade for one or more adjacent characters. A burst spans roughly
/// one active refresh interval, even when several lines arrive together.
struct MarkdownReveal: Equatable {
    let start: Date
    let count: Int

    static let duration = 0.14

    func opacity(at date: Date) -> Double {
        let t = min(1, max(0, date.timeIntervalSince(start) / Self.duration))
        return t * t * (3 - 2 * t)
    }
}

/// Track the rendered suffix, after Markdown has removed delimiters and URLs.
/// Keep unfinished fades across polls, including the last update on completion.
final class MarkdownFlow {
    private var previous: [MarkdownBlock]?
    private var reveals: [Int: [MarkdownReveal]] = [:]

    func update(_ blocks: [MarkdownBlock], streaming: Bool, now: Date = .now) -> [Int: [MarkdownReveal]] {
        if previous == nil {
            reveals.removeAll()
            guard streaming else { return [:] }
        }
        let old = previous ?? []
        previous = streaming ? blocks : nil

        // Earlier reference definitions and citations can also change an
        // existing block. Never apply old character offsets to revised text.
        guard old.count <= blocks.count,
              reveals.keys.allSatisfy({ $0 == old.count - 1 || old[$0].content == blocks[$0].content }) else {
            reveals.removeAll()
            return [:]
        }
        var pending: [Int: Int] = [:]
        for i in max(0, old.count - 1)..<blocks.count {
            let prefix = i < old.count ? old[i].text : ""
            let text = blocks[i].text
            guard text.hasPrefix(prefix) else {
                reveals.removeAll()
                return [:]
            }
            let count = text.count - prefix.count
            if count > 0 { pending[i] = count }
        }

        // Keep visible letters on their original curves. Redistribute only
        // unstarted letters so rapid updates cannot build up a typing queue.
        let appended = !pending.isEmpty
        for (index, fades) in reveals {
            let active = fades.filter { fade in
                if appended && fade.start > now {
                    pending[index, default: 0] += fade.count
                    return false
                }
                return fade.opacity(at: now) < 1
            }
            reveals[index] = active.isEmpty ? nil : active
        }
        let total = pending.values.reduce(0, +)
        guard total > 0 else { return reveals }
        let step = min(0.024, 0.30 / Double(total))
        // Two groups per frame across a 300 ms burst at 60 Hz.
        let groupSize = (total + 35) / 36
        var offset = 0
        for (index, count) in pending.sorted(by: { $0.key < $1.key }) {
            for i in stride(from: 0, to: count, by: groupSize) {
                let start = now.addingTimeInterval(Double(offset + i) * step)
                reveals[index, default: []].append(MarkdownReveal(start: start, count: min(groupSize, count - i)))
            }
            offset += count
        }
        return reveals
    }
}

/// Keep the full selectable layout from frame one. Only the ink changes.
/// A finite schedule leaves no display timer running during pauses.
struct MarkdownInk: View {
    let content: AttributedString
    let ink: Color
    let reveals: [MarkdownReveal]

    var body: some View {
        if let first = reveals.first, let last = reveals.last {
            let duration = last.start.timeIntervalSince(first.start) + MarkdownReveal.duration
            let frames = (0...Int(ceil(duration * 60))).map { first.start.addingTimeInterval(Double($0) / 60) }
            if #available(macOS 15.0, *) {
                let text = markedText()
                TimelineView(.explicit(frames)) { frame in
                    text.textRenderer(InkRenderer(date: frame.date))
                }
            } else {
                TimelineView(.explicit(frames)) { frame in
                    Text(paint(at: frame.date))
                }
            }
        } else {
            Text(content)
        }
    }

    @available(macOS 15.0, *)
    private func markedText() -> Text {
        var end = content.endIndex
        var text = Text(verbatim: "")
        for reveal in reveals.reversed() {
            let start = content.characters.index(end, offsetBy: -reveal.count)
            let part = Text(AttributedString(content[start..<end])).customAttribute(reveal)
            text = part + text
            end = start
        }
        return Text(AttributedString(content[..<end])) + text
    }

    // macOS 14 has no TextRenderer. Fade the attributed colors instead.
    private func paint(at date: Date) -> AttributedString {
        var result = content
        var end = content.endIndex
        for reveal in reveals.reversed() {
            let opacity = reveal.opacity(at: date)
            if opacity == 1 { break }
            let start = content.characters.index(end, offsetBy: -reveal.count)
            let range = start..<end
            for run in content[range].runs {
                result[run.range].foregroundColor = (run.foregroundColor ?? ink).opacity(opacity)
                if let background = run.backgroundColor {
                    result[run.range].backgroundColor = background.opacity(opacity)
                }
            }
            end = start
        }
        return result
    }
}

@available(macOS 15.0, *)
extension MarkdownReveal: TextAttribute {}

extension MarkdownReveal {
    /// Whether this Mac shows the fade. macOS 26.6 paints selectable text in
    /// full whatever its renderer draws. The letters appear at once, and a fade
    /// only thickens them while updating the chat 60 times a second. Check that
    /// a letter disappears when its renderer draws nothing.
    @MainActor static let drawn: Bool = {
        guard #available(macOS 15.0, *) else { return true }
        let host = NSHostingView(rootView: Text(verbatim: "a").textRenderer(NoInk()).textSelection(.enabled))
        host.frame = CGRect(x: 0, y: 0, width: 20, height: 20)
        host.layoutSubtreeIfNeeded()
        guard let image = host.bitmapImageRepForCachingDisplay(in: host.bounds) else { return true }
        host.cacheDisplay(in: host.bounds, to: image)
        return !(0..<image.pixelsWide).contains { x in
            (0..<image.pixelsHigh).contains { y in (image.colorAt(x: x, y: y)?.alphaComponent ?? 0) > 0.1 }
        }
    }()
}

@available(macOS 15.0, *)
private struct NoInk: TextRenderer {
    func draw(layout: Text.Layout, in context: inout GraphicsContext) {}
}

@available(macOS 15.0, *)
private struct InkRenderer: TextRenderer {
    let date: Date

    func draw(layout: Text.Layout, in context: inout GraphicsContext) {
        for line in layout {
            for run in line {
                var layer = context
                if let reveal = run[MarkdownReveal.self] {
                    layer.opacity = reveal.opacity(at: date)
                }
                layer.draw(run)
            }
        }
    }
}
