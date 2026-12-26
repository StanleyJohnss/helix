import CoreGraphics

/// One part of the transcript: a row, or a piece of a long answer.
struct TranscriptEntry: Equatable {
    let id: String
    /// The row it is a part of.
    let row: String
    /// The room above it.
    var gap: CGFloat = 0
    /// The same content takes the same room at the same width.
    let content: Int
    /// About how tall it is, until it is laid out.
    let estimate: CGFloat
    /// An answer that has not been read into its parts yet.
    var folded = false
    /// A button for another page. The page takes its place, so the reader never holds it.
    var passing = false
}

/// What stays still while everything around it changes.
enum TranscriptAnchor: Equatable {
    /// The end of the chat stays at the bottom of the window.
    case end
    /// The distance from the top of a part down to the top of the window. It is
    /// negative for a part that begins further down.
    case part(String, CGFloat)
}

/// Where every part of the transcript stands. It knows nothing about views, so
/// `Tests/check-transcript.sh` can change it at random and look for a shift.
struct TranscriptLayout {
    private(set) var entries: [TranscriptEntry] = []
    private(set) var width: CGFloat = 0
    var viewport: CGFloat = 0
    private(set) var anchor = TranscriptAnchor.end
    /// The room above the first part and below the last. The first part has its
    /// own gap of 13 too.
    let head: CGFloat, foot: CGFloat

    private var heights: [CGFloat] = []
    private var exact: [Bool] = []
    private var places: [String: Int] = [:]
    private var tops: [CGFloat] = []
    /// How many of `tops` are up to date.
    private var placed = 0

    init(head: CGFloat = -1, foot: CGFloat = 19) {
        self.head = head
        self.foot = foot
    }

    // MARK: Places

    private mutating func place(through count: Int) {
        guard placed < count else { return }
        var y = placed == 0 ? head : tops[placed - 1] + heights[placed - 1]
        for index in placed..<count {
            y += entries[index].gap
            tops[index] = y
            y += heights[index]
        }
        placed = count
    }

    mutating func top(_ index: Int) -> CGFloat {
        place(through: index + 1)
        return tops[index]
    }

    mutating func frame(_ index: Int) -> (top: CGFloat, height: CGFloat) { (top(index), heights[index]) }

    func isExact(_ index: Int) -> Bool { exact[index] }
    func index(of id: String) -> Int? { places[id] }

    /// The first part of a row.
    func index(ofRow row: String) -> Int? { places[row] ?? entries.firstIndex { $0.row == row } }

    mutating func height() -> CGFloat {
        guard let last = entries.indices.last else { return head + foot }
        return top(last) + heights[last] + foot
    }

    /// The parts that reach into a stretch of the transcript.
    mutating func range(from start: CGFloat, to end: CGFloat) -> Range<Int> {
        guard !entries.isEmpty else { return 0..<0 }
        place(through: entries.count)
        let first = search { tops[$0] + heights[$0] > start }
        let last = search { tops[$0] >= end }
        return first..<max(first, last)
    }

    /// The first index for which `test` holds. It holds for all that follow.
    private func search(_ test: (Int) -> Bool) -> Int {
        var low = 0, high = entries.count
        while low < high {
            let middle = (low + high) / 2
            if test(middle) { high = middle } else { low = middle + 1 }
        }
        return low
    }

    // MARK: Anchor

    mutating func end() -> CGFloat { max(0, height() - viewport) }

    /// Where the window has to stand.
    mutating func origin() -> CGFloat { min(max(0, wanted()), end()) }

    private mutating func wanted() -> CGFloat { origin(of: anchor) }

    /// Where an anchor puts the window, even past the start or the end.
    mutating func origin(of anchor: TranscriptAnchor) -> CGFloat {
        guard case .part(let id, let offset) = anchor, let index = places[id] else { return end() }
        return top(index) + offset
    }

    /// The start or the end of the chat kept the anchor from its place when the
    /// layout last settled.
    private(set) var isCutShort = false

    mutating func follow() { anchor = .end }

    mutating func hold(_ id: String, offset: CGFloat) {
        guard places[id] != nil else { return }
        anchor = .part(id, offset)
    }

    /// Hold what stands at the top of the window now.
    mutating func hold(at origin: CGFloat) {
        guard let index = first(at: origin) else { return }
        anchor = .part(entries[index].id, origin - top(index))
    }

    /// Hold what the reader sees while the window moves from `old` to `origin`. A
    /// guess that comes into view must not push away the text next to it.
    mutating func hold(at origin: CGFloat, seenAt old: CGFloat) {
        let shown = range(from: origin, to: origin + viewport).clamped(to: range(from: old, to: old + viewport))
        guard let index = shown.first(where: { exact[$0] && !entries[$0].passing }) else { return hold(at: origin) }
        anchor = .part(entries[index].id, origin - top(index))
    }

    /// The part at the top of the window, or the first one below it.
    mutating func first(at origin: CGFloat) -> Int? {
        let index = range(from: origin, to: .infinity).lowerBound
        return entries.indices.suffix(from: min(index, entries.count)).first { !entries[$0].passing } ?? entries.lastIndex { !$0.passing }
    }

    /// Hold a place that was saved when the part had this height.
    mutating func hold(_ id: String, offset: CGFloat, of height: CGFloat) {
        hold(id, offset: offset)
        if offset > 0, height > 0, places[id] != nil { rescaling = (id, offset, height) }
    }

    // MARK: Changes

    /// New contents. `known` is a height that was measured before for this width.
    mutating func replace(with next: [TranscriptEntry], known: (TranscriptEntry) -> CGFloat? = { _ in nil }) {
        var same = 0
        while same < min(entries.count, next.count), entries[same] == next[same] { same += 1 }
        if same == entries.count, same == next.count { return }

        // The part that holds the window can be gone. Then the nearest that is
        // still here takes over, at the place where it stands.
        var fallback: [(id: String, row: String, offset: CGFloat)] = []
        if case .part(let id, let offset) = anchor, let index = places[id] {
            let origin = top(index) + offset
            for other in Array(index..<entries.count) + (0..<index).reversed() where !entries[other].passing {
                fallback.append((entries[other].id, entries[other].row, origin - top(other)))
            }
        }

        var heights = Array(self.heights[..<same]), exact = Array(self.exact[..<same])
        heights.reserveCapacity(next.count)
        exact.reserveCapacity(next.count)
        for entry in next[same...] {
            let measured = height(of: entry, was: places[entry.id], known: known)
            heights.append(measured.height)
            exact.append(measured.exact)
        }
        entries = next
        (self.heights, self.exact) = (heights, exact)
        placed = min(placed, same)
        tops = Array(tops[..<placed]) + Array(repeating: 0, count: next.count - placed)
        places = Dictionary(next.indices.map { (next[$0].id, $0) }) { first, _ in first }

        guard case .part(let id, _) = anchor, places[id] == nil else { return }
        if let kept = fallback.first(where: { places[$0.id] != nil }) {
            anchor = .part(kept.id, kept.offset)
        } else if let row = fallback.first.flatMap({ index(ofRow: $0.row) }) {
            anchor = .part(entries[row].id, 0)
        } else if let first = entries.first(where: { !$0.passing }) {
            anchor = .part(first.id, 0)
        } else {
            anchor = .end
        }
    }

    /// New contents of a few parts that stand together, such as those of the answer
    /// that grows. What stands before them is not touched.
    mutating func replace(_ range: Range<Int>, with next: [TranscriptEntry], known: (TranscriptEntry) -> CGFloat? = { _ in nil }) {
        if case .part(let id, _) = anchor, let index = places[id], range.contains(index), !next.contains(where: { $0.id == id }) {
            // The nearest part that is left has to take over.
            var all = entries
            all.replaceSubrange(range, with: next)
            return replace(with: all, known: known)
        }
        var heights: [CGFloat] = [], exact: [Bool] = [], same = 0
        while same < min(range.count, next.count), entries[range.lowerBound + same] == next[same] { same += 1 }
        if same == range.count, same == next.count { return }
        for entry in next {
            let old = places[entry.id].flatMap { range.contains($0) ? $0 : nil }
            let measured = height(of: entry, was: old, known: known)
            heights.append(measured.height)
            exact.append(measured.exact)
        }
        for entry in entries[range] { places[entry.id] = nil }
        entries.replaceSubrange(range, with: next)
        self.heights.replaceSubrange(range, with: heights)
        self.exact.replaceSubrange(range, with: exact)
        tops.replaceSubrange((range.lowerBound + same)..<range.upperBound, with: repeatElement(0, count: next.count - same))
        placed = min(placed, range.lowerBound + same)
        let end = next.count == range.count ? range.upperBound : entries.count
        for index in range.lowerBound..<end { places[entries[index].id] = index }
    }

    private func height(of entry: TranscriptEntry, was old: Int?, known: (TranscriptEntry) -> CGFloat?) -> (height: CGFloat, exact: Bool) {
        if let old, entries[old].content == entry.content, exact[old] { return (heights[old], true) }
        if !entry.folded, let height = known(entry) { return (height, true) }
        // A growing text is nearer to its last height than to a guess.
        if let old, !entries[old].folded, !entry.folded { return (heights[old], false) }
        return (entry.estimate, false)
    }

    /// The parts of an answer take the place of the whole. An anchor in it goes
    /// to the part at that place.
    mutating func unfold(_ index: Int, into parts: [TranscriptEntry], known: (TranscriptEntry) -> CGFloat? = { _ in nil }) {
        guard !parts.isEmpty else { return }
        let old = entries[index].id
        var offset: CGFloat?
        if case .part(old, let held) = anchor { offset = held }
        let share = heights[index]
        var next = entries
        next.replaceSubrange(index...index, with: parts)
        // Keep the anchor off the parts, or `replace` would look for another.
        if offset != nil { anchor = .end }
        replace(with: next, known: known)
        guard let offset else { return }
        guard offset > 0, share > 0 else {
            anchor = .part(parts[0].id, offset)
            return
        }
        let start = top(index), last = index + parts.count - 1
        let y = start + offset * (top(last) + heights[last] - start) / share
        let part = (index...last).last { top($0) <= y } ?? index
        anchor = .part(entries[part].id, y - top(part))
    }

    /// The real height of a part. Whatever stands above the anchor may change
    /// without moving it.
    mutating func measured(_ index: Int, _ height: CGFloat) {
        exact[index] = true
        guard heights[index] != height else { return }
        heights[index] = height
        placed = min(placed, index + 1)
    }

    /// Another width wraps every text elsewhere. `reflow` tells where the line at
    /// an offset goes. Without it the offset keeps its share of the height.
    mutating func resize(to next: CGFloat, known: (TranscriptEntry) -> CGFloat? = { _ in nil },
                         reflow: (String, CGFloat) -> CGFloat? = { _, _ in nil }) {
        guard next != width else { return }
        let first = width == 0
        width = next
        var held: (index: Int, offset: CGFloat, height: CGFloat)?
        if !first, case .part(let id, let offset) = anchor, let index = places[id] { held = (index, offset, heights[index]) }
        for index in entries.indices {
            exact[index] = false
            if let height = entries[index].folded ? nil : known(entries[index]) { (heights[index], exact[index]) = (height, true) }
        }
        placed = 0
        guard let held, held.offset > 0 else { return }
        // Two changes of width can come before the next look at the window.
        if let old = rescaling, anchor == .part(old.id, old.offset) { return }
        let id = entries[held.index].id
        if let offset = reflow(id, held.offset) {
            anchor = .part(id, offset)
        } else {
            rescaling = (id, held.offset, held.height)
        }
    }

    /// An offset from another width, until its part has a height at this one.
    private var rescaling: (id: String, offset: CGFloat, height: CGFloat)?

    private mutating func rescale(_ index: Int) {
        guard let old = rescaling, old.id == entries[index].id else { return }
        rescaling = nil
        guard case .part(old.id, old.offset) = anchor, old.height > 0 else { return }
        anchor = .part(old.id, old.offset * heights[index] / old.height)
    }

    /// Measure what the window shows until nothing in it is a guess, and stay
    /// between the start and the end if `clamp` says so. `measure`
    /// returns the height of a part, or the parts of an answer it has read.
    /// Everything else keeps its estimate, so this costs one screen.
    enum Measure { case height(CGFloat), parts([TranscriptEntry]) }

    @discardableResult
    mutating func settle(margin: CGFloat = 0, clamp: Bool = true, known: (TranscriptEntry) -> CGFloat? = { _ in nil },
                         measure: (Int, TranscriptEntry) -> Measure) -> Range<Int> {
        if case .part(let id, _) = anchor, let index = places[id] {
            // Its own height decides where an offset from another width goes.
            if !exact[index] { step(index, known: known, measure: measure) }
            if let index = places[id] { rescale(index) }
        }
        rescaling = nil
        while true {
            let y = origin()
            let shown = range(from: y - margin, to: y + viewport + margin)
            // From the edge that stays still. The other edge moves with each height.
            let next = anchor == .end ? shown.last { !exact[$0] } : shown.first { !exact[$0] }
            guard let next else {
                // It stands where it can now. Text that arrives later must not
                // pull it to where it once wanted to be.
                isCutShort = abs(wanted() - y) > 0.001
                if clamp, isCutShort { hold(at: y) }
                return shown
            }
            step(next, known: known, measure: measure)
        }
    }

    private mutating func step(_ index: Int, known: (TranscriptEntry) -> CGFloat?, measure: (Int, TranscriptEntry) -> Measure) {
        switch measure(index, entries[index]) {
        case .height(let height): measured(index, height)
        case .parts(let parts) where !parts.isEmpty: unfold(index, into: parts, known: known)
        case .parts: measured(index, 0)
        }
    }

    /// The next part to measure while nothing else is going on: from the window
    /// outwards, the way the reader came.
    mutating func nextGuess() -> Int? {
        let shown = range(from: origin(), to: origin() + viewport)
        let above = entries.indices.prefix(shown.lowerBound).last { !exact[$0] }
        let below = entries.indices.suffix(from: min(shown.lowerBound, entries.count)).first { !exact[$0] }
        guard let above else { return below }
        guard let below else { return above }
        return shown.lowerBound - above <= below - shown.lowerBound ? above : below
    }
}
