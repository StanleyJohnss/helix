import AppKit
import SwiftUI

/// A wheel gesture sends live-scroll events. The keyboard and scroller
/// can instead move the clip view directly. A layout change alone must
/// neither follow a message the user just expanded nor interrupt streaming.
struct HelixScrollMonitor: NSViewRepresentable {
    let bottomMargin: CGFloat
    let onScroll: (Bool) -> Void

    final class Monitor: NSView {
        var bottomMargin: CGFloat = 0
        var onScroll: ((Bool) -> Void)?
        private var lastVisible: CGRect?
        private var lastDocument: CGSize?
        private var windowSize = CGSize.zero
        private var resized: TimeInterval = -1

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            let center = NotificationCenter.default
            center.removeObserver(self)
            lastVisible = nil
            lastDocument = nil
            guard let window, let scroll = enclosingScrollView, let document = scroll.documentView else { return }
            let clip = scroll.contentView
            windowSize = window.frame.size
            lastVisible = scroll.documentVisibleRect
            lastDocument = document.bounds.size
            document.postsFrameChangedNotifications = true
            clip.postsBoundsChangedNotifications = true
            clip.postsFrameChangedNotifications = true
            center.addObserver(self, selector: #selector(scrolled(_:)),
                               name: NSView.frameDidChangeNotification, object: clip)
            center.addObserver(self, selector: #selector(scrolled(_:)),
                               name: NSView.frameDidChangeNotification, object: document)
            center.addObserver(self, selector: #selector(scrolled(_:)),
                               name: NSView.boundsDidChangeNotification, object: clip)
            for name in [NSScrollView.didLiveScrollNotification, NSScrollView.didEndLiveScrollNotification] {
                center.addObserver(self, selector: #selector(scrolled(_:)), name: name, object: scroll)
            }
        }

        @objc private func scrolled(_ notification: Notification) {
            guard let scroll = enclosingScrollView, let document = scroll.documentView else { return }
            let visible = scroll.documentVisibleRect
            let previous = lastVisible
            let size = lastDocument
            lastVisible = visible
            lastDocument = document.bounds.size
            // A window resize shifts the clip view before its own size changes.
            // That is layout, not the user leaving the latest message.
            let now = ProcessInfo.processInfo.systemUptime
            if let size = window?.frame.size, size != windowSize {
                resized = now
                windowSize = size
            } else if let previous, previous.width != visible.width {
                resized = now
            }
            // A growing answer need not move the viewport. Refresh the baseline
            // now, or the next Page Up would look like a document resize.
            if notification.name == NSView.frameDidChangeNotification { return }
            if notification.name == NSView.boundsDidChangeNotification {
                guard let previous, previous.size == visible.size, previous.minY != visible.minY,
                      size == document.bounds.size else { return }
                let towardEnd = document.isFlipped ? visible.minY > previous.minY : visible.minY < previous.minY
                if !towardEnd && now - resized < 0.4 { return }
                // A small upward step must release the tail before a new height
                // estimate arrives. Only use the larger margin on the way back.
                let margin: CGFloat = towardEnd ? bottomMargin : 1
                // SwiftUI can move the clip view before measuring the rows. Check
                // the actual content once layout settles. Clamping upward at the
                // bottom must not pin.
                DispatchQueue.main.async { [weak self] in
                    guard let self, self.window != nil else { return }
                    let viewport = self.visibleRect
                    guard abs(viewport.height - visible.height) < 1 else { return }
                    let gap = self.isFlipped ? self.bounds.maxY - viewport.maxY : viewport.minY
                    let atEnd = gap <= margin
                    if towardEnd == atEnd { self.onScroll?(atEnd) }
                }
                return
            }
            let distance = document.isFlipped ? document.bounds.maxY - visible.maxY : visible.minY
            // The first frame of Page Up can move just two points. Suspend
            // following immediately, before lazy row measurements pull it back.
            let live = notification.name == NSScrollView.didLiveScrollNotification
            onScroll?(distance <= (live ? 1 : bottomMargin))
        }
    }

    func makeNSView(context: Context) -> Monitor { Monitor() }
    func updateNSView(_ view: Monitor, context: Context) {
        view.bottomMargin = bottomMargin
        view.onScroll = onScroll
    }
}
