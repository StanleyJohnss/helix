import SwiftUI

/// The same viewer for working copies, index, worktree, commits and pull requests.
/// Only an actionable local Git patch supplies editing controls.
@MainActor struct HelixDiffView: View {
    struct Actions {
        let staged: Bool
        let disabled: Bool
        let apply: (HelixPatchEdit) -> Void
    }

    let session: HelixSession
    let source: HelixDiffSource
    let file: HelixPatch.File
    var actions: Actions?
    @Environment(\.helixType) private var type
    @Environment(\.colorSchemeContrast) private var contrast
    @EnvironmentObject private var notes: HelixDiffNotes
    @AppStorage("HelixSplitDiff") private var wantColumns = false
    @State private var folded = false
    @State private var showHeaders = false
    @State private var expanded = false
    @State private var selected = Set<Int>()
    @State private var confirming: Int?
    @State private var editing: HelixDiffSource.Point?

    var body: some View {
        page(large: false)
            .sheet(isPresented: $expanded) {
                VStack(spacing: 0) {
                    HStack {
                        Text(verbatim: file.path.name).font(type.code(12)).lineLimit(1).truncationMode(.middle)
                        Spacer()
                        Button("Done") { expanded = false }.buttonStyle(.helixSoft).keyboardShortcut(.cancelAction)
                            .accessibilityIdentifier("helix.diff.close")
                    }
                    .padding(.horizontal, 14).padding(.vertical, 9)
                    page(large: true)
                    HelixDiffNoteBar(session: session)
                }
                .frame(minWidth: 500, idealWidth: 980, maxWidth: .infinity,
                       minHeight: 340, idealHeight: 680, maxHeight: .infinity)
                .background(Color.helixSidebar)
                .accessibilityElement(children: .contain)
                .accessibilityIdentifier("helix.dialog.diff")
                .accessibilityLabel("Changes to " + file.path.name)
                .accessibilityAddTraits(.isModal)
            }
    }

    private func page(large: Bool) -> some View {
        GeometryReader { area in
            let fits = area.size.width >= 480
            let split = fits && wantColumns
            VStack(spacing: 0) {
                toolbar(fits: fits, split: split, large: large)
                if let actions, !selected.isEmpty { selection(actions) }
                Divider()
                ScrollView(.vertical) {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(file.rows(split: split, folded: folded, headers: showHeaders)) { row in
                            VStack(alignment: .leading, spacing: 0) {
                                content(row, split: split)
                                if let editing, (row.left.map { file.lines[$0].offset == editing.key.offset } == true ||
                                                  row.right.map { file.lines[$0].offset == editing.key.offset } == true) {
                                    editor(editing)
                                }
                            }
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .topLeading)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(Color.helixWell)
                .helixCleanScroll()
            }
        }
    }

    private func toolbar(fits: Bool, split: Bool, large: Bool) -> some View {
        HStack(spacing: 4) {
            HelixSegments(id: "git.layout", label: "Diff layout", items: [(false, "Unified", nil), (true, "Side by Side", nil)],
                          selection: Binding(get: { split }, set: { wantColumns = $0 }))
                .disabled(!fits)
                .help(fits ? "Compare old and new lines" : "Expand the diff or widen the panel to compare side by side")
            Spacer(minLength: 2)
            if fits {
                Text("+\(file.additions)").foregroundStyle(HelixStyle.current.colors.syntaxString)
                Text("−\(file.removals)").foregroundStyle(HelixStyle.current.colors.syntaxRemoved)
            }
            if !file.hunks.isEmpty {
                HelixIconButton("info.circle", showHeaders ? "Hide patch headers" : "Show patch headers", id: "diff.headers",
                                hint: "Shows or hides file and patch details.",
                                value: showHeaders ? "Visible" : "Hidden",
                                size: 24, selected: showHeaders) { showHeaders.toggle() }
            }
            HelixIconButton("arrow.up.and.down.text.horizontal", folded ? "Show unchanged lines" : "Hide unchanged lines", id: "diff.unchanged",
                            hint: "Changes how much surrounding code is shown.",
                            value: folded ? "Collapsed" : "Expanded",
                            size: 24, selected: folded) {
                folded.toggle()
                editing = nil
            }
            if !large {
                HelixIconButton("arrow.up.left.and.arrow.down.right", "Expand diff", id: "diff.expand",
                                hint: "Opens a larger view of the changes.", size: 24) { expanded = true }
            }
        }
        .font(type.code(11)).foregroundStyle(Color.helixMuted)
        .padding(.horizontal, 8).padding(.vertical, 5)
    }

    private func selection(_ actions: Actions) -> some View {
        HStack(spacing: 6) {
            Button("Clear") { selected.removeAll() }.buttonStyle(.plain)
            Spacer()
            let count = selected.count
            Button("\(actions.staged ? "Unstage" : "Stage") \(count) \(count == 1 ? "line" : "lines")") {
                actions.apply(.lines(selected))
            }
            .buttonStyle(.helixPrimary).controlSize(.small)
        }
        .disabled(actions.disabled).padding(.horizontal, 10).padding(.bottom, 6)
    }

    @ViewBuilder private func content(_ row: HelixPatch.Row, split: Bool) -> some View {
        let line = file.lines[row.id]
        switch line.kind {
        case .meta:
            Text(verbatim: line.text)
                .font(type.code(11)).foregroundStyle(Color.helixMuted)
                .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal, 10).padding(.vertical, 2)
        case .hunk:
            if let number = line.hunk { hunk(number, at: row.id) }
        default:
            if split {
                HStack(alignment: .top, spacing: 0) {
                    half(row.left, before: true)
                    Color.helixLine.frame(width: 1)
                    half(row.right, before: false)
                }
                .fixedSize(horizontal: false, vertical: true)
            } else {
                cell(row.id, before: nil)
            }
        }
    }

    @ViewBuilder private func hunk(_ number: Int, at index: Int) -> some View {
        let title = file.lines[index].text
        HStack(spacing: 4) {
            HelixIconButton("plus", "Ask Astra about this hunk", id: "diff.ask.\(number)",
                            hint: "Opens a review note for this hunk.",
                            value: hasNote(index) ? "Has a review note" : "",
                            size: 22, selected: hasNote(index)) { edit(index) }
            Text(verbatim: title).font(type.code(11)).foregroundStyle(HelixStyle.current.colors.syntaxName)
                .lineLimit(1).help(title).textSelection(.enabled)
            Spacer(minLength: 2)
            if let actions {
                Button(actions.staged ? "Unstage Hunk" : "Stage Hunk") { actions.apply(.hunk(number)) }
                    .buttonStyle(.helixSoft).fixedSize().disabled(actions.disabled || !selected.isEmpty)
                if !actions.staged {
                    HelixIconButton("trash", "Discard hunk…", id: "diff.discard.\(number)",
                                    hint: "Asks before discarding this hunk.", size: 23) { confirming = number }
                        .disabled(actions.disabled || !selected.isEmpty)
                }
            }
        }
        .padding(.horizontal, 6).padding(.vertical, 4)
        .background(Color.helixTint)
        if let actions, !actions.staged, confirming == number {
            VStack(alignment: .leading, spacing: 6) {
                let newFile = file.hunks.count == 1 && file.lines.prefix(while: { $0.kind == .meta }).contains { $0.text == "--- /dev/null" }
                Text(newFile ? "Delete this untracked file? The hunk contains the entire file."
                             : "Discard this hunk? These unstaged changes will be lost.")
                    .fixedSize(horizontal: false, vertical: true)
                HStack {
                    Button("Cancel") { confirming = nil }.buttonStyle(.helixSoft)
                    Spacer()
                    Button("Discard Hunk", role: .destructive) {
                        confirming = nil
                        actions.apply(.discard(number))
                    }
                    .buttonStyle(HelixSoftButtonStyle(ink: .helixBad))
                    .disabled(actions.disabled)
                }
            }
            .padding(10).background(Color.helixSurface)
        }
    }

    @ViewBuilder private func half(_ index: Int?, before: Bool) -> some View {
        if let index {
            cell(index, before: before)
        } else {
            Color.helixTint.frame(maxWidth: .infinity)
        }
    }

    private func cell(_ index: Int, before: Bool?) -> some View {
        let line = file.lines[index]
        let ink = ink(line)
        let marked = selected.contains(line.offset)
        return HStack(alignment: .top, spacing: 0) {
            if let actions {
                if line.changed {
                    Toggle(isOn: Binding(get: { marked }, set: { on in
                        confirming = nil
                        if on { selected.insert(line.offset) } else { selected.remove(line.offset) }
                    })) {
                        Text("Select \(line.kind == .added ? "added" : "removed") line \(line.new ?? line.old ?? 0)")
                    }
                    .toggleStyle(.checkbox).labelsHidden().controlSize(.small)
                    .accessibilityIdentifier("helix.diff.select.\(line.offset)")
                    .frame(width: 22, height: 19).disabled(actions.disabled)
                } else {
                    Color.clear.frame(width: 22, height: 19)
                }
            }
            Button { edit(index) } label: {
                HStack(spacing: 4) {
                    if before != false { number(line.old) }
                    if before != true { number(line.new) }
                    Text(verbatim: line.prefix).font(type.code(12)).foregroundStyle(ink).frame(width: 14)
                }
                .frame(height: 19).contentShape(Rectangle())
            }
            .buttonStyle(.plain).foregroundStyle(hasNote(index) ? Color.helixAccentText : .helixMuted)
            .help("Ask Astra about this line")
            .accessibilityLabel("Ask Astra about \(line.kind == .removed ? "old" : "new") line \(line.new ?? line.old ?? 0)")
            .accessibilityIdentifier("helix.diff.line.\(line.offset)")
            .accessibilityValue(hasNote(index) ? "Has a review note" : "")
            .accessibilityHint("Opens a note for this line.")
            VStack(alignment: .leading, spacing: 0) {
                HelixDiffCode(text: line.text, language: file.path.language, emphasis: line.emphasis)
                    .equatable()
                if line.noNewline {
                    Text("No newline at end of file").font(type.regular(11)).foregroundStyle(Color.helixMuted)
                }
            }
            .frame(maxWidth: .infinity, minHeight: 19, alignment: .leading)
        }
        .padding(.leading, 4).padding(.trailing, 7).padding(.vertical, 1)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background {
            if line.changed && contrast != .increased { ink.opacity(0.06) }
        }
        .overlay(alignment: .leading) {
            if line.changed { ink.frame(width: marked ? 3 : 1.5) }
        }
        .accessibilityElement(children: .contain)
    }

    private func number(_ value: Int?) -> some View {
        Text(verbatim: value.map(String.init) ?? "").font(type.code(10.5))
            .frame(width: CGFloat(file.digits * 7 + 3), alignment: .trailing)
    }

    private func ink(_ line: HelixPatch.Line) -> Color {
        switch line.kind {
        case .added: HelixStyle.current.colors.syntaxString
        case .removed: HelixStyle.current.colors.syntaxRemoved
        default: .helixMuted
        }
    }

    private func hasNote(_ index: Int) -> Bool {
        let key = HelixDiffSource.Key(source: source, path: file.path.name, offset: file.lines[index].offset)
        return notes.items.contains { $0.id == key && !$0.text.isEmpty }
    }

    private func edit(_ index: Int) {
        let point = source.point(in: file, at: index)
        editing = editing == point ? nil : point
    }

    private func editor(_ point: HelixDiffSource.Point) -> some View {
        let text = notes.text(at: point)
        return VStack(alignment: .leading, spacing: 6) {
            Text(verbatim: point.label).font(type.code(11)).foregroundStyle(Color.helixMuted)
                .lineLimit(1).truncationMode(.middle)
            HelixDiffComment(text: text).onExitCommand { editing = nil }
            HStack {
                Button("Remove", role: .destructive) {
                    notes.items.removeAll { $0.id == point.key }
                    editing = nil
                }.buttonStyle(.plain).foregroundStyle(Color.helixMuted)
                Spacer()
                Button("Done") {
                    if text.wrappedValue.isEmpty { notes.items.removeAll { $0.id == point.key } }
                    editing = nil
                }.buttonStyle(.helixSoft)
            }
        }
        .disabled(notes.sending).padding(10).background(Color.helixSurface)
    }
}

/// Lex only mounted rows. A checkbox change doesn't recolor the visible file.
private struct HelixDiffCode: View, Equatable {
    let text: String
    let language: String
    let emphasis: NSRange?
    @Environment(\.helixType) private var type

    static func == (a: Self, b: Self) -> Bool {
        a.text == b.text && a.language == b.language && a.emphasis == b.emphasis
    }

    var body: some View {
        var value = MarkdownSyntax.highlight(text, language: language)
        if let emphasis, let range = Range(emphasis, in: value) {
            // Overlaying another fill can make syntax colors illegible.
            value[range].underlineStyle = .single
        }
        return Text(value).font(type.code(11.5)).foregroundStyle(Color.helixConversation)
            .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
    }
}

private struct HelixDiffComment: View {
    @Binding var text: String
    @FocusState private var focused: Bool

    var body: some View {
        TextField("Ask Astra about this change…", text: $text, axis: .vertical)
            .accessibilityIdentifier("helix.diff.comment")
            .accessibilityLabel("Review note")
            .textFieldStyle(.plain).lineLimit(1...6).focused($focused)
            .padding(8).background(Color.helixWell, in: HelixShape(7, .continuous))
            .overlay(HelixShape(7, .continuous).strokeBorder(Color.helixComposerLine))
            .task { focused = true }
    }
}
