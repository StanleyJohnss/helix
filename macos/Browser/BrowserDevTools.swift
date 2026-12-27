import SwiftUI
import WebKit

@MainActor
struct BrowserDevToolsButton: View {
    @ObservedObject var tab: HelixWebTab
    let broker: HelixBrowserBroker

    var body: some View {
        HelixIconButton("chevron.left.forwardslash.chevron.right", "DevTools", id: "devTools.toggle",
                        hint: "Shows or hides DevTools for this page. Option-Command-J.", size: 27,
                        selected: tab.devToolsVisible) {
            broker.manual(tab)
            tab.devToolsVisible.toggle()
        }
        .keyboardShortcut("j", modifiers: [.command, .option])
        .help("Toggle DevTools (⌥⌘J)")
        .disabled(tab.address.isEmpty || tab.pdf || tab.failure != nil)
    }
}

/// Keep the web view and its overlays in one coordinate system. Changing a
/// device preset never replaces the page or changes its zoom factor.
@MainActor
struct BrowserDevToolsPage<Page: View>: View {
    @ObservedObject var tab: HelixWebTab
    let broker: HelixBrowserBroker
    @ViewBuilder let content: () -> Page

    var body: some View {
        GeometryReader { bounds in
            VStack(spacing: 0) {
                GeometryReader { area in
                    let size = tab.preview.size ?? area.size
                    let scale = min(1, area.size.width / max(1, size.width), area.size.height / max(1, size.height))
                    content()
                        .frame(width: size.width, height: size.height)
                        .scaleEffect(scale)
                        .position(x: area.size.width / 2, y: area.size.height / 2)
                }
                .clipped()
                .background(Color.helixWell)
                if tab.devToolsVisible, !tab.address.isEmpty, !tab.pdf, tab.failure == nil {
                    Divider()
                    BrowserDevToolsDrawer(tab: tab, broker: broker, width: bounds.size.width)
                        .id(tab.id)
                        .frame(height: min(340, max(146, bounds.size.height * 0.39), bounds.size.height * 0.76))
                }
            }
        }
    }
}

@MainActor
private struct BrowserDevToolsDrawer: View {
    @ObservedObject var tab: HelixWebTab
    let broker: HelixBrowserBroker
    let width: CGFloat
    enum Pane: String, CaseIterable { case console = "Console", network = "Network", elements = "Elements" }
    private struct Refresh: Equatable {
        var pane: Pane
        var loading: Bool
        var change: Int
    }

    @State private var pane = Pane.console
    @State private var level = "All"
    @State private var expression = ""
    @State private var showSafari = false
    @State private var picking = false
    @State private var element: HelixObject?
    @State private var rows: [DiagnosticRow] = []
    @State private var problem: String?
    @State private var change = 0

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 4) {
                ViewThatFits(in: .horizontal) {
                    panePicker.pickerStyle(.segmented).fixedSize()
                    Menu { panePicker.pickerStyle(.inline) } label: { Text(pane.rawValue) }
                        .menuStyle(.borderlessButton).fixedSize()
                        .accessibilityLabel("DevTools panel").accessibilityValue(pane.rawValue)
                }
                Spacer(minLength: 0)
                viewport
                HelixIconButton("safari", "Safari Web Inspector", id: "devTools.safari",
                                hint: "Shows how to inspect this page with Safari.", size: 24) { showSafari = true }
                    .popover(isPresented: $showSafari) { inspectorHelp }
                HelixIconButton("xmark", "Close DevTools", id: "devTools.close",
                                hint: "Keeps the page open.", size: 24) {
                    broker.manual(tab)
                    tab.devToolsVisible = false
                }
            }
            .padding(.horizontal, 8).padding(.vertical, 5)
            Divider()
            if let problem {
                Text(problem).foregroundStyle(Color.helixBad).padding(6)
            }
            if pane == .elements {
                elements
            } else {
                events
            }
        }
        .font(.system(size: 12))
        .background(Color.helixSurface)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("DevTools")
        .onReceive(tab.diagnosticsChanged) { change += 1 }
        .task(id: Refresh(pane: pane, loading: tab.loading, change: change)) {
            guard !tab.loading, pane != .elements else { return }
            do {
                let result = try await HelixWebDiagnostics.read(tab.web, request: query, watch: true)
                guard !Task.isCancelled else { return }
                rows = result.rows(pane == .console ? "entries" : "requests").map(DiagnosticRow.init)
                problem = nil
            } catch {
                if !Task.isCancelled { problem = error.localizedDescription }
            }
        }
        .onChange(of: pane) { reset() }
        .onChange(of: tab.loading) { _, loading in if loading { reset() } }
        .onDisappear { reset() }
    }

    private var panePicker: some View {
        Picker("DevTools", selection: $pane) {
            ForEach(Pane.allCases, id: \.self) { Text($0.rawValue).tag($0) }
        }
        .labelsHidden().controlSize(.small)
    }

    private var query: HelixObject { ["action": pane == .console ? "console" : "network"] }

    private func reset() {
        if picking { tab.stopPicking() }
        if tab.resident { HelixWebDiagnostics.stopWatching(tab.web) }
        rows = []
        element = nil
        problem = nil
    }

    private var viewport: some View {
        Menu {
            preset("Responsive", .responsive)
            preset("Desktop · 1440 × 900", .desktop)
            preset("Mobile · 390 × 844", .mobile)
        } label: {
            let symbol = tab.preview == .mobile ? "iphone" : "display"
            if width >= 440 { Label(tab.preview.name.capitalized, systemImage: symbol) }
            else { Image(systemName: symbol) }
        }
        .menuStyle(.borderlessButton).fixedSize()
        .accessibilityLabel("Viewport")
        .accessibilityValue(tab.preview.name)
        .help("Viewport · " + tab.preview.name.capitalized)
    }

    private func preset(_ label: String, _ value: HelixWebViewport) -> some View {
        Button {
            broker.manual(tab)
            tab.setPreview(value)
        } label: {
            if tab.preview == value { Label(label, systemImage: "checkmark") }
            else { Text(label) }
        }
    }

    // WebKit exposes its inspector through Safari’s Develop menu.
    private var inspectorHelp: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Open Web Inspector").font(.headline)
            Text("In Safari, choose Develop → This Mac → Helix, then select this page.")
            Text(tab.title).fontWeight(.medium).lineLimit(2).textSelection(.enabled)
            Text("If Develop is missing, turn on web developer features in Safari → Settings → Advanced.")
                .foregroundStyle(Color.helixMuted)
            if let app = NSWorkspace.shared.urlForApplication(withBundleIdentifier: "com.apple.Safari") {
                Button("Open Safari") {
                    NSWorkspace.shared.openApplication(at: app, configuration: .init())
                    showSafari = false
                }
                .buttonStyle(.helixSoft)
            }
        }
        .frame(width: 266, alignment: .leading).fixedSize(horizontal: false, vertical: true)
        .padding(16)
    }

    private var events: some View {
        let filtered = pane == .network || level == "All" ? rows : rows.filter { $0.data.string("level") == level }
        return VStack(spacing: 0) {
            HStack(spacing: 8) {
                if pane == .console {
                    Menu {
                        Picker("Level", selection: $level) {
                            Text("All levels").tag("All")
                            ForEach(["log", "info", "warn", "error"], id: \.self) { Text($0.capitalized).tag($0) }
                        }
                        .pickerStyle(.inline).labelsHidden()
                    } label: {
                        Text(level == "All" ? "All levels" : level.capitalized)
                    }
                    .menuStyle(.borderlessButton).fixedSize()
                    .accessibilityLabel("Console level").accessibilityValue(level.capitalized)
                }
                Text(countLabel(filtered.count)).foregroundStyle(Color.helixMuted)
                Spacer()
                HelixIconButton("trash", "Clear " + pane.rawValue, id: "devTools.clear",
                                hint: "Removes the recorded entries from this panel.", size: 22) { clear() }
                    .disabled(rows.isEmpty)
            }
            .controlSize(.small).padding(.horizontal, 10).padding(.vertical, 4)
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(filtered) { item in
                        Divider()
                        if pane == .console { item.message }
                        else { item.request }
                    }
                }
            }
            .defaultScrollAnchor(pane == .console ? .bottom : .top)
            .overlay {
                if filtered.isEmpty {
                    Text(pane == .console ? "No messages" : "No fetch or XHR requests")
                        .foregroundStyle(Color.helixMuted)
                }
            }
            .background(Color.helixCanvas)
            if pane == .console {
                Divider()
                HStack(spacing: 6) {
                    HelixGlyph("chevron.right", size: 13).foregroundStyle(Color.helixMint)
                    TextField("Evaluate JavaScript", text: $expression)
                        .textFieldStyle(.plain).font(.system(size: 12, design: .monospaced))
                        .onSubmit(evaluate)
                    HelixIconButton("return", "Run JavaScript", id: "devTools.run",
                                    hint: "Evaluates the expression on this page.", size: 22, action: evaluate)
                        .disabled(expression.isEmpty || tab.loading)
                }
                .padding(.horizontal, 10).padding(.vertical, 5)
            }
        }
    }

    private func countLabel(_ count: Int) -> String {
        let noun = pane == .console ? "message" : "request"
        return "\(count) " + noun + (count == 1 ? "" : "s")
    }

    private func clear() {
        broker.manual(tab)
        var request = query
        request["clear"] = true
        Task {
            do { _ = try await HelixWebDiagnostics.read(tab.web, request: request); change += 1 }
            catch { problem = error.localizedDescription }
        }
    }

    private func evaluate() {
        guard !expression.isEmpty, !tab.loading else { return }
        broker.manual(tab)
        let value = expression, address = tab.address
        expression = ""
        Task {
            do { try await HelixWebDiagnostics.evaluate(value, at: address, in: tab.web); level = "All" }
            catch { problem = error.localizedDescription }
        }
    }

    private var elements: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Button(action: pick) {
                    Label(picking ? "Cancel" : "Pick Element", systemImage: "cursorarrow.rays")
                }
                .buttonStyle(.helixSoft).disabled(tab.loading)
                if picking { Text("Click an element on the page.").foregroundStyle(Color.helixMuted) }
                Spacer()
            }
            .controlSize(.small).padding(8)
            ScrollView {
                if let element {
                    let rect = element.object("rect")
                    let classes = element.strings("classes").map { "." + $0 }.joined()
                    VStack(alignment: .leading, spacing: 7) {
                        Text(element.string("tag") + classes).fontWeight(.semibold)
                        Text("\(rect.number("width")) × \(rect.number("height")) at (\(rect.number("x")), \(rect.number("y")))")
                            .foregroundStyle(Color.helixMuted)
                        Text([element.string("role"), element.string("name")].filter { !$0.isEmpty }.joined(separator: " · "))
                        if !element.string("text").isEmpty { Text(element.string("text")) }
                        properties("Attributes", element.object("attributes"))
                        properties("Computed styles", element.object("styles"))
                    }
                    .frame(maxWidth: .infinity, alignment: .leading).padding(10)
                    .font(.system(size: 12, design: .monospaced)).textSelection(.enabled)
                }
            }
            .frame(maxWidth: .infinity).background(Color.helixCanvas)
        }
    }

    @ViewBuilder private func properties(_ heading: String, _ values: HelixObject) -> some View {
        if !values.isEmpty {
            Text(heading).font(.headline).padding(.top, 4)
            ForEach(values.keys.sorted(), id: \.self) { key in
                HStack(alignment: .top) {
                    Text(key).foregroundStyle(Color.helixMuted)
                    Text(values.string(key))
                }
            }
        }
    }

    private func pick() {
        if picking { tab.stopPicking(); return }
        broker.manual(tab)
        picking = true
        problem = nil
        tab.web.window?.makeFirstResponder(tab.web)
        Task {
            defer { picking = false }
            do { if let hit = try await tab.pickElement() { element = hit } }
            catch { if !tab.loading { problem = error.localizedDescription } }
        }
    }
}

private struct DiagnosticRow: Identifiable {
    let data: HelixObject
    var id: Int64 { data.number("id") }

    var message: some View {
        let level = data.string("level")
        let time = Date(timeIntervalSince1970: Double(data.number("timestamp")) / 1000)
        return HStack(alignment: .firstTextBaseline, spacing: 7) {
            Text(time, format: .dateTime.hour().minute().second()).foregroundStyle(Color.helixMuted)
            Text(level).foregroundStyle(level == "error" ? Color.helixBad : level == "warn" ? .helixAmber : .helixOutput)
            Text(data.string("text")).frame(maxWidth: .infinity, alignment: .leading)
        }
        .textSelection(.enabled).padding(.horizontal, 10).padding(.vertical, 5)
        .font(.system(size: 11, design: .monospaced))
    }

    var request: some View {
        DisclosureGroup {
            VStack(alignment: .leading, spacing: 5) {
                Text(data.string("url"))
                if !data.string("error").isEmpty { Text(data.string("error")).foregroundStyle(Color.helixBad) }
                detail("Request headers", "request_headers")
                detail("Request body", "request_body")
                detail("Response headers", "response_headers")
                detail("Response body", "response_body")
            }
            .textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading).padding(.vertical, 6)
        } label: {
            HStack(spacing: 7) {
                Text(data.string("method")).fontWeight(.medium)
                Text(data["status"] == nil ? "…" : String(data.number("status")))
                    .foregroundStyle(data["error"] == nil ? Color.helixOutput : Color.helixBad)
                Text(data.string("url")).lineLimit(1).truncationMode(.middle)
                Spacer(minLength: 0)
                if data["duration_ms"] != nil { Text("\(data.number("duration_ms")) ms").foregroundStyle(Color.helixMuted) }
            }
            .lineLimit(1)
        }
        .font(.system(size: 11, design: .monospaced)).padding(.horizontal, 10).padding(.vertical, 5)
    }

    @ViewBuilder private func detail(_ title: String, _ field: String) -> some View {
        if !data.string(field).isEmpty {
            Text(title).font(.subheadline.bold()).padding(.top, 3)
            Text(data.string(field))
        }
    }
}
