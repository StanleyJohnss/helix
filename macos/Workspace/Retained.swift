import AppKit
import SwiftUI

/// A viewer that stays with its tab while another one is on screen.
@MainActor protocol HelixRetainedViewer: HelixDocumentViewer {
    var content: NSView { get }
    /// What a new viewer needs to look like this one. Nil when this one holds
    /// something that could not be brought back.
    func save() async -> Any?
    /// Gives up what another tab can use, after `save` and before `close`.
    func recycle()
}

extension HelixRetainedViewer {
    func recycle() {}
}

/// The place of a tab's viewer in the window. SwiftUI makes a new one on every
/// switch, and the viewer moves into it.
final class HelixViewerHost: NSView {
    private weak var content: NSView?
    /// Runs once, when the viewer has its size in the window.
    private var sized: (() -> Void)?

    func show(_ view: NSView, sized: (() -> Void)? = nil) {
        if let sized { self.sized = sized }
        guard view.superview !== self else { return }
        subviews.forEach { $0.removeFromSuperview() }
        content = view
        view.autoresizingMask = []
        addSubview(view)
        fit()
    }

    func clear() { subviews.forEach { $0.removeFromSuperview() } }

    /// A host has no size until it is laid out. The viewer keeps its own until
    /// then, so a switch never squeezes what it shows.
    private func fit() {
        guard let content, content.superview === self, bounds.width > 0, bounds.height > 0 else { return }
        content.frame = bounds
        if window != nil, let run = sized {
            sized = nil
            DispatchQueue.main.async(execute: run)
        }
    }

    override func resizeSubviews(withOldSize oldSize: NSSize) { fit() }
    override func layout() {
        super.layout()
        fit()
    }
    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        fit()
    }
}

extension HelixDocumentTab {
    /// The tab's viewer of this kind, made when there is none.
    func retained<Viewer: HelixRetainedViewer>(_ make: () -> Viewer) -> Viewer {
        if let viewer = page as? Viewer { return viewer }
        if let page {
            // Following a line link should not discard a form in the live page.
            if let live = page as? HelixLiveHTML.Viewer {
                livePreview = live
                self.viewer = nil
            } else {
                page.close()
            }
            kept = nil
        }
        let viewer: Viewer
        if let live = livePreview as? Viewer {
            livePreview = nil
            viewer = live
            self.viewer = live
            refreshFind(in: live)
        } else {
            viewer = make()
        }
        page = viewer
        // Not while SwiftUI is updating its views.
        DispatchQueue.main.async { [weak self] in self?.opened() }
        return viewer
    }

    /// Gives up the viewer of a tab in the background and keeps what it showed.
    /// False when something in it could be lost, so it stays.
    func park(while idle: () -> Bool) async -> Bool {
        guard let viewer = page as? HelixRetainedViewer, held == nil else { return false }
        let visit = visits
        if let livePreview, await livePreview.save() == nil { return false }
        guard let state = await viewer.save() else { return false }
        // Whatever the page said before it answers this has been heard.
        await viewer.commit()
        // Saving may have sent words that were still being typed.
        await settledEdits()
        // A visit meanwhile has made the saved state old.
        guard idle(), visits == visit, page === viewer, held == nil, unsaved == nil else { return false }
        kept = state
        livePreview?.close()
        livePreview = nil
        viewer.recycle()
        viewer.close()
        page = nil
        typing = false
        // The next viewer reports its own.
        selection = nil
        return true
    }
}
