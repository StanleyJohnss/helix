import AppKit
import SwiftUI

struct HelixVersionList: View {
    let versions: [HelixVersion]
    let compare: (HelixVersion) -> Void
    let restore: (HelixVersion) -> Void

    static func time(_ stamp: Int64) -> String {
        stamp == 0 ? "Unknown time" : Date(timeIntervalSince1970: TimeInterval(stamp)).formatted(date: .abbreviated, time: .shortened)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text("Versions").font(.system(size: 11, weight: .medium)).foregroundStyle(Color.helixMuted)
                .accessibilityIdentifier("helix.versions.heading")
                .padding(.horizontal, 12).padding(.top, 10).padding(.bottom, 4)
                .accessibilityAddTraits(.isHeader)
            if versions.isEmpty {
                Text("No earlier versions yet.").foregroundStyle(Color.helixMuted).padding(12)
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(versions.reversed()) { version in
                            row(version, current: version == versions.last)
                        }
                    }
                }
                .frame(height: min(300, CGFloat(versions.count) * 52))
            }
        }
        .font(.system(size: 13))
        .foregroundStyle(Color.helixConversation)
        .frame(width: 300)
    }

    private func row(_ version: HelixVersion, current: Bool) -> some View {
        HStack(spacing: 6) {
            VStack(alignment: .leading, spacing: 2) {
                Text(verbatim: Self.time(version.at) + " · " + version.authorName).lineLimit(1)
                Text(verbatim: version.note.isEmpty ? current ? "Current" : "" : version.note)
                    .font(.system(size: 11)).foregroundStyle(Color.helixMuted).lineLimit(1).help(version.note)
            }
            Spacer(minLength: 4)
            if !current {
                Button("Compare") { compare(version) }
                    .accessibilityIdentifier("helix.versions.compare.\(version.id)")
                    .accessibilityLabel("Compare version from \(Self.time(version.at))")
                    .accessibilityHint("Shows changes since this version.")
                Button("Restore") { restore(version) }
                    .accessibilityIdentifier("helix.versions.restore.\(version.id)")
                    .accessibilityLabel("Restore version from \(Self.time(version.at))")
                    .accessibilityHint("Replaces the file with the contents of this version.")
            }
        }
        .buttonStyle(.helixSoft)
        .padding(.horizontal, 12).frame(height: 52)
    }
}

private struct HelixFindBar: View {
    @ObservedObject var tab: HelixDocumentTab
    @State private var query: String
    @State private var anchor = HelixFocusAnchor()
    @FocusState private var focused: Bool

    init(tab: HelixDocumentTab) {
        self.tab = tab
        _query = State(initialValue: tab.query)
    }

    private func close() {
        if anchor.window?.helixComposing != true { tab.closeFind() }
    }

    var body: some View {
        HStack(spacing: 4) {
            TextField("Find in document", text: $query)
                .textFieldStyle(.plain).focused($focused)
                .background(anchor.allowsHitTesting(false))
                .accessibilityIdentifier("helix.document.findField")
                .accessibilityLabel("Find in document")
                .accessibilityHint("Return moves to the next match, Shift-Return to the previous one. Escape closes search.")
                .onSubmit { tab.find(query, step: NSApp.currentEvent?.modifierFlags.contains(.shift) == true ? -1 : 1) }
                .onChange(of: query) {
                    tab.query = query
                    tab.find(query, step: 1)
                }
                .onExitCommand(perform: close)
            Text(tab.found).font(.system(size: 11)).foregroundStyle(Color.helixMuted)
                .helixStatus("document.findStatus", tab.found)
                .accessibilityHidden(tab.found.isEmpty)
                .onChange(of: tab.found) {
                    if focused && !tab.found.isEmpty { AccessibilityNotification.Announcement(tab.found).post() }
                }
            HelixIconButton("chevron.up", "Previous match", id: "document.previousMatch",
                            hint: "Moves to the preceding search result.", size: 24) { tab.find(query, step: -1) }
            HelixIconButton("chevron.down", "Next match", id: "document.nextMatch",
                            hint: "Moves to the following search result.", size: 24) { tab.find(query, step: 1) }
            HelixIconButton("xmark", "Close find", id: "document.closeFind",
                            hint: "Closes search in this document.", size: 24, action: close)
        }
        .font(.system(size: 13))
        .padding(.leading, 14).padding(.trailing, 8).frame(height: 36)
        .overlay(alignment: .bottom) { Color.helixLine.frame(height: 1).accessibilityHidden(true) }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Document search")
        .accessibilityIdentifier("helix.document.search")
        .accessibilityAction(.escape, close)
        .task(id: tab.findRequest) {
            await Task.yield()
            guard !Task.isCancelled, tab.finding, anchor.window?.helixComposing != true else { return }
            if focused, let editor = anchor.window?.firstResponder as? NSTextView, editor.isFieldEditor {
                editor.selectAll(nil)
            } else {
                focused = true
            }
        }
    }
}

/// One document: a quiet toolbar, the viewer and what floats over it.
struct HelixDocumentView: View {
    @ObservedObject var tab: HelixDocumentTab
    let workspace: HelixWorkspace
    let openLink: (URL) -> Void
    @State private var versions = false

    var body: some View {
        if let embedded = tab.embedded { embedded }
        else { document }
    }

    private var document: some View {
        VStack(spacing: 0) {
            toolbar
            if tab.finding && !tab.dataStudio { HelixFindBar(tab: tab) }
            bars
            ZStack(alignment: .topLeading) {
                content
                overlays
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .clipped()
            if !tab.dataStudio && !tab.drafts.isEmpty {
                HelixCommentTray(drafts: tab.drafts, open: open, remove: { comment in
                    Task { await tab.comment("delete", ["id": comment.id]) }
                }, send: { send(tab.drafts) })
            }
        }
        .task(id: tab.id) { tab.start() }
        .onChange(of: tab.finding) {
            guard tab.finding, tab.dataStudio else { return }
            (tab.viewer as? HelixPageViewer)?.focusDataFilter()
            tab.finding = false
        }
    }

    private var readable: Bool { tab.load == .ready }
    private var showsText: Bool {
        tab.model?.string("kind") == "text" && (tab.kind == .page || tab.kind == .html && tab.source)
    }

    private var toolbar: some View {
        HStack(spacing: 2) {
            Text(verbatim: tab.position.isEmpty ? tab.name : tab.position)
                .font(.system(size: 12.5)).foregroundStyle(Color.helixMuted).lineLimit(1).truncationMode(.middle)
                .help(tab.path)
                .accessibilityIdentifier("helix.document.position")
                .accessibilityLabel(tab.position.isEmpty ? tab.name : tab.name + ", " + tab.position)
            Spacer(minLength: 6)
            Group {
                if tab.kind == .pdf {
                    HelixIconButton("sidebar.squares.left", "Page thumbnails", id: "document.thumbnails",
                                    hint: "Shows or hides the page list.",
                                    value: tab.thumbnails ? "Visible" : "Hidden", size: 26, selected: tab.thumbnails) {
                        tab.thumbnails.toggle()
                    }
                }
                if tab.kind == .html {
                    HelixIconButton("chevron.left.forwardslash.chevron.right", "Source", id: "document.source",
                                    hint: "Switches between the source and the preview.",
                                    value: tab.source ? "Source" : "Preview",
                                    size: 26, selected: tab.source) {
                        Task { await tab.toggleHTMLSource() }
                    }
                }
                if showsText {
                    if tab.canEditSource {
                        HelixIconButton("pencil", "Edit source", id: "document.editSource",
                                        hint: "Moves the insertion point into the source editor.", size: 26) {
                            (tab.viewer as? HelixPageViewer)?.focusSource()
                        }
                    }
                    HelixIconButton("folder", "Show in Finder", id: "document.reveal",
                                    hint: "Selects the file in its folder.", size: 26) {
                        NSWorkspace.shared.activateFileViewerSelecting([tab.url])
                    }
                }
                if tab.hasDataEditor {
                    Button(tab.dataStudio ? "Editor" : "Data Studio") {
                        Task { await tab.showDataStudio(!tab.dataStudio) }
                    }
                    .buttonStyle(.helixSoft).controlSize(.small)
                    .help(tab.dataStudio ? "Open the file with comments and version history" : "Explore rows in Data Studio")
                    .accessibilityIdentifier("helix.document.dataStudio")
                    .accessibilityValue(tab.dataStudio ? "Data Studio" : "Editor")
                }
                if tab.kind != .other {
                    if !tab.dataStudio {
                        HelixIconButton("magnifyingglass", "Find (⌘F)", id: "document.find",
                                        hint: "Searches this document.",
                                        value: tab.finding ? "Open" : "Closed",
                                        size: 26, selected: tab.finding) {
                            if tab.finding { tab.closeFind() }
                            else { tab.openFind(in: workspace.anchor?.window) }
                        }
                    }
                    HelixIconButton("minus.magnifyingglass", "Zoom out", id: "document.zoomOut",
                                    hint: "Decreases the document scale.", size: 26) { tab.viewer?.zoom(-1) }
                    HelixIconButton("plus.magnifyingglass", "Zoom in", id: "document.zoomIn",
                                    hint: "Increases the document scale.", size: 26) { tab.viewer?.zoom(1) }
                }
                if !tab.dataStudio {
                    comments
                    HelixIconButton("clock.arrow.circlepath", "Versions", id: "document.versions",
                                    hint: "Shows earlier versions of this file.",
                                    value: versions ? "Open" : "Closed",
                                    size: 26, selected: versions) { versions = true }
                        .popover(isPresented: $versions, arrowEdge: .bottom) {
                            HelixVersionList(versions: tab.versions, compare: { version in
                                versions = false
                                Task { await tab.compare(from: version.id) }
                            }, restore: { version in
                                versions = false
                                Task { await tab.restore(version.id) }
                            })
                            .helixPopoverSurface()
                        }
                }
            }
            .disabled(!readable)
            menu
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Document toolbar")
        .accessibilityIdentifier("helix.document.toolbar")
        .padding(.leading, 14).padding(.trailing, 8).frame(height: 36)
        .overlay(alignment: .bottom) { Color.helixLine.frame(height: 1).accessibilityHidden(true) }
    }

    @ViewBuilder private var comments: some View {
        let open = tab.comments.filter { !$0.resolved }
        Menu {
            if tab.comments.isEmpty { Text(tab.kind == .solid ? "Click a part to comment on it." : "Select something to comment on it.") }
            ForEach(tab.comments) { comment in
                Button((comment.resolved ? "✓ " : "") + String(comment.text.prefix(60))) { self.open(comment) }
            }
        } label: {
            HStack(spacing: 3) {
                Image(systemName: "bubble.left")
                if !open.isEmpty { Text("\(open.count)").font(.system(size: 11)) }
            }
        }
        .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
        .padding(.horizontal, 5)
        .help("Comments")
        .accessibilityLabel("Comments")
        .accessibilityIdentifier("helix.document.comments")
        .accessibilityValue("\(open.count) open")
        .accessibilityHint("Lists comments for this document.")
    }

    private var menu: some View {
        Menu {
            Button("Open in Default App") { NSWorkspace.shared.open(tab.url) }.disabled(tab.load == .missing)
            if !showsText {
                Button("Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([tab.url]) }
                    .disabled(tab.load == .missing)
            }
            Divider()
            Button("Copy Link") { HelixFormat.copy(HelixDocumentAddress(path: tab.path, location: tab.location).url.absoluteString) }
            Button("Copy Path") { HelixFormat.copy(tab.path) }
            Divider()
            Button("Ask About This Document") {
                workspace.ask(HelixContext(path: tab.path, title: tab.name, at: ""), nil)
            }
            Button("Actual Size") { tab.viewer?.zoom(0) }
            Button("Undo Last Change") { Task { await tab.undo() } }.disabled(!tab.canUndo)
            Button("Redo") { Task { await tab.redo() } }.disabled(!tab.canRedo)
            Button("Reload") { Task { await tab.read() } }
        } label: {
            Image(systemName: "ellipsis").frame(width: 18, height: 18)
        }
        .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
        .padding(.horizontal, 5)
        .help("Document actions")
        .accessibilityLabel("Document actions")
        .accessibilityIdentifier("helix.document.actions")
        .accessibilityHint("Shows file, link, undo and reload actions.")
    }

    @ViewBuilder private var bars: some View {
        if readable, !tab.approximate.isEmpty {
            HelixBar(text: "Approximate layout") {
                Button("Open in Default App") { NSWorkspace.shared.open(tab.url) }
            }
            .help(tab.approximate.joined(separator: "\n"))
        }
        if tab.load == .ready, !tab.dataStudio, !tab.editable, let reason = tab.info["reason"] as? String, !reason.isEmpty {
            HelixBar(text: reason) { EmptyView() }
        }
        if let review = tab.review { reviewBar(review) }
        if let recovery = tab.recovery {
            HelixBar(text: recovery, warning: true) {
                Button("Dismiss") { tab.recovery = nil }
                    .accessibilityIdentifier("helix.document.dismissRecovery")
                    .accessibilityLabel("Dismiss recovery message")
            }
            .help(recovery)
        }
        if let notice = tab.notice {
            HelixBar(text: notice, warning: true) {
                if tab.held != nil {
                    Button("Copy Your Text") { HelixFormat.copy(tab.heldText) }
                        .accessibilityIdentifier("helix.document.copyHeld")
                        .accessibilityHint("Copies the unsaved text to the clipboard.")
                    Button("Discard") { tab.discardHeld() }
                        .accessibilityIdentifier("helix.document.discardHeld")
                        .accessibilityLabel("Discard unsaved text")
                        .accessibilityHint("Removes the text that could not be written to the file.")
                } else {
                    Button("Dismiss") { tab.notice = nil }
                        .accessibilityIdentifier("helix.document.dismissNotice")
                        .accessibilityLabel("Dismiss document message")
                }
            }
        }
    }

    private func reviewBar(_ review: HelixReview) -> some View {
        let count = review.differences.count
        let places = count == 1 ? "1 place" : "\(count) places"
        let current = review.differences.indices.contains(review.index) ? review.differences[review.index] : [:]
        let text = review.comparing ? "\(places) \(count == 1 ? "differs" : "differ") from that version"
            : review.mixed ? "\(places) changed since Astra started, not all by Astra" : "Astra changed \(places)"
        return HelixBar(text: text) {
            HStack(spacing: 2) {
                HelixIconButton("chevron.left", "Previous change", id: "document.previousChange",
                                hint: "Shows the preceding edit.", size: 24) { tab.showChange(review.index - 1) }
                Text("\(review.index + 1) of \(count)").font(.system(size: 11)).foregroundStyle(Color.helixMuted)
                    .lineLimit(1).fixedSize()
                    .help(current["label"] as? String ?? "")
                HelixIconButton("chevron.right", "Next change", id: "document.nextChange",
                                hint: "Shows the following edit.", size: 24) { tab.showChange(review.index + 1) }
            }
            if current["revert"] != nil {
                Button("Undo This") { Task { await tab.revertChange() } }
                    .accessibilityIdentifier("helix.review.undoChange")
                    .accessibilityHint("Reverts only the displayed change.")
            }
            if review.comparing {
                Button("Restore") { Task { await tab.restore(review.base) } }
                    .accessibilityIdentifier("helix.review.restore")
                    .accessibilityHint("Replaces the file with the earlier version.")
                Button("Done") { tab.dismissReview() }
                    .accessibilityIdentifier("helix.review.done")
                    .accessibilityHint("Closes the comparison.")
            } else {
                Button("Review") { tab.showChange(review.index) }
                    .accessibilityIdentifier("helix.review.start")
                    .accessibilityHint("Shows the selected change.")
                Button(review.mixed ? "Undo All" : "Undo") { Task { await tab.restore(review.base) } }
                    .help(review.mixed ? "Also undoes the changes made outside Astra" : "Undo Astra’s changes")
                    .accessibilityIdentifier("helix.review.undo")
                Button("Keep") { Task { await tab.keep() } }.buttonStyle(.helixPrimary).controlSize(.small)
                    .accessibilityIdentifier("helix.review.keep")
                    .accessibilityHint("Keeps the current changes and ends this review.")
            }
        }
    }

    @ViewBuilder private var content: some View {
        switch tab.load {
        case .loading:
            ProgressView().controlSize(.small).accessibilityLabel("Opening " + tab.name)
                .accessibilityIdentifier("helix.document.loading")
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        case .missing:
            state("questionmark.folder", "File not found",
                  "\(tab.name) was moved or deleted.") {
                Button("Try Again") { Task { await tab.read() } }.buttonStyle(.helixSoft)
            }
        case .unreadable(let message):
            state("exclamationmark.triangle", "Can’t open this file", message) {
                Button("Try Again") { Task { await tab.read() } }.buttonStyle(.helixSoft)
                Button("Open in Default App") { NSWorkspace.shared.open(tab.url) }.buttonStyle(.helixSoft)
            }
        case .ready:
            viewer
        }
    }

    @ViewBuilder private var viewer: some View {
        switch tab.kind {
        case .pdf: HelixPDFContainer(tab: tab).id(tab.id)
        case .page, .image: page
        case .html:
            if !tab.source { HelixLiveHTML(tab: tab, openLink: openLink).id(tab.id) }
            else if showsText { page }
            else { HelixSourceView(tab: tab).id(tab.id) }
        case .solid: HelixSolidContainer(tab: tab, workspace: workspace).id(tab.id)
        case .other: HelixQuickLook(tab: tab).id(tab.id)
        case .embedded: EmptyView()
        }
    }

    private var page: some View {
        HelixPageContainer(tab: tab, workspace: workspace, openLink: openLink,
                           comment: { tab.compose($0) }).id(tab.id)
    }

    private func state(_ icon: String, _ title: String, _ text: String,
                       @ViewBuilder actions: () -> some View) -> some View {
        VStack(spacing: 8) {
            Image(systemName: icon).font(.system(size: 26, weight: .light)).foregroundStyle(Color.helixMuted)
                .accessibilityHidden(true)
            Text(title).font(.system(size: 14, weight: .semibold))
            Text(verbatim: text).foregroundStyle(Color.helixMuted).multilineTextAlignment(.center).textSelection(.enabled)
            HStack(spacing: 6, content: actions).padding(.top, 4)
        }
        .font(.system(size: 13))
        .padding(.horizontal, 24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    @ViewBuilder private var overlays: some View {
        if let draft = tab.draft {
            let selection = draft.selection, tab = tab
            HelixAnchored(rect: selection.rect) {
                HelixCommentEditor(initial: draft.text, keep: { draft.text = $0 }, cancel: { tab.endComment() }) { text in
                    Task { await tab.saveComment(text, on: selection) }
                }
                .id(ObjectIdentifier(draft))
            }
        } else if let id = tab.openComment, let comment = tab.comments.first(where: { $0.id == id }) {
            HelixCommentThread(comment: comment, close: { tab.openComment = nil }, change: { op, text in
                var extra: [String: Any] = ["id": comment.id]
                extra["text"] = text
                Task { await tab.comment(op, extra) }
            }, send: {
                tab.openComment = nil
                send([comment])
            }, kept: workspace.commentEdits[comment.id], keep: { workspace.commentEdits[comment.id] = $0 })
            .id(comment.id)
            .frame(maxWidth: .infinity, alignment: .trailing)
            .padding(8)
            .id(comment.id)
        } else if let selection = tab.selection, readable, tab.kind != .solid {
            HelixAnchored(rect: selection.rect) {
                HelixSelectionBar(ask: {
                    workspace.ask(HelixContext(path: tab.path, title: tab.name, at: selection.at, quote: selection.text),
                                  tab.picture(for: selection))
                    tab.viewer?.clearSelection()
                }, comment: {
                    tab.compose(selection)
                }, copy: selection.text.isEmpty ? nil : {
                    HelixFormat.copy(selection.text)
                })
            }
        }
    }

    private func open(_ comment: HelixComment) {
        tab.endComment()
        tab.openComment = comment.id
        tab.go(to: comment.place)
    }

    private func send(_ comments: [HelixComment]) {
        let items = comments.map(tab.context(for:))
        Task {
            if await workspace.send(items) { await tab.comment("sent", ["ids": comments.map(\.id)]) }
        }
    }
}
