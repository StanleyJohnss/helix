import AppKit
import SwiftUI
import WebKit

@MainActor
struct HelixBrowserPanel: View {
    @ObservedObject var broker: HelixBrowserBroker
    @State private var address = ""
    @State private var invalid = false
    @FocusState private var addressFocused: Bool

    var body: some View {
        VStack(spacing: 0) {
            if let tab = broker.current {
                HStack(spacing: 4) {
                    tabStrip
                    HelixIconButton("plus", "New Tab") {
                        broker.manual()
                        broker.add(nil, owner: nil)
                        addressFocused = true
                    }
                    .keyboardShortcut("t", modifiers: .command)
                    HelixIconButton("sidebar.right", "Hide Browser", action: broker.hideBrowser)
                }
                .padding(.horizontal, 10)
                .frame(height: 52)
                BrowserAddressBar(tab: tab, address: $address, focused: $addressFocused, invalid: $invalid, broker: broker)
                    .id(tab.id)
                if broker.paused || broker.owner != nil {
                    HStack {
                        Label(broker.paused ? "Control paused" : "Helix is in control",
                              systemImage: broker.paused ? "pause.circle" : "cursorarrow")
                            .font(.callout).lineLimit(1)
                        Spacer(minLength: 4)
                        if broker.paused {
                            Button("Resume Control", action: broker.resume)
                        } else {
                            Button("Take Control", action: broker.handoff)
                                .keyboardShortcut(.cancelAction)
                        }
                    }
                    .controlSize(.small)
                    .padding(.horizontal, 14).padding(.bottom, 10)
                }
                Divider()
                ZStack {
                    BrowserWebContainer(tab: tab, broker: broker).id(tab.id)
                    BrowserPageState(tab: tab, focus: { addressFocused = true })
                }
                .frame(minWidth: 0, maxWidth: .infinity, minHeight: 0, maxHeight: .infinity)
                .clipped()
            }
        }
        .frame(minWidth: 280, maxWidth: .infinity, minHeight: 240, maxHeight: .infinity)
        .background(Color.helixSidebar)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Browser")
    }

    private var tabStrip: some View {
        ScrollViewReader { reader in
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 4) {
                    ForEach(broker.tabs) { item in
                        BrowserTabLabel(tab: item, selected: item === broker.current) {
                            broker.manual()
                            broker.select(item)
                        } close: {
                            broker.manual()
                            broker.close(item)
                        }
                        .id(item.id)
                    }
                }
            }
            .onChange(of: broker.current?.id, initial: true) { _, id in
                if let id { reader.scrollTo(id) }
            }
        }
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
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 2) {
                HelixIconButton("chevron.left", "Back", size: 25) { broker.manual(); tab.web.goBack() }
                    .disabled(!tab.back).keyboardShortcut("[", modifiers: .command)
                HelixIconButton("chevron.right", "Forward", size: 25) { broker.manual(); tab.web.goForward() }
                    .disabled(!tab.forward).keyboardShortcut("]", modifiers: .command)
                HelixIconButton(tab.loading ? "xmark" : "arrow.clockwise",
                                tab.loading ? "Stop loading" : "Reload", size: 25) {
                    broker.manual()
                    if tab.loading { tab.stop() } else { tab.web.reload() }
                }
                .disabled(tab.address.isEmpty && !tab.loading)
                .keyboardShortcut("r", modifiers: .command)
                HStack(spacing: 7) {
                    Button { focused = true } label: {
                        Image(systemName: tab.address.hasPrefix("https://") ? "lock" : "globe")
                            .font(.system(size: 12)).foregroundStyle(.secondary)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Focus address").keyboardShortcut("l", modifiers: .command)
                    TextField("Enter a web address", text: $address)
                        .textFieldStyle(.plain).focused($focused).onSubmit(navigate)
                        .lineLimit(1)
                        .onAppear { address = tab.address; invalid = false }
                        .onChange(of: tab.address) { _, value in
                            if !focused { address = value; invalid = false }
                        }
                        .onChange(of: focused) { _, isEditing in
                            if isEditing { broker.manual() } else { address = tab.address; invalid = false }
                        }
                    if invalid {
                        Image(systemName: "exclamationmark.circle.fill").foregroundStyle(.orange)
                            .help("Enter an HTTP or HTTPS address.").accessibilityLabel("Invalid address")
                    }
                    if tab.loading { ProgressView().controlSize(.small) }
                }
                .padding(.horizontal, 10)
                .frame(height: 32)
                .background(Color.helixTint, in: RoundedRectangle(cornerRadius: 9))
                .overlay(RoundedRectangle(cornerRadius: 9).strokeBorder(focused ? Color.accentColor : Color.helixLine))
                .padding(.leading, 5)
            }
            if !tab.transfer.isEmpty {
                Text(tab.transfer).font(.caption).foregroundStyle(.secondary).lineLimit(1).padding(.leading, 6)
            }
        }
        .padding(.horizontal, 10).padding(.bottom, 10)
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
                HStack(spacing: 7) {
                    Image(systemName: "globe").font(.system(size: 12)).foregroundStyle(.secondary)
                    Text(tab.title).lineLimit(1)
                }
                .frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
            }.help(tab.address)
            HelixIconButton("xmark", "Close Tab", size: 20, action: close)
        }
        .font(.callout).buttonStyle(.plain)
        .padding(.leading, 10).padding(.trailing, 5).frame(width: 148, height: 30)
        .foregroundStyle(selected ? .primary : .secondary)
        .background(selected ? Color.helixTint : .clear, in: RoundedRectangle(cornerRadius: 8))
        .accessibilityAddTraits(selected ? [.isSelected] : [])
    }
}

@MainActor
private struct BrowserWebContainer: NSViewRepresentable {
    let tab: HelixWebTab
    let broker: HelixBrowserBroker

    @MainActor final class Coordinator {
        private var monitor: Any?

        // Observe only local events aimed at this visible web view. Typing in
        // the composer or navigating the chat must not interrupt automation.
        init(tab: HelixWebTab, broker: HelixBrowserBroker) {
            monitor = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown, .otherMouseDown, .keyDown]) {
                [weak tab, weak broker] event in
                guard let broker, let tab, broker.isPresented, broker.current === tab, broker.owner != nil,
                      let window = tab.web.window, event.window === window else { return event }
                if event.type == .keyDown {
                    if let responder = window.firstResponder as? NSView,
                       responder === tab.web || responder.isDescendant(of: tab.web) { broker.handoff() }
                } else if tab.web.visibleRect.contains(tab.web.convert(event.locationInWindow, from: nil)) {
                    broker.handoff()
                }
                return event
            }
        }

        func detach() {
            if let monitor { NSEvent.removeMonitor(monitor) }
            monitor = nil
        }
    }

    func makeCoordinator() -> Coordinator { Coordinator(tab: tab, broker: broker) }
    func makeNSView(context: Context) -> WKWebView { tab.web }
    func updateNSView(_ nsView: WKWebView, context: Context) {}
    static func dismantleNSView(_ nsView: WKWebView, coordinator: Coordinator) { coordinator.detach() }
}

@MainActor
private struct BrowserPageState: View {
    @ObservedObject var tab: HelixWebTab
    let focus: () -> Void
    var body: some View {
        if let site = tab.blockedOrigin, tab.address.isEmpty {
            ContentUnavailableView("Navigation stopped", systemImage: "hand.raised",
                                   description: Text("This page tried to open " + site + "."))
                .background(Color.helixSidebar)
        } else if let message = tab.failure {
            ContentUnavailableView("Page unavailable", systemImage: "network.slash", description: Text(message))
                .background(Color.helixSidebar)
        } else if tab.address.isEmpty && !tab.loading {
            VStack(spacing: 10) {
                Image(systemName: "globe").font(.system(size: 30, weight: .light)).foregroundStyle(.secondary)
                Text("Helix Browser").font(.title3.weight(.semibold))
                Text("Enter an address or open a link from chat. Your sign-ins stay in Helix.")
                    .multilineTextAlignment(.center)
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: 240)
                Button("Enter Address", action: focus).padding(.top, 4)
            }
            .padding(.horizontal, 16)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(Color.helixSidebar)
        }
    }
}

@MainActor
struct BrowserAccessView: View {
    @ObservedObject private var broker = HelixBrowserBroker.shared
    @ObservedObject private var personal = HelixBrowserBroker.shared.personal
    @StateObject private var access = HelixMacAccess.forSettings
    @State private var confirmClear = false
    @State private var showMac = false
    private static var revealAfterRestart = CommandLine.arguments.contains("--reopen-mac-controls")

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack {
                Label("Helix Browser", systemImage: "globe")
                Spacer()
                if broker.paused {
                    Button("Resume Control") { broker.resume() }
                } else if broker.owner != nil {
                    Button("Take Control") { broker.handoff() }
                }
                Button("Open Browser") { broker.showBrowser() }
                Menu {
                    Button("Clear Browser Data…", role: .destructive) { confirmClear = true }
                        .disabled(broker.clearing)
                } label: {
                    Image(systemName: "ellipsis.circle")
                }
                .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
                .accessibilityLabel("Browser data")
                .confirmationDialog("Clear Helix Browser data?", isPresented: $confirmClear) {
                    Button("Clear Data", role: .destructive) { Task { await broker.clearProfile() } }
                } message: {
                    Text("This closes all Helix tabs and removes their website data, including sign-ins. Your Chrome profile stays separate.")
                }
            }
            Divider()
            DisclosureGroup(isExpanded: $showMac) {
                HelixMacControlsPanel(access: access).padding(.top, 12)
            } label: {
                HStack {
                    Label("Mac control", systemImage: "cursorarrow")
                    Spacer()
                    Text(access.accessSummary).foregroundStyle(.secondary)
                }
            }
            Divider()
            DisclosureGroup {
                HelixChromePanel(personal: personal).padding(.top, 12)
            } label: {
                HStack {
                    Label("Chrome tabs", systemImage: "rectangle.on.rectangle")
                    Spacer()
                    Text(personal.shareSummary).foregroundStyle(.secondary)
                }
            }
        }
        .onAppear {
            if Self.revealAfterRestart {
                Self.revealAfterRestart = false
                showMac = true
            }
            access.refresh()
        }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            access.refresh()
        }
    }
}

extension HelixPersonalTab {
    var shareSummary: String {
        site != nil ? "Connected" : registered ? "Helper installed" : "Off"
    }
}

@MainActor
struct HelixChromePanel: View {
    @ObservedObject var personal: HelixPersonalTab
    @State private var confirm = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if let site = personal.site {
                Label(site, systemImage: "link").textSelection(.enabled)
                Button("Disconnect Tab") { personal.disconnect() }
            } else {
                Text("Choose a single tab in Chrome. Switch tabs or click the extension again to disconnect.")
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
                Button("Set Up Chrome…") { confirm = true }
                    .confirmationDialog("Set up Chrome tab sharing?", isPresented: $confirm) {
                        Button("Register Helper") { personal.register(true) }
                    } message: {
                        Text("Helix adds a Chrome helper for this user. You choose which tab to share after loading the extension.")
                    }
            }
            if !personal.notice.isEmpty { Text(personal.notice).foregroundStyle(.secondary).font(.caption) }
        }.frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder private var chromeActions: some View {
        Button("Show Extension Folder") { personal.reveal() }
        Button("Remove Chrome Helper") { personal.register(false) }
    }
}
