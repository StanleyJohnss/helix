import SwiftUI

/// A short fade for one or more adjacent characters. A burst spans roughly
/// one active refresh interval, even when several lines arrive together.
struct MarkdownReveal: Equatable {
    let start: Date
    let count: Int

    static let duration = 0.14

    func opacity(at date: Date) -> Double {
        Self.opacity(elapsed: date.timeIntervalSince(start))
    }

    static func opacity(elapsed: TimeInterval) -> Double {
        let t = min(1, max(0, elapsed / duration))
        return t * t * (3 - 2 * t)
    }
}

/// Monotonic time for one native view. Keep the UTF-16 ranges TextKit needs,
/// but only split the incoming text between whole characters.
struct MarkdownPace {
    static let window: TimeInterval = 0.18

    static func enabled(visible: Bool, reduceMotion: Bool, voiceOver: Bool) -> Bool {
        visible && !reduceMotion && !voiceOver
    }

    struct Span {
        var start: TimeInterval
        var range: NSRange
    }

    private(set) var spans: [Span] = []

    mutating func append(_ string: String, after offset: Int, now: TimeInterval) {
        let boundary = string.utf16.index(string.startIndex, offsetBy: offset)
        let text: Substring
        var location = offset
        if let index = String.Index(boundary, within: string) {
            text = string[index...]
        } else {
            // A later packet completed an emoji or added a combining mark.
            // Keep the whole glyph on its original curve.
            let source = string as NSString
            location = NSMaxRange(source.rangeOfComposedCharacterSequence(at: offset))
            if let last = spans.indices.last { spans[last].range.length += location - offset }
            text = source.substring(from: location)[...]
        }
        let count = text.count
        guard count > 0 else { return }
        // Give a short word up to 20 ms per letter. Fit even a succession
        // of bursts in 180 ms by compressing only starts still in the future.
        let duration = min(Self.window, Double(count) * 0.02)
        let remaining = max(0, (spans.last?.start ?? now) - now)
        let scale = min(1, Self.window / (remaining + duration))
        // While catching up, group nearby starts to draw fewer color runs.
        // Each fade still advances on every refresh, including at 120 Hz.
        let startsPerSecond = scale < 1 ? 60.0 : 120.0
        if scale < 1, let first = spans.firstIndex(where: { $0.start > now }) {
            var write = first
            for i in first..<spans.count {
                let start = now + (spans[i].start - now) * scale
                if write > first, start - spans[write - 1].start < 1 / startsPerSecond {
                    spans[write - 1].range.length += spans[i].range.length
                } else {
                    spans[write] = Span(start: start, range: spans[i].range)
                    write += 1
                }
            }
            spans.removeSubrange(write...)
        }
        let groups = min(count, Int(ceil(duration * scale * startsPerSecond)))
        let step = duration * scale / Double(groups)
        let first = remaining == 0 ? now : now + remaining * scale + step
        var index = text.startIndex
        for i in 0..<groups {
            let size = count / groups + (i < count % groups ? 1 : 0)
            let end = text.index(index, offsetBy: size)
            let length = text[index..<end].utf16.count
            spans.append(Span(start: first + Double(i) * step, range: NSRange(location: location, length: length)))
            (index, location) = (end, location + length)
        }
    }

    /// A frame can retire several groups together after a delayed callback.
    mutating func retire(at now: TimeInterval) -> NSRange? {
        let count = spans.prefix { now - $0.start >= MarkdownReveal.duration }.count
        guard count > 0 else { return nil }
        let finished = NSUnionRange(spans[0].range, spans[count - 1].range)
        spans.removeFirst(count)
        return finished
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
/// A last date that never comes keeps SwiftUI from redrawing every frame once
/// the fades are over: it does that when an explicit schedule runs out.
struct MarkdownInk: View {
    let content: AttributedString
    let ink: Color
    let reveals: [MarkdownReveal]

    var body: some View {
        if let first = reveals.first, let last = reveals.last {
            let duration = last.start.timeIntervalSince(first.start) + MarkdownReveal.duration
            let frames = (0...Int(ceil(duration * 60))).map { first.start.addingTimeInterval(Double($0) / 60) } + [.distantFuture]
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
