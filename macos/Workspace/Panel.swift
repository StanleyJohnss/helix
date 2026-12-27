import AppKit
import SwiftUI
import WebKit

/// One tab of the shared strip.
struct HelixTabLabel: View {
    let id: String
    let title: String
    let icon: String
    let help: String
    let selected: Bool
    let fresh: Bool
    var moveLeft: (() -> Void)?
    var moveRight: (() -> Void)?
    let choose: () -> Void
    let close: () -> Void
    @State private var hover = false
    @FocusState private var closeFocused: Bool
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver

    var body: some View {
        HStack(spacing: 4) {
            Button(action: choose) {
                HStack(spacing: 7) {
                    HelixGlyph(icon, size: 13).foregroundStyle(Color.helixMuted)
                    Text(verbatim: title).lineLimit(1).truncationMode(.middle)
                    if fresh {
                        Circle().fill(Color.helixMint).frame(width: 6, height: 6).accessibilityHidden(true)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
            }
            .help(help)
            .accessibilityLabel(Text(verbatim: title))
            .accessibilityIdentifier("helix.tab.select.\(id)")
            .accessibilityValue(fresh ? "New" : "")
            .accessibilityHint("Shows this tab in the panel.")
            .accessibilityAddTraits(selected ? [.isSelected] : [])
            .accessibilityActions {
                Button("Close Tab", action: close)
                if let moveLeft { Button("Move Tab Left", action: moveLeft) }
                if let moveRight { Button("Move Tab Right", action: moveRight) }
            }
            HelixIconButton("xmark", "Close " + title, id: "tab.close.\(id)",
                            hint: "Closes this tab and keeps the panel open if other tabs remain.",
                            size: 20, glyphSize: 11, action: close)
                .focused($closeFocused)
                .opacity(hover || selected || closeFocused || voiceOver ? 1 : 0)
        }
        .font(.system(size: 12.5)).buttonStyle(.plain)
        .padding(.leading, 10).padding(.trailing, 4).frame(width: 148, height: 30)
        .foregroundStyle(selected ? Color.helixConversation : .helixMuted)
        .background(selected ? Color.helixTint : hover ? .helixHover : .clear, in: HelixShape(8))
        .helixSelectionMark(selected)
        .overlay(HelixMiddleClick(action: close))
        .onHover { hover = $0 }
    }
}

private struct HelixMiddleClick: NSViewRepresentable {
    final class Handle: NSView {
        var action: () -> Void = {}
        // Transparent to every other event.
        override func hitTest(_ point: NSPoint) -> NSView? {
            let type = NSApp.currentEvent?.type
            return type == .otherMouseDown || type == .otherMouseUp ? super.hitTest(point) : nil
        }
        override func otherMouseDown(with event: NSEvent) {}
        override func otherMouseUp(with event: NSEvent) {
            if event.buttonNumber == 2, bounds.contains(convert(event.locationInWindow, from: nil)) { action() }
        }
    }
    let action: () -> Void
    func makeNSView(context: Context) -> Handle { Handle() }
    func updateNSView(_ view: Handle, context: Context) { view.action = action }
}

/// Watches where the user is working and takes the panel's own shortcuts.
struct HelixPanelFocus: NSViewRepresentable {
    let workspace: HelixWorkspace

    final class Anchor: NSView {
        var workspace: HelixWorkspace?
        private var monitor: Any?
        override func hitTest(_ point: NSPoint) -> NSView? { nil }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            if let monitor { NSEvent.removeMonitor(monitor) }
            monitor = nil
            guard window != nil else { return }
            workspace?.anchor = self
            monitor = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown, .keyDown, .scrollWheel]) {
                [weak self] event in
                MainActor.assumeIsolated { self?.seen(event) == true } ? nil : event
            }
        }

        deinit { if let monitor { NSEvent.removeMonitor(monitor) } }

        /// Returns true when the event was consumed.
        func seen(_ event: NSEvent) -> Bool {
            guard let workspace, let window, event.window === window else { return false }
            if event.type != .keyDown {
                let inside = bounds.contains(convert(event.locationInWindow, from: nil))
                if event.type != .scrollWheel { workspace.clickedInside = inside }
                if inside { workspace.touched = Date() }
                return false
            }
            guard workspace.hasFocus(in: window) else { return false }
            workspace.touched = Date()
            if window.firstResponder is WKWebView, event.modifierFlags.intersection([.command, .control]).isEmpty {
                workspace.keyed = Date()
            }
            // An artifact's page keeps its own keys.
            guard let tab = workspace.selected, tab.kind != .artifact else { return false }
            let flags = event.modifierFlags.intersection([.command, .shift, .option, .control])
            let key = event.charactersIgnoringModifiers?.lowercased()
            // Text fields and the page's editors keep their own undo.
            if key == "z", flags == .command || flags == [.command, .shift], !tab.keepsUndo(window.firstResponder) {
                if tab.kind == .html { return false }
                Task { if flags.contains(.shift) { await tab.redo() } else { await tab.undo() } }
                return true
            }
            if key == "f", flags == .command, tab.kind != .other {
                guard !window.helixComposing, !window.helixHasPopover else { return false }
                tab.openFind(in: window)
                return true
            }
            return false
        }
    }

    func makeNSView(context: Context) -> Anchor {
        let view = Anchor()
        view.workspace = workspace
        return view
    }
    func updateNSView(_ view: Anchor, context: Context) {
        view.workspace = workspace
        workspace.anchor = view
    }
}

/// The start of an empty panel.
struct HelixStartPage: View {
    @ObservedObject var workspace: HelixWorkspace
    let browse: () -> Void
    let openFile: () -> Void
    let open: (String) -> Void

    var body: some View {
        ScrollView {
            VStack(spacing: 10) {
                HelixGlyph(.globe, size: 30).foregroundStyle(Color.helixMuted)
                Text("Open a page or a file").font(.system(size: 15, weight: .semibold))
                    .accessibilityIdentifier("helix.workspace.start")
                Text("Search, enter a web address, open a file or drop one here.")
                    .multilineTextAlignment(.center).foregroundStyle(Color.helixMuted).frame(maxWidth: 260)
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 6) { buttons }
                    VStack(spacing: 6) { buttons }
                }
                .padding(.top, 4)
                if !workspace.recents.isEmpty {
                    VStack(alignment: .leading, spacing: 0) {
                        Text("Recent").font(.system(size: 11, weight: .medium)).foregroundStyle(Color.helixMuted)
                            .padding(.horizontal, 9).padding(.bottom, 4).accessibilityAddTraits(.isHeader)
                        ForEach(workspace.recents.prefix(8)) { item in
                            HelixNavRow(item.name, HelixDocumentKind.icon(item.path), id: "workspace.recent.\(item.id)") { open(item.path) }
                                .help(item.path)
                        }
                    }
                    .frame(maxWidth: 300)
                    .padding(.top, 14)
                }
            }
            .font(.system(size: 13))
            .foregroundStyle(Color.helixConversation)
            .padding(.horizontal, 16).padding(.vertical, 40)
            .frame(maxWidth: .infinity)
        }
        .background(HelixFileDrop(open: open))
        .background(Color.helixSidebar)
        .task { await workspace.refreshRecents() }
    }

    @ViewBuilder private var buttons: some View {
        Button("Search or Browse", action: browse).buttonStyle(.helixSoft)
            .accessibilityIdentifier("helix.workspace.browse")
            .accessibilityHint("Opens the address field for a search or website.")
        Button("Open File…", action: openFile).buttonStyle(.helixSoft)
            .accessibilityIdentifier("helix.workspace.openFile")
            .accessibilityHint("Chooses a local file for a new tab.")
    }
}

/// Sits above a blank web view, which would otherwise take the dropped file.
private struct HelixFileDrop: NSViewRepresentable {
    final class Target: NSView {
        var open: (String) -> Void = { _ in }
        override init(frame: NSRect) {
            super.init(frame: frame)
            registerForDraggedTypes([.fileURL])
        }
        required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }
        private func files(_ info: NSDraggingInfo) -> [URL] {
            info.draggingPasteboard.readObjects(forClasses: [NSURL.self],
                                                options: [.urlReadingFileURLsOnly: true]) as? [URL] ?? []
        }
        override func draggingEntered(_ sender: NSDraggingInfo) -> NSDragOperation { files(sender).isEmpty ? [] : .copy }
        override func performDragOperation(_ sender: NSDraggingInfo) -> Bool {
            let urls = files(sender)
            urls.forEach { open($0.path) }
            return !urls.isEmpty
        }
    }
    let open: (String) -> Void
    func makeNSView(context: Context) -> Target { Target(frame: .zero) }
    func updateNSView(_ view: Target, context: Context) { view.open = open }
}

/// The selection bar and comments over a web page.
struct HelixWebOverlay: View {
    @ObservedObject var marks: HelixWebMarks
    @ObservedObject var workspace: HelixWorkspace
    let url: String
    let title: String
    let enabled: Bool
    @State private var opened: String?

    private var comments: [HelixComment] { workspace.webComments[url] ?? [] }

    private func change(_ op: String, _ extra: [String: Any]) {
        Task { await workspace.comment(url: url, title: title, op, extra) }
    }

    private func send(_ list: [HelixComment]) {
        let items = list.map {
            HelixContext(url: url, title: title, at: $0.place, quote: $0.quote, comment: $0.text, commentID: $0.id)
        }
        Task {
            if await workspace.send(items) { await workspace.comment(url: url, title: title, "sent", ["ids": list.map(\.id)]) }
        }
    }

    var body: some View {
        VStack(spacing: 0) {
            ZStack(alignment: .topLeading) {
                ForEach(marks.marks, id: \.id) { mark in
                    Button { opened = mark.id } label: {
                        Rectangle().fill((mark.id.isEmpty ? Color.helixMint : .helixAmber).opacity(0.22))
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .allowsHitTesting(!mark.id.isEmpty)
                    .frame(width: max(1, mark.rect.width), height: max(1, mark.rect.height))
                    .offset(x: mark.rect.minX, y: mark.rect.minY)
                    .accessibilityLabel("Comment")
                }
                if let draft = workspace.webDrafts[url] {
                    let selection = draft.selection
                    HelixAnchored(rect: selection.rect) {
                        HelixCommentEditor(initial: draft.text, keep: { draft.text = $0 },
                                           cancel: { workspace.webDrafts[url] = nil }) { text in
                            workspace.webDrafts[url] = nil
                            change("add", ["at": selection.at, "quote": selection.text, "text": text])
                        }
                        .id(ObjectIdentifier(draft))
                    }
                } else if let comment = comments.first(where: { $0.id == opened }) {
                    HelixCommentThread(comment: comment, close: { opened = nil }, change: { op, text in
                        var extra: [String: Any] = ["id": comment.id]
                        extra["text"] = text
                        change(op, extra)
                    }, send: {
                        opened = nil
                        send([comment])
                    }, kept: workspace.commentEdits[comment.id], keep: { workspace.commentEdits[comment.id] = $0 })
                    .id(comment.id)
                    .frame(maxWidth: .infinity, alignment: .trailing).padding(8).id(comment.id)
                } else if let selection = marks.selection, enabled {
                    HelixAnchored(rect: selection.rect) {
                        HelixSelectionBar(ask: {
                            workspace.ask(HelixContext(url: url, title: title, at: selection.at, quote: selection.text), nil)
                            marks.clearSelection()
                        }, comment: {
                            let draft = HelixCommentDraft(selection)
                            draft.text = workspace.webDrafts[url]?.text ?? ""
                            workspace.webDrafts[url] = draft
                        }, copy: { HelixFormat.copy(selection.text) })
                    }
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            .clipped()
            let drafts = comments.filter(\.draft)
            if !drafts.isEmpty {
                HelixCommentTray(drafts: drafts, open: { opened = $0.id; marks.reveal($0.quote) },
                                 remove: { change("delete", ["id": $0.id]) }, send: { send(drafts) })
                    .background(Color.helixSidebar)
            }
        }
        .task(id: url) {
            opened = nil
            await workspace.loadComments(url: url)
            opened = comments.first { workspace.commentEdits[$0.id] != nil }?.id
        }
        .onChange(of: comments, initial: true) { marks.show(comments) }
    }
}
