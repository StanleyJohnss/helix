import SwiftUI

@MainActor
struct BrowserAccessView: View {
    @ObservedObject var service: SettingsService
    @ObservedObject private var broker = HelixBrowserBroker.shared
    @ObservedObject private var personal = HelixBrowserBroker.shared.personal
    @StateObject private var access = HelixMacAccess.forSettings
    @State private var confirmClear = false

    var body: some View {
        if broker.paused || broker.hasControl {
            SettingsRow(broker.state) {
                if broker.paused {
                    Button("Resume Control") { broker.resume() }
                        .accessibilityIdentifier("helix.settings.browser.resume")
                        .accessibilityHint("Lets Astra continue in the browser.")
                } else {
                    Button("Take Control") { broker.handoff() }
                        .accessibilityIdentifier("helix.settings.browser.takeControl")
                        .accessibilityHint("Pauses Astra so you can use the browser.")
                }
            }
        }
        SettingsGroup("Helix Browser") {
            SettingsRow("Separate profile", detail: "Helix can use sites you sign in to here. Chrome keeps its own data.") {
                HStack(spacing: 10) {
                    Button("Open Browser") { broker.showBrowser() }
                        .accessibilityIdentifier("helix.settings.browser.open")
                    Menu {
                        Button("Clear Browser Data…", role: .destructive) { confirmClear = true }
                    } label: {
                        Image(systemName: "ellipsis.circle")
                    }
                    .menuStyle(.borderlessButton).menuIndicator(.hidden)
                    .help("Browser data")
                    .accessibilityLabel("Browser data")
                    .accessibilityIdentifier("helix.settings.browser.data")
                    .accessibilityHint("Shows the option to clear the separate Helix browser profile.")
                    .confirmationDialog("Clear Helix Browser data?", isPresented: $confirmClear) {
                        Button("Clear Data", role: .destructive) { Task { await broker.clearProfile() } }
                    } message: {
                        Text("This closes all Helix tabs and removes their website data, including sign-ins. Your Chrome profile stays separate.")
                    }
                }
                .disabled(broker.clearing)
            }
        }
        SettingsGroup("Mac control") {
            HelixMacControlsPanel(access: access, canRestart: !service.stopped)
        }
        SettingsGroup("Chrome tabs") {
            HelixChromePanel(personal: personal)
        }
    }
}
