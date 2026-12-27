import SwiftUI

/// Keep only disclosure IDs in local UI storage. Transport.root is private
/// to the test instance in the fixture build, including across relaunches.
@MainActor final class HelixSidebarPreferences: ObservableObject {
    static let shared = HelixSidebarPreferences()

    @Published private var collapsed: Set<String>
    private lazy var persistence = HelixPreference(collapsed.sorted())
    private let file: URL

    init() {
        file = Transport.root.appendingPathComponent("sidebar.json")
        let saved = try? JSONDecoder().decode([String].self, from: Data(contentsOf: file))
        collapsed = Set((saved ?? []).filter(Self.valid))
    }

    private static func valid(_ id: String) -> Bool {
        HelixLayout.Group(rawValue: id) != nil || UUID(uuidString: id) != nil
    }

    func isCollapsed(_ id: String) -> Bool { collapsed.contains(id) }

    @discardableResult
    func toggle(_ id: String) -> Bool {
        guard Self.valid(id) else { return false }
        let next = collapsed.symmetricDifference([id])
        persistence.save(next.sorted(), to: file) { [weak self] previous in self?.collapsed = Set(previous) }
        collapsed = next
        return true
    }
}

/// The text field for a section's name, in the place where the name will be.
struct HelixSectionField: View {
    @State var name: String
    let commit: (String) -> Void
    let cancel: () -> Void
    @State private var done = false
    @FocusState private var focused: Bool

    var body: some View {
        TextField("Section name", text: $name)
            .accessibilityIdentifier("helix.sidebar.sectionName")
            .accessibilityHint("Return saves the name. Escape cancels.")
            .textFieldStyle(.plain)
            .font(.system(size: 12, weight: .semibold))
            .focused($focused)
            .onSubmit { finish(true) }
            .onExitCommand { finish(false) }
            // Clicking elsewhere keeps what was typed, as in Finder.
            .onChange(of: focused) { _, now in if !now { finish(true) } }
            .onAppear { DispatchQueue.main.async { focused = true } }
            // So does anything that takes the field away.
            .onDisappear { finish(true) }
            .padding(.horizontal, 8)
            .frame(height: 28)
            .background(Color.helixCanvas, in: HelixShape(7, .continuous))
            .overlay(HelixShape(7, .continuous).strokeBorder(Color.helixMint, lineWidth: 1))
    }

    private func finish(_ keep: Bool) {
        guard !done else { return }
        done = true
        if keep { commit(name) } else { cancel() }
    }
}

struct HelixSectionHeader<Trailing: View>: View {
    let id: String
    let title: String
    let count: Int
    /// The number matters even while the rows are shown.
    let counted: Bool
    let hidden: Bool
    let icon: HelixIcon?
    let color: Color
    var marked = false
    var edit: (() -> Void)? = nil
    let compact: Bool
    let toggle: () -> Void
    let trailing: Trailing
    @State private var hover = false

    var body: some View {
        HStack(spacing: 2) {
            if let edit {
                Button(action: edit) {
                    HelixSectionMark(icon: icon, color: color).frame(width: 20, height: 22).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("helix.sidebar.editSection." + id)
                .accessibilityLabel("Edit " + title)
                .accessibilityHint("Change the section’s name, icon or color.")
                .padding(.leading, 9)
            }
            Button(action: toggle) {
                HStack(spacing: 5) {
                    if edit == nil && (marked || icon != nil) {
                        HelixSectionMark(icon: icon, color: color).frame(width: 20).padding(.trailing, 1)
                    }
                    Text(verbatim: title).font(.system(size: 12, weight: .semibold)).lineLimit(1)
                        .textCase(HelixStyle.current.capitals ? .uppercase : nil)
                        .tracking(HelixStyle.current.capitals ? 0.8 : 0)
                    if counted && !hidden {
                        Text(count.formatted()).font(.system(size: 11)).monospacedDigit().foregroundStyle(Color.helixMuted)
                    }
                    HelixGlyph(.chevd, size: 10)
                        .rotationEffect(.degrees(hidden ? -90 : 0))
                        .helixMotion(HelixMotion.quick, value: hidden)
                        .foregroundStyle(Color.helixMuted)
                        .opacity(hover || hidden ? 1 : 0)
                    Spacer(minLength: 0)
                    if hidden && count > 0 && id != HelixLayout.Group.chats.rawValue {
                        Text(count.formatted()).font(.system(size: 11)).monospacedDigit().foregroundStyle(Color.helixMuted)
                    }
                }
                .padding(.leading, edit == nil ? 9 : 4)
                .frame(height: compact ? 24 : 28)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("helix.sidebar.section." + id)
            .accessibilityLabel(counted || hidden && count > 0 ? "\(title), \(count)" : title)
            .accessibilityValue(hidden ? "Collapsed" : "Expanded")
            .accessibilityAddTraits(.isHeader)
            .help((hidden ? "Show " : "Hide ") + title)
            .accessibilityHint(hidden ? "Expands this group." : "Collapses this group.")
            trailing.foregroundStyle(Color.helixMuted)
        }
        .padding(.trailing, 4)
        .foregroundStyle(Color.helixOutput)
        .contentShape(Rectangle())
        .onHover { hover = $0 }
    }
}

/// Says that some groups are out of sight, and whether to look.
struct HelixHiddenRow: View {
    let count: Int
    let news: Bool
    let action: () -> Void

    var body: some View {
        HelixAddRow(id: "hidden", title: "\(count) hidden \(count == 1 ? "group" : "groups")", icon: .lid, help: "Show or hide groups", action: action)
            .overlay(alignment: .trailing) {
                if news { Circle().fill(Color.helixSidebarMint).frame(width: 7, height: 7).padding(.trailing, 13).allowsHitTesting(false) }
            }
            .accessibilityValue(news ? "Something new" : "")
    }
}

/// A quiet row that makes something new in the list.
struct HelixAddRow: View {
    let id: String
    let title: String
    var icon = HelixIcon.plus
    var help = "Group chats by what they are about"
    let action: () -> Void
    @State private var hover = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 6) {
                HelixGlyph(icon, size: 14).frame(width: 20)
                Text(title).font(.system(size: 12))
                Spacer(minLength: 0)
            }
            .foregroundStyle(hover ? Color.helixConversation : .helixMuted)
            .padding(.horizontal, 9)
            .frame(height: 28)
            .background(hover ? Color.helixHover : .clear, in: HelixShape(7, .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .help(help)
        .accessibilityIdentifier("helix.sidebar." + id)
        .accessibilityHint(help)
    }
}

/// Shows or folds the rest of a project's chats.
struct HelixMoreRow: View {
    let project: String
    let title: String
    let compact: Bool
    let news: Bool
    let action: () -> Void
    @State private var hover = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 6) {
                Text(title).font(.system(size: 12))
                Spacer(minLength: 0)
                if news { Circle().fill(Color.helixSidebarMint).frame(width: 7, height: 7) }
            }
            .foregroundStyle(hover ? Color.helixConversation : .helixMuted)
            // Lines up with the titles above.
            .padding(.leading, 47).padding(.trailing, 13)
            .frame(height: compact ? 25 : 30)
            .background(hover ? Color.helixHover : .clear, in: HelixShape(7, .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .accessibilityIdentifier("helix.sidebar.moreChats." + project)
        .accessibilityLabel(title)
        .accessibilityValue(news ? "New result" : "")
    }
}

/// Says what was just put away and brings it back.
@MainActor struct HelixArchivedNote: View {
    let session: HelixSession
    @ObservedObject private var archive = HelixArchive.shared

    var body: some View {
        ZStack { if let recent = archive.recent { note(recent) } }
            .helixMotion(HelixMotion.quick, value: archive.recent)
    }

    private func title(_ recent: HelixArchive.Recent) -> String {
        if session.threads.contains(where: { recent.chats.contains($0.recordID) && $0["worktree"] is HelixObject }) {
            return recent.chats.count == 1 ? "Archived. Worktree kept." : "Archived \(recent.chats.count). Worktrees kept."
        }
        return recent.chats.count == 1 ? "Archived “\(recent.title)”" : "Archived \(recent.chats.count) chats"
    }

    private func note(_ recent: HelixArchive.Recent) -> some View {
        let title = title(recent)
        return HStack(spacing: 8) {
            Text(verbatim: title).lineLimit(1).truncationMode(.middle)
            Spacer(minLength: 0)
            Button("Undo") { session.unarchive(recent.chats, open: recent.open) }
                .accessibilityIdentifier("helix.sidebar.undoArchive")
                .accessibilityLabel("Undo archive")
                .accessibilityHint("Returns the archived chats to their previous groups.")
                .buttonStyle(.plain).fontWeight(.semibold).foregroundStyle(Color.helixSurfaceMint)
                .padding(.vertical, 6).contentShape(Rectangle())
        }
        .font(.system(size: 12)).foregroundStyle(Color.helixConversation)
        .padding(.horizontal, 12)
        .frame(height: 36)
        .background(Color.helixSurface, in: HelixShape(8, .continuous))
        .overlay(HelixShape(8, .continuous).strokeBorder(Color.helixComposerLine, lineWidth: 1))
        .transition(.opacity)
        .onHover { archive.held = $0 }
        .onDisappear { archive.held = false }
        .onChange(of: title, initial: true) { AccessibilityNotification.Announcement(title).post() }
    }
}
