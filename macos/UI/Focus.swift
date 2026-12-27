import AppKit
import SwiftUI

/// The text field owns its selection even when AppKit lends the same field
/// editor to a search box. Keep neither the old field nor its window alive.
@MainActor final class HelixFocusTarget {
    private weak var window: NSWindow?
    private weak var view: NSView?
    private let selection: NSRange?

    init(in window: NSWindow?) {
        self.window = window
        let editor = window?.firstResponder as? NSTextView
        if let editor, editor.isFieldEditor {
            view = editor.delegate as? NSView
        } else {
            view = window?.firstResponder as? NSView
        }
        selection = editor?.selectedRange()
    }

    @discardableResult
    func restore(or fallback: NSView? = nil) -> Bool {
        guard let window, let view = view ?? fallback, view.window === window, !view.isHiddenOrHasHiddenAncestor,
              window.attachedSheet == nil, !window.helixComposing,
              window.makeFirstResponder(view) else { return false }
        if let selection, let editor = window.firstResponder as? NSTextView,
           editor === view || editor.delegate === view, NSMaxRange(selection) <= editor.string.utf16.count {
            editor.setSelectedRange(selection)
        }
        return true
    }
}

/// Locate a control's window even when it is in a sheet or a background window.
/// Keep the anchor in the control's state so the reference survives updates.
struct HelixFocusAnchor: NSViewRepresentable {
    private final class Reference { weak var view: NSView? }
    private let reference = Reference()
    var window: NSWindow? { reference.view?.window }

    func makeNSView(context: Context) -> NSView { NSView() }
    func updateNSView(_ view: NSView, context: Context) { reference.view = view }
}

extension NSWindow {
    var helixComposing: Bool { (firstResponder as? NSTextView)?.hasMarkedText() == true }

    var helixHasPopover: Bool {
        childWindows?.contains { $0.isVisible && $0.className.contains("Popover") } == true
    }
}
