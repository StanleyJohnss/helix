import SwiftUI

extension HelixLayout {
    static let shared = HelixLayout(root: Transport.root)
}

extension HelixLayout.Group {
    var title: String {
        switch self {
        case .needs: "Needs You"
        case .running: "Running"
        case .pinned: "Pinned"
        case .chats: "Chats"
        case .projects: "Projects"
        }
    }

    var note: String {
        switch self {
        case .needs: "Unanswered questions"
        case .running: "Chats at work now"
        case .pinned, .chats, .projects: ""
        }
    }

    var icon: HelixIcon {
        switch self {
        case .needs: .ask
        case .running: .strand
        case .pinned: .pin
        case .chats: .chat
        case .projects: .folder
        }
    }
}

extension HelixPanelTab {
    var title: String { rawValue.capitalized }

    var icon: HelixIcon {
        switch self {
        case .activity: .strand
        case .changes: .merge
        case .memory: .memory
        }
    }
}

/// What a section can look like. Amber is left out: it means "needs you".
@MainActor enum HelixSectionLook {
    static let icons: [HelixIcon] = [.goal, .bolt, .clock, .file, .term, .globe, .inbox, .edit, .moon, .evidence, .merge, .memory]
    static let names: [HelixIcon: String] = [
        .goal: "Flag", .bolt: "Bolt", .clock: "Clock", .file: "File", .term: "Terminal", .globe: "Globe",
        .inbox: "Inbox", .edit: "Pencil", .moon: "Moon", .evidence: "Check", .merge: "Merge", .memory: "Layers"
    ]
    static let hues = ["gray"] + HelixChatSection.hues.reversed()

    static func colorName(_ hue: String) -> String {
        HelixStyle.current.sectionColorNames[hue] ?? hue.capitalized
    }

    static func color(_ name: String?) -> Color {
        switch name {
        case "mint": .helixMint
        case "azure": .helixAzure
        case "iris": .helixIris
        case "rose": .helixRose
        case "moss": .helixMoss
        default: .helixMuted
        }
    }

    static func icon(_ name: String?) -> HelixIcon? { name.flatMap(HelixIcon.init(rawValue:)) }
}

/// A short list whose rows are dragged into a new order. The other rows make
/// room at once, and the order is saved when the row is dropped.
@MainActor struct HelixArrange<Row: View>: View {
    let ids: [String]
    let move: (_ id: String, _ index: Int) -> Void
    @ViewBuilder let row: (String) -> Row
    @State private var held: String?
    @State private var offset: CGFloat = 0
    @State private var target: Int?
    @GestureState private var dragging = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    static var height: CGFloat { 38 }

    /// Where a row is drawn while another one is held.
    private func shift(_ index: Int) -> CGFloat {
        guard let held, let target, let from = ids.firstIndex(of: held) else { return 0 }
        if index == from { return offset }
        if from < index && index <= target { return -Self.height }
        if target <= index && index < from { return Self.height }
        return 0
    }

    private func animate(_ change: () -> Void) {
        withAnimation(reduceMotion ? nil : HelixMotion.quick, change)
    }

    private func release() {
        held = nil
        target = nil
        offset = 0
    }

    var body: some View {
        VStack(spacing: 0) {
            ForEach(Array(ids.enumerated()), id: \.element) { index, id in
                row(id)
                    .frame(height: Self.height - 2)
                    .background {
                        if held == id {
                            HelixShape(7, .continuous).fill(Color.helixSurface)
                                .overlay(HelixShape(7, .continuous).strokeBorder(Color.helixComposerLine, lineWidth: 1))
                                .shadow(color: .black.opacity(0.22), radius: 8, y: 4)
                        }
                    }
                    .padding(.vertical, 1)
                    .contentShape(Rectangle())
                    .offset(y: shift(index))
                    .zIndex(held == id ? 1 : 0)
                    .gesture(DragGesture(minimumDistance: 3, coordinateSpace: .global)
                        .updating($dragging) { _, state, _ in state = true }
                        .onChanged { value in
                            guard held == nil || held == id else { return }
                            if held == nil {
                                held = id
                                target = index
                            }
                            // The row stays inside the list.
                            offset = min(CGFloat(ids.count - 1 - index) * Self.height, max(-CGFloat(index) * Self.height, value.translation.height))
                            let next = index + Int((offset / Self.height).rounded())
                            if next != target { animate { target = next } }
                        }
                        .onEnded { _ in
                            guard held == id else { return }
                            let place = target
                            animate {
                                if let place, place != index { move(id, place) }
                                release()
                            }
                        })
                    .accessibilityElement(children: .contain)
                    .accessibilityAction(named: "Move Up") { if index > 0 { move(id, index - 1) } }
                    .accessibilityAction(named: "Move Down") { if index < ids.count - 1 { move(id, index + 1) } }
                    .contextMenu {
                        Button("Move Up") { animate { move(id, index - 1) } }.disabled(index == 0)
                        Button("Move Down") { animate { move(id, index + 1) } }.disabled(index == ids.count - 1)
                    }
            }
        }
        // A drag that the system cancels never ends.
        .onChange(of: dragging) { _, now in
            if !now { DispatchQueue.main.async { if held != nil, !dragging { animate(release) } } }
        }
    }
}

/// A grip, what the row stands for, and the eye that shows or hides it.
private struct HelixArrangeRow<Mark: View>: View {
    let id: String
    let title: String
    var note = ""
    let hidden: Bool
    var locked = false
    let toggle: () -> Void
    @ViewBuilder let mark: Mark
    @State private var hover = false

    var body: some View {
        HStack(spacing: 4) {
            HelixGlyph(.grip, size: 14).foregroundStyle(Color.helixMuted).opacity(hover ? 1 : 0.6)
                .frame(width: 18)
            mark.frame(width: 26, height: 26).opacity(hidden ? 0.45 : 1)
            VStack(alignment: .leading, spacing: 0) {
                Text(verbatim: title).lineLimit(1).foregroundStyle(hidden ? Color.helixMuted : .helixConversation)
                if !note.isEmpty { Text(note).font(.system(size: 11)).foregroundStyle(Color.helixMuted).lineLimit(1) }
            }
            .padding(.leading, 3)
            Spacer(minLength: 4)
            HelixIconButton(hidden ? "eye.slash" : "eye", (hidden ? "Show " : "Hide ") + title, id: "layout.visibility.\(id)",
                            hint: "Shows or hides this item without changing its position.",
                            value: hidden ? "Hidden" : "Visible", size: 26, action: toggle)
                .foregroundStyle(hidden ? Color.helixMuted : .helixOutput)
                .disabled(locked)
                .opacity(locked ? 0.35 : 1)
                .accessibilityValue(hidden ? "Hidden" : "Shown")
        }
        .padding(.leading, 2).padding(.trailing, 4)
        .frame(maxHeight: .infinity)
        .background(hover ? Color.helixHover : .clear, in: HelixShape(7, .continuous))
        .onHover { hover = $0 }
    }
}

/// Takes the place of the list of chats while its groups are arranged.
@MainActor struct HelixSidebarEditor: View {
    @ObservedObject var session: HelixSession
    @ObservedObject private var layout = HelixLayout.shared
    @ObservedObject private var sections = HelixSections.shared
    @State private var adding: UUID?
    @State private var styling: String?

    private func saved(_ success: Bool) {
        if !success { session.failure = "Helix couldn’t save your sidebar layout. Nothing was changed." }
    }

    var body: some View {
        let ids = sections.all.map(\.id)
        VStack(spacing: 0) {
            HStack {
                Text("Customize Sidebar").fontWeight(.semibold).accessibilityAddTraits(.isHeader)
                Spacer(minLength: 4)
                Button("Done") { layout.editing = false }
                    .accessibilityIdentifier("helix.sidebar.finishLayout")
                    .buttonStyle(.helixPrimary)
                    .help("Back to chats (Esc)")
            }
            .padding(.leading, 9).padding(.trailing, 2)
            .frame(height: 32)
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    HelixArrange(ids: layout.order(ids)) { id, index in
                        saved(layout.move(id, to: index, sections: ids))
                    } row: { row($0) }
                    if let adding {
                        HelixSectionField(name: "") { name in
                            let count = sections.all.count
                            if !sections.add(name) { saved(false) }
                            // A new section shows at once what else it can have.
                            else if sections.all.count > count { styling = sections.all.last?.id }
                            if self.adding == adding { self.adding = nil }
                        } cancel: { self.adding = nil }
                        .id(adding)
                        .padding(.top, 6)
                    } else {
                        HelixAddRow(id: "addSection", title: "Add Section") { adding = UUID() }.padding(.top, 6)
                    }
                    Text("Row height").font(.system(size: 12, weight: .medium)).foregroundStyle(Color.helixMuted)
                        .padding(.leading, 9).padding(.top, 18).padding(.bottom, 6)
                    HelixSegments(id: "sidebar.spacing", label: "Chat row spacing", items: [(value: false, title: "Comfortable", icon: nil), (value: true, title: "Compact", icon: nil)],
                                  selection: Binding { layout.compact } set: { saved(layout.setCompact($0)) }, fill: true)
                    HelixAddRow(id: "restore", title: "Restore Defaults", icon: .reset, help: "Usual order, groups and row height. Sections stay.") {
                        saved(layout.reset())
                    }
                    .padding(.top, 14)
                }
                .padding(.top, 8).padding(.bottom, 16)
            }
            .helixCleanScroll()
            .scrollIndicators(.automatic)
        }
        .background(HelixEscapeKey(enabled: styling == nil && !session.settingsOpen && !HelixQuickOpenState.shared.presented) {
            layout.editing = false
        })
        .disabled(session.stopped)
    }

    @ViewBuilder private func row(_ id: String) -> some View {
        let hidden = layout.isHidden(id)
        let toggle = { saved(layout.setHidden(id, !hidden)) }
        if let group = HelixLayout.Group(rawValue: id) {
            HelixArrangeRow(id: id, title: group.title, note: group.note, hidden: hidden, toggle: toggle) {
                HelixGlyph(group.icon).foregroundStyle(Color.helixMuted)
            }
        } else if let section = sections.all.first(where: { $0.id == id }) {
            HelixArrangeRow(id: id, title: section.name, hidden: hidden, toggle: toggle) {
                HelixSectionButton(section: section, open: Binding { styling == id } set: { styling = $0 ? id : nil })
            }
        }
    }
}

struct HelixSectionMark: View {
    let icon: HelixIcon?
    let color: Color

    var body: some View {
        if let icon { HelixGlyph(icon).foregroundStyle(color) }
        else { Circle().fill(color).frame(width: 7, height: 7) }
    }
}

/// The icon of a section, which opens its look.
private struct HelixSectionButton: View {
    let section: HelixChatSection
    @Binding var open: Bool
    @State private var hover = false

    var body: some View {
        Button { open.toggle() } label: {
            HelixSectionMark(icon: HelixSectionLook.icon(section.icon), color: HelixSectionLook.color(section.color))
                .frame(width: 26, height: 26)
                .background(open || hover ? Color.helixPress : .clear, in: HelixShape(7, .continuous))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .help("Name, icon and color")
        .accessibilityLabel("Name, icon and color of " + section.name)
        .accessibilityIdentifier("helix.sidebar.style.\(section.id)")
        .accessibilityHint("Opens section settings.")
        .popover(isPresented: $open, arrowEdge: .trailing) { HelixSectionStyle(id: section.id) }
    }
}

/// Every choice applies at once, so the popover needs no buttons.
@MainActor struct HelixSectionStyle: View {
    let id: String
    @ObservedObject private var sections = HelixSections.shared
    @State private var name = ""
    @State private var failed = false
    @FocusState private var focused: Bool
    @Environment(\.dismiss) private var dismiss

    private func rename() { failed = !sections.rename(id, to: name) }

    var body: some View {
        if let section = sections.all.first(where: { $0.id == id }) {
            let color = HelixSectionLook.color(section.color)
            VStack(alignment: .leading, spacing: 10) {
                TextField("Section name", text: $name)
                    .accessibilityIdentifier("helix.layout.sectionName")
                    .accessibilityHint("Saves the name when the picker closes.")
                    .textFieldStyle(.plain)
                    .focused($focused)
                    .onSubmit(rename)
                    .onChange(of: focused) { _, now in if !now { rename() } }
                    .padding(.horizontal, 8).frame(height: 28)
                    .background(Color.helixCanvas, in: HelixShape(7, .continuous))
                    .overlay(HelixShape(7, .continuous).strokeBorder(focused ? Color.helixMint : .helixComposerLine, lineWidth: 1))
                LazyVGrid(columns: Array(repeating: GridItem(.fixed(30), spacing: 4), count: 6), spacing: 4) {
                    ForEach(HelixSectionLook.icons, id: \.self) { icon in
                        let on = section.icon == icon.rawValue
                        HelixSwatchButton(id: "icon." + icon.rawValue, label: HelixSectionLook.names[icon] ?? "", on: on, wash: on ? color.opacity(0.18) : nil) {
                            // The chosen icon goes when it is picked again.
                            failed = !sections.style(id, icon: on ? nil : icon.rawValue, color: section.color)
                        } content: {
                            HelixGlyph(icon).foregroundStyle(on ? color : .helixOutput)
                        }
                    }
                }
                Color.helixLine.frame(height: 1)
                HStack(spacing: 4) {
                    ForEach(HelixSectionLook.hues, id: \.self) { hue in
                        let on = (section.color ?? "gray") == hue
                        HelixSwatchButton(id: "color." + hue, label: HelixSectionLook.colorName(hue), on: on, wash: nil) {
                            failed = !sections.style(id, icon: section.icon, color: hue)
                        } content: {
                            Circle().fill(HelixSectionLook.color(hue)).frame(width: 14, height: 14)
                                .padding(3)
                                .overlay { if on { Circle().strokeBorder(HelixSectionLook.color(hue), lineWidth: 1.5) } }
                        }
                    }
                }
                Color.helixLine.frame(height: 1)
                HelixAddRow(id: "removeSection", title: "Remove Section", icon: .x, help: "Its chats return to their project or to Chats.") {
                    failed = !sections.remove(id)
                    if !failed { dismiss() }
                }
                .padding(.horizontal, -4).padding(.vertical, -4)
                if failed {
                    Text("Helix couldn’t save this. Nothing was changed.").font(.system(size: 11)).foregroundStyle(Color.helixBad)
                }
            }
            .font(.system(size: 13))
            .foregroundStyle(Color.helixConversation)
            .padding(12)
            .frame(width: 224)
            .helixPopoverSurface()
            .onAppear { name = section.name }
            .onDisappear(perform: rename)
        }
    }
}

private struct HelixSwatchButton<Content: View>: View {
    let id: String
    let label: String
    let on: Bool
    let wash: Color?
    let action: () -> Void
    @ViewBuilder let content: Content
    @State private var hover = false

    var body: some View {
        Button(action: action) {
            content
                .frame(width: 30, height: 28)
                .background(wash ?? (hover ? .helixHover : .clear), in: HelixShape(7, .continuous))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .help(label)
        .accessibilityLabel(label)
        .accessibilityIdentifier("helix.layout." + id)
        .accessibilityHint(on && id.hasPrefix("icon.") ? "Removes this icon." : "Applies this choice immediately.")
        .accessibilityAddTraits(on ? .isSelected : [])
    }
}

/// Order and visibility of the panel's tabs.
@MainActor struct HelixTabEditor: View {
    @ObservedObject var session: HelixSession
    @ObservedObject private var layout = HelixLayout.shared

    private func saved(_ success: Bool) {
        if !success { session.failure = "Helix couldn’t save your tabs. Nothing was changed." }
    }

    var body: some View {
        HelixArrange(ids: layout.tabs.map(\.rawValue)) { id, index in
            if let tab = HelixPanelTab(rawValue: id) { saved(layout.move(tab, to: index)) }
        } row: { id in
            if let tab = HelixPanelTab(rawValue: id) {
                let hidden = layout.isHidden(tab)
                HelixArrangeRow(id: id, title: tab.title, note: tab == .changes ? "In chats with a project" : "", hidden: hidden,
                                locked: !hidden && !layout.canHide(tab), toggle: { saved(layout.setHidden(tab, !hidden)) }) {
                    HelixGlyph(tab.icon).foregroundStyle(Color.helixMuted)
                }
            }
        }
        .font(.system(size: 13))
        .padding(6)
        .frame(width: 236)
        .helixPopoverSurface()
    }
}
