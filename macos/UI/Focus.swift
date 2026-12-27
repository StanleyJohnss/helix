import AppKit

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

    func restore() {
        guard let window, let view, view.window === window, !view.isHiddenOrHasHiddenAncestor,
              window.attachedSheet == nil, !window.helixComposing,
              window.makeFirstResponder(view) else { return }
        if let selection, let editor = window.firstResponder as? NSTextView,
           editor === view || editor.delegate === view, NSMaxRange(selection) <= editor.string.utf16.count {
            editor.setSelectedRange(selection)
        }
    }
}

extension NSWindow {
    var helixComposing: Bool { (firstResponder as? NSTextView)?.hasMarkedText() == true }

    var helixHasPopover: Bool {
        childWindows?.contains { $0.isVisible && $0.className.contains("Popover") } == true
    }
}
