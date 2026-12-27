import SwiftUI

/// A switch that the service owns. The toggle shows the last confirmed value
/// and changes only after the service accepts the write.
@MainActor
final class ServiceSwitch: ObservableObject {
    @Published private(set) var enabled: Bool?
    @Published private(set) var pending = false
    @Published private(set) var error: String?
    fileprivate let prefix: String
    private let transport: Transport
    private let onSet: () -> Void

    init(_ name: String, _ transport: Transport, onSet: @escaping () -> Void = {}) {
        prefix = name + "."
        self.transport = transport
        self.onSet = onSet
    }

    func load() { request("get", [:]) }

    func set(_ value: Bool) { request("set", ["enabled": value]) }

    private func request(_ command: String, _ args: [String: Any]) {
        guard !pending else { return }
        error = nil
        pending = true
        Task {
            defer { pending = false }
            do {
                let response = try await transport.send(prefix + command, args)
                guard let reply = response as? [String: Any], let value = reply["enabled"] as? Bool else {
                    throw CocoaError(.coderReadCorrupt)
                }
                enabled = value
                if !args.isEmpty { onSet() }
            } catch {
                self.error = error.localizedDescription
            }
        }
    }
}

@MainActor
struct ServiceSwitchPanel: View {
    let title: String
    let detail: String
    let hint: String
    @ObservedObject var session: ServiceSwitch

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            SettingsRow(title, detail: detail) {
                if let enabled = session.enabled {
                    Toggle(title, isOn: Binding(get: { enabled }, set: { session.set($0) }))
                        .labelsHidden()
                        .accessibilityIdentifier("helix.settings." + session.prefix + "toggle")
                        .accessibilityLabel(title)
                        .accessibilityHint(hint)
                        .toggleStyle(.switch)
                        .disabled(session.pending)
                } else if session.pending {
                    ProgressView().controlSize(.small).helixStatus("settings." + session.prefix + "loading", "Checking " + title)
                }
            }
            if let error = session.error {
                SettingsWarning(message: error)
                if session.enabled == nil {
                    Button("Try again") { session.load() }
                        .accessibilityIdentifier("helix.settings." + session.prefix + "retry")
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
