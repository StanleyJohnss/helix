import AppKit
import SwiftUI

struct PlanStatus: Decodable {
    struct Account: Decodable, Identifiable {
        let id: String
        let label: String
        let connected: Bool
        let pending_removal: Bool?
    }

    let connected, plan_enabled, usage_limited: Bool
    let pending_removal: Bool?
    let account, label, model, notice: String?
    let accounts: [Account]
    let persistent_available: Bool?

    var accountName: String? {
        guard let account, let label else { return label }
        return displayName(label, id: account)
    }

    // Show the registration suffix only when an email alone is ambiguous.
    func displayName(_ label: String, id: String) -> String {
        let suffix = " · " + id.prefix(8)
        guard label.hasSuffix(suffix) else { return label }
        let email = String(label.dropLast(suffix.count))
        guard !email.isEmpty, !accounts.contains(where: {
            $0.id != id && $0.label.lowercased().hasPrefix(email.lowercased() + " · ")
        }) else { return label }
        return email
    }
}

@MainActor
struct ChatGPTPanel: View {
    @ObservedObject var session: SettingsSession<PlanStatus>
    let status: PlanStatus
    @State private var showSignOut = false
    private let usageURL = URL(string: "https://chatgpt.com/settings/usage")!

    var body: some View {
        if let notice = status.notice, !notice.isEmpty, !status.usage_limited {
            SettingsWarning(message: notice)
        }
        SettingsGroup(status.connected || status.pending_removal == true ? "Account" : "Use your ChatGPT plan") {
            if let id = status.account, status.pending_removal == true {
                Text(status.accountName ?? "ChatGPT")
                finishSignOut(id)
            } else if let id = status.account, status.connected {
                accountRow(id)
                if status.usage_limited {
                    SettingsWarning(message: "Requests are paused. Check your ChatGPT limit before resuming.")
                    HStack {
                        Button("Manage usage", action: manageUsage).buttonStyle(.borderedProminent)
                        Button("Resume requests") { session.perform("resume", ["account": id]) }
                    }
                } else if !status.plan_enabled {
                    if status.notice == nil {
                        Text("Allow Helix to use your ChatGPT plan to start chatting.")
                    }
                    login(id)
                } else {
                    Button("Manage usage", action: manageUsage).buttonStyle(.link)
                    if status.model == nil || status.persistent_available == false {
                        Divider()
                        HStack {
                            Text(status.model == nil ? "Astra is unavailable for this account." : "Persistent is unavailable. You can use Local continuation.")
                                .foregroundStyle(.secondary)
                            Spacer()
                            Button("Check again") { session.perform("models", ["account": id]) }
                        }
                    }
                }
            } else {
                if let label = status.accountName { Text(label).fontWeight(.medium) }
                Text("Astra uses your ChatGPT plan or credits.")
                login(status.account)
            }
            if !status.accounts.isEmpty {
                Divider()
                DisclosureGroup("Manage accounts") { accounts }
            }
        }
        if let id = status.account { HelixLegacyUsageRemoval(account: id) }
    }

    private func accountRow(_ id: String) -> some View {
        HStack {
            Label(status.accountName ?? "ChatGPT", systemImage: "person.crop.circle").textSelection(.enabled)
            Spacer()
            Button("Sign out…") { showSignOut = true }
                .confirmationDialog("Sign out of ChatGPT?", isPresented: $showSignOut) {
                    Button("Sign out", role: .destructive) {
                        session.perform("logout", ["account": id])
                    }
                } message: {
                    Text("Helix will cancel active tasks for this account. Schedules will wait for it to reconnect. Your chats stay on this Mac.")
                }
        }
    }

    private var accounts: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(status.accounts) { account in
                HStack {
                    Text(status.displayName(account.label, id: account.id))
                    Spacer()
                    if account.id == status.account {
                        Text(status.connected ? "Selected" : "Signed out").foregroundStyle(.secondary)
                    } else if account.pending_removal == true {
                        finishSignOut(account.id)
                    } else if account.connected {
                        Button("Use account") { session.perform("select", ["account": account.id]) }
                    } else {
                        login(account.id)
                    }
                }
            }
            Text("To add another account, choose it in your browser.").foregroundStyle(.secondary)
            login(nil)
        }.padding(.top, 8)
    }

    private func manageUsage() {
        NSWorkspace.shared.open(usageURL)
    }

    private func login(_ account: String?) -> some View {
        Button("Continue with ChatGPT") {
            session.perform("login", account.map { ["account": $0] } ?? [:])
        }
        .buttonStyle(.borderedProminent)
        .controlSize(.large)
    }

    private func finishSignOut(_ id: String) -> some View {
        Button("Finish sign-out") { session.perform("logout", ["account": id]) }
            .help("Retry removing credentials from Keychain.")
    }
}
