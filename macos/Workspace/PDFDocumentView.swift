import PDFKit
import SwiftUI

/// PDFKit with area selection by Option-drag and marks for places and comments.
final class HelixPDFView: PDFView {
    var picked: ((PDFPage, CGRect) -> Void)?
    var used: (() -> Void)?
    /// A form field was clicked, so the document may hold what only it has.
    var filled = false
    private var origin: (page: PDFPage, point: CGPoint)?
    private let band = CAShapeLayer()

    override func mouseDown(with event: NSEvent) {
        used?()
        let point = convert(event.locationInWindow, from: nil)
        if let page = page(for: point, nearest: false),
           page.annotation(at: convert(point, to: page))?.type == "Widget" { filled = true }
        guard event.modifierFlags.contains(.option), let page = page(for: point, nearest: false) else {
            super.mouseDown(with: event)
            return
        }
        clearSelection()
        origin = (page, point)
        band.strokeColor = NSColor(Color.helixMint).cgColor
        band.fillColor = NSColor(Color.helixMint).withAlphaComponent(0.12).cgColor
        band.lineWidth = 1
        wantsLayer = true
        layer?.addSublayer(band)
    }

    override func mouseDragged(with event: NSEvent) {
        guard let origin else { super.mouseDragged(with: event); return }
        band.path = CGPath(rect: area(origin.point, convert(event.locationInWindow, from: nil)), transform: nil)
    }

    override func mouseUp(with event: NSEvent) {
        guard let origin else { super.mouseUp(with: event); return }
        self.origin = nil
        band.removeFromSuperlayer()
        band.path = nil
        let view = area(origin.point, convert(event.locationInWindow, from: nil))
        guard view.width > 6, view.height > 6 else { return }
        picked?(origin.page, convert(view, to: origin.page).intersection(origin.page.bounds(for: .cropBox)))
    }

    private func area(_ a: CGPoint, _ b: CGPoint) -> CGRect {
        CGRect(x: min(a.x, b.x), y: min(a.y, b.y), width: abs(a.x - b.x), height: abs(a.y - b.y))
    }

    /// PNG of part of a page, for the message's files.
    nonisolated static func png(_ page: PDFPage, _ rect: CGRect) -> Data? {
        let box = page.bounds(for: .cropBox)
        let fractions = HelixPageMath.fractions(rect, box: box, rotation: page.rotation)
        let turned = page.rotation % 180 != 0
        let shown = CGSize(width: turned ? box.height : box.width, height: turned ? box.width : box.height)
        let longest = max(shown.width, shown.height)
        guard longest > 0, fractions.width > 0, fractions.height > 0 else { return nil }
        let scale = min(2.5, 3000 / longest)
        let size = CGSize(width: shown.width * scale, height: shown.height * scale)
        guard let image = page.thumbnail(of: size, for: .cropBox).cgImage(forProposedRect: nil, context: nil, hints: nil)
        else { return nil }
        let crop = CGRect(x: fractions.minX * CGFloat(image.width), y: fractions.minY * CGFloat(image.height),
                          width: fractions.width * CGFloat(image.width), height: fractions.height * CGFloat(image.height))
        return image.cropping(to: crop).flatMap { NSBitmapImageRep(cgImage: $0).representation(using: .png, properties: [:]) }
    }
}

/// Thumbnails, when shown, beside the pages. Placed by hand: a stack leaves the
/// pages without a height inside the tab's host.
private final class HelixPDFColumns: NSView {
    override func resizeSubviews(withOldSize oldSize: NSSize) { arrange() }
    override func layout() {
        super.layout()
        arrange()
    }

    func arrange() {
        if subviews.count == 1 { subviews[0].frame = bounds; return }
        guard subviews.count == 2 else { return }
        let side: CGFloat = subviews[0].isHidden ? 0 : 80
        subviews[0].frame = CGRect(x: 0, y: 0, width: side, height: bounds.height)
        subviews[1].frame = CGRect(x: side, y: 0, width: max(0, bounds.width - side), height: bounds.height)
    }
}

struct HelixPDFContainer: NSViewRepresentable {
    @ObservedObject var tab: HelixDocumentTab

    func makeNSView(context: Context) -> HelixViewerHost { HelixViewerHost() }

    func updateNSView(_ host: HelixViewerHost, context: Context) {
        let viewer = tab.retained { Viewer(tab) }
        host.show(viewer.content) { [weak viewer] in viewer?.restore() }
        viewer.view.backgroundColor = NSColor(Color.helixSidebar)
        viewer.update()
    }

    static func dismantleNSView(_ host: HelixViewerHost, coordinator: ()) { host.clear() }

    @MainActor final class Viewer: NSObject, HelixRetainedViewer {
        /// What an evicted viewer showed.
        private struct Saved {
            var place: (page: Int, point: CGPoint)?
            /// The exact scroll, which holds while the view keeps its size.
            var scroll: (origin: CGPoint, size: CGSize)?
            var scale: CGFloat?
            var selection: [(page: Int, range: NSRange)]
            var query: String
            var match: Int
            var token: Int
        }

        let tab: HelixDocumentTab
        let view = HelixPDFView()
        private var thumbnails: PDFThumbnailView?
        let content: NSView
        private let columns = HelixPDFColumns(frame: NSRect(x: 0, y: 0, width: 400, height: 500))
        private var restoring: Saved?
        private var observers: [NSObjectProtocol] = []
        private var revision = -1
        private var token = 0
        private var marked: [HelixComment] = []
        private var changes: [String] = []
        private var notes: [(PDFPage, PDFAnnotation)] = []
        private var flash: [(PDFPage, PDFAnnotation)] = []
        private var matches: [PDFSelection] = []
        private var query = ""
        private var searchID = UUID()
        private var match = 0
        private var located: [String: PDFSelection?] = [:]

        init(_ tab: HelixDocumentTab) {
            self.tab = tab
            view.autoScales = true
            view.displayMode = .singlePageContinuous
            view.displaysPageBreaks = true
            view.backgroundColor = NSColor(Color.helixSidebar)
            // Dropped files belong to the panel, not to PDFKit.
            view.unregisterDraggedTypes()
            columns.addSubview(view)
            columns.arrange()
            content = columns
            super.init()
            restoring = tab.kept as? Saved
            token = restoring?.token ?? 0
            watch()
        }

        private var clip: NSClipView? { view.documentView?.enclosingScrollView?.contentView }

        func save() async -> Any? {
            // An unlocked document would ask for its password again, and typed
            // fields exist only here.
            if view.filled || view.document?.isEncrypted == true && view.document?.isLocked == false { return nil }
            // A viewer that never got its size has not shown the earlier one.
            if let restoring { return restoring }
            var place: (Int, CGPoint)?
            if let document = view.document, let destination = view.currentDestination, let page = destination.page {
                place = (document.index(for: page), destination.point)
            }
            var selection: [(Int, NSRange)] = []
            if let document = view.document, let current = view.currentSelection {
                for page in current.pages {
                    for index in 0..<current.numberOfTextRanges(on: page) {
                        selection.append((document.index(for: page), current.range(at: index, on: page)))
                    }
                }
            }
            return Saved(place: place, scroll: clip.map { ($0.bounds.origin, view.bounds.size) }, scale: view.autoScales ? nil : view.scaleFactor, selection: selection,
                         query: query, match: match, token: token)
        }

        /// Puts back what an earlier viewer of this tab showed, once there is room for it.
        func restore() {
            guard let saved = restoring, let document = view.document, !document.isLocked else { return }
            restoring = nil
            if let scale = saved.scale {
                view.autoScales = false
                view.scaleFactor = scale
            }
            view.layoutDocumentView()
            if let place = saved.place, let page = document.page(at: place.page) {
                view.go(to: PDFDestination(page: page, at: place.point))
            }
            if let scroll = saved.scroll, scroll.size == view.bounds.size, let clip {
                clip.scroll(to: scroll.origin)
                clip.enclosingScrollView?.reflectScrolledClipView(clip)
            }
            if !saved.selection.isEmpty {
                let selection = PDFSelection(document: document)
                for part in saved.selection {
                    // The file may have changed meanwhile.
                    guard let page = document.page(at: part.page), NSMaxRange(part.range) <= page.numberOfCharacters else { continue }
                    if let found = page.selection(for: part.range) { selection.add(found) }
                }
                view.setCurrentSelection(selection, animate: false)
            }
            guard !saved.query.isEmpty, query.isEmpty else { return }
            let id = searchID
            Task {
                guard id == searchID, view.document === document, tab.finding else { return }
                let found = await Self.search(document, saved.query)
                guard id == searchID, view.document === document, tab.finding else { return }
                (query, matches, match) = (saved.query, found, min(saved.match, max(0, found.count - 1)))
                view.highlightedSelections = found.isEmpty ? nil : found
            }
        }

        func commit() async {}

        func watch() {
            tab.viewer = self
            view.picked = { [weak self] page, rect in self?.picked(page, rect) }
            let center = NotificationCenter.default
            func on(_ name: Notification.Name, _ action: @escaping @MainActor (Viewer, Notification) -> Void) {
                observers.append(center.addObserver(forName: name, object: view, queue: .main) { [weak self] note in
                    MainActor.assumeIsolated { if let self { action(self, note) } }
                })
            }
            on(.PDFViewSelectionChanged) { me, _ in me.selectionChanged() }
            on(.PDFViewPageChanged) { me, _ in me.pageChanged() }
            on(.PDFViewScaleChanged) { me, _ in me.moved() }
            on(.PDFViewAnnotationHit) { me, note in
                if let id = (note.userInfo?["PDFAnnotationHit"] as? PDFAnnotation)?.userName, !id.isEmpty {
                    me.tab.openComment = id
                }
            }
            observers.append(center.addObserver(forName: .PDFDocumentDidUnlock, object: nil, queue: .main) { [weak self] note in
                MainActor.assumeIsolated {
                    guard let self, note.object as? PDFDocument === self.view.document else { return }
                    self.marked = []
                    self.changes = []
                    self.update()
                    self.pageChanged()
                }
            })
            // A selection bar must not drift away from its text.
            DispatchQueue.main.async { [weak self] in
                guard let self, self.tab.viewer === self, let clip = self.view.documentView?.enclosingScrollView?.contentView else { return }
                clip.postsBoundsChangedNotifications = true
                self.observers.append(center.addObserver(forName: NSView.boundsDidChangeNotification, object: clip,
                                                         queue: .main) { [weak self] _ in
                    MainActor.assumeIsolated { self?.moved() }
                })
            }
        }

        func close() {
            view.document?.cancelFindString()
            observers.forEach(NotificationCenter.default.removeObserver)
            observers = []
            if tab.viewer === self { tab.viewer = nil }
            thumbnails?.pdfView = nil
            view.document = nil
            content.removeFromSuperview()
        }

        func update() {
            // PDFKit observes the document even when its thumbnails are hidden.
            // Attach the strip on first use and keep its place across toggles.
            if tab.thumbnails && thumbnails == nil {
                let strip = PDFThumbnailView()
                strip.thumbnailSize = CGSize(width: 56, height: 74)
                strip.backgroundColor = NSColor(Color.helixSidebar)
                strip.pdfView = view
                columns.addSubview(strip, positioned: .below, relativeTo: view)
                thumbnails = strip
                columns.arrange()
            } else if let thumbnails, thumbnails.isHidden == tab.thumbnails {
                thumbnails.isHidden = !tab.thumbnails
                columns.arrange()
            }
            if revision != tab.revision { reload() }
            let comments = tab.comments.filter { !$0.resolved }
            if comments != marked || (tab.review?.places ?? []) != changes { mark(comments) }
            if let reveal = tab.reveal, reveal.token != token, view.document?.isLocked == false {
                token = reveal.token
                // A place asked for now comes before the one to restore.
                restoring?.place = nil
                restoring?.scroll = nil
                show(reveal.at)
            }
        }

        private func reload() {
            revision = tab.revision
            let place = view.currentPage.flatMap { page in view.document.map { $0.index(for: page) } }
            let destination = view.currentDestination
            guard let document = PDFDocument(url: tab.url), document.pageCount > 0 || document.isLocked else {
                // Not during the view update that got here.
                DispatchQueue.main.async { [tab] in tab.fail("This PDF is damaged or incomplete, so Helix can’t show it.") }
                return
            }
            view.document?.cancelFindString()
            view.document = document
            view.filled = false
            marked = []
            changes = []
            notes = []
            flash = []
            matches = []
            query = ""
            located = [:]
            if let place, let page = document.page(at: min(place, document.pageCount - 1)) {
                view.go(to: PDFDestination(page: page, at: destination?.point ?? page.bounds(for: .cropBox).origin))
            } else if let saved = HelixLocation(tab.location).page, let page = document.page(at: saved - 1) {
                view.go(to: page)
            }
            DispatchQueue.main.async { [weak self] in self?.pageChanged() }
        }

        private func page(of location: HelixLocation) -> PDFPage? {
            location.page.flatMap { view.document?.page(at: $0 - 1) }
        }

        private func rect(of location: HelixLocation, on page: PDFPage) -> CGRect? {
            location.rect.map { HelixPageMath.page($0, box: page.bounds(for: .cropBox), rotation: page.rotation) }
        }

        /// Looks on the named page first: a search of a whole long document stops the window.
        /// Words that moved are taken from the page closest to it.
        private func text(_ quote: String, near location: HelixLocation) -> PDFSelection? {
            guard let document = view.document, !quote.isEmpty else { return nil }
            let page = page(of: location)
            // The file may have had more pages.
            let near = min(max(0, (location.page ?? 1) - 1), max(0, document.pageCount - 1))
            let key = "\(page == nil ? -1 : 0) \(near) \(quote)"
            if let known = located[key] { return known }
            func away(_ found: PDFSelection) -> Int { found.pages.first.map { abs(document.index(for: $0) - near) } ?? .max }
            let found = page.flatMap { Self.quote(quote, on: $0) }
                ?? document.findString(String(quote.prefix(200)), withOptions: [.caseInsensitive]).min { away($0) < away($1) }
            located[key] = .some(found)
            return found
        }

        private static func quote(_ quote: String, on page: PDFPage) -> PDFSelection? {
            // Lines break in other places than in the quote.
            let words = quote.prefix(200).split(whereSeparator: \.isWhitespace).map { NSRegularExpression.escapedPattern(for: String($0)) }
            guard let content = page.string, !words.isEmpty,
                  let pattern = try? NSRegularExpression(pattern: words.joined(separator: "\\s+"), options: [.caseInsensitive]),
                  let match = pattern.firstMatch(in: content, range: NSRange(content.startIndex..., in: content)) else { return nil }
            return page.selection(for: match.range)
        }

        /// Comment marks and changed places live in memory only; nothing is saved.
        private func mark(_ comments: [HelixComment]) {
            guard view.document?.isLocked == false else { return }
            marked = comments
            changes = tab.review?.places ?? []
            notes.forEach { $0.0.removeAnnotation($0.1) }
            notes = []
            for comment in comments {
                let location = HelixLocation(comment.place)
                let page = page(of: location)
                if let page, let rect = rect(of: location, on: page) {
                    add(page, rect, .square, Color.helixAmber, comment.id)
                } else if let selection = text(comment.quote, near: location), let found = selection.pages.first {
                    add(found, selection.bounds(for: found), .highlight, Color.helixAmber, comment.id)
                }
            }
            for at in changes {
                let location = HelixLocation(at)
                if let page = page(of: location) {
                    add(page, rect(of: location, on: page) ?? page.bounds(for: .cropBox).insetBy(dx: 6, dy: 6), .square,
                        Color.helixMint, "")
                }
            }
        }

        private func add(_ page: PDFPage, _ rect: CGRect, _ type: PDFAnnotationSubtype, _ color: Color, _ id: String) {
            let note = PDFAnnotation(bounds: rect, forType: type, withProperties: nil)
            note.color = NSColor(color).withAlphaComponent(type == .highlight ? 0.4 : 0.9)
            note.userName = id
            page.addAnnotation(note)
            notes.append((page, note))
        }

        private func show(_ at: String) {
            flash.forEach { $0.0.removeAnnotation($0.1) }
            flash = []
            let location = HelixLocation(at)
            let page = page(of: location)
            if let quote = location.text, let selection = text(quote, near: location) {
                view.highlightedSelections = [selection]
                view.go(to: selection)
                return
            }
            view.highlightedSelections = nil
            guard let page else { return }
            guard let rect = rect(of: location, on: page) else { view.go(to: page); return }
            let note = PDFAnnotation(bounds: rect.insetBy(dx: -2, dy: -2), forType: .square, withProperties: nil)
            note.color = NSColor(Color.helixMint)
            page.addAnnotation(note)
            flash.append((page, note))
            view.go(to: rect.insetBy(dx: -20, dy: -40), on: page)
        }

        private func place(_ rect: CGRect, on page: PDFPage) -> CGRect {
            let local = view.convert(rect, from: page)
            let top = view.isFlipped ? local.minY : view.bounds.height - local.maxY
            // The thumbnails column shifts the page view to the right.
            return CGRect(x: local.minX + view.frame.minX, y: top, width: local.width, height: local.height)
        }

        private func location(page: PDFPage, rect: CGRect) -> String {
            let index = view.document?.index(for: page) ?? 0
            let fractions = HelixPageMath.fractions(rect, box: page.bounds(for: .cropBox), rotation: page.rotation)
            return "page=\(index + 1)&" + HelixLocation.rect(fractions)
        }

        private func selectionChanged() {
            guard let selection = view.currentSelection, let page = selection.pages.first,
                  let text = selection.string?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty else {
                if tab.selection?.area == nil { tab.selection = nil }
                return
            }
            let bounds = selection.bounds(for: page)
            tab.selection = HelixSelection(at: location(page: page, rect: bounds), text: text, rect: place(bounds, on: page))
        }

        private func picked(_ page: PDFPage, _ rect: CGRect) {
            guard !rect.isNull, !rect.isEmpty else { return }
            let text = page.selection(for: rect)?.string?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            tab.selection = HelixSelection(at: location(page: page, rect: rect), text: text,
                                           rect: place(rect, on: page), area: .pdf(page, rect), revision: tab.revision)
        }

        private func moved() {
            guard let shown = tab.selection else { return }
            // Coming back to the window also reports a move, with everything where it was.
            if let selection = view.currentSelection, let page = selection.pages.first {
                let now = place(selection.bounds(for: page), on: page).insetBy(dx: -0.5, dy: -0.5)
                if now.contains(shown.rect) && shown.rect.insetBy(dx: -0.5, dy: -0.5).contains(now.insetBy(dx: 0.5, dy: 0.5)) {
                    return
                }
            }
            tab.selection = nil
            view.clearSelection()
        }

        private func pageChanged() {
            guard let document = view.document, !document.isLocked, let page = view.currentPage else {
                tab.position = view.document?.isLocked == true ? "Locked" : ""
                return
            }
            let index = document.index(for: page)
            tab.position = "Page \(index + 1) of \(document.pageCount)"
            tab.location = "page=\(index + 1)"
        }

        func find(_ text: String, step: Int) async -> (count: Int, index: Int) {
            if text != query {
                let id = UUID()
                searchID = id
                query = text
                matches = []
                view.document?.cancelFindString()
                if !text.isEmpty, let document = view.document {
                    // Wait for a pause in typing, then search without stopping the window.
                    try? await Task.sleep(for: .milliseconds(200))
                    guard id == searchID, view.document === document else { return (0, 0) }
                    let found = await Self.search(document, text)
                    guard id == searchID, view.document === document else { return (0, 0) }
                    guard !Task.isCancelled else { query = ""; return (0, 0) }
                    matches = found
                }
                match = step < 0 ? max(0, matches.count - 1) : 0
            } else if !matches.isEmpty {
                match = (match + step + matches.count) % matches.count
            }
            view.highlightedSelections = matches.isEmpty ? nil : matches
            if matches.indices.contains(match) {
                view.setCurrentSelection(matches[match], animate: false)
                view.go(to: matches[match])
            } else {
                view.clearSelection()
            }
            return (matches.count, matches.isEmpty ? 0 : match + 1)
        }

        /// PDFKit reports matches on the main thread.
        @MainActor private final class Matches {
            var found: [PDFSelection] = []
            var ended = false
        }

        private static func search(_ document: PDFDocument, _ text: String) async -> [PDFSelection] {
            guard !Task.isCancelled else { return [] }
            let matches = Matches()
            let center = NotificationCenter.default
            let matched = center.addObserver(forName: .PDFDocumentDidFindMatch, object: document, queue: .main) { note in
                let selection = note.userInfo?["PDFDocumentFoundSelection"] as? PDFSelection
                MainActor.assumeIsolated { if let selection, !matches.ended { matches.found.append(selection) } }
            }
            let (completion, signal) = AsyncStream<Void>.makeStream()
            let ended = center.addObserver(forName: .PDFDocumentDidEndFind, object: document, queue: .main) { _ in
                MainActor.assumeIsolated { matches.ended = true }
                signal.finish()
            }
            defer {
                center.removeObserver(matched)
                center.removeObserver(ended)
            }
            document.beginFindString(text, withOptions: [.caseInsensitive])
            if document.isFinding {
                var iterator = completion.makeAsyncIterator()
                _ = await iterator.next()
                // Cancelling the task also ends the stream. Only stop our own
                // search, since a new query may already be using the document.
                if !matches.ended { document.cancelFindString() }
            }
            return matches.found
        }

        func zoom(_ step: Int) {
            if step == 0 { view.autoScales = true; return }
            view.autoScales = false
            view.scaleFactor = min(6, max(0.25, view.scaleFactor * (step > 0 ? 1.2 : 1 / 1.2)))
        }

        func clearSelection() {
            view.clearSelection()
            tab.selection = nil
        }
    }
}
