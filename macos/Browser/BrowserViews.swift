import AppKit
import SwiftUI
import WebKit

@MainActor
struct HelixBrowserWindow: View {
    @ObservedObject var broker: HelixBrowserBroker
    @State private var address = ""
    @State private var invalid = false
    @FocusState private var addressFocused: Bool

    var body: some View {
        VStack(spacing: 0) {
            if let tab = broker.current {
                HStack(spacing: 10) {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 6) {
                            ForEach(broker.tabs) { item in
                                BrowserTabLabel(tab: item, selected: item === tab) {
                                    broker.manual()
                                    broker.select(item)
                                } close: {
                                    broker.manual()
                                    broker.close(item)
                                }
                            }
                        }
                    }
                    Button {
                        broker.manual()
                        broker.add(nil, owner: nil)
                        addressFocused = true
                    } label: { Image(systemName: "plus") }
                        .accessibilityLabel("New tab")
                        .help("New tab")
                        .keyboardShortcut("t", modifiers: .command)
                        .buttonStyle(.plain)
                    Divider().frame(height: 18)
                    if broker.paused {
                        Button("Resume Control") { broker.resume() }
                    } else if broker.owner != nil {
                        Button("Take Control") { broker.handoff() }.keyboardShortcut(.cancelAction)
                    } else {
                        Label("Helix", systemImage: "globe").font(.caption).foregroundStyle(.secondary)
                    }
                }
                .padding(.horizontal, 14).padding(.top, 8)
                BrowserAddressBar(tab: tab, address: $address, focused: $addressFocused, invalid: $invalid, broker: broker)
                    .id(tab.id)
                Divider()
                ZStack {
                    BrowserWebContainer(web: tab.web).id(tab.id)
                    BrowserPageState(tab: tab, focus: { addressFocused = true })
                }
            }
        }
        .frame(minWidth: 470, minHeight: 280)
        .background(.background)
    }
}

@MainActor
private struct BrowserAddressBar: View {
    @ObservedObject var tab: HelixWebTab
    @Binding var address: String
    @FocusState.Binding var focused: Bool
    @Binding var invalid: Bool
    let broker: HelixBrowserBroker

    private func navigate() {
        let raw = address.trimmingCharacters(in: .whitespacesAndNewlines)
        let input = raw.contains("://") ? raw : "https://" + raw
        guard let url = HelixBrowserSafety.webURL(input) else { invalid = true; return }
        broker.manual()
        invalid = false
        focused = false
        tab.load(url)
    }

    var body: some View {
        HStack(spacing: 14) {
            Button { broker.manual(); tab.web.goBack() } label: { Image(systemName: "chevron.left") }
                .disabled(!tab.back).accessibilityLabel("Back").keyboardShortcut("[", modifiers: .command)
            Button { broker.manual(); tab.web.goForward() } label: { Image(systemName: "chevron.right") }
                .disabled(!tab.forward).accessibilityLabel("Forward").keyboardShortcut("]", modifiers: .command)
            Button {
                broker.manual()
                if tab.loading { tab.stop() } else { tab.web.reload() }
            } label: { Image(systemName: tab.loading ? "xmark" : "arrow.clockwise") }
                .disabled(tab.address.isEmpty).accessibilityLabel(tab.loading ? "Stop loading" : "Reload")
                .keyboardShortcut("r", modifiers: .command)
            HStack(spacing: 8) {
                Button { focused = true } label: {
                    Image(systemName: tab.address.hasPrefix("https://") ? "lock" : "globe").foregroundStyle(.secondary)
                }
                .accessibilityLabel("Focus address").keyboardShortcut("l", modifiers: .command)
                TextField("Enter a web address", text: $address)
                    .textFieldStyle(.plain).focused($focused).onSubmit(navigate)
                    .onAppear { address = tab.address; invalid = false }
                    .onChange(of: tab.address) { _, value in
                        if !focused { address = value; invalid = false }
                    }
                    .onChange(of: focused) { _, isEditing in
                        if !isEditing { address = tab.address; invalid = false }
                    }
                if invalid {
                    Image(systemName: "exclamationmark.circle.fill").foregroundStyle(.orange)
                        .help("Enter an HTTP or HTTPS address.").accessibilityLabel("Invalid address")
                }
                if tab.loading { ProgressView().controlSize(.small) }
                if !tab.transfer.isEmpty {
                    Text(tab.transfer).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                }
            }
            .padding(.vertical, 6).padding(.horizontal, 10)
            .background(.quaternary.opacity(0.6), in: RoundedRectangle(cornerRadius: 8))
        }
        .buttonStyle(.plain)
        .padding(.horizontal, 14).padding(.vertical, 9)
    }
}

@MainActor
private struct BrowserTabLabel: View {
    @ObservedObject var tab: HelixWebTab
    let selected: Bool
    let choose: () -> Void
    let close: () -> Void
    var body: some View {
        HStack(spacing: 6) {
            Button(action: choose) {
                Text(tab.title).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
            }.help(tab.address)
            Button(action: close) { Image(systemName: "xmark").font(.caption2) }
                .accessibilityLabel("Close tab")
        }
        .font(.callout).buttonStyle(.plain)
        .padding(.vertical, 6).padding(.horizontal, 10).frame(width: 166)
        .foregroundStyle(selected ? .primary : .secondary)
        .background(selected ? Color.secondary.opacity(0.15) : .clear, in: RoundedRectangle(cornerRadius: 7))
        .accessibilityAddTraits(selected ? [.isSelected] : [])
    }
}

@MainActor
private struct BrowserWebContainer: NSViewRepresentable {
    let web: WKWebView
    func makeNSView(context: Context) -> WKWebView { web }
    func updateNSView(_ nsView: WKWebView, context: Context) {}
}

@MainActor
private struct BrowserPageState: View {
    @ObservedObject var tab: HelixWebTab
    let focus: () -> Void
    var body: some View {
        if let site = tab.blockedOrigin, tab.address.isEmpty {
            ContentUnavailableView("Navigation stopped", systemImage: "hand.raised",
                                   description: Text("This page tried to open " + site + "."))
                .background(.background)
        } else if let message = tab.failure {
            ContentUnavailableView("Page unavailable", systemImage: "network.slash", description: Text(message))
                .background(.background)
        } else if tab.address.isEmpty && !tab.loading {
            ContentUnavailableView {
                Label("Helix Browser", systemImage: "globe")
            } description: {
                Text("Sign-ins stay in Helix. Your other browser profiles stay separate.")
            } actions: {
                Button("Enter Address", action: focus)
            }
            .background(.background)
        }
    }
}

@MainActor
struct BrowserAccessView: View {
    @ObservedObject private var broker = HelixBrowserBroker.shared
    @ObservedObject private var personal = HelixBrowserBroker.shared.personal
    @State private var accessibility = AXIsProcessTrusted()
    @State private var capture = CGPreflightScreenCaptureAccess()
    @State private var confirm = false
    @State private var confirmClear = false

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            GroupBox {
                VStack(alignment: .leading, spacing: 10) {
                    Text("The built-in browser keeps its own sign-ins between sessions.").foregroundStyle(.secondary)
                    HStack {
                        Button("Open Browser") { broker.showBrowser() }
                        if broker.paused {
                            Button("Resume Control") { broker.resume() }
                        } else if broker.owner != nil {
                            Button("Take Control") { broker.handoff() }
                        }
                    }
                    Text(broker.state).font(.caption).foregroundStyle(.secondary)
                    Button("Clear Browser Data…") { confirmClear = true }
                        .disabled(broker.clearing)
                        .confirmationDialog("Clear Helix Browser data?", isPresented: $confirmClear) {
                            Button("Clear Data", role: .destructive) { Task { await broker.clearProfile() } }
                        } message: {
                            Text("This closes all Helix tabs and removes their website data, including sign-ins. Your Chrome profile stays separate.")
                        }
                }.frame(maxWidth: .infinity, alignment: .leading).padding(8)
            } label: { Label("Helix Browser", systemImage: "globe") }

            GroupBox {
                VStack(alignment: .leading, spacing: 10) {
                    if let site = personal.site {
                        Label(site, systemImage: "link").textSelection(.enabled)
                        Button("Disconnect Tab") { personal.disconnect() }
                    } else {
                        Text("Share a single tab from Google Chrome. Click the extension again or switch tabs to disconnect.")
                            .foregroundStyle(.secondary)
                    }
                    if personal.registered {
                        Text("In chrome://extensions, enable Developer mode. Choose Load unpacked and select the HelixTab folder.")
                            .textSelection(.enabled)
                        ViewThatFits(in: .horizontal) {
                            HStack { chromeActions }
                            VStack(alignment: .leading) { chromeActions }
                        }
                    } else {
                        Button("Set Up Chrome") { confirm = true }
                            .confirmationDialog("Register the Helix helper with Google Chrome?", isPresented: $confirm) {
                                Button("Register Helper") { personal.register(true) }
                            } message: {
                                Text("Helix adds a native messaging host for this user. You choose which tab to share after loading the extension.")
                            }
                    }
                    if !personal.notice.isEmpty { Text(personal.notice).foregroundStyle(.secondary).font(.caption) }
                }.frame(maxWidth: .infinity, alignment: .leading).padding(8)
            } label: { Label("Personal tab", systemImage: "rectangle.on.rectangle") }

            GroupBox {
                VStack(alignment: .leading, spacing: 10) {
                    Text("Helix checks the active window before acting. Enter passwords and verification codes yourself.")
                        .foregroundStyle(.secondary)
                    permission("Accessibility", enabled: accessibility, destination: "Privacy_Accessibility")
                    permission("Screen Recording", enabled: capture, destination: "Privacy_ScreenCapture")
                    Text("Screen Recording is only needed for snapshots of another app.").font(.caption).foregroundStyle(.secondary)
                    Button("Check Access") { refresh() }
                }.frame(maxWidth: .infinity, alignment: .leading).padding(8)
            } label: { Label("Mac controls", systemImage: "macwindow") }
        }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in refresh() }
    }

    @ViewBuilder private var chromeActions: some View {
        Button("Show Extension Folder") { personal.reveal() }
        Button("Remove Chrome Helper") { personal.register(false) }
    }

    private func permission(_ name: String, enabled: Bool, destination: String) -> some View {
        HStack {
            Image(systemName: enabled ? "checkmark.circle.fill" : "circle")
                .foregroundStyle(enabled ? Color.green : Color.secondary)
            Text(name)
            Spacer()
            Button(enabled ? "Allowed" : "Open Settings") {
                if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?\(destination)") {
                    NSWorkspace.shared.open(url)
                }
            }.help("Manage \(name) in System Settings")
        }
    }

    private func refresh() { accessibility = AXIsProcessTrusted(); capture = CGPreflightScreenCaptureAccess() }
}
