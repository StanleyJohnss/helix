import SwiftUI

struct ServersStatus: Decodable {
    struct Server: Decodable, Identifiable {
        enum State: String, Decodable {
            case signedIn = "signed_in", signedOut = "signed_out", required, expired, header, removed, unavailable
        }

        let name: String
        let host: String?
        let state: State
        /// A sign-in is stored, even if it no longer works.
        let saved: Bool
        var id: String { name }

        var canSignIn: Bool { [.signedOut, .required, .expired].contains(state) }

        var detail: String {
            let note = switch state {
            case .signedIn: "Signed in"
            case .signedOut: "Not signed in"
            case .required: "Sign-in needed"
            case .expired: "Sign in again to continue"
            case .header: "Uses the Authorization header in mcp.json"
            case .removed: "Off or removed in mcp.json"
            case .unavailable: "Check the address in mcp.json"
            }
            return [host, note].compactMap { $0 }.joined(separator: " · ")
        }
    }

    let servers: [Server]
    let warning: String?
}

/// Sign-in for the HTTP servers in the user's mcp.json. Hidden without any.
@MainActor
struct ServersPanel: View {
    @ObservedObject var session: SettingsSession<ServersStatus>

    var body: some View {
        if session.status?.servers.isEmpty == false || session.error != nil {
            SettingsGroup("MCP servers") {
                if let error = session.error { SettingsWarning(message: error) }
                if let warning = session.status?.warning { SettingsWarning(message: warning) }
                ForEach(session.status?.servers ?? []) { server in
                    SettingsRow(server.name, detail: detail(server)) { controls(server) }
                        .accessibilityElement(children: .contain)
                }
            }
        }
    }

    private func signingIn(_ server: ServersStatus.Server) -> Bool {
        session.pending == "login" && session.subject == server.name
    }

    private func detail(_ server: ServersStatus.Server) -> String {
        guard signingIn(server) else { return server.detail }
        return session.cancelling ? "Cancelling sign-in…" : "Continue in your browser."
    }

    @ViewBuilder private func controls(_ server: ServersStatus.Server) -> some View {
        if signingIn(server) {
            HStack(spacing: 10) {
                ProgressView().controlSize(.small)
                    .helixStatus("settings.server.pending." + server.id, session.cancelling ? "Cancelling sign-in" : "Signing in to " + server.name)
                Button("Cancel") { session.cancelLogin() }.disabled(session.cancelling)
                    .accessibilityIdentifier("helix.settings.server.cancel.\(server.id)")
                    .accessibilityLabel("Cancel sign-in to \(server.name)")
            }
        } else {
            HStack(spacing: 10) {
                if server.canSignIn {
                    Button("Sign In") { session.perform("login", ["server": server.name]) }
                        .accessibilityLabel("Sign in to \(server.name)")
                        .accessibilityIdentifier("helix.settings.server.in.\(server.id)")
                }
                if server.saved {
                    Button("Sign Out") { session.perform("logout", ["server": server.name]) }
                        .accessibilityLabel("Sign out of \(server.name)")
                        .accessibilityIdentifier("helix.settings.server.out.\(server.id)")
                }
            }
            .disabled(session.pending != nil)
        }
    }
}
