import SwiftUI
import UserNotifications

struct NoticesPanel: View {
    @ObservedObject private var notices = HelixNotices.shared
    @State private var failure: String?

    private let running = "Helix must be running, but its window can be closed."

    private var detail: String {
        switch notices.mode {
        case .all: "Questions and tasks over a minute that finish or fail while you use another app. \(running)"
        case .needed: "Only questions. \(running)"
        case .off: "The sidebar still marks questions and new results."
        }
    }

    var body: some View {
        SettingsGroup("Notifications") {
            SettingsRow("Notify me", detail: detail) {
                Picker("Notify me", selection: $notices.mode) {
                    ForEach(HelixNotices.Mode.allCases, id: \.self) { Text($0.title).tag($0) }
                }
                .labelsHidden()
                .accessibilityIdentifier("helix.settings.notifications")
                .accessibilityHint("Choose when Helix sends notifications.")
                .fixedSize()
            }
            if notices.mode != .off {
                switch notices.status {
                case .notDetermined: permission("macOS will ask for permission.", "Allow…")
                case .denied: permission("Notifications from Helix are turned off in macOS.", "Open System Settings…")
                default: EmptyView()
                }
            }
            if let failure { SettingsWarning(message: failure) }
        }
        .onAppear { notices.refresh() }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            notices.refresh()
        }
    }

    private func permission(_ detail: String, _ button: String) -> some View {
        SettingsRow("Permission needed", detail: detail) {
            Button(button) {
                failure = nil
                Task {
                    do { try await notices.allow() } catch { failure = error.localizedDescription }
                }
            }
            .accessibilityIdentifier("helix.settings.notifications.permission")
        }
    }
}
