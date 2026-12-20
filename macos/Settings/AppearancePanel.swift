import SwiftUI

/// The View menu and Settings edit the same in-process chat preferences.
/// The application owns persistence, including isolation of fixture builds.
@MainActor
final class HelixAppearance: ObservableObject {
    @Published var typography = HelixTypography()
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
                Text("Can I resize text in chat?")
                    .padding(.horizontal, 14).padding(.vertical, 9)
                    .background(Color.helixPanel, in: RoundedRectangle(cornerRadius: 15))
                    .frame(maxWidth: .infinity, alignment: .trailing)
                Text("Press ⌘+ or ⌘− to change the size. Use ⌘0 to return to \(HelixTypography.normal) pt.")
                    .fixedSize(horizontal: false, vertical: true)
            }
            .font(type.body)
            .lineSpacing(type.leading)
            .foregroundStyle(Color.helixConversation)
            .padding(20)
            .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(Color.helixLine))
        }
    }
}
