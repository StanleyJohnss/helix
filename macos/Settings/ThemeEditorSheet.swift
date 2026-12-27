import AppKit
import SwiftUI
import UniformTypeIdentifiers

@MainActor
enum ThemeTransfer {
    #if HELIX_UI_TESTING
    static let board = NSPasteboard.withUniqueName()
    #else
    static var board: NSPasteboard { .general }
    #endif

    static func copy(_ data: Data) throws -> String {
        board.clearContents()
        guard board.setString(String(decoding: data, as: UTF8.self), forType: .string) else {
            throw HelixThemeFile.Problem("Couldn’t copy the theme to the clipboard.")
        }
        return "Theme JSON copied."
    }

    static func paste(into appearance: HelixAppearance) throws -> String {
        guard let text = board.string(forType: .string), !text.isEmpty else {
            throw HelixThemeFile.Problem("Copy a JSON theme to the clipboard first.")
        }
        try appearance.pasteTheme(Data(text.utf8))
        return "Using \(appearance.selection.style.name)."
    }

    static func export(_ data: Data, name: String) throws -> String {
        let panel = NSSavePanel()
        panel.title = "Export Theme"
        panel.allowedContentTypes = [.json]
        panel.nameFieldStringValue = name + ".json"
        guard panel.runModal() == .OK, let file = panel.url else { return "" }
        try data.write(to: file, options: .atomic)
        return "Saved \(file.lastPathComponent)."
    }
}

@MainActor
struct ThemeEditorSheet: View {
    private let appearance: HelixAppearance
    private let source: HelixAppearance.ThemeSource?
    @Environment(\.dismiss) private var dismiss
    @State private var file: HelixThemeFile
    @State private var template: HelixStyle
    @State private var drafts: [String: HelixThemeFile] = [:]
    @State private var name: String
    @State private var dark: Bool
    @State private var styleTab = false
    @State private var message = ""

    init(appearance: HelixAppearance, source: HelixAppearance.ThemeSource?, dark: Bool) {
        self.appearance = appearance
        self.source = source
        let base = source?.style ?? appearance.selection.style
        var file = source?.file ?? HelixThemeFile(base, id: base.id, name: base.name)
        file.modes = base.modes.rawValue
        _file = State(initialValue: file)
        _template = State(initialValue: base)
        _name = State(initialValue: source == nil ? base.name + " Copy" : base.name)
        _dark = State(initialValue: base.modes == .dark || (base.modes == .both && dark))
    }

    private var title: String { name.trimmingCharacters(in: .whitespacesAndNewlines) }

    var body: some View {
        let preview = self.preview
        VStack(alignment: .leading, spacing: 16) {
            Text(source == nil ? "New Custom Theme" : "Edit Theme")
                .font(.system(size: 18, weight: .semibold))
                .accessibilityAddTraits(.isHeader)
            identity
            Divider()
            HStack(alignment: .top, spacing: 24) {
                VStack(spacing: 14) {
                    tabs
                    if styleTab {
                        ThemeDetails(file: $file)
                    } else {
                        ThemeWells(file: $file, style: preview.style, dark: dark)
                            .id(dark)
                    }
                }
                .frame(width: 314)
                sample(preview)
            }
            .frame(height: 346, alignment: .top)
            Divider()
            if !message.isEmpty {
                Text(message).font(.callout).fixedSize(horizontal: false, vertical: true)
            }
            HStack(spacing: 10) {
                Button("Copy Theme JSON") { perform { try ThemeTransfer.copy($0.data()) } }
                Button("Export…") { perform { try ThemeTransfer.export($0.data(), name: $0.id ?? "theme") } }
                Spacer()
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Button(source == nil ? "Save and Use" : "Save") {
                    perform {
                        try appearance.saveTheme($0, editing: source)
                        dismiss()
                        return ""
                    }
                }
                .keyboardShortcut(.defaultAction)
                .buttonStyle(.borderedProminent)
                .disabled(title.isEmpty || preview.problem != nil)
            }
        }
        .buttonStyle(.automatic)
        .padding(22)
        .frame(width: 748)
    }

    private var identity: some View {
        HStack(spacing: 16) {
            VStack(alignment: .leading, spacing: 5) {
                Text("Name")
                TextField("Theme name", text: $name).textFieldStyle(.roundedBorder).labelsHidden()
            }
            if source == nil {
                VStack(alignment: .leading, spacing: 5) {
                    Text("Base theme")
                    Picker("Base theme", selection: Binding(get: { template.id }, set: { changeTemplate($0) })) {
                        ForEach(HelixStyle.all) { Text($0.name).tag($0.id) }
                    }
                    .labelsHidden()
                    .help("Switch back to a base theme to resume its edits.")
                }
                .frame(width: 190)
            }
            VStack(alignment: .leading, spacing: 5) {
                Text("Supported modes")
                Picker("Supported modes", selection: Binding(get: { file.modes ?? "both" }, set: { setModes($0) })) {
                    Text("Light and dark").tag("both")
                    Text("Light only").tag("light")
                    Text("Dark only").tag("dark")
                }
                .labelsHidden()
            }
            .frame(width: 162)
        }
    }

    private func changeTemplate(_ id: String) {
        let base = HelixStyle.named(id)
        if name == template.name + " Copy" { name = base.name + " Copy" }
        drafts[template.id] = file
        template = base
        file = drafts[id] ?? HelixThemeFile(base, id: base.id, name: base.name)
        setModes(file.modes ?? base.modes.rawValue)
    }

    private func setModes(_ modes: String) {
        file.modes = modes
        if modes != "both" { dark = modes == "dark" }
    }

    private enum Tab { case light, dark, style }

    private var tabs: some View {
        Picker("Edit", selection: Binding<Tab>(
            get: { styleTab ? .style : dark ? .dark : .light },
            set: {
                styleTab = $0 == .style
                if !styleTab { dark = $0 == .dark }
            })) {
            if file.modes != "dark" { Text("Light").tag(Tab.light) }
            if file.modes != "light" { Text("Dark").tag(Tab.dark) }
            Text("Style").tag(Tab.style)
        }
        .labelsHidden().pickerStyle(.segmented)
    }

    private struct Preview {
        var style: HelixStyle
        var warning: String?
        var problem: String?
    }

    private var preview: Preview {
        var warnings: [String] = []
        do {
            let style = try file.resolve(filename: template.id, warnings: &warnings)
            return Preview(style: style, warning: warnings.first)
        } catch {
            return Preview(style: template, problem: error.localizedDescription)
        }
    }

    private func sample(_ preview: Preview) -> some View {
        let contrast = preview.style.minimumContrast(dark: dark)
        let passing = contrast.ratio >= 4.5
        let ratio = String(format: "%.2f", (contrast.ratio * 100).rounded(.down) / 100)
        return VStack(alignment: .leading, spacing: 12) {
            Text(dark ? "Dark preview" : "Light preview").font(.headline)
                .frame(height: 23)
            ThemeChatPreview(style: preview.style)
                .environment(\.colorScheme, dark ? .dark : .light)
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 6) {
                    Image(systemName: passing ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                        .foregroundStyle(passing ? Color.green : .orange)
                    Text("WCAG contrast \(ratio):1")
                        .monospacedDigit().fontWeight(.medium)
                    Spacer()
                    Text("Target 4.5:1").foregroundStyle(.secondary)
                }
                Text("Lowest pair · \(contrast.pair)").foregroundStyle(.secondary)
            }
            .font(.callout)
            if let issue = preview.problem ?? preview.warning {
                Text(issue).font(.callout).fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private func perform(_ action: (HelixThemeFile) throws -> String) {
        do {
            var draft = file
            draft.name = title
            draft.id = source?.style.id ?? appearance.newThemeID(for: title)
            var warnings: [String] = []
            _ = try draft.resolve(filename: "", warnings: &warnings)
            message = try action(draft)
        } catch {
            message = error.localizedDescription
        }
    }
}

@MainActor
private struct ThemeWells: View {
    @Binding var file: HelixThemeFile
    let style: HelixStyle
    let dark: Bool

    var body: some View {
        HStack(alignment: .top, spacing: 24) {
            VStack(alignment: .leading, spacing: 12) {
                group("Surfaces", [
                    ("canvas", "Canvas"), ("side", "Sidebar"), ("surface", "Composer"),
                    ("well", "Code well"), ("line", "Line"), ("frame", "Frame")
                ])
                group("Messages", [("bubble", "Bubble"), ("send", "Send"), ("sendInk", "Send icon")])
            }
            VStack(alignment: .leading, spacing: 12) {
                group("Text", [("ink", "Ink"), ("output", "Output"), ("muted", "Muted"), ("mint", "Astra")])
                group("Code", [
                    ("string", "String"), ("literal", "Literal"), ("keyword", "Keyword"),
                    ("name", "Name"), ("removed", "Removed")
                ], opacity: false)
            }
        }
    }

    private func group(_ title: String, _ colors: [(String, String)], opacity: Bool = true) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            Text(title).font(.headline).accessibilityAddTraits(.isHeader)
            ForEach(colors, id: \.0) { key, label in
                HStack {
                    Text(label)
                    Spacer()
                    ColorPicker(label, selection: Binding(
                        get: { HelixThemeFile.swatch(key, in: style, dark: dark) },
                        set: { file.setSwatch($0, key: key, dark: dark) }), supportsOpacity: opacity)
                        .labelsHidden()
                        .accessibilityLabel("\(dark ? "Dark" : "Light") \(label) color")
                }
                .frame(height: 22)
            }
        }
        .frame(maxWidth: .infinity)
    }
}

@MainActor
private struct ThemeDetails: View {
    @Binding var file: HelixThemeFile

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Shape and texture").font(.headline).accessibilityAddTraits(.isHeader)
            row("Corners") {
                Picker("Corners", selection: choice(\.corner, fallback: HelixStyle.Corner.round)) {
                    ForEach(HelixStyle.Corner.allCases, id: \.self) { Text($0.rawValue.capitalized).tag($0) }
                }
            }
            row("Radius") {
                HStack(spacing: 6) {
                    let radius = Binding(get: { Double(file.radius ?? 1) }, set: { file.radius = CGFloat($0) })
                    let knob = Binding(get: { min(2, max(0, radius.wrappedValue)) }, set: { radius.wrappedValue = $0 })
                    Slider(value: knob, in: 0...2, step: 0.05)
                        .accessibilityLabel("Corner radius scale")
                    TextField("Radius scale", value: radius, format: .number.precision(.fractionLength(0...2)))
                        .frame(width: 52).monospacedDigit()
                    Text("×").foregroundStyle(.secondary)
                }
            }
            row("Texture") {
                Picker("Texture", selection: choice(\.texture, fallback: HelixStyle.Texture.none)) {
                    ForEach(HelixStyle.Texture.allCases, id: \.self) {
                        Text($0 == .fineGrain ? "Fine grain" : $0.rawValue.capitalized).tag($0)
                    }
                }
            }
            row("Frame mark") {
                Picker("Frame mark", selection: choice(\.mark, fallback: HelixStyle.Mark.none)) {
                    ForEach(HelixStyle.Mark.allCases, id: \.self) {
                        Text($0 == .doubleRule ? "Double rule" : $0.rawValue.capitalized).tag($0)
                    }
                }
            }
            Divider()
            Text("Fonts").font(.headline).accessibilityAddTraits(.isHeader)
            face("Chat", $file.textFace)
            face("Headings", $file.headFace)
            face("Code", $file.monoFace)
        }
    }

    private func row<Control: View>(_ title: String, @ViewBuilder _ control: () -> Control) -> some View {
        HStack(spacing: 8) {
            Text(title).frame(width: 78, alignment: .leading)
            control().labelsHidden().frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private func choice<T: RawRepresentable>(_ key: WritableKeyPath<HelixThemeFile, String?>, fallback: T)
        -> Binding<T> where T.RawValue == String {
        Binding(get: { file[keyPath: key].flatMap(T.init(rawValue:)) ?? fallback },
                set: { file[keyPath: key] = $0.rawValue })
    }

    private static let families = NSFontManager.shared.availableFontFamilies.sorted()

    private func face(_ label: String, _ value: Binding<String?>) -> some View {
        row(label) {
            Picker(label, selection: value) {
                Text("Default").tag(String?.none)
                if let current = value.wrappedValue, !Self.families.contains(current) {
                    Text(current).tag(Optional(current))
                }
                ForEach(Self.families, id: \.self) { Text($0).tag(Optional($0)) }
            }
        }
    }
}

/// All visual tokens come from the draft, including shapes and fonts. The
/// rest of the sheet stays in the current theme while editing.
private struct ThemeChatPreview: View {
    let style: HelixStyle

    var body: some View {
        let colors = style.colors
        let bubble = HelixShape(11, .continuous, theme: style)
        let field = HelixShape(14, .continuous, theme: style)
        let code = HelixShape(8, .continuous, theme: style)
        let face = style.textFace.map { Font.custom($0, fixedSize: 13) } ?? .system(size: 13)
        let mono = style.monoFace.map { Font.custom($0, fixedSize: 12) } ?? .system(size: 12, design: .monospaced)
        return VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Image(systemName: "sidebar.left").foregroundStyle(colors.muted)
                Text("Build report").fontWeight(.semibold)
                    .modifier(HelixTitle(size: 13, style: style, scale: 0.65))
                Spacer()
            }
            .padding(.horizontal, 14)
            .frame(height: 32)
            .background(HelixBackdrop(color: colors.sidebar, style: style))
            .overlay(alignment: .bottom) { Rectangle().fill(colors.line).frame(height: 1) }
            VStack(alignment: .leading, spacing: 10) {
                Text("Did the checks pass?")
                    .padding(.horizontal, 10).padding(.vertical, 6)
                    .background(colors.bubble, in: bubble)
                    .frame(maxWidth: .infinity, alignment: .trailing)
                HStack(spacing: 6) {
                    Circle().fill(colors.mint).frame(width: 8, height: 8)
                    Text("Astra").fontWeight(.medium).foregroundStyle(colors.mint)
                    Text("All 24 checks passed.").foregroundStyle(colors.output)
                }
                (Text("let ").foregroundColor(colors.syntaxKeyword) +
                    Text("passed").foregroundColor(colors.syntaxName) +
                    Text(" = ") + Text("24\n").foregroundColor(colors.syntaxLiteral) +
                    Text("print(") + Text("\"Ready\"").foregroundColor(colors.syntaxString) + Text(")"))
                    .font(mono).frame(maxWidth: .infinity, alignment: .leading)
                    .padding(10).background(colors.well, in: code)
                Spacer(minLength: 0)
                HStack {
                    Text("Ask a follow-up").foregroundStyle(colors.muted)
                    Spacer()
                    Image(systemName: "arrow.up")
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(colors.sendInk)
                        .frame(width: 26, height: 26)
                        .background(colors.send, in: HelixShape(10, .continuous, theme: style))
                }
                .padding(.leading, 12).padding(6)
                .background {
                    field.fill(colors.surface)
                        .shadow(color: style.lift?.color ?? .clear, radius: 0,
                                x: (style.lift?.x ?? 0) * 0.7, y: (style.lift?.y ?? 0) * 0.7)
                }
                .overlay(field.strokeBorder(colors.composerLine, lineWidth: max(0.5, style.frame)))
                .overlay { HelixFrameMark(style: style, scale: 0.7) }
            }
            .padding(.horizontal, 14)
            .padding(.bottom, 14)
        }
        .font(face)
        .foregroundStyle(colors.ink)
        .background(HelixBackdrop(color: colors.canvas, decor: true, style: style))
        .clipShape(RoundedRectangle(cornerRadius: 12))
        .overlay { RoundedRectangle(cornerRadius: 12).strokeBorder(colors.frame, lineWidth: max(0.5, style.frame)) }
    }
}
