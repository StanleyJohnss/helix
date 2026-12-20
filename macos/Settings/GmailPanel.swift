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
        case .readonly: "Search and read messages and attachments."
        case .compose: "Read mail, manage drafts and send messages at your request."
        case .modify: "Read and send mail, manage drafts and labels, archive messages and move them to Trash."
        }
    }
}

@MainActor
struct GmailPanel: View {
    @ObservedObject var session: SettingsSession<MailStatus>
    let status: MailStatus
    var embedded = false
    @State private var selection: MailAccess?
    @State private var address = ""
    @State private var clientID = ""
    @State private var secret = ""
    @State private var pickingFile = false
    @State private var fileError: String?
    @State private var disconnecting = false
    @State private var forgetting = false

    private var bundledID: String {
        Bundle.main.object(forInfoDictionaryKey: "HelixGoogleClientID") as? String ?? ""
    }

    private var effectiveID: String {
        let entered = clientID.trimmingCharacters(in: .whitespacesAndNewlines)
        return entered.isEmpty ? bundledID : entered
    }

    private var clientHint: String {
        bundledID.isEmpty
            ? "Enter your Google Cloud details or import a JSON file. Helix saves the client in Keychain."
            : "Use the included client or enter a different one. Helix saves your choice in Keychain."
    }

    private var granted: MailAccess? { status.access.flatMap(MailAccess.init) }
    private var access: MailAccess { selection ?? granted ?? .modify }

    var body: some View {
        if let warning = status.warning {
            SettingsWarning(message: warning)
        } else if status.revoked == false {
            SettingsWarning(message: "Helix removed local credentials. Google hasn’t confirmed that access was revoked.")
        }
        if let fileError { SettingsWarning(message: fileError) }
        if !status.configured { credentials }
        account
            .onChange(of: status.access) {
                selection = nil
                address = ""
            }
            .onChange(of: status.configured) {
                clientID = ""
                secret = ""
                fileError = nil
            }
        if status.configured && !status.connected { savedClient }
    }

    private var account: some View {
        group(status.connected ? "Connected account" : "Account") {
            if status.connected, let email = status.account {
                HStack(spacing: 12) {
                    Label(email, systemImage: "envelope")
                        .lineLimit(1).truncationMode(.middle).textSelection(.enabled)
                        .help(email)
                    Spacer(minLength: 0)
                    disconnect(email)
                }
                Divider()
            }
            SettingsRow("Access", detail: access.detail) {
                Picker("Gmail access", selection: Binding(get: { access }, set: { selection = $0 })) {
                    ForEach(MailAccess.allCases, id: \.self) { level in
                        Text(level.label).tag(level)
                    }
                }
                .labelsHidden()
            }
            if status.connected {
                if let granted, granted != access {
                    HStack(spacing: 12) {
                        Text("Access stays at “\(granted.label)” until you confirm the change with Google.")
                            .font(.callout).foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 0)
                        Button("Update access", action: connect).buttonStyle(.borderedProminent).fixedSize()
                    }
                } else {
                    Button("Sign in again", action: connect).buttonStyle(.link)
                }
            } else {
                HStack(spacing: 12) {
                    TextField("Email address (optional)", text: $address)
                        .textFieldStyle(.roundedBorder).autocorrectionDisabled()
                        .help("If you enter an address, Helix will only connect that account.")
                    Button("Connect Gmail", action: connect)
                        .buttonStyle(.borderedProminent).fixedSize()
                        .disabled(!status.configured && effectiveID.isEmpty)
                }
            }
        }
    }

    private func connect() {
        var args = ["access": access.rawValue]
        let expected = status.account ?? address.trimmingCharacters(in: .whitespacesAndNewlines)
        if !expected.isEmpty { args["account"] = expected }
        if !status.configured {
            args["client_id"] = effectiveID
            if !secret.isEmpty { args["client_secret"] = secret }
        }
        fileError = nil
        session.perform("login", args)
    }

    private func disconnect(_ email: String) -> some View {
        Button("Disconnect…") { disconnecting = true }
            .fixedSize()
            .confirmationDialog("Disconnect Gmail?", isPresented: $disconnecting) {
                Button("Disconnect", role: .destructive) {
                    session.perform("logout", ["account": email])
                }
            } message: {
                Text("Helix will lose access to \(email). Scheduled tasks keep this address and can continue without Gmail. The desktop client stays in Keychain.")
            }
    }

    private var credentials: some View {
        group("Google desktop client") {
            SettingsRow("OAuth credentials", detail: clientHint) {
                Button("Import JSON…") {
                    fileError = nil
                    pickingFile = true
                }
                .fileImporter(isPresented: $pickingFile, allowedContentTypes: [.json]) { result in
                    switch result {
                    case .success(let url):
                        session.perform("config", ["path": url.path])
                    case .failure(let failure):
                        fileError = failure.localizedDescription
                    }
                }
            }
            Grid(alignment: .leading, horizontalSpacing: 14, verticalSpacing: 10) {
                GridRow {
                    Text("Client ID")
                    TextField(bundledID.isEmpty ? "…apps.googleusercontent.com" : "Included in this build", text: $clientID)
                        .accessibilityLabel("Client ID").autocorrectionDisabled()
                }
                GridRow {
                    Text("Client secret")
                    SecureField("If required by your client", text: $secret)
                        .accessibilityLabel("Client secret")
                }
            }
            .textFieldStyle(.roundedBorder)
            DisclosureGroup("How to create a desktop client") {
                VStack(alignment: .leading, spacing: 10) {
                    step(1, "Enable the [Gmail API](https://console.cloud.google.com/apis/library/gmail.googleapis.com) in a separate Google Cloud project.")
                    step(2, "Set up the OAuth consent screen. If your app is in testing, add yourself as a test user.")
                    step(3, "[Create an OAuth client](https://developers.google.com/workspace/guides/create-credentials) for a Desktop app. Copy its details or download the JSON file.")
                }
                .padding(.top, 8)
            }
        }
    }

    private var savedClient: some View {
        group("Google desktop client") {
            HStack {
                Label("Saved in Keychain", systemImage: "key")
                Spacer()
                Button("Remove client…") { forgetting = true }
                    .confirmationDialog("Remove the desktop client?", isPresented: $forgetting) {
                        Button("Remove client", role: .destructive) {
                            session.perform("logout", ["forget": true])
                        }
                    } message: {
                        Text("Helix will remove the saved Google desktop client from Keychain.")
                    }
            }
        }
    }

    private func step(_ number: Int, _ instruction: LocalizedStringKey) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Text("\(number)").font(.callout.weight(.medium)).foregroundStyle(.secondary)
                .frame(width: 21, height: 21)
                .background(Color.helixTint, in: Circle())
            Text(instruction).lineSpacing(2).fixedSize(horizontal: false, vertical: true)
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
