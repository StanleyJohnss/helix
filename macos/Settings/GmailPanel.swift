import SwiftUI
import UniformTypeIdentifiers

struct MailStatus: Decodable {
    let configured, connected: Bool
    let account, access, warning: String?
    let revoked: Bool?
}

private enum MailAccess: String, CaseIterable {
    case readonly, compose, modify

    var label: String {
        switch self {
        case .readonly: "Read only"
        case .compose: "Drafts and sending"
        case .modify: "Manage mail"
        }
    }

    var detail: String {
        switch self {
        case .readonly: "Search and read mail, including attachments."
        case .compose: "Read mail and manage drafts. Google includes permission to send mail with draft access."
        case .modify: "Read mail, manage drafts, send messages, apply labels, archive and move mail to Trash."
        }
    }
}

@MainActor
struct GmailPanel: View {
    @ObservedObject var session: SettingsSession<MailStatus>
    let status: MailStatus
    var embedded = false
    @State private var access = MailAccess.readonly
    @State private var address = ""
    @State private var pickingFile = false
    @State private var fileError: String?
    @State private var disconnecting = false
    @State private var forgetting = false

    var body: some View {
        if let warning = status.warning {
            SettingsWarning(message: warning)
        } else if status.revoked == false {
            SettingsWarning(message: "Helix removed local credentials. Google hasn’t confirmed that access was revoked.")
        }
        if let fileError { SettingsWarning(message: fileError) }
        if status.connected, let account = status.account {
            connection(account)
        } else {
            if status.configured { signIn }
            setup
        }
    }

    private func connection(_ account: String) -> some View {
        group("Connected account") {
            HStack {
                Label(account, systemImage: "envelope").textSelection(.enabled)
                Spacer()
                Button("Disconnect…") { disconnecting = true }
                    .confirmationDialog("Disconnect Gmail?", isPresented: $disconnecting) {
                        Button("Disconnect", role: .destructive) {
                            session.perform("logout", ["account": account])
                        }
                    } message: {
                        Text("Helix will cancel active tasks using \(account). Scheduled tasks will wait for it to reconnect. Your desktop client will stay in Keychain.")
                    }
            }
            Divider()
            if let level = status.access.flatMap(MailAccess.init) {
                Text(level.label).fontWeight(.medium)
                Text(level.detail)
            }
            Text("Disconnect to change accounts or access. Schedules stay linked to this account.")
                .foregroundStyle(.secondary)
        }
    }

    private var signIn: some View {
        group("Connect your account") {
            Picker("Access", selection: $access) {
                ForEach(MailAccess.allCases, id: \.self) { permission in
                    Text(permission.label).tag(permission)
                }
            }
            Text(access.detail)
            TextField("Require a specific email address (optional)", text: $address)
                .textFieldStyle(.roundedBorder)
                .autocorrectionDisabled()
            Text("Sign in through your browser. Choose Gmail in a chat or schedule to grant it access.")
                .foregroundStyle(.secondary)
            Button("Connect Gmail") {
                var args = ["access": access.rawValue]
                let expected = address.trimmingCharacters(in: .whitespacesAndNewlines)
                if !expected.isEmpty { args["account"] = expected }
                session.perform("login", args)
            }
            .buttonStyle(.borderedProminent)
        }
    }

    private var setup: some View {
        group("Google desktop client") {
            if status.configured {
                HStack {
                    Label("Saved in Keychain", systemImage: "key")
                    Spacer()
                    Button("Remove client…") { forgetting = true }
                        .confirmationDialog("Remove the desktop client?", isPresented: $forgetting) {
                            Button("Remove client", role: .destructive) {
                                session.perform("logout", ["forget": true])
                            }
                        } message: {
                            Text("You’ll need the Google Cloud JSON file to connect Gmail again.")
                        }
                }
            } else {
                Text("To connect Gmail, choose your Google Cloud client file. Helix saves it in Keychain.")
                Button("Choose JSON file…") {
                    fileError = nil
                    pickingFile = true
                }
                .buttonStyle(.borderedProminent)
                .fileImporter(isPresented: $pickingFile, allowedContentTypes: [.json]) { result in
                    switch result {
                    case .success(let url):
                        session.perform("config", ["path": url.path])
                    case .failure(let failure):
                        fileError = failure.localizedDescription
                    }
                }
                DisclosureGroup("How to get the file") {
                    VStack(alignment: .leading, spacing: 10) {
                        Text("Enable the Gmail API in a separate Google Cloud project. Configure the OAuth consent screen and add yourself as a test user if needed.")
                        Text("Create an OAuth client for a Desktop app and download its JSON file.")
                        HStack {
                            Link("Open Google Cloud", destination: URL(string: "https://console.cloud.google.com/")!)
                            Divider().frame(height: 14)
                            Link("Create credentials", destination: URL(string: "https://developers.google.com/workspace/guides/create-credentials")!)
                        }
                    }
                    .padding(.top, 6)
                }
            }
        }
    }

    @ViewBuilder private func group<Content: View>(_ title: String, @ViewBuilder content: @escaping () -> Content) -> some View {
        if embedded {
            VStack(alignment: .leading, spacing: 10, content: content)
        } else {
            SettingsGroup(title, content: content)
        }
    }
}
