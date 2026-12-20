import AppKit
import SwiftUI

enum HelixTheme: String, CaseIterable {
    case system, light, dark

    var appearance: NSAppearance? {
        let highContrast = NSWorkspace.shared.accessibilityDisplayShouldIncreaseContrast
        switch self {
        case .system: return nil
        case .light: return NSAppearance(named: highContrast ? .accessibilityHighContrastAqua : .aqua)
        case .dark: return NSAppearance(named: highContrast ? .accessibilityHighContrastDarkAqua : .darkAqua)
        }
    }
}

/// The View menu and Settings edit the same in-process chat preferences.
/// The application owns persistence, including isolation of fixture builds.
@MainActor
final class HelixAppearance: ObservableObject {
    @Published var typography = HelixTypography()
    @Published var theme = HelixTheme.system
}

@MainActor
struct AppearancePanel: View {
    @ObservedObject var appearance: HelixAppearance
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.displayScale) private var scale

    private var preview: HelixTypography {
        var type = appearance.typography
        type.soften = scheme == .dark && contrast == .standard && scale >= 2
        return type
    }

    var body: some View {
        let type = preview
        VStack(alignment: .leading, spacing: 10) {
            Text("Theme").font(.headline).accessibilityAddTraits(.isHeader)
            HStack(spacing: 14) {
                ForEach(HelixTheme.allCases, id: \.self) { theme in
                    ThemeChoice(theme: theme, selected: appearance.theme == theme) {
                        appearance.theme = theme
                    }
                }
            }
        }

        SettingsGroup("Chat text") {
            SettingsRow("Font") {
                if HelixTypography.available {
                    Picker("Chat font", selection: $appearance.typography.system) {
                        Text("Inter").tag(false)
                        Text("System").tag(true)
                    }
                    .labelsHidden()
                    .pickerStyle(.segmented)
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
                    Text("\(Int(type.size)) pt").monospacedDigit()
                    Stepper("Chat text size", value: $appearance.typography.size,
                            in: CGFloat(HelixTypography.sizes.lowerBound)...CGFloat(HelixTypography.sizes.upperBound))
                        .labelsHidden()
                        .accessibilityValue("\(Int(type.size)) points")
                }
            }
        }

        VStack(alignment: .leading, spacing: 10) {
            Text("Preview").font(.headline).accessibilityAddTraits(.isHeader)
            VStack(alignment: .leading, spacing: 18) {
                Text("How do I change the text size?")
                    .padding(.horizontal, 16).padding(.vertical, 10)
                    .background(Color.helixTint, in: RoundedRectangle(cornerRadius: 21))
                    .frame(maxWidth: .infinity, alignment: .trailing)
                Text("Press ⌘+ or ⌘− to change the size. Use ⌘0 to return to \(HelixTypography.normal) pt.")
                    .fixedSize(horizontal: false, vertical: true)
            }
            .font(type.body)
            .lineSpacing(type.leading)
            .foregroundStyle(Color.helixConversation)
            .padding(20)
            .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(Color.helixLine))
        }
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
                    .clipShape(RoundedRectangle(cornerRadius: 10))
                    .overlay {
                        RoundedRectangle(cornerRadius: 10)
                            .strokeBorder(selected ? Color.accentColor : Color.primary.opacity(hovering ? 0.3 : 0.14),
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
