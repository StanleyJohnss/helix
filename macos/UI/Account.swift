import SwiftUI

/// The account menu and any verified update at the foot of the sidebar.
@MainActor struct HelixAccountButton: View {
    @ObservedObject private var accountNames = HelixAccountNames.shared
    @ObservedObject var session: HelixSession
    @State private var presented = false
    @State private var hover = false

    var body: some View {
        let account = HelixAccountSummary(session, names: accountNames)
        HStack(spacing: 2) {
            Button { presented.toggle() } label: {
                HStack(spacing: 8) {
                    HelixInitials(account: account, size: 26)
                    Text(verbatim: account.title)
                        .fontWeight(.medium)
                        .lineLimit(1).truncationMode(.middle)
                    Spacer(minLength: 4)
                }
                .foregroundStyle(hover || presented ? Color.helixConversation : .helixOutput)
                .padding(.horizontal, 9)
                .frame(height: 38)
                .background(presented ? Color.helixSelection : hover ? .helixHover : .clear,
                            in: HelixShape(10, .continuous))
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .onHover { hover = $0 }
            .onDisappear { hover = false }
            .accessibilityLabel("Account menu")
            .accessibilityIdentifier("helix.account.menu")
            .accessibilityHint("Opens account actions, Settings and appearance modes.")
            .accessibilityValue(account.title)
            .preference(key: HelixKeepSidebarOpen.self, value: presented)
            .popover(isPresented: $presented, arrowEdge: .top) {
                HelixAccountMenu(session: session) { presented = false }
            }
            HelixUpdateButton(session: session, size: 36, glyphSize: 18)
        }
        .onChange(of: session.settingsOpen) { presented = false }
    }
}

@MainActor private struct HelixAccountSummary {
    let title: String
    let detail: String
    let signedIn: Bool

    init(_ session: HelixSession, names: HelixAccountNames) {
        let provider = session.provider
        signedIn = provider.flag("connected") && !provider.flag("pending_removal")
        if session.fixture {
            title = "Test session"
        } else if provider.string("account").isEmpty {
            // Before the first reply the account is unknown, not missing.
            title = provider.isEmpty || session.stopped ? "Account" : "Not signed in"
        } else {
            title = names.name(for: provider)
        }
        detail = session.stopped ? "The service is stopped"
            : provider.isEmpty ? "Connecting…"
            : !signedIn ? "Sign in to start chats"
            : provider.flag("usage_limited") ? "ChatGPT limit reached" : "Signed in with ChatGPT"
    }
}

private struct HelixInitials: View {
    let account: HelixAccountSummary
    let size: CGFloat

    var body: some View {
        Group {
            if account.signedIn {
                Text(verbatim: String(account.title.prefix(2)).uppercased())
                    .font(.system(size: (size * 0.4).rounded(), weight: .semibold))
            } else {
                Image(systemName: "person.fill").font(.system(size: size * 0.42)).foregroundStyle(Color.helixMuted)
            }
        }
        .frame(width: size, height: size)
        .background(Color.helixPress, in: Circle())
        .accessibilityHidden(true)
    }
}

@MainActor struct HelixAccountMenu: View {
    @ObservedObject private var website = UsageWebsite.shared
    @ObservedObject private var accountNames = HelixAccountNames.shared
    @ObservedObject var session: HelixSession
    let dismiss: () -> Void

    var body: some View {
        let account = HelixAccountSummary(session, names: accountNames)
        VStack(alignment: .leading, spacing: 1) {
            HStack(spacing: 10) {
                HelixInitials(account: account, size: 32)
                VStack(alignment: .leading, spacing: 1) {
                    Text(verbatim: account.title).fontWeight(.semibold).lineLimit(1).truncationMode(.middle)
                    Text(account.detail).font(.system(size: 11)).foregroundStyle(Color.helixMuted)
                }
            }
            .padding(.horizontal, 9).padding(.vertical, 6)
            .accessibilityElement(children: .combine)
            line
            let alternatives = accountNames.switchTargets(for: session.provider)
            if !alternatives.isEmpty {
                ScrollView {
                    VStack(spacing: 1) {
                        ForEach(alternatives, id: \.id) { target in
                            HelixPopoverRow(action: {
                                dismiss()
                                session.request("provider.select", ["account": target.id], key: "provider.select")
                            }) {
                                HelixGlyph("person.crop.circle").frame(width: 18).foregroundStyle(Color.helixMuted)
                                Text(verbatim: "Switch to " + target.name).lineLimit(1).truncationMode(.middle)
                            }
                        }
                    }
                }
                .frame(height: min(123, CGFloat(alternatives.count * 31 - 1)))
                .scrollBounceBehavior(.basedOnSize)
                .disabled(!session.connected || session.fixture || session.working.contains("provider.select"))
                line
            }
            row("Settings", .gear, hint: "⌘,") { session.openSettings() }
            row(account.signedIn ? "Manage Account" : "Sign In", .chat) { session.openSettings("chatgpt") }
            if account.signedIn {
                row("Usage", .gauge, hint: usage) { session.openSettings("chatgpt") }
            }
            line
            HStack(spacing: 9) {
                HelixGlyph(.contrast).frame(width: 18).foregroundStyle(Color.helixMuted)
                Text("Mode")
                Spacer(minLength: 6)
                HelixThemeSwitch(appearance: session.appearance)
            }
            .padding(.leading, 9).padding(.trailing, 5)
            .frame(height: 34)
        }
        .font(.system(size: 13))
        .foregroundStyle(Color.helixConversation)
        .padding(7)
        .frame(width: 268)
        .helixPopoverSurface()
    }

    /// The tightest plan limit, the same one the composer shows.
    private var usage: String {
        guard let limit = UsageReadings(provider: session.provider, website: website.report).current(at: .now)
            .min(by: { $0.remaining < $1.remaining }) else { return "" }
        return limit.percent + " left"
    }

    private var line: some View {
        Color.helixLine.frame(height: 1).padding(.vertical, 5).accessibilityHidden(true)
    }

    private func row(_ title: String, _ icon: HelixIcon, hint: String = "", perform: @escaping () -> Void) -> some View {
        // Let the menu go first, so a sheet never opens under it.
        HelixPopoverRow(action: { dismiss(); DispatchQueue.main.async(execute: perform) }) {
            HelixGlyph(icon).frame(width: 18).foregroundStyle(Color.helixMuted)
            Text(title)
            Spacer(minLength: 6)
            Text(hint).font(.system(size: 11)).monospacedDigit().foregroundStyle(Color.helixMuted)
        }
    }
}

private struct HelixThemeSwitch: View {
    @ObservedObject var appearance: HelixAppearance

    var body: some View {
        let only = appearance.availableModes
        return HStack(spacing: 2) {
            ForEach(HelixTheme.allCases, id: \.self) { theme in
                // A theme with one mode shows that mode as chosen.
                let selected = only == .both ? appearance.theme == theme : theme == (only == .light ? .light : .dark)
                Button { appearance.theme = theme } label: {
                    Image(systemName: Self.symbol(theme)).font(.system(size: 11.5, weight: .medium))
                        .foregroundStyle(selected ? Color.helixConversation : .helixMuted)
                        .frame(width: 28, height: 22)
                        .background(selected ? Color.helixSelection : .clear,
                                    in: HelixShape(6, .continuous))
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(only != .both && theme != .system)
                .help(only == .both || theme == .system ? theme.rawValue.capitalized : appearance.style.name + " is " + appearance.style.modeNote)
                .accessibilityLabel(theme.rawValue.capitalized + " theme")
                .accessibilityIdentifier("helix.account.appearance." + theme.rawValue)
                .accessibilityHint("Changes the window appearance.")
                .accessibilityAddTraits(selected ? .isSelected : [])
            }
        }
        .padding(2)
        .background(Color.helixTint, in: HelixShape(8, .continuous))
    }

    private static func symbol(_ theme: HelixTheme) -> String {
        switch theme {
        case .system: "display"
        case .light: "sun.max"
        case .dark: "moon"
        }
    }
}
