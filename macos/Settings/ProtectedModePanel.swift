import SwiftUI

/// The service owns the setting. The toggle shows the last confirmed value
/// and changes only after the service accepts the write.
@MainActor
final class ProtectedModeSession: ObservableObject {
    @Published private(set) var enabled: Bool?
    @Published private(set) var pending = false
    @Published private(set) var error: String?
    private let transport: Transport

    init(_ transport: Transport) {
        self.transport = transport
    }

    func load() { request("protected.get", [:]) }

    func set(_ value: Bool) { request("protected.set", ["enabled": value]) }

    private func request(_ command: String, _ args: [String: Any]) {
        guard !pending else { return }
        error = nil
        pending = true
        Task {
            defer { pending = false }
            do {
                let response = try await transport.send(command, args)
                guard let reply = response as? [String: Any], let value = reply["enabled"] as? Bool else {
                    throw CocoaError(.coderReadCorrupt)
                }
                enabled = value
            } catch {
                self.error = error.localizedDescription
            }
        }
    }
}

@MainActor
struct ProtectedModePanel: View {
    @ObservedObject var session: ProtectedModeSession

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            SettingsRow("Protected mode",
                        detail: "Protected mode turns off web search, MCP, Gmail, Mac control and scheduling until permissions land.") {
                if let enabled = session.enabled {
                    Toggle("Protected mode", isOn: Binding(get: { enabled }, set: { session.set($0) }))
                        .labelsHidden()
                        .disabled(session.pending)
                } else if session.pending {
                    ProgressView().controlSize(.small)
                }
            }
            if let error = session.error {
                SettingsWarning(message: error)
                if session.enabled == nil {
                    Button("Try again") { session.load() }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
