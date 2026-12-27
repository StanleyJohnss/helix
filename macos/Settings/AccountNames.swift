import SwiftUI

/// Presentation only. Registration IDs remain the sole target of account commands.
/// A local name is used only when ChatGPT doesn't supply a name for that account.
@MainActor
final class HelixAccountNames: ObservableObject {
    static let shared = HelixAccountNames()
    static let maximumLength = 60
    private static let preference = "ChatGPTDisplayNames"
    @Published private var local: [String: String]

    private init() {
        #if HELIX_UI_TESTING
        local = [:]
        #else
        local = UserDefaults.standard.dictionary(forKey: Self.preference) as? [String: String] ?? [:]
        #endif
    }

    static func normalized(_ value: String) -> String {
        value.components(separatedBy: CharacterSet.controlCharacters.union(.newlines))
            .joined(separator: " ").trimmingCharacters(in: .whitespacesAndNewlines)
    }

    static func profile(_ value: String?) -> String? {
        guard let value else { return nil }
        let name = normalized(value)
        return name.isEmpty || name.contains("@") ? nil : String(name.prefix(maximumLength))
    }

    func localName(for id: String) -> String { local[id] ?? "" }

    func save(_ value: String, for id: String) {
        guard UUID(uuidString: id) != nil else { return }
        let name = Self.normalized(value)
        guard name.count <= Self.maximumLength else { return }
        local[id] = name.isEmpty ? nil : name
        #if !HELIX_UI_TESTING
        UserDefaults.standard.set(local, forKey: Self.preference)
        #endif
    }

    func name(for provider: HelixObject) -> String {
        guard let id = provider["account"] as? String, !id.isEmpty else { return "Settings" }
        let accounts = provider.rows("accounts").map { ($0.recordID, $0["display_name"] as? String) }
        return name(id, profile: provider["display_name"] as? String, accounts: accounts)
    }

    func switchTargets(for provider: HelixObject) -> [(id: String, name: String)] {
        let active = provider.string("account")
        let accounts = provider.rows("accounts")
        let profiles = accounts.map { ($0.recordID, $0["display_name"] as? String) }
        let signedIn = accounts.filter { $0.flag("connected") && !$0.flag("pending_removal") }
        guard signedIn.count > 1 else { return [] }
        return signedIn.filter { $0.recordID != active }.map {
            ($0.recordID, name($0.recordID, profile: $0["display_name"] as? String, accounts: profiles))
        }
    }

    func name(_ id: String, profile: String?, accounts: [(String, String?)]) -> String {
        // Legacy registration labels contain emails. Never use them as a name.
        func base(_ id: String, _ value: String?) -> String {
            Self.profile(value) ?? local[id] ?? "ChatGPT"
        }
        let chosen = base(id, profile)
        let duplicate = accounts.contains { other, value in
            other != id && base(other, value).caseInsensitiveCompare(chosen) == .orderedSame
        }
        return duplicate ? chosen + " · " + id.prefix(8) : chosen
    }
}

@MainActor
struct AccountNameEditor: View {
    let account: String
    @ObservedObject private var names = HelixAccountNames.shared
    @State private var draft: String

    init(account: String) {
        self.account = account
        _draft = State(initialValue: HelixAccountNames.shared.localName(for: account))
    }

    var body: some View {
        let name = HelixAccountNames.normalized(draft)
        let tooLong = name.count > HelixAccountNames.maximumLength
        let hint = tooLong ? "Use up to \(HelixAccountNames.maximumLength) characters." : "Only in Helix on this Mac."
        SettingsRow("Display name", detail: hint) {
            HStack {
                TextField("Your name", text: $draft)
                    .accessibilityLabel("Local display name")
                    .accessibilityIdentifier("helix.settings.displayName")
                    .accessibilityHint(hint)
                    .textFieldStyle(.roundedBorder)
                    .frame(width: 150)
                    .autocorrectionDisabled()
                    .onSubmit { if !tooLong { save(name) } }
                Button(name.isEmpty && !names.localName(for: account).isEmpty ? "Reset" : "Save") {
                    save(name)
                }
                .disabled(tooLong || name == names.localName(for: account))
                .accessibilityIdentifier("helix.settings.saveDisplayName")
                .accessibilityHint("Updates the name shown in Helix on this Mac.")
            }
        }
        .preference(key: HelixUnsavedForm.self, value: draft != names.localName(for: account))
        .onChange(of: names.localName(for: account)) { _, value in draft = value }
    }

    private func save(_ name: String) {
        names.save(name, for: account)
        draft = names.localName(for: account)
    }
}
