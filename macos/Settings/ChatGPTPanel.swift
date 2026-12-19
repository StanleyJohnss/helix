import SwiftUI

struct PlanStatus: Decodable {
    struct Account: Decodable, Identifiable {
        let id: String
        let label: String
        let connected: Bool
        let pending_removal: Bool?
    }

    struct Model: Decodable {
        let slug: String
        let display_name: String
    }

    struct Usage: Decodable {
        let requests, input_tokens, output_tokens, cached_tokens: Int
        let cache_ratio: Double?
        let missing_usage, missing_cached_tokens: Int
        let missing_input_tokens, missing_output_tokens: Int?
    }

    let connected, plan_enabled, usage_limited: Bool
    let pending_removal: Bool?
    let account, label, model, notice: String?
    let accounts: [Account]
    let models: [Model]
    let capabilities: [String: String]
    let usage: Usage?
}

@MainActor
struct ChatGPTPanel: View {
    @ObservedObject var session: SettingsSession<PlanStatus>
    let status: PlanStatus
    @State private var showSignOut = false
    @Environment(\.openURL) private var openURL
    private let usageURL = URL(string: "https://chatgpt.com/settings/usage")!

    var body: some View {
        if let warning = status.notice, !warning.isEmpty, !status.usage_limited {
            SettingsWarning(message: warning)
        }
        if status.usage_limited, let id = status.account {
            SettingsGroup("Usage limit reached") {
                Text("Review the limit for your plan or Helix in ChatGPT settings.")
                HStack {
                    Button("Manage usage") { openURL(usageURL) }.buttonStyle(.borderedProminent)
                    Button("Resume requests") { session.perform("resume", ["account": id]) }
                        .help("Allow requests for this account after the limit changes.")
                }
            }
        }
        SettingsGroup(status.connected || status.pending_removal == true ? "Account" : "Use your ChatGPT plan") {
            if let id = status.account, status.pending_removal == true {
                Text(status.label ?? "ChatGPT")
                finishSignOut(id)
            } else if let id = status.account, status.connected {
                HStack {
                    Label(status.label ?? "ChatGPT", systemImage: "person.crop.circle")
                        .textSelection(.enabled)
                    Spacer()
                    Button("Sign out…") { showSignOut = true }
                        .confirmationDialog("Sign out of ChatGPT?", isPresented: $showSignOut) {
                            Button("Sign out", role: .destructive) {
                                signOut(id)
                            }
                        } message: {
                            Text("Helix will cancel active tasks for this account and clear its Usage web sign-in. Scheduled tasks will wait for it to reconnect. Your chats will stay on this Mac.")
                        }
                }
                if !status.plan_enabled {
                    if status.notice == nil {
                        SettingsWarning(message: "Allow Helix to use your ChatGPT plan to start chatting.")
                    }
                    login(id)
                }
            } else {
                if let label = status.label { Text(label).fontWeight(.medium) }
                Text("Eligible requests use your ChatGPT plan or credits. Helix can’t read your ChatGPT conversations.")
                login(status.account)
            }
            if !status.accounts.isEmpty {
                DisclosureGroup("Manage accounts") {
                    VStack(alignment: .leading, spacing: 10) {
                        ForEach(status.accounts) { account in
                            HStack {
                                Text(account.label)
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
                        Text("To add another account, sign in with a different profile in your browser.")
                            .foregroundStyle(.secondary)
                        login(nil)
                    }
                    .padding(.top, 8)
                }
            }
        }
        if let id = status.account, status.connected, status.plan_enabled {
            catalog(id)
            usage
        }
    }

    private func login(_ account: String?) -> some View {
        Button("Continue with ChatGPT") {
            session.perform("login", account.map { ["account": $0] } ?? [:])
        }
        .buttonStyle(.borderedProminent)
        .controlSize(.large)
    }

    private func finishSignOut(_ id: String) -> some View {
        Button("Finish sign-out") { signOut(id) }
            .help("Retry removing credentials from Keychain.")
    }

    private func signOut(_ id: String) {
        HelixUsageWindow.shared.clearWebSession(for: id)
        session.perform("logout", ["account": id])
    }

    private func catalog(_ id: String) -> some View {
        SettingsGroup("GPT-6.3 Astra") {
            HStack {
                if let slug = status.model {
                    Text(slug).font(.system(.body, design: .monospaced)).textSelection(.enabled)
                } else {
                    Text("Astra is missing from this catalog. Chat is unavailable.")
                }
                Spacer()
                Button("Refresh catalog") { session.perform("models", ["account": id]) }
            }
            if !status.models.isEmpty {
                DisclosureGroup("Model catalog (\(status.models.count))") {
                    ForEach(status.models, id: \.slug) { model in
                        LabeledContent(model.display_name, value: model.slug).textSelection(.enabled)
                    }
                    .font(.callout)
                }
            }
            if status.model != nil {
                Divider()
                Text("Each test uses your plan and sends a public example. Your chats and files stay out of the test.")
                    .foregroundStyle(.secondary)
                capability("Chat", "chat", id)
                capability("Web search", "web_search", id)
                capability("Persistent", "persistent", id)
                if status.capabilities["persistent"] == "Unavailable" {
                    Text("Choose Local continuation in chat to let Helix continue the task on this Mac.")
                        .foregroundStyle(.secondary)
                }
            }
        }
    }

    private func capability(_ name: String, _ kind: String, _ id: String) -> some View {
        let state = status.capabilities[kind] ?? "Not tested"
        return HStack {
            Text(name)
            Spacer()
            if state == "Verified" {
                Image(systemName: "checkmark.circle.fill").foregroundStyle(.green).accessibilityHidden(true)
            }
            Text(state).foregroundStyle(.secondary)
            Button("Test") { session.perform("probe", ["account": id, "kind": kind]) }
                .accessibilityLabel("Test \(name) using your ChatGPT plan")
                .disabled(status.usage_limited)
        }
    }

    private var usage: some View {
        SettingsGroup("ChatGPT plan usage") {
            ReportedUsage(summary: status.usage)
            if !status.usage_limited { Link("Manage usage", destination: usageURL) }
        }
    }
}

struct ReportedUsage: View {
    let summary: PlanStatus.Usage?

    var body: some View {
        VStack(alignment: .leading, spacing: 9) {
            if let summary, summary.requests > 0 {
                let inputMissing = summary.missing_input_tokens ?? summary.missing_usage
                let outputMissing = summary.missing_output_tokens ?? summary.missing_usage
                metric("Requests", summary.requests.formatted())
                metric("Input tokens", inputMissing < summary.requests ? summary.input_tokens.formatted() : "—")
                metric("Output tokens", outputMissing < summary.requests ? summary.output_tokens.formatted() : "—")
                metric("Cached input tokens", summary.missing_cached_tokens < summary.requests ? summary.cached_tokens.formatted() : "—")
                metric("Cache share", summary.cache_ratio?.formatted(.percent.precision(.fractionLength(0...1))) ?? "—")
                if summary.missing_usage > 0 {
                    metric("Requests with incomplete usage", summary.missing_usage.formatted())
                }
                if summary.missing_cached_tokens > 0 {
                    metric("Requests missing cache data", summary.missing_cached_tokens.formatted())
                }
            } else {
                Text("No usage reported for this account yet.").foregroundStyle(.secondary)
            }
            Text("Totals include tests and agent requests. Input includes cached tokens. Token counts don’t predict your remaining allowance.")
                .foregroundStyle(.secondary).font(.callout)
        }
    }

    private func metric(_ label: String, _ value: String) -> some View {
        HStack {
            Text(label)
            Spacer()
            Text(value).monospacedDigit().textSelection(.enabled)
        }
        .accessibilityElement(children: .combine)
    }
}
