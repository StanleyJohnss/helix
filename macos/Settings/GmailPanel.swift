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
        case .compose: "Read mail and manage drafts. Astra can send mail at your request without a second confirmation."
        case .modify: "Read mail, manage drafts and labels, and archive messages. At your request, Astra can send messages or move them to Trash without a second confirmation."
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

    @ViewBuilder private func connection(_ account: String) -> some View {
        group("Connected account") {
            HStack(spacing: 12) {
                Label(account, systemImage: "envelope")
                    .textSelection(.enabled)
                Spacer(minLength: 0)
                Button("Disconnect…") { disconnecting = true }
                    .fixedSize()
                    .confirmationDialog("Disconnect Gmail?", isPresented: $disconnecting) {
                        Button("Disconnect", role: .destructive) {
                            session.perform("logout", ["account": account])
                        }
                    } message: {
                        Text("Helix will lose access to \(account). Scheduled tasks can continue without this mailbox. Your Google desktop client will stay in Keychain.")
                    }
            }
            if let level = status.access.flatMap(MailAccess.init) {
                Divider()
                VStack(alignment: .leading, spacing: 5) {
                    Text(level.label).fontWeight(.medium)
                    Text(level.detail).font(.callout).foregroundStyle(.secondary)
                }
            }
        }
        Text("Disconnect to change accounts or access. Schedules linked to this address won’t switch to another mailbox.")
            .font(.callout).foregroundStyle(.secondary)
    }

    private var signIn: some View {
        group("Connect your account") {
            SettingsRow("Access", detail: access.detail) {
                Picker("Gmail access", selection: $access) {
                    ForEach(MailAccess.allCases, id: \.self) { permission in
                        Text(permission.label).tag(permission)
                    }
                }
                .labelsHidden()
            }
            Divider()
            TextField("Require a specific email address (optional)", text: $address)
                .textFieldStyle(.roundedBorder)
                .autocorrectionDisabled()
            HStack(spacing: 16) {
                Text("Once connected, Astra can use this mailbox in chats and scheduled tasks.")
                    .font(.callout).foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Button("Connect Gmail") {
                    var args = ["access": access.rawValue]
                    let expected = address.trimmingCharacters(in: .whitespacesAndNewlines)
                    if !expected.isEmpty { args["account"] = expected }
                    session.perform("login", args)
                }
                .buttonStyle(.borderedProminent)
                .fixedSize()
            }
        }
    }

    @ViewBuilder private var setup: some View {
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
                SettingsRow("OAuth credentials", detail: "Choose your Google Cloud client file. Helix saves it in Keychain.") {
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
                }
                if embedded {
                    DisclosureGroup("How to get the file") { instructions.padding(.top, 8) }
                }
            }
        }
        if !embedded && !status.configured {
            VStack(alignment: .leading, spacing: 14) {
                Text("How to get the file").font(.headline).accessibilityAddTraits(.isHeader)
                instructions
            }
        }
    }

    private var instructions: some View {
        VStack(alignment: .leading, spacing: 12) {
            step(1, "Enable the Gmail API in a separate [Google Cloud](https://console.cloud.google.com/) project.")
            step(2, "Configure the OAuth consent screen. If your app is in testing, add yourself as a test user.")
            step(3, "[Create an OAuth client](https://developers.google.com/workspace/guides/create-credentials) for a Desktop app and download its JSON file.")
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
