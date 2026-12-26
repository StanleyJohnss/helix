import CoreGraphics
import Foundation

/// Changes a transcript at random, as streaming, paging, toggling and resizing
/// do, and looks at the part the reader holds after every change.
@main enum TranscriptCheck {
    struct Random: RandomNumberGenerator {
        var state: UInt64
        mutating func next() -> UInt64 {
            state &+= 0x9E3779B97F4A7C15
            var z = state
            z = (z ^ (z >> 30)) &* 0xBF58476D1CE4E5B9
            z = (z ^ (z >> 27)) &* 0x94D049BB133111EB
            return z ^ (z >> 31)
        }
    }

    static func fail(_ message: String, line: Int = #line) -> Never {
        print("Line \(line): \(message)")
        exit(1)
    }

    /// The height a part really has. Its estimate can be far off.
    static func real(_ content: Int, _ width: CGFloat) -> CGFloat {
        var random = Random(state: UInt64(truncatingIfNeeded: content))
        let area = CGFloat.random(in: 9_000...400_000, using: &random)
        return (area / width).rounded(.up) + 0.5
    }

    static func main() {
        let seeds = CommandLine.arguments.dropFirst().first.flatMap { Int($0) } ?? 300
        var changes = 0, measured = 0
        for seed in 0..<seeds { run(UInt64(seed), &changes, &measured) }
        unfolding()
        paging()
        print("Passed \(changes) changes in \(seeds) transcripts, \(measured) heights, no shift")
    }

    static func run(_ seed: UInt64, _ changes: inout Int, _ measured: inout Int) {
        var random = Random(state: seed)
        var layout = TranscriptLayout()
        var made = 0
        /// What a folded answer reads as.
        var answers: [String: [TranscriptEntry]] = [:]
        /// Heights that were measured before, as the list keeps them.
        var heights: [String: CGFloat] = [:]
        var column: CGFloat = 688
        func known(_ entry: TranscriptEntry) -> CGFloat? { heights["\(entry.content) \(column)"] }

        func part(_ row: String, folded: Bool = false, id: String? = nil) -> TranscriptEntry {
            made += 1
            let content = made &* 7919 &+ Int(seed)
            return TranscriptEntry(id: id ?? row, row: row, gap: 13, content: content,
                                   estimate: .random(in: 5...900, using: &random), folded: folded)
        }
        func row() -> [TranscriptEntry] {
            made += 1
            let id = "row \(made)"
            switch Int.random(in: 0..<4, using: &random) {
            case 0:
                let whole = part(id, folded: true)
                answers[id] = (0..<Int.random(in: 1...9, using: &random)).map { part(id, id: "\(id) \($0)") }
                return [whole]
            case 1: return (0..<Int.random(in: 1...7, using: &random)).map { part(id, id: "\(id) \($0)") }
            default: return [part(id)]
            }
        }
        func settle(clamp: Bool = true) -> Range<Int> {
            let width = layout.width
            return layout.settle(clamp: clamp, known: known) { _, entry in
                measured += 1
                if entry.folded { return .parts(answers[entry.id]!) }
                heights["\(entry.content) \(width)"] = real(entry.content, width)
                return .height(real(entry.content, width))
            }
        }

        layout.viewport = 700
        layout.resize(to: 688)
        layout.replace(with: (0..<Int.random(in: 0...30, using: &random)).flatMap { _ in row() })
        _ = settle()

        for _ in 0..<60 {
            changes += 1
            // Every part in the window, and where it stands in it.
            let before = layout.origin()
            let shown = layout.range(from: before, to: before + layout.viewport)
            var held: [String: CGFloat] = [:], contents: [String: Int] = [:]
            for index in shown {
                held[layout.entries[index].id] = layout.top(index) - before
                contents[layout.entries[index].id] = layout.entries[index].content
            }
            let anchor = layout.anchor
            var next = layout.entries
            var wide = false
            var share: (id: String, offset: CGFloat, part: CGFloat)?
            if case .part(let id, let offset) = anchor, let index = layout.index(of: id), layout.isExact(index) {
                share = (id, offset, layout.frame(index).height)
            }

            switch Int.random(in: 0..<11, using: &random) {
            case 0: // The reader scrolls. What was in the window and still is moves as far as the wheel.
                let far = Bool.random(using: &random)
                let y = min(layout.end(), max(0, far ? .random(in: 0...max(1, layout.end()), using: &random)
                                                 : before + .random(in: -400...400, using: &random)))
                layout.hold(at: y, seenAt: before)
                let from = layout.origin(of: layout.anchor)
                guard next.isEmpty || abs(from - y) < 0.001 else { fail("seed \(seed): scrolled to \(from), not \(y)") }
                let still = layout.range(from: y, to: y + layout.viewport).filter { layout.isExact($0) }.map { layout.entries[$0].id }
                _ = settle(clamp: false)
                let now = y + layout.origin(of: layout.anchor) - from
                for id in still {
                    guard let index = layout.index(of: id), let old = held[id] else { continue }
                    // Between two parts that stay there can be a guess only after a jump.
                    guard far || abs(layout.top(index) - now - (old - (y - before))) < 0.001 else {
                        fail("seed \(seed): \(id) jumped while scrolling from \(before) to \(y): \(old) \(layout.top(index) - now), still \(still), \(layout.anchor), window \(layout.viewport)")
                    }
                }
                layout.hold(at: now)
                _ = settle()
                continue
            case 1:
                layout.follow()
                _ = settle()
                guard abs(layout.origin() - layout.end()) < 0.001 else { fail("seed \(seed): not at the end") }
                continue
            case 2: // Another page above.
                next = (0..<Int.random(in: 1...20, using: &random)).flatMap { _ in row() } + next
                layout.replace(with: next, known: known)
            case 3: // A new row below.
                next += row()
                layout.replace(with: next, known: known)
            case 4, 5: // The last part grows, or splits off a new one.
                guard let last = next.last, !last.folded else { continue }
                next[next.count - 1] = part(last.row, id: last.id)
                next[next.count - 1].gap = last.gap
                if Bool.random(using: &random) { next.append(part(last.row, id: "\(last.row) more \(made)")) }
                if Bool.random(using: &random) {
                    // As the list does it for the answer that grows.
                    let start = 1 + (layout.entries.lastIndex { $0.row != last.row } ?? -1)
                    layout.replace(start..<layout.entries.count, with: Array(next[start...]), known: known)
                } else {
                    layout.replace(with: next, known: known)
                }
                contents[last.id] = nil
            case 6: // Something above or below the window grows.
                let outside = next.indices.filter { !shown.contains($0) && !next[$0].folded }
                guard let index = outside.randomElement(using: &random) else { continue }
                next[index] = part(next[index].row, id: next[index].id)
                if Bool.random(using: &random) {
                    layout.replace(index..<(index + 1), with: [next[index]], known: known)
                } else {
                    layout.replace(with: next, known: known)
                }
            case 7: // Rows go, for example when a turn is closed.
                guard next.count > 3 else { continue }
                let first = Int.random(in: 0..<next.count - 1, using: &random)
                next.removeSubrange(first..<min(next.count - 1, first + Int.random(in: 1...6, using: &random)))
                layout.replace(with: next, known: known)
            case 8: // The reader opens a row in the window, which stays under the pointer.
                guard let index = shown.randomElement(using: &random), !next[index].folded else { continue }
                layout.hold(next[index].id, offset: before - layout.top(index))
                next.insert(contentsOf: row(), at: index + 1)
                layout.replace(with: next, known: known)
                guard let now = layout.index(of: next[index].id) else { fail("the opened row is gone") }
                _ = settle()
                let place = layout.top(now) - layout.origin()
                guard abs(place - held[next[index].id]!) < 0.001 || layout.isCutShort else {
                    fail("seed \(seed): the opened row moved from \(held[next[index].id]!) to \(place)")
                }
                continue
            case 9: // A quiet moment. Guesses give way to heights.
                for _ in 0..<5 {
                    guard let index = layout.nextGuess() else { break }
                    let entry = layout.entries[index]
                    measured += 1
                    if entry.folded { layout.unfold(index, into: answers[entry.id]!) }
                    else { layout.measured(index, real(entry.content, layout.width)) }
                }
            default: // Another window size.
                layout.viewport = .random(in: 300...1200, using: &random)
                if Bool.random(using: &random) {
                    let next = [CGFloat(420), 560, 688].randomElement(using: &random)!
                    column = next
                    layout.resize(to: next, known: known)
                    wide = true
                }
            }

            let now = settle()
            check(&layout, seed)
            for index in now where !layout.isExact(index) { fail("seed \(seed): a guess is on screen") }
            if anchor == .end {
                guard abs(layout.origin() - layout.end()) < 0.001 else { fail("seed \(seed): left the end") }
                continue
            }
            // Near the end there may be too little below to keep the place.
            if layout.isCutShort { continue }
            if wide {
                guard case .part(let id, let offset) = layout.anchor, let index = layout.index(of: id) else { fail("no anchor") }
                guard abs(layout.origin() - layout.top(index) - offset) < 0.001 else { fail("seed \(seed): resize lost the anchor") }
                // What the reader sees of a part keeps its share of the height at any width, also at one seen before.
                if let share, share.id == id {
                    let wanted = share.offset > 0 ? share.offset * layout.frame(index).height / share.part : share.offset
                    guard abs(offset - wanted) < 0.01 else { fail("seed \(seed): resize moved the reader from \(wanted) to \(offset)") }
                }
                continue
            }
            // Nothing that was in the window and is the same has moved, from
            // the anchor on. What stands above it moves only if it changed.
            guard case .part(let id, _) = layout.anchor, let index = layout.index(of: id) else { fail("no anchor") }
            guard let old = held[id] else { continue }
            let place = layout.top(index) - layout.origin()
            guard abs(place - old) < 0.001 else { fail("seed \(seed): \(id) moved from \(old) to \(place)") }
        }
    }

    /// Tops follow from heights, and the search agrees with a plain walk.
    static func check(_ layout: inout TranscriptLayout, _ seed: UInt64) {
        var y = layout.head
        for (index, entry) in layout.entries.enumerated() {
            guard layout.index(of: entry.id) == index else { fail("seed \(seed): part \(index) is not found") }
            y += entry.gap
            let frame = layout.frame(index)
            guard abs(frame.top - y) < 0.001 else { fail("seed \(seed): part \(index) at \(frame.top), not \(y)") }
            y += frame.height
        }
        guard abs(layout.height() - y - layout.foot) < 0.001 else { fail("seed \(seed): height") }
        let from = layout.origin(), to = from + layout.viewport
        let walked = layout.entries.indices.filter { layout.top($0) + layout.frame($0).height > from && layout.top($0) < to }
        guard Array(layout.range(from: from, to: to)) == walked else { fail("seed \(seed): range") }
    }

    /// The button above the chat is not a place. A page comes in between it and the reader.
    static func paging() {
        func rows(_ range: ClosedRange<Int>) -> [TranscriptEntry] {
            [TranscriptEntry(id: "earlier", row: "earlier", gap: 13, content: -1, estimate: 28, passing: true)]
                + range.map { TranscriptEntry(id: "\($0)", row: "\($0)", gap: 13, content: $0, estimate: 90) }
        }
        var layout = TranscriptLayout()
        layout.viewport = 700
        layout.resize(to: 688)
        layout.replace(with: rows(50...80))
        for y in [CGFloat(0), 20, 60] {
            layout.replace(with: rows(50...80))
            layout.hold(at: y)
            layout.settle { _, _ in .height(100) }
            let before = layout.top(layout.index(of: "50")!) - layout.origin()
            layout.replace(with: rows(20...80))
            layout.settle { _, _ in .height(100) }
            guard abs(layout.top(layout.index(of: "50")!) - layout.origin() - before) < 0.001 else { fail("A page above moved the reader at \(y)") }
        }
    }

    /// Opening a tall chat reads and measures one screen, not the chat.
    static func unfolding() {
        var layout = TranscriptLayout()
        layout.viewport = 700
        layout.resize(to: 688)
        layout.replace(with: (0..<2000).map { TranscriptEntry(id: "\($0)", row: "\($0)", gap: 13, content: $0, estimate: 90, folded: true) })
        var steps = 0
        layout.settle { _, entry in
            steps += 1
            if entry.folded {
                return .parts((0..<10).map { TranscriptEntry(id: "\(entry.id) \($0)", row: entry.id, content: entry.content * 10 + $0, estimate: 20) })
            }
            return .height(100)
        }
        guard steps < 16 else { fail("Opening took \(steps) steps") }
        // A saved place inside an answer that is not read yet.
        guard layout.index(of: "7") != nil else { fail("no row") }
        layout.hold("7", offset: 45)
        layout.settle { _, entry in
            entry.folded ? .parts((0..<4).map { TranscriptEntry(id: "\(entry.id) \($0)", row: entry.id, content: entry.content * 10 + $0, estimate: 50) }) : .height(100)
        }
        guard case .part(let id, _) = layout.anchor, id.hasPrefix("7 ") else { fail("The anchor left its row: \(layout.anchor)") }
    }
}
