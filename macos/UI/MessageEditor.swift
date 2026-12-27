import AppKit
import ImageIO
import SwiftUI
import UniformTypeIdentifiers

/// Native marked text, undo and selection. A composing IME consumes Return
/// before the editor receives the command to send.
struct HelixMessageEditor: NSViewRepresentable {
    @Environment(\.helixType) private var type
    @ObservedObject var draft: HelixDraft
    let slash: HelixSlashController
    @Binding var height: CGFloat
    @Binding var writing: Bool
    @Binding var focused: Bool
    var returning = false
    var scope = "composer"
    let attach: ([URL]) -> Void
    let paste: (Data) -> Void
    let send: () -> Void

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    static func rememberSelection(in window: NSWindow?) {
        guard let text = window?.firstResponder as? NSTextView,
              let editor = text.delegate as? Coordinator, text.string == editor.parent.draft.text else { return }
        editor.parent.draft.themeSelection = text.selectedRange()
    }

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = HelixDraftTextView.scrollableTextView()
        scroll.drawsBackground = false
        scroll.backgroundColor = .clear
        scroll.contentView.drawsBackground = false
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        scroll.borderType = .noBorder
        guard let text = scroll.documentView as? HelixDraftTextView else { return scroll }
        text.attached = { [weak coordinator = context.coordinator] view in
            coordinator?.updateFocus(view)
        }
        text.focusChanged = { [weak coordinator = context.coordinator] on in coordinator?.parent.focused = on }
        text.attach = { [weak coordinator = context.coordinator] urls in coordinator?.parent.attach(urls) }
        text.pasteImage = { [weak coordinator = context.coordinator] data in coordinator?.parent.paste(data) }
        text.drawsBackground = false
        text.backgroundColor = .clear
        text.isRichText = false
        text.importsGraphics = false
        text.allowsUndo = true
        text.isAutomaticQuoteSubstitutionEnabled = false
        text.isAutomaticDashSubstitutionEnabled = false
        text.isAutomaticTextReplacementEnabled = false
        text.textContainerInset = .zero
        text.textContainer?.lineFragmentPadding = 0
        text.font = type.editor
        text.textColor = NSColor(Color.helixConversation)
        text.insertionPointColor = NSColor(Color.helixSurfaceMint)
        text.string = draft.text
        if let selection = draft.themeSelection {
            draft.themeSelection = nil
            text.setSelectedRange(selection)
        }
        text.setAccessibilityLabel("Message Helix")
        text.setAccessibilityIdentifier("helix.\(scope).message")
        text.setAccessibilityHelp("Return sends the message. Shift-Return starts a new line.")
        text.delegate = context.coordinator
        draft.messageEditor = text
        context.coordinator.highlightScreens(in: text)
        slash.edit(text, of: draft)
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        guard let text = scroll.documentView as? NSTextView else { return }
        let coordinator = context.coordinator
        coordinator.parent = self
        text.isEditable = !draft.sending
        text.textColor = NSColor(Color.helixConversation)
        text.insertionPointColor = NSColor(Color.helixSurfaceMint)
        if !text.hasMarkedText(), text.font != type.editor {
            text.font = type.editor
            coordinator.invalidateMeasurement()
        }
        if text.string != draft.text, !text.hasMarkedText() {
            coordinator.invalidateMeasurement()
            coordinator.updating = true
            text.string = draft.text
            text.setSelectedRange(NSRange(location: text.string.utf16.count, length: 0))
            coordinator.updating = false
            text.undoManager?.removeAllActions(withTarget: text)
            let slash = slash
            DispatchQueue.main.async { slash.update(text) }
        }
        coordinator.highlightScreens(in: text)
        DispatchQueue.main.async {
            coordinator.updateFocus(text)
            coordinator.measure(text)
            draft.finishScreenEdits()
        }
    }

    @MainActor final class Coordinator: NSObject, NSTextViewDelegate {
        var parent: HelixMessageEditor
        var focus = -1
        var updating = false

        init(_ parent: HelixMessageEditor) { self.parent = parent }
        func updateFocus(_ text: NSTextView) {
            let draft = parent.draft
            let request = draft.focus
            guard focus != request, parent.slash.editor === text,
                  let window = text.window, text.isEditable else { return }
            // A returning editor leaves search alone. A new explicit request
            // stays pending until the mounted editor actually takes focus.
            if draft.focusSeen == request, let responder = window.firstResponder as? NSTextView,
               (parent.returning && responder.isEditable && !(responder is HelixDraftTextView)) || responder.isFieldEditor {
                focus = request
                return
            }
            if window.makeFirstResponder(text), window.firstResponder === text {
                focus = request
                draft.focusSeen = request
            }
        }

        func textDidBeginEditing(_ notification: Notification) {
            parent.writing = true
        }
        func textDidEndEditing(_ notification: Notification) {
            parent.draft.finishScreenEdits()
        }
        func textDidChange(_ notification: Notification) {
            guard let text = notification.object as? NSTextView else { return }
            invalidateMeasurement()
            parent.writing = text.hasMarkedText() || !text.string.isEmpty
            parent.draft.text = text.string
            parent.slash.update(text)
            measure(text)
        }
        func textViewDidChangeSelection(_ notification: Notification) {
            // Text set from the draft reports itself after the view update.
            guard !updating, let text = notification.object as? NSTextView, text.string == parent.draft.text else { return }
            parent.slash.update(text)
        }
        private var highlighted: (text: String, count: Int)?
        func highlightScreens(in text: NSTextView) {
            guard !text.hasMarkedText(), let layout = text.layoutManager else { return }
            let count = parent.draft.screens.count
            guard highlighted?.count != count || highlighted?.text != text.string else { return }
            defer { highlighted = (text.string, count) }
            guard count > 0 || (highlighted?.count ?? 0) > 0 else { return }
            let all = NSRange(location: 0, length: text.string.utf16.count)
            layout.removeTemporaryAttribute(.backgroundColor, forCharacterRange: all)
            layout.removeTemporaryAttribute(.foregroundColor, forCharacterRange: all)
            for tag in HelixScreenTags.matches(in: text.string, count: count) {
                layout.addTemporaryAttributes([.backgroundColor: NSColor(Color.helixSurfaceMint.opacity(0.18)),
                                               .foregroundColor: NSColor(Color.helixConversation)],
                                              forCharacterRange: tag.range)
            }
        }
        private var measured: (width: CGFloat, height: CGFloat)?
        func invalidateMeasurement() { measured = nil }

        func measure(_ text: NSTextView) {
            guard let container = text.textContainer, let manager = text.layoutManager else { return }
            let width = container.containerSize.width
            if !text.hasMarkedText(), let measured, measured.width == width {
                if parent.height != measured.height { parent.height = measured.height }
                return
            }
            manager.ensureLayout(for: container)
            let bottom = max(manager.usedRect(for: container).maxY, manager.extraLineFragmentRect.maxY)
            let next = min(160, max(40, ceil(bottom) + 1))
            measured = text.hasMarkedText() ? nil : (width, next)
            if parent.height != next { parent.height = next }
        }
        func textView(_ text: NSTextView, doCommandBy commandSelector: Selector) -> Bool {
            // Shift-Return stays a new line while the list is open.
            let shifted = NSApp.currentEvent?.modifierFlags.contains(.shift) == true
            if !shifted, parent.slash.handle(commandSelector, text) { return true }
            guard !text.hasMarkedText() else { return false }
            // Tab accepts a slash command first. Leave modified text insertion
            // (Option-Tab) to AppKit and use the native key loop for traversal.
            if let window = text.window, NSApp.currentEvent?.modifierFlags.contains(.option) != true {
                if commandSelector == #selector(NSResponder.insertTab(_:)) {
                    window.selectNextKeyView(text)
                    return true
                }
                if commandSelector == #selector(NSResponder.insertBacktab(_:)) {
                    window.selectPreviousKeyView(text)
                    return true
                }
            }
            guard commandSelector == #selector(NSResponder.insertNewline(_:)), !shifted else { return false }
            parent.send()
            return true
        }
    }
}

#if HELIX_UI_TESTING
extension NSTextView {
    /// During a transition the outgoing chat can still have a mounted editor.
    func editsHelixDraft(_ draft: HelixDraft) -> Bool {
        (delegate as? HelixMessageEditor.Coordinator)?.parent.draft === draft
    }
}
#endif

/// AppKit delivers the user's chosen paste or drop here. Leave ordinary
/// text, including rich text converted to plain text, to NSTextView.
private final class HelixDraftTextView: NSTextView {
    var attach: (([URL]) -> Void)?
    var pasteImage: ((Data) -> Void)?
    var focusChanged: ((Bool) -> Void)?
    var attached: ((NSTextView) -> Void)?

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        guard window != nil else { return }
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            self.attached?(self)
        }
    }

    private static let images: [NSPasteboard.PasteboardType] = [.png, .tiff, .init(UTType.jpeg.identifier)]

    override func becomeFirstResponder() -> Bool {
        let accepted = super.becomeFirstResponder()
        if accepted { DispatchQueue.main.async { [weak self] in self?.focusChanged?(true) } }
        return accepted
    }

    override func resignFirstResponder() -> Bool {
        let accepted = super.resignFirstResponder()
        if accepted { DispatchQueue.main.async { [weak self] in self?.focusChanged?(false) } }
        return accepted
    }

    override var readablePasteboardTypes: [NSPasteboard.PasteboardType] {
        [.fileURL] + Self.images + super.readablePasteboardTypes
    }

    override func readSelection(from board: NSPasteboard, type: NSPasteboard.PasteboardType) -> Bool {
        guard isEditable else { return false }
        if type == .fileURL, let attach,
           let urls = board.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL],
           !urls.isEmpty {
            attach(urls)
            return true
        }
        if Self.images.contains(type), let pasteImage {
            var pasted = false
            for item in board.pasteboardItems ?? [] {
                guard let format = item.availableType(from: Self.images), let data = item.data(forType: format) else { continue }
                pasteImage(data)
                pasted = true
            }
            if pasted { return true }
        }
        return super.readSelection(from: board, type: type)
    }
}

enum HelixPasteImage {
    /// Preserve PNG screenshots verbatim. ImageIO converts TIFF and JPEG
    /// representations on the session's background attachment task.
    nonisolated static func png(_ data: Data) throws -> Data {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil),
              CGImageSourceGetCount(source) > 0, CGImageSourceGetStatus(source) == .statusComplete
        else { throw CocoaError(.fileReadCorruptFile) }
        if CGImageSourceGetType(source) as String? == UTType.png.identifier { return data }
        let output = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(output, UTType.png.identifier as CFString, 1, nil)
        else { throw CocoaError(.fileWriteUnknown) }
        CGImageDestinationAddImageFromSource(destination, source, 0, nil)
        guard CGImageDestinationFinalize(destination) else { throw CocoaError(.fileWriteUnknown) }
        return output as Data
    }
}
