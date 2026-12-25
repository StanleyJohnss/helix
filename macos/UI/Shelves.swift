import AppKit
import SwiftUI

/// What scrolls the chat.
@MainActor protocol HelixReader: AnyObject {
    /// The part of the transcript in the window.
    var reading: CGRect { get }
    func scroll(to y: CGFloat)
}

/// The parts of long answers in one chat. SwiftUI walks everything it holds on
/// each update, seen or not. So parts far from the window give way to an empty
/// space of the same height, and a chat opens with only its end in place. The
/// rest is measured in short steps after the first frame.
@MainActor final class HelixShelves {
    struct Key: Hashable {
        let row: String
        let part: Int
    }

    @MainActor @Observable final class Part {
        fileprivate(set) var shown: Bool
        fileprivate(set) var height: CGFloat
        @ObservationIgnored fileprivate var measured = false
        /// On screen now, and where in the transcript.
        @ObservationIgnored fileprivate var frame: CGRect?
        @ObservationIgnored fileprivate let content: Int

        fileprivate init(content: Int, estimate: CGFloat, shown: Bool) {
            self.content = content
            height = estimate
            self.shown = shown
        }
    }

    private var parts: [Key: Part] = [:]
    weak var monitor: (NSView & HelixReader)?
    /// After the page moved to keep its text still.
    var settled: (() -> Void)?
    /// Room left for parts at the end of a chat that is being opened.
    /// Nothing is held back once it is on screen.
    private var room: [String: CGFloat]?
    private var checking = false
    private var filling: Task<Void, Never>?

    /// VoiceOver reads the whole chat, so then every part stays.
    static var useful: Bool { !NSWorkspace.shared.isVoiceOverEnabled }

    /// `rows` are the answers from the last to the first, with their length.
    func open(_ rows: [(id: String, text: String)], viewport: CGFloat) {
        guard room == nil else { return }
        var left = viewport * 1.5
        var room: [String: CGFloat] = [:]
        for row in rows {
            room[row.id] = max(0, left)
            left -= Self.height(row.text)
        }
        self.room = room
    }

    /// The first frame is up.
    func opened() {
        room = [:]
        fill()
    }

    func close() {
        filling?.cancel()
        filling = nil
        room = nil
        monitor = nil
        for part in parts.values { part.frame = nil }
    }

    /// About how tall a text is. It only decides what the first frame needs.
    nonisolated static func height(_ text: String) -> CGFloat {
        var lines = 0, length = 0
        for byte in text.utf8 {
            if byte == 10 { lines += 1 + length / 96; length = 0 } else { length += 1 }
        }
        return CGFloat(lines + 1 + length / 96) * 21
    }

    /// `after` is the height of what follows in the same row.
    func part(_ key: Key, content: Int, estimate: CGFloat, after: CGFloat) -> Part {
        if let part = parts[key], part.content == content { return part }
        let shown = room?[key.row].map { after < $0 } ?? true
        let part = Part(content: content, estimate: estimate, shown: shown)
        parts[key] = part
        return part
    }

    fileprivate func placed(_ part: Part, _ frame: CGRect) {
        let old = part.frame
        part.frame = frame
        if part.shown {
            let before = part.height
            if part.height != frame.height { part.height = frame.height }
            part.measured = true
            // Text above the reader turned out taller or shorter than thought.
            if let old, old.width == frame.width, let monitor, let change = Optional(frame.height - before), abs(change) > 0.5,
               filling != nil, old.maxY <= monitor.reading.minY + 1, monitor.reading.maxY < monitor.bounds.height - change - 1 {
                monitor.scroll(to: monitor.reading.minY + change)
                settled?()
            }
        }
        if let old, old.width != frame.width {
            // Text wraps elsewhere now.
            for part in parts.values where !part.shown { part.shown = true; part.measured = false }
        }
        check()
    }

    fileprivate func removed(_ part: Part) { part.frame = nil }

    private func check() {
        guard !checking else { return }
        checking = true
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            self.checking = false
            self.moved()
        }
    }

    /// The page moved. What comes near has to be there before the next frame.
    func moved() {
        guard let monitor, monitor.window != nil else { return }
        let reading = monitor.reading
        guard reading.height > 0 else { return }
        let near = reading.insetBy(dx: -.greatestFiniteMagnitude / 4, dy: -reading.height)
        let far = reading.insetBy(dx: -.greatestFiniteMagnitude / 4, dy: -reading.height * 2)
        let cull = Self.useful
        for part in parts.values {
            guard let frame = part.frame else { continue }
            if !part.shown {
                if !cull || frame.maxY > near.minY && frame.minY < near.maxY { part.shown = true }
            } else if cull, part.measured, frame.maxY < far.minY || frame.minY > far.maxY {
                part.shown = false
            }
        }
    }

    /// Measure what the first frame left out, from the end up.
    private func fill() {
        guard filling == nil else { return }
        filling = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(12))
                guard let self, !Task.isCancelled else { return }
                let next = self.parts.values.filter { !$0.measured && !$0.shown && $0.frame != nil }
                    .max { $0.frame!.maxY < $1.frame!.maxY }
                guard let next else { self.filling = nil; return }
                next.shown = true
            }
        }
    }
}

extension EnvironmentValues {
    /// The answer's row in a chat that holds back distant parts.
    @Entry var helixShelf: HelixShelf?
}

struct HelixShelf: Equatable {
    let shelves: HelixShelves
    let row: String

    static func == (lhs: Self, rhs: Self) -> Bool { lhs.shelves === rhs.shelves && lhs.row == rhs.row }
}

/// A part of an answer, or its empty place.
struct HelixShelfPart<Content: View>: View {
    let shelves: HelixShelves
    let part: HelixShelves.Part
    @ViewBuilder let content: () -> Content

    var body: some View {
        Group {
            if part.shown { content() }
            else { Color.clear.frame(height: part.height).accessibilityHidden(true) }
        }
        .onGeometryChange(for: CGRect.self, of: { $0.frame(in: .named("transcript")) }) { shelves.placed(part, $0) }
        .onDisappear { shelves.removed(part) }
    }
}
