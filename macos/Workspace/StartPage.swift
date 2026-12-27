import SwiftUI

/// The native side of a new tab. WebKit starts only after a web destination
/// is submitted. No changes to a search field send a query to a provider.
@MainActor struct HelixStartPage: View {
    @ObservedObject var workspace: HelixWorkspace
    let broker: HelixBrowserBroker
    let tab: HelixWebTab
    let roots: [String]
    let changes: (() -> Void)?
    @FocusState.Binding var focused: Bool
    @Environment(\.colorSchemeContrast) private var contrast
    @State private var entry = ""
    @State private var webOnly = false
    @State private var index: HelixProjectFiles?
    @State private var matches: [HelixProjectFiles.File] = []
    @State private var answered = ""
    @State private var pending: String?
    @State private var selection = 0
    @State private var invalid = false
    @State private var returnTo: HelixFocusTarget?

    private var query: String { entry.trimmingCharacters(in: .whitespacesAndNewlines) }

    private var search: String {
        let text = query
        guard !webOnly, !roots.isEmpty, !text.isEmpty,
              !text.hasPrefix("/"), !text.hasPrefix("~/"), !text.contains("://"),
              !text.lowercased().hasPrefix("localhost:"), !text.hasPrefix("127."),
              !text.hasPrefix("[::1]") else { return "" }
        return text.hasPrefix("./") ? String(text.dropFirst(2)) : text
    }

    private var busy: Bool { !search.isEmpty && answered != search }
    private var files: [HelixProjectFiles.File] { search.isEmpty || busy ? [] : matches }

    var body: some View {
        GeometryReader { proxy in
            VStack(alignment: .leading, spacing: 16) {
                heading
                field
                if invalid {
                    Text("Enter a file path, a search or an HTTP or HTTPS address.")
                        .font(.callout).foregroundStyle(Color.helixBad).textSelection(.enabled)
                }
                if query.isEmpty {
                    ScrollView { shortcuts(width: proxy.size.width) }
                        .scrollBounceBehavior(.basedOnSize)
                } else {
                    results
                }
            }
            .frame(maxWidth: 488)
            .padding(.horizontal, 22)
            .padding(.top, max(10, min(154, (proxy.size.height - 300) * 0.30)))
            .padding(.bottom, 12)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        }
        .font(.system(size: 13)).foregroundStyle(Color.helixConversation)
        .background(Color.helixSidebar)
        .task(id: !search.isEmpty) {
            guard !search.isEmpty else { index = nil; return }
            let files = try? await HelixProjectFiles.read(roots)
            if !Task.isCancelled { index = files }
        }
        .task(id: Lookup(text: search, ready: index != nil)) {
            let text = search
            guard !text.isEmpty, let index else { matches = []; answered = ""; return }
            guard let result = try? await index.matches(text), !Task.isCancelled else { return }
            matches = result
            answered = text
            if pending == query { submit() }
        }
        .onChange(of: entry) {
            pending = nil
            selection = 0
            invalid = false
        }
    }

    private struct Lookup: Equatable {
        let text: String
        let ready: Bool
    }

    private var heading: some View {
        HStack(spacing: 8) {
            HelixGlyph(.workspace, size: 19).foregroundStyle(Color.helixMint)
            Text("Workspace").font(.system(size: 16, weight: .semibold))
                .fixedSize().accessibilityAddTraits(.isHeader)
                .accessibilityIdentifier("helix.workspace.start")
            Spacer(minLength: 2)
            if let root = roots.first {
                Text(verbatim: (root as NSString).lastPathComponent)
                    .font(.system(size: 12)).lineLimit(1).truncationMode(.middle)
                    .foregroundStyle(Color.helixMuted).help(root)
            }
        }
    }

    private func focusSearch() {
        let window = tab.addressArea?.window
        guard window?.helixComposing != true else { return }
        if !focused {
            returnTo = HelixFocusTarget(in: window)
            focused = true
        } else if let editor = window?.firstResponder as? NSTextView, editor.isFieldEditor {
            editor.selectAll(nil)
        }
    }

    private func cancelSearch() {
        guard tab.addressArea?.window?.helixComposing != true else { return }
        if let previous = returnTo {
            returnTo = nil
            webOnly = false
            entry = ""
            invalid = false
            if !previous.restore() { focused = false }
        } else if webOnly || !entry.isEmpty {
            reset()
        } else {
            focused = false
        }
    }

    private var field: some View {
        HStack(spacing: 8) {
            HelixGlyph(webOnly ? HelixIcon.globe : .search, size: 16).foregroundStyle(Color.helixMuted)
            TextField(webOnly ? "Search the web or enter a URL" : "Search files or enter a URL", text: $entry)
                .textFieldStyle(.plain).focused($focused).focusEffectDisabled().lineLimit(1)
                .background(AddressArea(tab: tab).allowsHitTesting(false))
                .onSubmit(submit)
                .onKeyPress(.downArrow) { move(1) }
                .onKeyPress(.upArrow) { move(-1) }
                .onExitCommand(perform: cancelSearch)
                .onChange(of: focused) { if !focused { returnTo = nil } }
                .accessibilityIdentifier("helix.browser.address")
                .accessibilityLabel(webOnly ? "Search the web or enter a URL" : "Search files or enter a URL")
                .accessibilityHint("Return opens the selection. Escape cancels editing.")
            if busy { ProgressView().controlSize(.small) }
            if !entry.isEmpty || webOnly {
                HelixIconButton("xmark", webOnly ? "Search files and web" : "Clear search", id: "workspace.clear",
                                hint: "Clears the field and restores file and web search.", size: 20, action: reset)
            } else {
                Button("⌘L", action: focusSearch)
                    .buttonStyle(.plain).foregroundStyle(Color.helixMuted)
                    .font(.system(size: 11, weight: .medium))
                    .accessibilityLabel("Focus search")
                    .accessibilityIdentifier("helix.browser.focusAddress")
            }
        }
        .background {
            Button("Focus search", action: focusSearch).keyboardShortcut("l", modifiers: .command)
                .opacity(0).accessibilityHidden(true)
        }
        .padding(.horizontal, 12).frame(height: 42)
        .background(Color.helixSurface, in: HelixShape(11, .continuous))
        .overlay(HelixShape(11, .continuous)
            .strokeBorder(focused ? Color.helixMint : Color.helixComposerLine,
                          lineWidth: contrast == .increased ? 2 : 1))
    }

    private func reset() {
        webOnly = false
        entry = ""
        invalid = false
        focused = true
    }

    private func header(_ text: String) -> some View {
        Text(text).font(.system(size: 12, weight: .medium)).foregroundStyle(Color.helixMuted)
            .accessibilityAddTraits(.isHeader)
    }

    private func shortcuts(width: CGFloat) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            header("Open")
            LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 8), count: width < 460 ? 2 : 4), spacing: 8) {
                Shortcut("Changes", "plus.forwardslash.minus", .helixMint) {
                    if let changes { broker.useStartPage(changes) }
                }
                .disabled(changes == nil)
                .help(changes == nil ? "Open a chat to see changes" : "Review task and project changes")
                Shortcut("Terminal", "terminal", .helixIris) { broker.openTerminal(in: roots.first) }
                    .help(roots.first ?? "Choose a folder to open in Terminal")
                Shortcut("Files", "folder", .helixAmber) { broker.useStartPage(broker.chooseFile) }
                    .accessibilityIdentifier("helix.workspace.openFile")
                    .help("Open files or drop them here")
                Shortcut("Web", "globe", .helixAzure) {
                    webOnly = true
                    focused = true
                }
                .accessibilityIdentifier("helix.workspace.browse")
                .help("Search the web or open a local server")
            }
            if !workspace.recents.isEmpty {
                header("Recent").padding(.top, 12)
                VStack(spacing: 0) {
                    ForEach(workspace.recents.prefix(8)) { item in
                        HelixNavRow(item.name, HelixDocumentKind.icon(item.path), id: "workspace.recent.\(item.id)") { open(.init(path: item.path)) }
                            .help(item.path)
                    }
                }
            }
        }
    }

    private var results: some View {
        // The lazy rows must read the same result set that supplied their indices.
        let files = self.files
        return ScrollViewReader { reader in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 2) {
                    if !files.isEmpty {
                        header("Files").padding(.bottom, 5)
                        ForEach(files.indices, id: \.self) { position in
                            let file = files[position]
                            FileRow(file: file, selected: selection == position) { open(.init(path: file.path)) }
                                .id(position)
                        }
                    }
                    if !busy {
                        if files.isEmpty, let local = typedFile {
                            HelixNavRow(query, HelixDocumentKind.icon(local.path), id: "workspace.localFile", selected: true) { open(local) }
                        } else if let url = HelixBrowserSafety.destination(for: query) {
                            HelixNavRow(url.host == "www.google.com" && url.path == "/search" ? "Search the web" : "Open in Web",
                                        "globe", id: "workspace.webResult", selected: selection == files.count) { navigate(url) }
                                .id(files.count)
                        }
                    }
                }
            }
            .onChange(of: selection) { reader.scrollTo(selection) }
            .onChange(of: answered) { reader.scrollTo(0, anchor: .top) }
        }
    }

    private func move(_ delta: Int) -> KeyPress.Result {
        guard !files.isEmpty else { return .ignored }
        let count = files.count + (HelixBrowserSafety.destination(for: query) == nil ? 0 : 1)
        selection = (selection + count + delta) % count
        return .handled
    }

    private var typedFile: HelixDocumentAddress? {
        HelixDocumentAddress(typed: query, roots: webOnly ? [] : roots)
    }

    private func submit() {
        guard !query.isEmpty else { return }
        if selection == 0, let file = typedFile {
            return open(file)
        }
        // Return during the first directory walk must not send a filename to a web search.
        if busy { pending = query; return }
        if files.indices.contains(selection) { return open(.init(path: files[selection].path)) }
        guard let url = HelixBrowserSafety.destination(for: query) else { invalid = true; return }
        navigate(url)
    }

    private func open(_ file: HelixDocumentAddress) {
        focused = false
        broker.useStartPage { broker.openDocument(file) }
    }

    private func navigate(_ url: URL) {
        focused = false
        tab.load(url)
    }

    private struct Shortcut: View {
        let title: String
        let icon: String
        let tint: Color
        let action: () -> Void
        @Environment(\.isEnabled) private var enabled
        @Environment(\.colorSchemeContrast) private var contrast
        @State private var hover = false

        init(_ title: String, _ icon: String, _ tint: Color, action: @escaping () -> Void) {
            self.title = title
            self.icon = icon
            self.tint = tint
            self.action = action
        }

        var body: some View {
            Button(action: action) {
                VStack(spacing: 7) {
                    HelixGlyph(icon, size: 20)
                        .foregroundStyle(enabled && contrast == .standard ? tint : Color.helixConversation)
                    Text(title).font(.system(size: 12.5, weight: .medium)).lineLimit(1)
                }
                .frame(maxWidth: .infinity).frame(height: 70)
                .background(enabled && hover ? Color.helixHover : .helixSurface, in: HelixShape(10, .continuous))
                .overlay(HelixShape(10, .continuous).strokeBorder(contrast == .increased ? Color.helixMuted : .helixLine))
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain).onHover { hover = $0 }
            .accessibilityLabel(title)
        }
    }

    private struct FileRow: View {
        let file: HelixProjectFiles.File
        let selected: Bool
        let action: () -> Void
        @State private var hover = false

        var body: some View {
            Button(action: action) {
                HStack(spacing: 8) {
                    HelixGlyph(HelixDocumentKind.icon(file.path), size: 15)
                    Text(verbatim: file.name).lineLimit(1).truncationMode(.middle).layoutPriority(1)
                    if !file.parent.isEmpty {
                        Text(verbatim: file.parent).font(.caption).lineLimit(1).truncationMode(.head)
                            .foregroundStyle(selected ? Color.helixRowSelectionInk : .helixMuted)
                    }
                    Spacer(minLength: 0)
                    if selected { Image(systemName: "return").font(.caption).accessibilityHidden(true) }
                }
                .padding(.horizontal, 9).frame(height: 32)
                .foregroundStyle(selected ? Color.helixRowSelectionInk : .helixConversation)
                .background(selected ? Color.helixRowSelection : hover ? .helixHover : .clear, in: HelixShape(8))
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain).onHover { hover = $0 }.help(file.path)
            .accessibilityLabel(file.relative)
            .accessibilityAddTraits(selected ? .isSelected : [])
        }
    }
}
