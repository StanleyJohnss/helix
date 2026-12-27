import AppKit
import SwiftUI
import WebKit

@MainActor
struct HelixBrowserPanel: View {
    @ObservedObject var broker: HelixBrowserBroker
    var expanded: Binding<Bool>?
    var controlsInset: CGFloat = 0
    var roots: [String] = []
    var changes: (() -> Void)?

    var body: some View {
        HelixPanelContent(broker: broker, workspace: broker.workspace, expanded: expanded,
                          controlsInset: controlsInset, roots: roots, changes: changes)
    }
}

@MainActor
private struct HelixPanelContent: View {
    @ObservedObject var broker: HelixBrowserBroker
    @ObservedObject var workspace: HelixWorkspace
    let expanded: Binding<Bool>?
    let controlsInset: CGFloat
    let roots: [String]
    let changes: (() -> Void)?
    @State private var dropping = false
    @State private var focusTab: String?

    private func newTab() {
        focusTab = broker.add(nil, owner: nil).id
    }

    private func open(_ urls: [URL]) {
        broker.useStartPage {
            for url in urls where url.isFileURL { broker.openDocument(HelixDocumentAddress(path: url.path)) }
        }
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 4) {
                tabStrip
                addMenu
                if let expanded {
                    let full = expanded.wrappedValue
                    HelixIconButton(full ? "arrow.down.right.and.arrow.up.left" : "arrow.up.left.and.arrow.down.right",
                                    full ? "Restore Panel" : "Expand Panel", id: "browser.expand",
                                    hint: "Switches between the split view and the full window.",
                                    value: full ? "Full window" : "Split view") {
                        // Typing must not go to the composer behind the panel.
                        if !full, let window = workspace.anchor?.window, !workspace.hasFocus(in: window) {
                            window.makeFirstResponder(nil)
                        }
                        expanded.wrappedValue.toggle()
                    }
                }
                HelixIconButton("sidebar.right", "Hide Panel", id: "browser.hide",
                                hint: "Hides the panel and keeps its tabs.", action: broker.hideBrowser)
            }
            .padding(.leading, expanded?.wrappedValue == true ? controlsInset : 0)
            .padding(.horizontal, 10)
            .frame(height: 52)
            if let notice = workspace.notice {
                HelixBar(text: notice) { Button("Dismiss") { workspace.notice = nil } }
            }
            if let document = workspace.selected {
                Divider()
                HelixDocumentView(tab: document, workspace: workspace, openLink: broker.openLink).id(document.id)
            } else if let tab = broker.current {
                HelixWorkspacePage(tab: tab, broker: broker, roots: roots, changes: changes, focusTab: $focusTab)
                    .id(tab.id)
            } else {
                Button("New Tab", action: newTab).frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .frame(minWidth: 280, maxWidth: .infinity, minHeight: 240, maxHeight: .infinity)
        .font(.system(size: 13))
        .background(Color.helixSidebar)
        .background(HelixPanelFocus(workspace: workspace))
        .background {
            Button("New Tab", action: newTab).keyboardShortcut("t", modifiers: .command)
                .opacity(0).accessibilityHidden(true)
        }
        .overlay { if dropping { Rectangle().strokeBorder(Color.helixMint, lineWidth: 2).allowsHitTesting(false) } }
        .dropDestination(for: URL.self) { urls, _ in
            guard urls.contains(where: \.isFileURL) else { return false }
            open(urls)
            return true
        } isTargeted: { dropping = $0 }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Workspace")
        .accessibilityIdentifier("helix.browser.panel")
    }

    private var addMenu: some View {
        Menu {
            Button("New Tab", action: newTab)
            if let changes { Button("Changes") { broker.useStartPage(changes) } }
            Button(roots.isEmpty ? "New Terminal…" : "New Terminal") { broker.openTerminal(in: roots.first) }
            Button("Open File…") { broker.useStartPage(broker.chooseFile) }
            if !workspace.recents.isEmpty {
                Section("Recent") {
                    ForEach(workspace.recents.prefix(8)) { item in
                        Button(item.name) { broker.useStartPage { broker.openDocument(HelixDocumentAddress(path: item.path)) } }
                    }
                }
            }
        } label: {
            // A menu label draws only system images and text.
            Image(systemName: "plus")
        }
        .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
        .frame(width: 29, height: 29)
        .help("New tab or open a file")
        .accessibilityLabel("Add Tab")
        .accessibilityIdentifier("helix.browser.add")
        .accessibilityHint("Opens a new web tab, a file or a recent document.")
        .task { await workspace.refreshRecents() }
    }

    /// A VoiceOver move uses the same order and save path as a drop.
    private func move(_ id: String, by step: Int, in order: [String]) -> (() -> Void)? {
        guard let index = order.firstIndex(of: id), order.indices.contains(index + step) else { return nil }
        return { workspace.move(id, onto: order[index + step], web: broker.tabs.map(\.id)) }
    }

    private var tabStrip: some View {
        let order = broker.strip
        return ScrollViewReader { reader in
            ScrollView(.horizontal, showsIndicators: false) {
                LazyHStack(spacing: 4) {
                    ForEach(order, id: \.self) { id in
                        Group {
                            if let item = broker.tabs.first(where: { $0.id == id }) {
                                BrowserTabLabel(tab: item,
                                                selected: workspace.selected == nil && item === broker.current,
                                                fresh: workspace.fresh.contains(id),
                                                moveLeft: move(id, by: -1, in: order),
                                                moveRight: move(id, by: 1, in: order)) {
                                    broker.select(item)
                                } close: {
                                    broker.close(item)
                                }
                            } else if let document = workspace.documents.first(where: { $0.id == id }) {
                                documentTab(document, in: order)
                            }
                        }
                        .draggable(Self.drag + id)
                        .dropDestination(for: String.self) { items, _ in
                            guard let item = items.first, item.hasPrefix(Self.drag) else { return false }
                            workspace.move(String(item.dropFirst(Self.drag.count)), onto: id, web: broker.tabs.map(\.id))
                            return true
                        }
                        .id(id)
                    }
                }
            }
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("helix.browser.tabs")
            .accessibilityLabel("Document and web tabs")
            .onChange(of: workspace.selected?.id ?? broker.current?.id, initial: true) { _, id in
                if let id { reader.scrollTo(id) }
            }
        }
    }

    private static let drag = "helix-tab:"

    private func documentTab(_ document: HelixDocumentTab, in order: [String]) -> some View {
        HelixTabLabel(id: document.id, title: document.name, icon: document.embedded?.icon ?? HelixDocumentKind.icon(document.path),
                      help: document.embedded?.help ?? document.path,
                      selected: workspace.selected === document, fresh: workspace.fresh.contains(document.id),
                      moveLeft: move(document.id, by: -1, in: order),
                      moveRight: move(document.id, by: 1, in: order)) {
            workspace.select(document)
        } close: {
            broker.close(document)
        }
        .contextMenu {
            Button("Close Tab") { broker.close(document) }
            if document.kind != .embedded {
                Button("Copy Path") { HelixFormat.copy(document.path) }
                Button("Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([document.url]) }
            }
        }
    }
}

/// Observe the selected tab itself: starting a navigation replaces the native
/// picker with the browser without changing the tab's identity or position.
@MainActor private struct HelixWorkspacePage: View {
    @ObservedObject var tab: HelixWebTab
    let broker: HelixBrowserBroker
    let roots: [String]
    let changes: (() -> Void)?
    @Binding var focusTab: String?
    @State private var address = ""
    @State private var invalid = false
    @FocusState private var focused: Bool

    var body: some View {
        if tab.isStartPage {
            Divider()
            HelixStartPage(workspace: broker.workspace, broker: broker, tab: tab,
                           roots: roots, changes: changes, focused: $focused)
                .id(roots)
                .onAppear {
                    if focusTab == tab.id {
                        focusTab = nil
                        focused = true
                    }
                }
        } else {
            BrowserAddressBar(tab: tab, address: $address, focused: $focused, invalid: $invalid, broker: broker)
            Divider()
            BrowserPage(tab: tab, broker: broker)
        }
    }
}

/// A normal window stays on its own Space. Attaching a page does not order
/// the window in, change the key window or touch the chat's first responder.
@MainActor
final class HelixAgentWindow: NSWindow {
    init() {
        super.init(contentRect: NSRect(x: 0, y: 0, width: 1000, height: 820),
                   styleMask: [.titled, .closable, .miniaturizable, .resizable], backing: .buffered, defer: false)
        isReleasedWhenClosed = false
        tabbingMode = .disallowed
        title = "Astra’s Browser"
        minSize = NSSize(width: 420, height: 320)
        center()
    }

    func display(_ tab: HelixWebTab, broker: HelixBrowserBroker) {
        let host = NSHostingView(rootView: AgentBrowserPanel(broker: broker, tab: tab))
        host.sizingOptions = []
        contentView = host
        host.layoutSubtreeIfNeeded()
        initialFirstResponder = tab.web
        makeFirstResponder(tab.web)
    }

    func showWaitingPage() {
        initialFirstResponder = nil
        makeFirstResponder(nil)
        let host = NSHostingView(rootView: VStack(spacing: 12) {
            Image(systemName: "cursorarrow").font(.system(size: 30)).foregroundStyle(Color.helixMint).accessibilityHidden(true)
            Text("No tabs open").font(.headline)
            Text("Astra’s pages will appear here. You can leave this window on another desktop.")
                .foregroundStyle(.secondary).multilineTextAlignment(.center).frame(maxWidth: 290)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color.helixCanvas))
        host.sizingOptions = []
        contentView = host
    }

    // Closing the viewer should leave the task and its viewport intact.
    override func performClose(_ sender: Any?) {
        if attachedSheet == nil { orderOut(sender) }
    }
}

@MainActor
private struct AgentBrowserPanel: View {
    @ObservedObject var broker: HelixBrowserBroker
    let tab: HelixWebTab
    @State private var address = ""
    @State private var invalid = false
    @FocusState private var addressFocused: Bool

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                ScrollViewReader { reader in
                    ScrollView(.horizontal, showsIndicators: false) {
                        LazyHStack(spacing: 4) {
                            ForEach(broker.agentTabs) { item in
                                BrowserTabLabel(tab: item, selected: item === tab, fresh: false) {
                                    if item !== tab {
                                        broker.manual(tab)
                                        broker.selectAgentTab(item)
                                    }
                                } close: {
                                    if item === tab { broker.manual(tab) }
                                    broker.close(item)
                                }
                            }
                        }
                    }
                    .onAppear { reader.scrollTo(tab.id) }
                }
                if broker.paused {
                    Button("Resume Control", action: broker.resume)
                        .accessibilityIdentifier("helix.browser.resume")
                        .accessibilityHint("Lets Astra continue in this browser.")
                } else if broker.controllingBrowser {
                    Label("Astra", systemImage: "cursorarrow").foregroundStyle(Color.helixMint)
                        .accessibilityIdentifier("helix.browser.agentStatus")
                        .accessibilityLabel("Astra controls the browser")
                    Button("Take Control", action: broker.handoff)
                        .accessibilityIdentifier("helix.browser.takeControl")
                        .accessibilityHint("Pauses Astra so you can use this tab.")
                }
            }
            .controlSize(.small)
            .padding(.horizontal, 12)
            .frame(height: 46)
            BrowserAddressBar(tab: tab, address: $address, focused: $addressFocused, invalid: $invalid, broker: broker)
            Divider()
            BrowserPage(tab: tab, broker: broker)
        }
        .font(.system(size: 13))
        .background(Color.helixSidebar)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Astra’s Browser")
        .accessibilityIdentifier("helix.browser.agent")
    }
}

@MainActor
private struct BrowserPage: View {
    let tab: HelixWebTab
    let broker: HelixBrowserBroker

    var body: some View {
        BrowserDevToolsPage(tab: tab, broker: broker) {
            ZStack {
                BrowserWebContainer(tab: tab, broker: broker).id(tab.id)
                BrowserPageState(tab: tab)
                BrowserMarks(tab: tab, marks: tab.marks, broker: broker, workspace: broker.workspace)
                if tab.owner != nil {
                    BrowserPointer(tab: tab).allowsHitTesting(false).accessibilityHidden(true)
                }
            }
        }
        .frame(minWidth: 0, maxWidth: .infinity, minHeight: 0, maxHeight: .infinity)
        .clipped()
    }
}

/// A sibling of the web view. It cannot appear in a page snapshot or intercept input.
private struct BrowserPointer: NSViewRepresentable {
    let tab: HelixWebTab

    func makeNSView(context: Context) -> HelixAgentPointer {
        let pointer = HelixAgentPointer(frame: .zero)
        pointer.keepPosition = true
        tab.pointer = pointer
        return pointer
    }
    func updateNSView(_ view: HelixAgentPointer, context: Context) {}
}

@MainActor
private struct BrowserMarks: View {
    @ObservedObject var tab: HelixWebTab
    let marks: HelixWebMarks
    @ObservedObject var broker: HelixBrowserBroker
    let workspace: HelixWorkspace

    var body: some View {
        if !tab.address.isEmpty && tab.failure == nil {
            HelixWebOverlay(marks: marks, workspace: workspace, url: tab.address, title: tab.title,
                            enabled: tab.owner == nil || !broker.hasControl)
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
    @State private var returnTo: HelixFocusTarget?
    private static let invalidHelp = "Enter a search or an HTTP or HTTPS address."

    private func editAddress() {
        let window = tab.addressArea?.window
        guard window?.helixComposing != true else { return }
        broker.manual(tab)
        if !focused {
            returnTo = HelixFocusTarget(in: window)
            focused = true
        } else if let editor = window?.firstResponder as? NSTextView, editor.isFieldEditor {
            editor.selectAll(nil)
        }
    }

    private func cancelAddress() {
        guard tab.addressArea?.window?.helixComposing != true else { return }
        let previous = returnTo
        address = tab.shown
        invalid = false
        returnTo = nil
        // AppKit ends field editing as it restores the previous responder.
        // A second focus change from SwiftUI would clear that responder again.
        if previous?.restore() != true { focused = false }
    }

    private func navigate() {
        if let file = HelixDocumentAddress(typed: address) {
            invalid = false
            focused = false
            address = tab.shown
            broker.openDocument(file)
            return
        }
        guard let url = HelixBrowserSafety.destination(for: address) else {
            invalid = true
            AccessibilityNotification.Announcement("Invalid address. " + Self.invalidHelp).post()
            return
        }
        broker.manual(tab)
        invalid = false
        focused = false
        tab.load(url)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 2) {
                HelixIconButton("chevron.left", "Back", id: "browser.back",
                                hint: "Returns to the previous page in this tab.",
                                size: 25) { broker.manual(tab); tab.web.goBack() }
                    .disabled(!tab.back).keyboardShortcut("[", modifiers: .command)
                HelixIconButton("chevron.right", "Forward", id: "browser.forward",
                                hint: "Moves to the next page in this tab’s history.",
                                size: 25) { broker.manual(tab); tab.web.goForward() }
                    .disabled(!tab.forward).keyboardShortcut("]", modifiers: .command)
                HelixIconButton(tab.loading ? "xmark" : "arrow.clockwise",
                                tab.loading ? "Stop loading" : "Reload", id: "browser.reload",
                                hint: "Reloads the page or stops the current load.",
                                value: tab.loading ? "Loading" : "", size: 25) {
                    broker.manual(tab)
                    if tab.loading { tab.stop() } else { tab.reload() }
                }
                .disabled(tab.shown.isEmpty && !tab.loading)
                .keyboardShortcut("r", modifiers: .command)
                HStack(spacing: 7) {
                    Button(action: editAddress) {
                        Image(systemName: tab.shown.hasPrefix("https://") ? "lock" : "globe")
                            .font(.system(size: 12)).foregroundStyle(.secondary)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Focus address").keyboardShortcut("l", modifiers: .command)
                    .accessibilityIdentifier("helix.browser.focusAddress")
                    .accessibilityHint("Selects the address for editing. Command-L.")
                    TextField("Search the web or enter a URL", text: $address)
                        .textFieldStyle(.plain).focused($focused).focusEffectDisabled().onSubmit(navigate)
                        .onExitCommand(perform: cancelAddress)
                        .accessibilityIdentifier("helix.browser.address")
                        .accessibilityLabel("Search the web or enter a URL")
                        .accessibilityHint(invalid ? Self.invalidHelp : "Return opens the address. Escape cancels editing.")
                        .background(AddressArea(tab: tab).allowsHitTesting(false))
                        .lineLimit(1)
                        .onAppear { address = tab.shown; invalid = false }
                        .onChange(of: tab.shown) { _, value in
                            if !focused { address = value; invalid = false }
                        }
                        .onChange(of: focused) { _, isEditing in
                            // AppKit can focus the first field just because the
                            // window appeared. Only real input is a handoff.
                            if !isEditing {
                                address = tab.shown
                                invalid = false
                                returnTo = nil
                            }
                        }
                    if invalid {
                        Image(systemName: "exclamationmark.circle.fill").foregroundStyle(Color.helixAmber)
                            .help(Self.invalidHelp).helixStatus("browser.addressError", "Invalid address")
                    }
                    if tab.loading {
                        ProgressView().controlSize(.small).helixStatus("browser.loading", "Loading page")
                    }
                }
                .padding(.horizontal, 10)
                .frame(height: 32)
                .background(Color.helixTint, in: HelixShape(9))
                .overlay(HelixShape(9).strokeBorder(focused ? Color.helixMint : Color.helixComposerLine, lineWidth: focused ? 2 : 1))
                .padding(.leading, 5)
                BrowserDevToolsButton(tab: tab, broker: broker)
            }
            if !tab.transfer.isEmpty || tab.pdf {
                HStack(spacing: 8) {
                    if !tab.transfer.isEmpty {
                        Text(tab.transfer).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                            .accessibilityIdentifier("helix.browser.transfer")
                    }
                    if let file = tab.saved {
                        Button("Open") { broker.openDocument(HelixDocumentAddress(path: file.path)) }
                            .accessibilityIdentifier("helix.browser.openDownload")
                            .accessibilityLabel("Open download")
                            .accessibilityHint("Opens the saved file in this panel.")
                    }
                    if tab.pdf {
                        Button("Open as Document") { broker.manual(tab); tab.openAsDocument() }
                            .accessibilityIdentifier("helix.browser.openDocument")
                            .accessibilityHint("Opens this PDF in the document viewer.")
                    }
                }
                .buttonStyle(.helixSoft).controlSize(.small).padding(.leading, 6)
            }
        }
        .padding(.horizontal, 10).padding(.bottom, 10)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("helix.browser.toolbar")
        .accessibilityLabel("Browser toolbar")
    }
}

/// AppKit can dispatch Close Tab before SwiftUI has updated FocusState.
/// Keep an anchor for the address editor in this tab's own coordinate system.
struct AddressArea: NSViewRepresentable {
    let tab: HelixWebTab
    func makeNSView(context: Context) -> NSView {
        let view = NSView()
        tab.addressArea = view
        return view
    }
    func updateNSView(_ view: NSView, context: Context) {}
}

@MainActor
private struct BrowserTabLabel: View {
    @ObservedObject var tab: HelixWebTab
    let selected: Bool
    let fresh: Bool
    var moveLeft: (() -> Void)?
    var moveRight: (() -> Void)?
    let choose: () -> Void
    let close: () -> Void
    var body: some View {
        HelixTabLabel(id: tab.id, title: tab.isStartPage ? "New tab" : tab.title, icon: tab.isStartPage ? "plus" : "globe",
                      help: tab.isStartPage ? "Workspace" : tab.address, selected: selected, fresh: fresh,
                      moveLeft: moveLeft, moveRight: moveRight, choose: choose, close: close)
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
            guard tab.owner != nil else { return }
            monitor = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown, .otherMouseDown, .keyDown]) {
                [weak tab, weak broker] event in
                guard let broker, let tab, broker.agentTab === tab, broker.controllingBrowser,
                      let window = tab.web.window, event.window === window else { return event }
                if event.type == .keyDown {
                    if HelixWebTab.isPageKey(event) { return nil }
                    guard !event.modifierFlags.contains(.command), broker.hasBrowserFocus(in: window) else { return event }
                    if event.keyCode == 53 {
                        return broker.handoffBrowserIfActive() ? nil : event
                    }
                    broker.manual(tab)
                } else {
                    for view in [tab.web, tab.addressArea].compactMap({ $0 }) where view.window === window {
                        if view.visibleRect.contains(view.convert(event.locationInWindow, from: nil)) {
                            broker.manual(tab)
                            break
                        }
                    }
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
    var body: some View {
        if let message = tab.failure {
            ContentUnavailableView("Page unavailable", systemImage: "network.slash", description: Text(message))
                .accessibilityIdentifier("helix.browser.unavailable")
                .background(Color.helixSidebar)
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
                    .accessibilityIdentifier("helix.settings.chrome.site")
                Button("Disconnect Tab") { personal.disconnect() }
                    .accessibilityIdentifier("helix.settings.chrome.disconnect")
                    .accessibilityHint("Stops sharing the connected Chrome tab.")
            } else {
                Text("Choose a single tab in Chrome. Switch tabs or click the extension again to disconnect.")
                    .foregroundStyle(.secondary)
            }
            if personal.registered {
                Text("In chrome://extensions, enable Developer mode. Choose Load unpacked and select the HelixTab folder. Reload the extension after updating Helix.")
                    .textSelection(.enabled)
                Text("Chrome asks for website access so the shared tab can follow links across sites. Helix uses only the tab you share.")
                    .font(.callout).foregroundStyle(.secondary)
                ViewThatFits(in: .horizontal) {
                    HStack { chromeActions }
                    VStack(alignment: .leading) { chromeActions }
                }
            } else {
                Button("Set Up Chrome…") { confirm = true }
                    .accessibilityIdentifier("helix.settings.chrome.setup")
                    .accessibilityHint("Explains how to connect a Chrome tab.")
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
            .accessibilityIdentifier("helix.settings.chrome.folder")
        Button("Remove Chrome Helper") { personal.register(false) }
            .accessibilityIdentifier("helix.settings.chrome.remove")
    }
}
