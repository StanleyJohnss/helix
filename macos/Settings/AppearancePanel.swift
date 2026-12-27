import AppKit
import SwiftUI
import UniformTypeIdentifiers

@MainActor
struct AppearancePanel: View {
    @ObservedObject var appearance: HelixAppearance
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.displayScale) private var scale

    private var preview: HelixTypography {
        var type = appearance.typography.themed(appearance.style)
        type.soften = scheme == .dark && contrast == .standard && scale >= 2
        return type
    }

    var body: some View {
        let type = preview
        let style = appearance.style
        AccentControls(appearance: appearance)

        VStack(alignment: .leading, spacing: 10) {
            Text("Theme").font(.headline).accessibilityAddTraits(.isHeader)
            if appearance.theme == .system || appearance.selection.paired || style.modes != .both {
                Toggle("Match System with Separate Themes", isOn: Binding(
                    get: { appearance.selection.paired },
                    set: { appearance.selection.matchSystem($0) }))
                    .toggleStyle(.switch)
                    .accessibilityIdentifier("helix.settings.appearance.matchSystem")
                    .accessibilityLabel("Match System with Separate Themes")
                    .accessibilityHint("Uses a different theme for each system appearance.")
                if appearance.selection.paired {
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 22) { pair }
                        VStack(alignment: .leading, spacing: 8) { pair }
                    }
                    Text("Choosing a theme below turns off matching. Your pair is saved.")
                        .font(.callout).foregroundStyle(Color.helixMuted)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            CustomThemeFiles(appearance: appearance)
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 128), spacing: 12)], spacing: 14) {
                ForEach(HelixStyle.all) { choice in
                    StyleChoice(style: choice, selected: style.id == choice.id) {
                        appearance.style = choice
                    }
                }
            }
        }

        VStack(alignment: .leading, spacing: 10) {
            Text("Mode").font(.headline).accessibilityAddTraits(.isHeader)
            HStack(spacing: 14) {
                ForEach(HelixTheme.allCases, id: \.self) { theme in
                    let selected = switch appearance.availableModes {
                    case .both: appearance.theme == theme
                    case .light: theme == .light
                    case .dark: theme == .dark
                    }
                    ThemeChoice(theme: theme, selected: selected) {
                        appearance.theme = theme
                    }
                    .disabled(appearance.availableModes != .both && theme != .system)
                    .opacity(appearance.availableModes == .both || theme == .system ? 1 : 0.5)
                }
            }
            if appearance.availableModes != .both {
                Text("\(style.name) is \(style.modeNote). Your mode choice applies to other themes.")
                    .font(.callout).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }

        VStack(alignment: .leading, spacing: 10) {
            Text("Dock icon").font(.headline).accessibilityAddTraits(.isHeader)
            HStack(spacing: 14) {
                ForEach(HelixDockIcon.allCases, id: \.self) { icon in
                    DockIconChoice(icon: icon, selected: appearance.icon == icon) {
                        appearance.icon = icon
                    }
                }
            }
        }

        SettingsGroup("Chat text") {
            SettingsRow("Font") {
                if HelixTypography.available || HelixStyle.current.textFace != nil {
                    HelixSegments(id: "settings.font", label: "Chat font", items: [(value: false, title: HelixStyle.current.textFace ?? "Inter", icon: nil),
                                          (value: true, title: "System", icon: nil)],
                                  selection: $appearance.typography.system)
                } else {
                    Text("System").foregroundStyle(.secondary)
                }
            }
            Divider()
            SettingsRow("Size") {
                HStack(spacing: 12) {
                    Button("Reset") { appearance.typography.size = CGFloat(HelixTypography.normal) }
                        .buttonStyle(.link)
                        .disabled(Int(type.size) == HelixTypography.normal)
                        .accessibilityLabel("Reset text size to \(HelixTypography.normal) points")
                        .accessibilityIdentifier("helix.settings.font.reset")
                    Text("\(Int(type.size)) pt").monospacedDigit()
                    Stepper("Chat text size", value: $appearance.typography.size,
                            in: CGFloat(HelixTypography.sizes.lowerBound)...CGFloat(HelixTypography.sizes.upperBound))
                        .labelsHidden()
                        .accessibilityIdentifier("helix.settings.font.size")
                        .accessibilityValue("\(Int(type.size)) points")
                }
            }
        }

        VStack(alignment: .leading, spacing: 10) {
            Text("Preview").font(.headline).accessibilityAddTraits(.isHeader)
            VStack(alignment: .leading, spacing: 18) {
                Text("How do I change the text size?")
                    .padding(.horizontal, 16).padding(.vertical, 10)
                    .background(Color.helixBubble, in: HelixShape(21))
                    .frame(maxWidth: .infinity, alignment: .trailing)
                Text("Press ⌘+ or ⌘− to change the size. Use ⌘0 to return to \(HelixTypography.normal) pt.")
                    .fixedSize(horizontal: false, vertical: true)
            }
            .font(type.body)
            .lineSpacing(type.leading)
            .foregroundStyle(Color.helixConversation)
            .padding(20)
            .overlay(HelixShape(12).strokeBorder(Color.helixLine))
        }
    }

    @ViewBuilder private var pair: some View {
        Picker("Light", selection: $appearance.selection.light) {
            ForEach(HelixStyle.all.filter { $0.modes != .dark }) { Text($0.name).tag($0.id) }
        }
        .accessibilityLabel("Light theme")
        .accessibilityIdentifier("helix.settings.appearance.light")
        Picker("Dark", selection: $appearance.selection.dark) {
            ForEach(HelixStyle.all.filter { $0.modes != .light }) { Text($0.name).tag($0.id) }
        }
        .accessibilityLabel("Dark theme")
        .accessibilityIdentifier("helix.settings.appearance.dark")
    }
}

/// All file operations are explicit. Importing or duplicating never changes
/// the active theme or switches off a saved day/night pair.
@MainActor private struct CustomThemeFiles: View {
    @ObservedObject var appearance: HelixAppearance
    @Environment(\.colorScheme) private var scheme
    @State private var editor: Editor?
    @State private var deletion: HelixAppearance.ThemeSource?
    @State private var message = ""
    @State private var failed = false
    @State private var expanded = false

    private struct Editor: Identifiable {
        let id = UUID()
        let source: HelixAppearance.ThemeSource?
    }

    private var custom: Bool { appearance.selection.style.revision != nil }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) {
                    editActions
                    Spacer(minLength: 8)
                    shareActions
                    menu
                }
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 8) { editActions; menu }
                    HStack(spacing: 8) { shareActions }
                }
                VStack(alignment: .leading, spacing: 8) { editActions; shareActions; menu }
            }
            if !message.isEmpty {
                Label(message, systemImage: failed ? "exclamationmark.triangle" : "checkmark.circle")
                    .font(.callout).foregroundStyle(failed ? Color.helixBad : Color.helixOutput)
                    .accessibilityIdentifier("helix.settings.appearance.fileResult")
                    .onChange(of: message, initial: true) { AccessibilityNotification.Announcement(message).post() }
                    .fixedSize(horizontal: false, vertical: true)
            } else if custom {
                Text("Using \(appearance.selection.style.name)").font(.callout).foregroundStyle(Color.helixMuted)
            }
            if let first = appearance.themeNotes.first {
                DisclosureGroup(isExpanded: $expanded) {
                    VStack(alignment: .leading, spacing: 8) {
                        ForEach(appearance.themeNotes) { note in
                            VStack(alignment: .leading, spacing: 2) {
                                Button(note.url.lastPathComponent) {
                                    NSWorkspace.shared.activateFileViewerSelecting([note.url])
                                }
                                .buttonStyle(.link).help("Show in Finder")
                                Text(note.message).fixedSize(horizontal: false, vertical: true)
                            }
                        }
                    }
                    .font(.callout).foregroundStyle(Color.helixOutput)
                    .frame(maxWidth: .infinity, alignment: .leading)
                } label: {
                    Label(appearance.themeNotes.count == 1 ? "Check \(first.url.lastPathComponent)" :
                          "Check \(appearance.themeNotes.count) theme files", systemImage: "exclamationmark.triangle")
                        .font(.callout).foregroundStyle(Color.helixAmber).lineLimit(1).truncationMode(.middle)
                }
            }
        }
        .onAppear { appearance.reloadThemes() }
        .sheet(item: $editor) { item in
            ThemeEditorSheet(appearance: appearance, source: item.source, dark: scheme == .dark)
        }
        .alert("Delete this theme?", isPresented: Binding(
            get: { deletion != nil }, set: { if !$0 { deletion = nil } }), presenting: deletion
        ) { source in
            Button("Cancel", role: .cancel) {}
            Button("Delete", role: .destructive) {
                perform {
                    try appearance.deleteTheme(source)
                    return "Moved \(source.url.lastPathComponent) to the Trash."
                }
            }
        } message: { source in
            Text("Helix will move \(source.url.lastPathComponent) to the Trash. Instrument will replace “\(source.style.name)” wherever it’s selected.")
        }
    }

    @ViewBuilder private var editActions: some View {
        Button("New Custom Theme…") {
            message = ""
            editor = Editor(source: nil)
        }
        if custom {
            Button("Edit…") {
                perform {
                    editor = Editor(source: try appearance.currentThemeSource())
                    return ""
                }
            }
            .help("Edit \(appearance.selection.style.name)")
        }
    }

    @ViewBuilder private var shareActions: some View {
        Button("Copy Theme JSON") { perform { try ThemeTransfer.copy(appearance.exportedTheme()) } }
        Button("Paste Theme JSON") { perform { try ThemeTransfer.paste(into: appearance) } }
    }

    private var menu: some View {
        Menu {
            if custom {
                Button("Open JSON") {
                    perform {
                        guard NSWorkspace.shared.open(try appearance.currentThemeSource().url) else {
                            throw HelixThemeFile.Problem("Couldn’t open the theme file.")
                        }
                        return ""
                    }
                }
            }
            Button("Duplicate as Custom Theme…") {
                perform {
                    let file = try appearance.duplicateTheme()
                    NSWorkspace.shared.activateFileViewerSelecting([file])
                    return "Choose the copy below to see your edits as you save."
                }
            }
            .accessibilityIdentifier("helix.settings.appearance.duplicate")
            Button("Open Themes Folder") {
                perform {
                    guard NSWorkspace.shared.open(try appearance.themesDirectory()) else {
                        throw HelixThemeFile.Problem("Finder couldn’t open the themes folder.")
                    }
                    return ""
                }
            }
            .accessibilityIdentifier("helix.settings.appearance.folder")
            Divider()
            Button("Import Theme…", action: importFile)
            Button("Export…") {
                perform {
                    try ThemeTransfer.export(appearance.exportedTheme(), name: appearance.selection.style.id)
                }
            }
            if custom {
                Divider()
                Button("Delete…", role: .destructive) {
                    perform {
                        deletion = try appearance.currentThemeSource()
                        return ""
                    }
                }
            }
        } label: {
            Label("More theme actions", systemImage: "ellipsis")
                .labelStyle(.iconOnly)
        }
        .menuStyle(.borderlessButton).menuIndicator(.hidden)
        .fixedSize().help("More theme actions")
        .accessibilityIdentifier("helix.settings.appearance.files")
        .accessibilityLabel("Import or export a theme")
        .accessibilityHint("Shows file actions for custom themes.")
    }

    private func perform(_ operation: () throws -> String) {
        do {
            message = try operation()
            failed = false
        } catch {
            message = error.localizedDescription
            failed = true
        }
    }

    private func importFile() {
        let panel = NSOpenPanel()
        panel.title = "Import Theme"
        panel.allowedContentTypes = [.json]
        panel.allowsMultipleSelection = false
        guard panel.runModal() == .OK, let file = panel.url else { return }
        perform {
            try appearance.importTheme(from: file)
            return "Theme imported. Choose it below to use it."
        }
    }
}

private struct DockIconChoice: View {
    let icon: HelixDockIcon
    let selected: Bool
    let select: () -> Void
    @State private var hovering = false

    var body: some View {
        Button(action: select) {
            HStack(spacing: 6) {
                if let image = icon.image {
                    Image(nsImage: image)
                        .resizable().interpolation(.high)
                        .frame(width: 54, height: 54)
                        .accessibilityHidden(true)
                }
                Text(icon.rawValue.capitalized).fontWeight(selected ? .medium : .regular)
            }
            .padding(.leading, 3).padding(.trailing, 14).padding(.vertical, 3)
            .background(Color.helixPanel, in: HelixShape(10))
            .overlay {
                HelixShape(10)
                    .strokeBorder(selected ? Color.helixMint : Color.primary.opacity(hovering ? 0.3 : 0.14),
                                  lineWidth: selected ? 2 : 1)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .accessibilityLabel("\(icon.rawValue.capitalized) Dock icon")
        .accessibilityIdentifier("helix.settings.dock.\(icon.rawValue)")
        .accessibilityHint("Changes the Helix icon in the Dock.")
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

private struct ThemeChoice: View {
    let theme: HelixTheme
    let selected: Bool
    let select: () -> Void
    @State private var hovering = false

    var body: some View {
        Button(action: select) {
            VStack(spacing: 7) {
                preview
                    .environment(\.colorScheme, theme == .dark ? .dark : .light)
                    .overlay {
                        if theme == .system {
                            preview.environment(\.colorScheme, .dark)
                                .mask { HStack(spacing: 0) { Color.clear; Color.black } }
                        }
                    }
                    .frame(height: 76)
                    .clipShape(HelixShape(10))
                    .overlay {
                        HelixShape(10)
                            .strokeBorder(selected ? Color.helixMint : Color.primary.opacity(hovering ? 0.3 : 0.14),
                                          lineWidth: selected ? 2 : 1)
                    }
                    .accessibilityHidden(true)
                Text(theme.rawValue.capitalized).fontWeight(selected ? .medium : .regular)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityIdentifier("helix.settings.mode.\(theme.rawValue)")
        .accessibilityLabel("\(theme.rawValue.capitalized) mode")
        .accessibilityHint("Changes the window appearance.")
    }

    private var preview: some View {
        HStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 3) {
                    ForEach(0..<3) { _ in Circle().frame(width: 4, height: 4) }
                }
                Capsule().frame(height: 4)
                Capsule().frame(width: 17, height: 4)
                Spacer(minLength: 0)
            }
            .foregroundStyle(Color.primary.opacity(0.22))
            .padding(9).frame(width: 42)
            .background(Color.helixSidebar)
            VStack(alignment: .leading, spacing: 5) {
                Capsule().fill(Color.primary.opacity(0.12))
                    .frame(width: 42, height: 10).frame(maxWidth: .infinity, alignment: .trailing)
                Capsule().fill(Color.primary.opacity(0.33)).frame(height: 4)
                Capsule().fill(Color.primary.opacity(0.33)).frame(width: 37, height: 4)
                Spacer(minLength: 0)
                Capsule().fill(Color.helixComposer)
                    .overlay(Capsule().strokeBorder(Color.helixLine))
                    .overlay(alignment: .trailing) { Circle().padding(3) }
                    .frame(height: 14)
            }
            .padding(11)
            .background(Color.helixCanvas)
        }
    }
}

/// A small window drawn with one theme's own colors, faces and shapes.
private struct StyleChoice: View {
    let style: HelixStyle
    let selected: Bool
    let select: () -> Void
    @Environment(\.colorScheme) private var scheme
    @State private var hovering = false

    var body: some View {
        let card = HelixShape(10, .continuous, theme: style)
        Button(action: select) {
            VStack(spacing: 7) {
                miniature
                    .environment(\.colorScheme, style.modes == .both ? scheme : style.modes == .dark ? .dark : .light)
                    .frame(height: 92)
                    .clipShape(card)
                    .overlay {
                        card
                            .strokeBorder(selected ? Color.helixMint : Color.primary.opacity(hovering ? 0.3 : 0.14),
                                          lineWidth: selected ? 2 : 1)
                    }
                    .accessibilityHidden(true)
                VStack(spacing: 1) {
                    Text(style.name).fontWeight(selected ? .medium : .regular).lineLimit(1)
                    Text(style.modes == .both ? "Light and dark" : style.modeNote.prefix(1).uppercased() + style.modeNote.dropFirst())
                        .font(.caption).foregroundStyle(.secondary)
                }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .help(style.name)
        .accessibilityIdentifier("helix.settings.theme." + style.id)
        .accessibilityLabel(Text(verbatim: style.name))
        .accessibilityValue(style.modes == .both ? "Light and dark" : style.modeNote)
        .accessibilityHint("Applies this theme and turns off separate light and dark themes.")
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    private var miniature: some View {
        let colors = style.colors
        let pane = HelixShape(8, .continuous, theme: style)
        let row = HelixShape(5, .continuous, theme: style)
        let field = HelixShape(10, .continuous, theme: style)
        let lift = style.lift
        return HStack(spacing: 4) {
            VStack(alignment: .leading, spacing: 5) {
                Text("Helix").foregroundStyle(colors.ink)
                    .modifier(HelixTitle(size: 9, style: style, scale: 0.5))
                    .font(.system(size: 9, weight: .semibold))
                    .lineLimit(1).minimumScaleFactor(0.8)
                row.fill(colors.rowSelection).frame(height: 10)
                Capsule().fill(colors.muted).frame(width: 22, height: 3)
                Capsule().fill(colors.muted).frame(width: 17, height: 3)
                Spacer(minLength: 0)
                HStack(spacing: 3) {
                    ForEach(Array([colors.mint, colors.azure, colors.iris, colors.rose].enumerated()), id: \.offset) {
                        Circle().fill($0.element).frame(width: 5, height: 5)
                    }
                }
            }
            .padding(6).frame(width: 46)
            .background { HelixBackdrop(color: colors.sidebar, style: style).clipShape(pane) }
            .overlay(pane.strokeBorder(colors.frame, lineWidth: style.frame))
            VStack(alignment: .leading, spacing: 5) {
                Text("Aa Яя").font(face(style.textFace, 8)).foregroundStyle(colors.ink)
                    .padding(.horizontal, 6).padding(.vertical, 2)
                    .background(colors.bubble, in: row)
                    .frame(maxWidth: .infinity, alignment: .trailing)
                Text("Build passed").font(face(style.textFace, 9)).foregroundStyle(colors.ink).lineLimit(1)
                Capsule().fill(colors.output).frame(width: 40, height: 3)
                Spacer(minLength: 0)
                HStack {
                    Spacer(minLength: 0)
                    HelixShape(6, .continuous, theme: style).fill(colors.send).frame(width: 14, height: 12)
                }
                .padding(3)
                .background {
                    field.fill(colors.surface)
                        .shadow(color: lift?.color ?? .clear, radius: 0,
                                x: (lift?.x ?? 0) * 0.5, y: (lift?.y ?? 0) * 0.5)
                }
                .overlay(field.strokeBorder(colors.composerLine, lineWidth: max(0.5, style.frame * 0.5)))
                .overlay { HelixFrameMark(style: style, scale: 0.5) }
            }
            .padding(6)
        }
        .padding(4)
        .background(HelixBackdrop(color: colors.canvas, decor: true, style: style))
    }

    private func face(_ name: String?, _ size: CGFloat) -> Font {
        name.map { .custom($0, fixedSize: size) } ?? .system(size: size, weight: .medium)
    }
}

@MainActor private struct AccentControls: View {
    @ObservedObject var appearance: HelixAppearance
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @State private var editing = false
    @State private var draft = ""

    private var selection: HelixAccent { appearance.selection.accent }
    private var hex: Int? { HelixTone.hex(draft.trimmingCharacters(in: .whitespacesAndNewlines)) }
    private var custom: Bool {
        if case .custom = selection { return true }
        return false
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("Accent color").font(.headline).accessibilityAddTraits(.isHeader)
                Spacer()
                Toggle("Tint Send button with accent", isOn: $appearance.selection.accentSend)
                    .toggleStyle(.switch).controlSize(.small).tint(.helixSwitch)
            }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 12) { defaults; presets; customButton }.fixedSize()
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 12) { defaults; customButton }
                    presets
                }
            }
            if editing { editor }
        }
        .preference(key: HelixUnsavedForm.self, value: editing)
    }

    private var defaults: some View {
        HStack(spacing: 8) {
            option("Theme Default", color: appearance.style.colors.mint, selected: selection == .theme) {
                choose(.theme)
            }
            option("System", color: Color(nsColor: .controlAccentColor), selected: selection == .system) {
                choose(.system)
            }
        }
    }

    private var presets: some View {
        HStack(spacing: 5) {
            ForEach(HelixAccent.Preset.allCases, id: \.self) { preset in
                let selected = selection == .preset(preset)
                Button { choose(.preset(preset)) } label: {
                    Circle().fill(preset.color).padding(4)
                        .overlay(Circle().strokeBorder(selected ? Color.helixConversation : .clear, lineWidth: 2))
                        .frame(width: 28, height: 28).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .help(preset.rawValue.capitalized)
                .accessibilityLabel(preset.rawValue.capitalized + " accent")
                .accessibilityAddTraits(selected ? .isSelected : [])
            }
        }
    }

    private var customButton: some View {
        option("Custom", color: custom ? selection.color : nil, selected: custom) {
            guard !editing else { return }
            // Button actions can run outside the window's drawing appearance.
            let mint = appearance.displayed.style.palette.mint
            draft = custom ? selection.rawValue : mint.sample(scheme == .dark, contrast: contrast == .increased).text
            editing = true
        }
        .help(custom ? selection.rawValue : "Choose a custom color")
    }

    private func option(_ title: String, color: Color?, selected: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 6) {
                if let color {
                    Circle().fill(color).frame(width: 13, height: 13)
                        .overlay(Circle().strokeBorder(Color.helixLine))
                } else {
                    Image(systemName: "eyedropper")
                }
                Text(title).fontWeight(selected ? .medium : .regular)
            }
            .padding(.horizontal, 10).frame(height: 28)
            .background(Color.helixPanel, in: HelixShape(8))
            .overlay(HelixShape(8).strokeBorder(selected ? Color.helixMint : .clear, lineWidth: 1.5))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(title)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    /// Applying an accent rebuilds the native views. Keep the color well
    /// mounted throughout a drag and commit a single choice to the service.
    private var editor: some View {
        HStack(spacing: 10) {
            ColorPicker("Custom accent", selection: Binding(
                get: { hex.map { Color(nsColor: HelixTone.srgb($0)) } ?? .helixMint },
                set: { draft = HelixRGB($0).text }), supportsOpacity: false)
                .labelsHidden()
            TextField("#RRGGBB", text: $draft)
                .font(.system(.body, design: .monospaced))
                .frame(width: 96).accessibilityLabel("Custom accent hex")
                .onSubmit(apply)
            if hex == nil { Text("Use #RRGGBB.").foregroundStyle(Color.helixBad) }
            Spacer()
            Button("Cancel") { editing = false }
            Button("Apply", action: apply).disabled(hex == nil)
        }
    }

    private func apply() {
        if let hex { choose(.custom(hex)) }
    }

    private func choose(_ accent: HelixAccent) {
        editing = false
        appearance.selection.accent = accent
    }
}
