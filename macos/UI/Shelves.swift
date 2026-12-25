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
        @ObservationIgnored fileprivate var width: CGFloat = 0
        /// It just came back and may turn out taller or shorter than its place.
        @ObservationIgnored fileprivate var returned = false
        /// Something in it was opened or changed, which a new view would forget.
        @ObservationIgnored var kept = false
        /// On screen now, and where in the transcript.
        @ObservationIgnored fileprivate var frame: CGRect?
        /// The view that is on screen. SwiftUI can remove an old one after it made the next.
        @ObservationIgnored fileprivate weak var holder: AnyObject?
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
    /// Whether the chat stays at its end.
    var following: (() -> Bool)?
    /// Room left for parts at the end of a chat that is being opened.
    /// Nothing is held back once it is on screen.
    private var room: [String: CGFloat]?
    /// The chat view that shows them now.
    private weak var owner: AnyObject?
    private var checking = false
    private var resized: TimeInterval = -1
    private var filling: Task<Void, Never>?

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

    func opened(by owner: AnyObject) {
        self.owner = owner
        // After the first frame.
        DispatchQueue.main.async { [weak self, weak owner] in
            guard let self, let owner, self.owner === owner else { return }
            self.room = [:]
            self.fill()
        }
    }

    /// A change of theme makes a new view of the chat before the old one goes.
    func close(by owner: AnyObject) {
        guard self.owner === owner else { return }
        self.owner = nil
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
        part.kept = parts[key]?.kept ?? false
        parts[key] = part
        return part
    }

    fileprivate func placed(_ part: Part, _ frame: CGRect, for holder: AnyObject) {
        let old = part.holder === holder ? part.frame : nil
        part.frame = frame
        part.holder = holder
        if part.shown {
            let before = part.height
            if part.height != frame.height { part.height = frame.height }
            part.measured = true
            part.width = frame.width
            // Text above the reader turned out taller or shorter than thought.
            if part.returned, let old, old.width == frame.width, let monitor, case let change = frame.height - before, abs(change) > 0.5,
               old.maxY <= monitor.reading.minY + 1, monitor.reading.maxY < monitor.bounds.height - change - 1 {
                monitor.scroll(to: monitor.reading.minY + change)
                settled?()
            }
            part.returned = false
        } else if part.measured, part.width != frame.width {
            // The window had another width when this chat was last open.
            part.measured = false
            if room == [:] { fill() }
        }
        if let old, old.width != frame.width {
            // Text wraps elsewhere now.
            resized = ProcessInfo.processInfo.systemUptime
            for part in parts.values where !part.shown { part.shown = true; part.measured = false }
        }
        check()
    }

    fileprivate func removed(_ part: Part, from holder: AnyObject) {
        if part.holder === holder { part.frame = nil }
    }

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
        // While the window changes its size, places are only good for one frame.
        let still = ProcessInfo.processInfo.systemUptime - resized > 0.5
        for part in parts.values {
            guard let frame = part.frame else { continue }
            if !part.shown {
                if frame.maxY > near.minY && frame.minY < near.maxY { show(part) }
            } else if still, part.measured, !part.kept, frame.maxY < far.minY || frame.minY > far.maxY {
                part.shown = false
            }
        }
    }

    private func show(_ part: Part) {
        part.returned = true
        part.shown = true
    }

    /// SwiftUI can lose one of several scrolls to the end that follow each other
    /// closely, and counts the next ones from the wrong place.
    private func follow() {
        guard following?() == true, let monitor, monitor.window != nil else { return }
        let end = monitor.bounds.height - monitor.reading.height
        if end - monitor.reading.minY > 0.5 { monitor.scroll(to: end) }
    }

    /// Parts are still being measured. A scroll through SwiftUI can be drawn before
    /// the height it answers to, and the text would jump for a frame.
    var measuring: Bool { filling != nil }

    /// The transcript has a new height, but is not drawn yet. When it gets shorter,
    /// SwiftUI scrolls first, and that alone can be drawn too.
    func resettled() {
        guard measuring, following?() == true, let monitor, monitor.window != nil else { return }
        // Its own view may still have the old height, so aim past the end.
        monitor.scroll(to: monitor.bounds.height + 1_000_000)
    }

    /// Measure what the first frame left out, from the end up.
    private func fill() {
        guard filling == nil else { return }
        filling = Task { [weak self] in
            var quiet = 0
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(12))
                guard let self, !Task.isCancelled else { return }
                let next = self.parts.values.filter { !$0.measured && !$0.shown && $0.frame != nil }
                    .max { $0.frame!.maxY < $1.frame!.maxY }
                if let next {
                    quiet = 0
                    self.show(next)
                } else {
                    // The last heights take a few frames to arrive.
                    quiet += 1
                    if quiet % 4 == 0 { self.follow() }
                    if quiet == 8 { self.filling = nil; return }
                }
            }
        }
    }
}

extension EnvironmentValues {
    /// The answer's row in a chat that holds back distant parts.
    @Entry var helixShelf: HelixShelf?
    /// The part of the answer around this view.
    @Entry var helixShelfPart: HelixShelves.Part?
}

struct HelixShelf: Equatable {
    let shelves: HelixShelves
    let row: String

    static func == (lhs: Self, rhs: Self) -> Bool { lhs.shelves === rhs.shelves && lhs.row == rhs.row }
}

/// A part of an answer, or its empty place.
struct HelixShelfPart<Content: View>: View {
    private final class Holder {}

    let shelves: HelixShelves
    let part: HelixShelves.Part
    @ViewBuilder let content: () -> Content
    @State private var holder = Holder()
    /// VoiceOver reads the whole chat, so then every part stays.
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver

    var body: some View {
        Group {
            if part.shown || voiceOver { content().environment(\.helixShelfPart, part) }
            else { Color.clear.frame(height: part.height).accessibilityHidden(true) }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .onGeometryChange(for: CGRect.self, of: { $0.frame(in: .named("transcript")) }) { shelves.placed(part, $0, for: holder) }
        .onDisappear { shelves.removed(part, from: holder) }
    }
}
