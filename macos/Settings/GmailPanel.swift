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

    /// Mirrors the Google scopes and actions the Gmail service allows per level.
    var abilities: [(title: String, detail: String, granted: Bool)] {
        [("Read", "Search and read messages, attachments, drafts and labels.", true),
         ("Write and send", "Create and edit drafts, send, reply and forward.", self != .readonly),
         ("Organize", "Manage labels, archive and move mail to Trash.", self == .modify)]
    }

    var note: String {
        switch self {
        case .readonly: "Helix can’t change or send anything."
        case .compose: "When you ask Helix to send, it sends without a second confirmation."
        case .modify: "When you ask Helix to send or trash, it does so without a second confirmation. It never deletes mail permanently."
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
    /// The last command from this panel was a sign-in, so an error belongs to it.
    @State private var signingIn = false

    private var bundledID: String {
        Bundle.main.object(forInfoDictionaryKey: "HelixGoogleClientID") as? String ?? ""
    }

    private var effectiveID: String {
        let entered = clientID.trimmingCharacters(in: .whitespacesAndNewlines)
        return entered.isEmpty ? bundledID : entered
    }

    private var granted: MailAccess? { status.access.flatMap(MailAccess.init) }
    private var access: MailAccess { selection ?? granted ?? .modify }

    private var connecting: Bool { session.pending == "login" }
    private var email: String? { status.connected ? status.account : nil }

    var body: some View {
        if let warning = status.warning {
            SettingsWarning(message: warning)
        } else if status.revoked == false {
            SettingsWarning(message: "Helix removed local credentials. Google hasn’t confirmed that access was revoked.")
        }
        if let fileError { SettingsWarning(message: fileError) }
        group("Account") {
            header
            if status.connected {
                Divider()
                accessChoice
                accessActions
            }
        }
        .preference(key: HelixUnsavedForm.self,
                    value: !clientID.isEmpty || !secret.isEmpty || !address.isEmpty || selection != nil && selection != granted)
        .onChange(of: status.access) {
            selection = nil
            address = ""
        }
        .onChange(of: status.configured) {
            clientID = ""
            secret = ""
            fileError = nil
        }
        if !status.connected {
            if !status.configured {
                if embedded { Divider() }
                setup
            }
            if embedded { Divider() }
            group(status.configured ? "Connect" : "Choose access and connect") {
                accessChoice
                signIn
            }
            if status.configured {
                if embedded { Divider() }
                savedClient
            }
        }
    }

    private var header: some View {
        HStack(spacing: 12) {
            ZStack {
                Circle().fill(Color.helixTint)
                if connecting {
                    ProgressView().controlSize(.small)
                } else {
                    Image(systemName: status.connected ? "checkmark" : failed ? "exclamationmark" : "envelope")
                        .font(.system(size: 15, weight: .semibold))
                        .foregroundStyle(status.connected ? Color.helixMint : failed ? .helixAmber : .helixMuted)
                }
            }
            .frame(width: 38, height: 38)
            .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 3) {
                Text(stateTitle)
                    .font(.system(size: 15, weight: .semibold))
                    .lineLimit(1).truncationMode(.middle)
                    .textSelection(.enabled).help(stateTitle)
                Text(stateDetail)
                    .accessibilityIdentifier("helix.settings.gmail.state")
                    .onChange(of: status.connected) { _, connected in
                        if connected { AccessibilityNotification.Announcement("Gmail connected.").post() }
                    }
                    .font(.callout).foregroundStyle(Color.helixMuted)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if let email { disconnect(email) }
        }
    }

    private var failed: Bool { signingIn && !status.connected && !connecting && session.error != nil }

    private var stateTitle: String {
        if connecting { return "Waiting for Google" }
        if status.connected { return status.account ?? "Gmail" }
        return failed ? "Sign-in didn’t finish" : "Not connected"
    }

    private var stateDetail: String {
        if connecting {
            return status.connected
                ? "Approve access in your browser. Your current connection stays active until Google confirms."
                : "Choose your account and approve access in your browser, then return here."
        }
        if status.connected { return granted.map { "Connected · \($0.label)" } ?? "Connected" }
        if failed { return "Gmail is still disconnected. See the message above, then try again." }
        return status.configured
            ? "Your Google client is saved. Sign in to connect one mailbox."
            : "Set up your own Google client once, then sign in. Helix connects one mailbox."
    }

    private var accessChoice: some View {
        VStack(alignment: .leading, spacing: 10) {
            SettingsRow("Access") {
                Picker("Gmail access", selection: Binding(get: { access }, set: { selection = $0 })) {
                    ForEach(MailAccess.allCases, id: \.self) { level in
                        Text(level.label).tag(level)
                    }
                }
                .labelsHidden()
                .accessibilityIdentifier("helix.settings.gmail.access")
                .accessibilityHint("Choose what Helix can do with this mailbox.")
            }
            ForEach(access.abilities, id: \.title) { ability in
                HStack(alignment: .firstTextBaseline, spacing: 10) {
                    Image(systemName: ability.granted ? "checkmark" : "minus")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(ability.granted ? Color.helixMint : .helixMuted)
                        .frame(width: 14)
                        .accessibilityLabel(ability.granted ? "Included" : "Not included")
                    VStack(alignment: .leading, spacing: 2) {
                        Text(ability.title).fontWeight(.medium)
                        Text(ability.detail).font(.callout).foregroundStyle(Color.helixMuted)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    .foregroundStyle(ability.granted ? Color.helixConversation : .helixMuted)
                }
                .accessibilityElement(children: .combine)
            }
            caption(access.note)
        }
    }

    @ViewBuilder private var accessActions: some View {
        if let granted, granted != access {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 12) {
                    caption("Access stays at “\(granted.label)” until Google confirms.")
                        .frame(minWidth: 220, maxWidth: .infinity, alignment: .leading)
                    updateButton
                }
                VStack(alignment: .leading, spacing: 8) {
                    caption("Access stays at “\(granted.label)” until Google confirms.")
                    updateButton
                }
            }
        } else {
            Button("Sign in again", action: connect).buttonStyle(.link)
        }
    }

    private var updateButton: some View {
        Button("Update access", action: connect).buttonStyle(.helixPrimary).fixedSize()
    }

    private var signIn: some View {
        VStack(alignment: .leading, spacing: 8) {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 12) {
                    addressField.frame(minWidth: 220)
                    connectButton
                }
                VStack(alignment: .leading, spacing: 10) {
                    addressField
                    connectButton
                }
            }
            caption("Google sign-in opens in your browser. Helix keeps the sign-in in your Keychain.")
        }
    }

    private var addressField: some View {
        TextField("Email address (optional)", text: $address)
            .textFieldStyle(.roundedBorder).autocorrectionDisabled()
            .help("If you enter an address, Helix will only connect that account.")
            .accessibilityIdentifier("helix.settings.gmail.address")
            .accessibilityLabel("Gmail address, optional")
    }

    private var connectButton: some View {
        Button("Connect Gmail", action: connect)
            .accessibilityIdentifier("helix.settings.gmail.connect")
            .accessibilityHint("Opens Google sign-in in your browser.")
            .buttonStyle(.helixPrimary).controlSize(.large).fixedSize()
            .disabled(!status.configured && effectiveID.isEmpty)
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
        signingIn = true
        session.perform("login", args)
    }

    private func disconnect(_ email: String) -> some View {
        Button("Disconnect…") { disconnecting = true }
            .accessibilityIdentifier("helix.settings.gmail.disconnect")
            .accessibilityHint("Asks before disconnecting Gmail.")
            .fixedSize()
            .confirmationDialog("Disconnect Gmail?", isPresented: $disconnecting) {
                Button("Disconnect", role: .destructive) {
                    signingIn = false
                    session.perform("logout", ["account": email])
                }
            } message: {
                Text("Helix will lose access to \(email). Scheduled tasks keep this address and can continue without Gmail. The desktop client stays in Keychain.")
            }
    }

    @ViewBuilder private var setup: some View {
        if bundledID.isEmpty {
            group("Create your Google client") { guide }
        } else {
            group("Google desktop client") {
                caption("This build includes a client, so you can connect right away.")
                DisclosureGroup("Use your own client") { guide.padding(.top, 10) }
            }
        }
    }

    private var guide: some View {
        VStack(alignment: .leading, spacing: 14) {
            step(1, "Create a project in [Google Cloud](https://console.cloud.google.com/) and enable the [Gmail API](https://console.cloud.google.com/apis/library/gmail.googleapis.com).")
            step(2, "In Google Auth Platform, set up the consent screen and audience. For an external app in testing, add your Gmail address as a test user.")
            step(3, "[Create an OAuth client](https://developers.google.com/workspace/guides/create-credentials) of type **Desktop app**. There’s no redirect URI to add.")
            step(4, "Import the downloaded JSON file, or enter the client ID and secret.")
            VStack(alignment: .leading, spacing: 12) {
                Button("Import JSON…") {
                    fileError = nil
                    pickingFile = true
                }
                .fileImporter(isPresented: $pickingFile, allowedContentTypes: [.json]) { result in
                    switch result {
                    case .success(let url):
                        signingIn = false
                        session.perform("config", ["path": url.path])
                    case .failure(let failure):
                        fileError = failure.localizedDescription
                    }
                }
                Grid(alignment: .leading, horizontalSpacing: 14, verticalSpacing: 10) {
                    GridRow {
                        Text("Client ID")
                        TextField(bundledID.isEmpty ? "…apps.googleusercontent.com" : "Included in this build", text: $clientID)
                            .accessibilityLabel("Client ID").autocorrectionDisabled()
                                .accessibilityIdentifier("helix.settings.gmail.clientID")
                    }
                    GridRow {
                        Text("Client secret")
                        SecureField("If required by your client", text: $secret)
                            .accessibilityLabel("Client secret")
                                .accessibilityIdentifier("helix.settings.gmail.clientSecret")
                    }
                }
                .textFieldStyle(.roundedBorder)
                caption("An imported file is saved in Keychain right away. Typed details are saved after you sign in.")
            }
            .padding(.leading, 31)
        }
    }

    private var savedClient: some View {
        group("Google desktop client") {
            DisclosureGroup("Saved client") {
                VStack(alignment: .leading, spacing: 10) {
                    Label("Saved in Keychain", systemImage: "key")
                    caption("Helix doesn’t show the client ID or secret again. To use a different client, remove this one first.")
                    Button("Remove client…") { forgetting = true }
                        .confirmationDialog("Remove the desktop client?", isPresented: $forgetting) {
                            Button("Remove client", role: .destructive) {
                                signingIn = false
                                session.perform("logout", ["forget": true])
                            }
                        } message: {
                            Text("Helix will remove the saved Google desktop client from Keychain.")
                        }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.top, 10)
            }
        }
    }

    private func caption(_ text: String) -> some View {
        Text(text).font(.callout).foregroundStyle(Color.helixMuted).lineSpacing(2)
            .fixedSize(horizontal: false, vertical: true)
    }

    private func step(_ number: Int, _ instruction: LocalizedStringKey) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Text("\(number)").font(.callout.weight(.medium)).foregroundStyle(Color.helixMuted)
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
