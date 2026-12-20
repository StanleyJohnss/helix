import SwiftUI

@MainActor
struct BrowserAccessView: View {
    @ObservedObject private var broker = HelixBrowserBroker.shared
    @ObservedObject private var personal = HelixBrowserBroker.shared.personal
    @StateObject private var access = HelixMacAccess.forSettings
    @State private var confirmClear = false

    var body: some View {
        if broker.paused || broker.owner != nil {
            SettingsRow(broker.state) {
                if broker.paused {
                    Button("Resume Control") { broker.resume() }
                } else {
                    Button("Take Control") { broker.handoff() }
                }
            }
        }
        SettingsGroup("Helix Browser") {
            SettingsRow("Separate profile", detail: "Astra can use sites you sign in to here. Chrome keeps its own data.") {
                HStack(spacing: 10) {
                    Button("Open Browser") { broker.showBrowser() }
                    Menu {
                        Button("Clear Browser Data…", role: .destructive) { confirmClear = true }
                    } label: {
                        Image(systemName: "ellipsis.circle")
                    }
                    .menuStyle(.borderlessButton).menuIndicator(.hidden)
                    .accessibilityLabel("Browser data")
                    .help("Browser data")
                    .confirmationDialog("Clear Helix Browser data?", isPresented: $confirmClear) {
                        Button("Clear Data", role: .destructive) { Task { await broker.clearProfile() } }
                    } message: {
                        Text("This closes all Helix tabs and removes their website data, including sign-ins. Your Chrome profile stays separate.")
                    }
                }
                .disabled(broker.clearing)
            }
        }
        // Keep both permission states visible, including after Restart Helix.
        // The panel only performs passive checks until the user chooses Check Access.
        SettingsGroup("Mac control") {
            HelixMacControlsPanel(access: access)
        }
        SettingsGroup("Chrome tabs") {
            HelixChromePanel(personal: personal)
        }
    }
}
