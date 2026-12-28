import AppKit
import SwiftUI

/// A narrow drawing in the transcript's existing margin. Only the viewport
/// gets a backing store. Scrolling never adds a cell or changes text width.
@MainActor final class HelixThreadRail: NSView {
    override var isFlipped: Bool { true }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    var lanes: [String: [HelixThreadLane]] = [:] {
        didSet { count = lanes.values.compactMap { $0.last?.column }.max() ?? 0 }
    }
    private var count = 0
    private var segments: [(CGRect, [HelixThreadLane])] = []

    func place(_ layout: inout TranscriptLayout, in document: NSView, margin: CGFloat, from: CGFloat, to: CGFloat) {
        guard count > 0 else { if superview != nil { removeFromSuperview() }; return }
        segments.removeAll(keepingCapacity: true)
        let width = min(margin - 4, 9 + 8 * CGFloat(count))
        for index in layout.range(from: from - 20, to: to + 20) {
            let entry = layout.entries[index]
            guard var lines = lanes[entry.row] else { continue }
            if index + 1 < layout.entries.count, layout.entries[index + 1].row == entry.row {
                for i in lines.indices where lines[i].edge == .open { lines[i].edge = .through }
            }
            let (top, height) = layout.frame(index)
            segments.append((CGRect(x: 0, y: top - entry.gap - from, width: width, height: height + entry.gap), lines))
        }
        guard !segments.isEmpty else { removeFromSuperview(); return }
        frame = CGRect(x: margin - width - 4, y: from, width: width, height: to - from)
        if superview == nil { document.addSubview(self) }
        needsDisplay = true
    }

    override func draw(_ dirtyRect: NSRect) {
        let root: CGFloat = 3
        let pitch = (bounds.width - 6) / CGFloat(max(1, count))
        for (box, lines) in segments where dirtyRect.intersects(box) {
            let spine = NSBezierPath()
            spine.move(to: NSPoint(x: root, y: box.minY))
            spine.line(to: NSPoint(x: root, y: box.maxY))
            NSColor(Color.helixMint).withAlphaComponent(0.55).setStroke()
            spine.stroke()
            for branch in lines {
                let x = root + CGFloat(branch.column) * pitch
                let middle = box.midY + min(box.height * 0.15, 5)
                let start = branch.edge == .start
                let end = branch.edge != .through && !start
                let join = branch.edge == .join
                let path = NSBezierPath()
                let ink = NSColor(branch.hue.color)
                path.lineWidth = 1.45
                path.lineCapStyle = .round
                path.move(to: NSPoint(x: start ? root : x, y: box.minY))
                if start || join {
                    let split = start ? root : x, target = join ? root : x
                    let ramp = min(middle - box.minY, 17)
                    path.line(to: NSPoint(x: split, y: middle - ramp))
                    path.curve(to: NSPoint(x: target, y: middle),
                               controlPoint1: NSPoint(x: split, y: middle - ramp * 0.4),
                               controlPoint2: NSPoint(x: target, y: middle - ramp * 0.6))
                }
                if !join { path.line(to: NSPoint(x: x, y: end ? middle : box.maxY)) }
                ink.withAlphaComponent(0.8).setStroke()
                path.stroke()
                if start || end {
                    let dot = NSRect(x: (join ? root : x) - 2.5, y: middle - 2.5, width: 5, height: 5)
                    ink.set()
                    switch branch.edge {
                    case .stop: NSBezierPath(roundedRect: dot, xRadius: 1, yRadius: 1).fill()
                    case .fail:
                        NSBezierPath.strokeLine(from: NSPoint(x: dot.minX, y: dot.maxY), to: NSPoint(x: dot.maxX, y: dot.minY))
                    case .open: NSBezierPath(ovalIn: dot).stroke()
                    default: NSBezierPath(ovalIn: dot).fill()
                    }
                }
            }
        }
    }
}
