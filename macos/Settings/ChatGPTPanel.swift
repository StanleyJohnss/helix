import SwiftUI

struct PlanStatus: Decodable {
    struct Capabilities: Decodable {
        let web_search: String?
    }

    struct Account: Decodable, Identifiable {
        let id: String
        let display_name: String?
        let connected: Bool
        let pending_removal: Bool?
    }

    struct Model: Decodable {
        let display_name: String
    }

    let connected, plan_enabled, usage_limited: Bool
    let pending_removal: Bool?
    let account, display_name, model, notice: String?
    let accounts: [Account]
    let models: [Model]?
    let persistent_available: Bool?
    let capabilities: Capabilities?
    let usage_resets_at: Int64?

    var canShowUsage: Bool {
        connected && pending_removal != true && (plan_enabled || usage_limited)
    }

    var reset: Date? {
        guard usage_limited, let usage_resets_at, usage_resets_at > 0 else { return nil }
        let date = Date(timeIntervalSince1970: TimeInterval(usage_resets_at))
        return date < .distantFuture ? date : nil
    }

    var availabilityIssue: (title: String, detail: String)? {
        guard model != nil else {
            return ("Astra is unavailable", models?.isEmpty == false
                ? "Choose another model in the chat." : "Check this account’s model access.")
        }
        switch (persistent_available == false, capabilities?.web_search == "Unavailable") {
        case (true, true):
            return ("Astra can’t use Persistent or web search", "Choose a fixed effort to continue without search.")
        case (true, false):
            return ("Persistent is unavailable for Astra", "Choose a fixed effort to continue.")
        case (false, true):
            return ("Web search is unavailable for Astra", "You can still chat without web search.")
        default:
            return nil
        }
    }

    var modelSummary: String {
        guard let models, !models.isEmpty else { return "ChatGPT plan" }
        return models.count == 1 ? HelixFormat.modelName(models[0].display_name) : "\(models.count) models available"
    }

    @MainActor var accountName: String? {
        account.map { displayName($0, profile: display_name) }
    }

    @MainActor func displayName(_ id: String, profile: String?) -> String {
        HelixAccountNames.shared.name(id, profile: profile, accounts: accounts.map { ($0.id, $0.display_name) })
    }
}

@MainActor
struct ChatGPTPanel: View {
    @ObservedObject var session: SettingsSession<PlanStatus>
    let status: PlanStatus
    var provider: HelixObject = [:]
    @State private var showSignOut = false
    @ObservedObject private var names = HelixAccountNames.shared

    var body: some View {
        if let notice = status.notice, !notice.isEmpty, !status.usage_limited {
            SettingsWarning(message: notice)
        }
        SettingsGroup("Account") {
            if let id = status.account, status.pending_removal == true {
                SettingsRow(status.accountName ?? "ChatGPT", detail: "Sign-out pending") {
                    finishSignOut(id)
                }
            } else if let id = status.account, status.connected {
                accountRow(id)
                if HelixAccountNames.profile(status.display_name) == nil, UUID(uuidString: id) != nil {
                    Divider()
                    AccountNameEditor(account: id).id(id)
                }
                if !status.plan_enabled, !status.usage_limited {
                    Divider()
                    if status.notice?.isEmpty != false {
                        Text("Sign in again to allow Helix to use your ChatGPT plan.")
                    }
                    login(id)
                }
            } else {
                if let name = status.accountName {
                    Text(name).fontWeight(.medium)
                }
                Text("Sign in to use your ChatGPT plan or credits.")
                login(status.account)
            }
            if !status.accounts.isEmpty {
                Divider()
                let canSwitch = status.accounts.contains { $0.id != status.account }
                DisclosureGroup(canSwitch ? "Manage accounts" : "Add another account") { accounts }
                    .accessibilityIdentifier("helix.settings.provider.accounts")
            }
        }
        .onChange(of: status.connected) { _, connected in
            if connected { AccessibilityNotification.Announcement("Signed in to ChatGPT.").post() }
        }
        if let id = status.account {
            // Usually empty, so it must not add a second gap below the plan.
            VStack(alignment: .leading, spacing: 0) {
                if status.canShowUsage {
                    plan(id)
                }
                HelixLegacyUsageRemoval(account: id)
            }
        }
    }

    private func accountRow(_ id: String) -> some View {
        let name = status.accountName ?? "ChatGPT"
        return HStack(spacing: 12) {
            Text(verbatim: String(name.prefix(1)).uppercased())
                .font(.system(size: 17, weight: .medium))
                .frame(width: 38, height: 38)
                .background(Color.helixTint, in: Circle())
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 3) {
                Text(name).font(.system(size: 15, weight: .semibold))
                    .lineLimit(2).truncationMode(.middle)
                    .textSelection(.enabled).help(name)
                Text("Signed in").font(.callout).foregroundStyle(.secondary)
                    .accessibilityIdentifier("helix.settings.provider.state")
            }
            Spacer(minLength: 0)
            Button("Sign out…") { showSignOut = true }
                .accessibilityIdentifier("helix.settings.provider.signOut")
                .accessibilityHint("Reviews what happens to active tasks before signing out.")
                .fixedSize()
                .confirmationDialog("Sign out of ChatGPT?", isPresented: $showSignOut) {
                    Button("Sign out", role: .destructive) {
                        session.perform("logout", ["account": id])
                    }
                } message: {
                    Text("Helix will cancel active tasks for this account. Schedules will wait for it to reconnect. Helix will clear its separate Usage sign-in. Your chats stay on this Mac.")
                }
        }
    }

    private func plan(_ id: String) -> some View {
        SettingsGroup("Plan and usage") {
            if status.usage_limited {
                let message = status.reset.map { "Requests are paused until " +
                    $0.formatted(date: .abbreviated, time: .shortened) + "." }
                SettingsWarning(message: message ?? "Requests are paused. Check your ChatGPT limit before resuming.")
                ViewThatFits(in: .horizontal) {
                    HStack { usageActions(id) }
                    VStack(alignment: .leading) { usageActions(id) }
                }
            } else {
                SettingsRow(status.modelSummary,
                            detail: "Requests use your ChatGPT plan or credits.") {
                    Button(action: HelixFormat.manageUsage) {
                        HStack(spacing: 5) {
                            Text("Manage usage")
                            Image(systemName: "arrow.up.right").font(.caption).accessibilityHidden(true)
                        }
                    }
                    .help("Open ChatGPT Usage in your default browser.")
                    .accessibilityIdentifier("helix.settings.provider.usage")
                }
                if provider.string("account") == id { HelixPlanLimits(provider: provider) }
                if let issue = status.availabilityIssue {
                    Divider()
                    SettingsRow(issue.title, detail: issue.detail) { checkAgain(id) }
                }
            }
            Divider()
            HelixUsageConnection(account: id, name: status.accountName ?? "ChatGPT")
        }
        .id(id)
        .task(id: status.reset) {
            // Settings has its own status snapshot. Read the local service
            // once at reset without sending a model request or resuming early.
            guard let reset = status.reset else { return }
            do {
                while reset.timeIntervalSinceNow > 0 {
                    try await Task.sleep(for: .seconds(reset.timeIntervalSinceNow))
                }
            } catch { return }
            guard !Task.isCancelled, session.status?.account == id, session.status?.reset == reset else { return }
            session.perform("status")
        }
    }

    @ViewBuilder private func usageActions(_ id: String) -> some View {
        Button("Manage usage", action: HelixFormat.manageUsage).buttonStyle(.helixPrimary)
            .accessibilityIdentifier("helix.settings.provider.usage")
            .accessibilityHint("Opens ChatGPT Usage in your default browser.")
        checkAgain(id)
        Button("Resume requests") { session.perform("resume", ["account": id]) }
            .accessibilityIdentifier("helix.settings.provider.resume")
    }

    private func checkAgain(_ id: String) -> some View {
        Button("Check again") { session.perform("models", ["account": id]) }
            .accessibilityIdentifier("helix.settings.provider.refresh")
    }

    private var accounts: some View {
        VStack(alignment: .leading, spacing: 14) {
            ForEach(status.accounts.filter { $0.id != status.account }) { account in
                SettingsRow(status.displayName(account.id, profile: account.display_name)) {
                    if account.pending_removal == true {
                        finishSignOut(account.id)
                    } else if account.connected {
                        Button("Use account") { session.perform("select", ["account": account.id]) }
                            .accessibilityIdentifier("helix.settings.provider.use." + account.id)
                            .accessibilityLabel("Use " + status.displayName(account.id, profile: account.display_name))
                    } else {
                        login(account.id)
                    }
                }
                Divider()
            }
            Text("To add an account, select it in your browser.").foregroundStyle(.secondary)
            login(nil)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.top, 10)
    }

    private func login(_ account: String?) -> some View {
        Button("Continue with ChatGPT") {
            session.perform("login", account.map { ["account": $0] } ?? [:])
        }
        .buttonStyle(.helixPrimary)
        .controlSize(.large)
        .accessibilityIdentifier("helix.settings.provider.login." + (account ?? "new"))
        .accessibilityHint("Opens the ChatGPT sign-in page in your browser.")
    }

    private func finishSignOut(_ id: String) -> some View {
        Button("Finish sign-out") { session.perform("logout", ["account": id]) }
            .help("Retry removing credentials from Keychain.")
            .accessibilityIdentifier("helix.settings.provider.finishSignOut.\(id)")
    }
}
