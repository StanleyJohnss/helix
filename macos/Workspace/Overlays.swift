import SwiftUI

/// Places a floating control above a rectangle, or below when there is no room.
struct HelixAnchored: Layout {
    let rect: CGRect

    static func origin(_ size: CGSize, beside rect: CGRect, in bounds: CGSize) -> CGPoint {
        let x = min(max(8, rect.midX - size.width / 2), max(8, bounds.width - size.width - 8))
        var y = rect.minY - size.height - 6
        if y < 6 { y = rect.maxY + 6 }
        return CGPoint(x: x, y: min(max(6, y), max(6, bounds.height - size.height - 6)))
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        proposal.replacingUnspecifiedDimensions()
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        for view in subviews {
            let size = view.sizeThatFits(ProposedViewSize(width: bounds.width - 16, height: nil))
            let point = Self.origin(size, beside: rect, in: bounds.size)
            view.place(at: CGPoint(x: bounds.minX + point.x, y: bounds.minY + point.y), proposal: ProposedViewSize(size))
        }
    }
}

/// The one floating surface of the panel.
struct HelixFloating: ViewModifier {
    var radius: CGFloat = 10

    func body(content: Content) -> some View {
        content
            .background(Color.helixPopover, in: HelixShape(radius, .continuous))
            .overlay(HelixShape(radius, .continuous).strokeBorder(Color.helixComposerLine, lineWidth: 0.5))
            .shadow(color: .black.opacity(0.18), radius: 10, y: 4)
    }
}

struct HelixSelectionBar: View {
    let ask: () -> Void
    let comment: () -> Void
    let copy: (() -> Void)?

    var body: some View {
        HStack(spacing: 2) {
            button("Ask Astra", id: "ask", hint: "Adds the selection to your message.", action: ask)
            button("Comment", id: "comment", hint: "Writes a comment on this selection.", action: comment)
            if let copy { button("Copy", id: "copy", hint: "Copies the selected text.", action: copy) }
        }
        .padding(3)
        .modifier(HelixFloating())
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Selection")
        .accessibilityIdentifier("helix.selection")
    }

    private func button(_ title: String, id: String, hint: String, action: @escaping () -> Void) -> some View {
        Button(action: action) { HelixBarLabel(title) }.buttonStyle(.plain)
            .accessibilityIdentifier("helix.selection." + id)
            .accessibilityHint(hint)
    }
}

private struct HelixBarLabel: View {
    let title: String
    @State private var hover = false
    init(_ title: String) { self.title = title }

    var body: some View {
        Text(title)
            .font(.system(size: 12.5, weight: .medium)).foregroundStyle(Color.helixConversation)
            .padding(.horizontal, 10).frame(height: 26)
            .background(hover ? Color.helixHover : .clear, in: HelixShape(7, .continuous))
            .contentShape(Rectangle())
            .onHover { hover = $0 }
    }
}

struct HelixCommentEditor: View {
    var initial = ""
    var action = "Comment"
    /// Hears every change, so a half written comment outlives the view.
    var keep: (String) -> Void = { _ in }
    let cancel: () -> Void
    let save: (String) -> Void
    @State private var text = ""
    @FocusState private var focused: Bool
    @State private var anchor = HelixFocusAnchor()

    private var trimmed: String { text.trimmingCharacters(in: .whitespacesAndNewlines) }

    var body: some View {
        VStack(alignment: .trailing, spacing: 8) {
            TextField("Add a comment…", text: $text, axis: .vertical)
                .textFieldStyle(.plain).font(.system(size: 13)).lineLimit(2...6)
                .focused($focused)
                .background(anchor.allowsHitTesting(false))
                .onExitCommand { if anchor.window?.helixComposing != true { cancel() } }
                .accessibilityLabel("Comment")
                .accessibilityIdentifier("helix.comment.text")
                .accessibilityHint("Command-Return saves. Escape cancels.")
            HStack(spacing: 6) {
                Button("Cancel", action: cancel).buttonStyle(.helixSoft).keyboardShortcut(.cancelAction)
                    .accessibilityIdentifier("helix.comment.cancel")
                    .accessibilityLabel("Cancel editing comment")
                Button(action) { save(trimmed) }
                    .buttonStyle(.helixPrimary).controlSize(.small)
                    .keyboardShortcut(.return, modifiers: .command)
                    .accessibilityIdentifier("helix.comment.save")
                    .accessibilityHint("Saves this comment.")
                    .disabled(trimmed.isEmpty)
            }
        }
        .padding(10)
        .frame(width: 270)
        .modifier(HelixFloating(radius: 12))
        .onChange(of: text) { keep(text) }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("helix.comment.editor")
        .accessibilityLabel("Comment editor")
        .accessibilityAction(.escape, cancel)
        .task {
            text = initial
            await Task.yield()
            focused = true
        }
    }
}

struct HelixCommentThread: View {
    let comment: HelixComment
    let close: () -> Void
    let change: (_ op: String, _ text: String?) -> Void
    let send: () -> Void
    /// Words typed into an edit that was not finished.
    var kept: String? = nil
    var keep: (String?) -> Void = { _ in }
    @State private var editing = false

    var body: some View {
        if editing || kept != nil {
            HelixCommentEditor(initial: kept ?? comment.text, action: "Save", keep: { keep($0) },
                               cancel: { keep(nil); editing = false }) { text in
                keep(nil)
                change("edit", text)
                editing = false
            }
        } else {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 6) {
                    Text(comment.author == "astra" ? "Astra" : "You").font(.system(size: 12, weight: .medium))
                    Text(comment.draft ? "Draft" : comment.resolved ? "Resolved" : "Sent")
                        .accessibilityIdentifier("helix.comment.status")
                        .font(.system(size: 11)).foregroundStyle(Color.helixMuted)
                    Spacer(minLength: 8)
                    HelixIconButton("xmark", "Close comment", id: "comment.close",
                                    hint: "Closes the comment editor.", size: 22, glyphSize: 11, action: close)
                }
                ScrollView {
                    VStack(alignment: .leading, spacing: 8) {
                        if !comment.quote.isEmpty {
                            Text(verbatim: comment.quote).lineLimit(3).foregroundStyle(Color.helixMuted)
                        }
                        Text(verbatim: comment.text).textSelection(.enabled)
                        ForEach(comment.replies.indices, id: \.self) { index in
                            VStack(alignment: .leading, spacing: 2) {
                                Text(comment.replies[index].author == "astra" ? "Astra" : "You")
                                    .font(.system(size: 11, weight: .medium)).foregroundStyle(Color.helixMuted)
                                Text(verbatim: comment.replies[index].text).textSelection(.enabled)
                            }
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .fixedSize(horizontal: false, vertical: true)
                }
                .frame(maxHeight: 180)
                .fixedSize(horizontal: false, vertical: true)
                HStack(spacing: 6) {
                    if comment.draft {
                        Button("Edit") { editing = true }.buttonStyle(.helixSoft)
                            .accessibilityIdentifier("helix.comment.edit")
                            .accessibilityLabel("Edit draft comment")
                        Button("Delete") { change("delete", nil); close() }.buttonStyle(.helixSoft)
                            .accessibilityIdentifier("helix.comment.delete")
                            .accessibilityLabel("Delete comment")
                        Spacer(minLength: 0)
                        Button("Send", action: send).buttonStyle(.helixPrimary).controlSize(.small)
                            .accessibilityIdentifier("helix.comment.send")
                            .accessibilityLabel("Send comment to Astra")
                    } else {
                        Button(comment.resolved ? "Reopen" : "Resolve") { change(comment.resolved ? "reopen" : "resolve", nil) }
                            .accessibilityIdentifier("helix.comment.resolve")
                            .buttonStyle(.helixSoft)
                        Button("Delete") { change("delete", nil); close() }.buttonStyle(.helixSoft)
                            .accessibilityIdentifier("helix.comment.delete")
                            .accessibilityLabel("Delete comment")
                        Spacer(minLength: 0)
                    }
                }
            }
            .font(.system(size: 13))
            .foregroundStyle(Color.helixConversation)
            .padding(10)
            .frame(width: 290)
            .modifier(HelixFloating(radius: 12))
            .accessibilityElement(children: .contain)
            .accessibilityLabel("Document comment")
            .accessibilityIdentifier("helix.comment.thread")
            .accessibilityAction(.escape, close)
            .onExitCommand(perform: close)
        }
    }
}

/// Draft comments collect here until they are sent together.
struct HelixCommentTray: View {
    let drafts: [HelixComment]
    let open: (HelixComment) -> Void
    let remove: (HelixComment) -> Void
    let send: () -> Void
    @State private var listed = false

    var body: some View {
        HStack(spacing: 8) {
            Button { listed = true } label: {
                Text(drafts.count == 1 ? "1 comment" : "\(drafts.count) comments")
                    .font(.system(size: 13, weight: .medium)).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("helix.comment.drafts")
            .accessibilityValue(listed ? "Expanded" : "Collapsed")
            .accessibilityHint("Shows draft comments before you send them.")
            .popover(isPresented: $listed, arrowEdge: .top) {
                ScrollView {
                    VStack(alignment: .leading, spacing: 0) {
                        ForEach(drafts) { comment in
                            HStack(alignment: .top, spacing: 6) {
                                Button { listed = false; open(comment) } label: {
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(verbatim: comment.text).lineLimit(2)
                                        Text(verbatim: HelixLocation(comment.place).label)
                                            .font(.system(size: 11)).foregroundStyle(Color.helixMuted)
                                    }
                                    .frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
                                }
                                .buttonStyle(.plain)
                                .accessibilityIdentifier("helix.comment.open." + comment.id)
                                .accessibilityHint("Opens this draft at its location in the document.")
                                HelixIconButton("xmark", "Delete comment", id: "comment.delete.\(comment.id)",
                                                hint: "Removes this draft comment.",
                                                size: 22, glyphSize: 11) { remove(comment) }
                            }
                            .padding(.horizontal, 10).padding(.vertical, 6)
                        }
                    }
                    .font(.system(size: 13))
                    .padding(6)
                }
                .frame(width: 280)
                .frame(maxHeight: 260)
                .helixPopoverSurface()
            }
            Spacer(minLength: 0)
            Button("Send to Astra", action: send).buttonStyle(.helixPrimary).controlSize(.small)
                .accessibilityIdentifier("helix.comment.sendAll")
                .accessibilityHint("Sends all draft comments for this document.")
        }
        .foregroundStyle(Color.helixConversation)
        .padding(.horizontal, 14).frame(height: 40)
        .overlay(alignment: .top) { Color.helixLine.frame(height: 1).accessibilityHidden(true) }
    }
}

/// A thin bar under the toolbar: a message and its actions.
struct HelixBar<Actions: View>: View {
    let text: String
    var warning = false
    @ViewBuilder let actions: Actions

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 6) {
                label.lineLimit(1)
                Spacer(minLength: 4)
                actions.fixedSize()
            }
            // A narrow panel puts the actions below, on as many rows as they need.
            VStack(alignment: .leading, spacing: 4) {
                label.fixedSize(horizontal: false, vertical: true)
                HelixWrap(spacing: 6) { actions }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .font(.system(size: 13))
        .foregroundStyle(Color.helixConversation)
        .buttonStyle(.helixSoft)
        .lineLimit(nil)
        .padding(.horizontal, 14).padding(.vertical, 6)
        .background(warning ? Color.helixAmber.opacity(0.09) : .clear)
        .overlay(alignment: .bottom) { Color.helixLine.frame(height: 1).accessibilityHidden(true) }
    }

    private var label: some View { Text(verbatim: text).textSelection(.enabled) }
}

/// Controls at their own size, left to right, moving down when a row is full.
private struct HelixWrap: Layout {
    let spacing: CGFloat

    private func rows(_ subviews: Subviews, width: CGFloat) -> [(items: [(Int, CGSize)], height: CGFloat)] {
        var rows: [(items: [(Int, CGSize)], height: CGFloat)] = []
        var used: CGFloat = 0
        for index in subviews.indices {
            let size = subviews[index].sizeThatFits(.unspecified)
            if rows.isEmpty || used + spacing + size.width > width {
                rows.append(([(index, size)], size.height))
                used = size.width
            } else {
                rows[rows.count - 1].items.append((index, size))
                rows[rows.count - 1].height = max(rows[rows.count - 1].height, size.height)
                used += spacing + size.width
            }
        }
        return rows
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout Void) -> CGSize {
        let rows = rows(subviews, width: proposal.width ?? .infinity)
        let width = rows.map { $0.items.reduce(-spacing) { $0 + spacing + $1.1.width } }.max() ?? 0
        return CGSize(width: width, height: rows.reduce(-spacing) { $0 + spacing + $1.height }.rounded(.up))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout Void) {
        var y = bounds.minY
        for row in rows(subviews, width: bounds.width) {
            var x = bounds.minX
            for (index, size) in row.items {
                subviews[index].place(at: CGPoint(x: x, y: y + (row.height - size.height) / 2), proposal: .init(size))
                x += size.width + spacing
            }
            y += row.height + spacing
        }
    }
}
