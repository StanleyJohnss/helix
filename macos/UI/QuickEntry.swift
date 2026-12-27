import AppKit
import Carbon.HIToolbox
import SwiftUI

/// What the panel holds between openings. The draft belongs to no chat until
/// it is sent.
@MainActor final class HelixQuickEntryState: ObservableObject {
    let draft = HelixDraft()
    @Published var project: String?
    @Published var error: String?
    @Published var choosingModel = false
    /// The chat the message will start. Kept until the service confirms it.
    var thread = UUID().uuidString.lowercased()
    /// The message last handed to the service under `thread`.
    var attempted: String?
    /// What the panel chose for a send whose reply may have been lost.
    struct Target: Equatable {
        let project: String?
        let account, model, effort, speed: String
        let mailbox: String?
    }
    var attemptedTarget: Target?

    var isEmpty: Bool {
        draft.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && draft.files.isEmpty && draft.pendingPaste == 0
    }

    /// What a repeated send must match to count as the same message.
    var message: String { ([draft.text, project ?? ""] + draft.files).joined(separator: "\0") }

    func clear() {
        draft.text = ""
        draft.files = []
        draft.model = ""
        draft.effort = ""
        draft.speed = ""
        draft.speedReset = false
        error = nil
        attempted = nil
        attemptedTarget = nil
        thread = UUID().uuidString.lowercased()
    }
}

/// Keeps the panel in front of other apps without making Helix active.
@MainActor final class HelixQuickEntry: NSObject, NSWindowDelegate {
    private let session: HelixSession
    private(set) var panel: HelixQuickPanel?
    private var choosing = false

    init(_ session: HelixSession) {
        self.session = session
        super.init()
        session.closeQuickEntry = { [weak self] in self?.close() }
    }

    func toggle() {
        if let panel, panel.isVisible, panel.isKeyWindow { close() } else { open() }
    }

    func open() {
        guard !session.restarting else { return }
        if let panel, panel.isVisible {
            position(panel)
            panel.makeKeyAndOrderFront(nil)
            return
        }
        let state = session.quick
        if state.isEmpty { state.project = session.project?.recordID }
        let panel = HelixQuickPanel(
            contentRect: NSRect(origin: .zero, size: HelixQuickEntryView.size),
            styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false
        )
        panel.title = "Quick Entry"
        panel.isReleasedWhenClosed = false
        panel.isOpaque = false
        panel.backgroundColor = .clear
        // The view draws its own shadow; the window is larger than the card.
        panel.hasShadow = false
        panel.level = .floating
        panel.collectionBehavior = [.moveToActiveSpace, .fullScreenAuxiliary, .transient]
        panel.hidesOnDeactivate = false
        panel.canHide = false
        panel.isMovableByWindowBackground = true
        panel.delegate = self
        panel.dismiss = { [weak self] in self?.close() }
        let host = NSHostingView(rootView: HelixQuickEntryView(
            session: session, state: state, draft: state.draft,
            choose: { [weak self] in self?.chooseFiles() }, send: { [weak self] in self?.send() }))
        host.sizingOptions = []
        host.safeAreaRegions = []
        panel.contentView = host
        self.panel = panel
        position(panel)
        state.draft.focus += 1
        #if HELIX_UI_TESTING
        // A check never takes the keyboard from the user.
        if ProcessInfo.processInfo.environment["HELIX_UI_SMOKE"] != nil { return }
        #endif
        panel.makeKeyAndOrderFront(nil)
    }

    // A nonempty draft can stay visible while the user moves to a different display.
    private func position(_ panel: NSPanel) {
        let pointer = NSEvent.mouseLocation
        if let screen = NSScreen.screens.first(where: { $0.frame.contains(pointer) }) ?? .main,
           !panel.isVisible || panel.screen !== screen {
            let area = screen.visibleFrame
            panel.setFrameOrigin(NSPoint(x: (area.midX - panel.frame.width / 2).rounded(),
                                         y: (area.maxY - area.height * 0.18 - panel.frame.height).rounded()))
        }
    }

    /// The text and files stay for the next opening.
    func close() {
        guard let panel else { return }
        self.panel = nil
        panel.delegate = nil
        session.quick.choosingModel = false
        panel.orderOut(nil)
        // The view follows every snapshot, so it must not outlive the panel.
        panel.contentView = nil
    }

    func windowDidResignKey(_ notification: Notification) {
        // A started message stays in view, for example while dragging a file to it.
        if !choosing, !session.quick.choosingModel, session.quick.isEmpty { close() }
    }

    private func chooseFiles() {
        guard !choosing else { return }
        choosing = true
        let open = NSOpenPanel()
        open.canChooseDirectories = true
        open.canChooseFiles = true
        open.allowsMultipleSelection = true
        // The service must see a link to refuse one that leaves the project.
        open.resolvesAliases = false
        open.prompt = "Attach"
        open.level = .modalPanel
        open.begin { [weak self] response in
            MainActor.assumeIsolated {
                guard let self else { return }
                self.choosing = false
                if response == .OK, !self.session.quick.draft.sending { self.session.quick.draft.attach(open.urls, referencing: true) }
                self.panel?.makeKeyAndOrderFront(nil)
            }
        }
    }

    func send() {
        Task {
            if await session.startQuickEntry() { close() } else if panel == nil, let error = session.quick.error {
                // Closed while sending. The message still waits in the panel.
                session.failure = "Quick entry didn’t start the chat. " + error
            }
        }
    }
}

final class HelixQuickPanel: NSPanel {
    var dismiss: () -> Void = {}

    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { false }
    override func performClose(_ sender: Any?) { dismiss() }

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        // The keys go to Helix while another app is in front. Command-Q must not quit Helix unseen.
        // `characters` holds "q" on a Russian layout too, as the menu sees it.
        if !NSApp.isActive, event.modifierFlags.intersection([.command, .shift, .option, .control]) == .command,
           event.characters?.lowercased() == "q" {
            dismiss()
            return true
        }
        return super.performKeyEquivalent(with: event)
    }

    override func sendEvent(_ event: NSEvent) {
        // Esc while an input method is composing belongs to the input method.
        if event.type == .keyDown, event.keyCode == UInt16(kVK_Escape),
           !helixComposing, !helixHasPopover, attachedSheet == nil {
            dismiss()
            return
        }
        super.sendEvent(event)
    }
}

struct HelixQuickEntryView: View {
    static let size = NSSize(width: 688, height: 420)

    @ObservedObject var session: HelixSession
    @ObservedObject var state: HelixQuickEntryState
    @ObservedObject var draft: HelixDraft
    let choose: () -> Void
    let send: () -> Void
    @StateObject private var slash = HelixSlashController()
    @State private var height: CGFloat = 40
    @State private var writing = false
    @State private var focused = false
    @State private var hoveringFiles = false

    private var type: HelixTypography { session.typography.themed(.current) }
    private var project: HelixObject? { session.projects.first { $0.recordID == state.project } }
    private var blocker: String? { session.quickEntryBlocker }
    private var canSend: Bool {
        blocker == nil && !state.isEmpty && draft.pendingPaste == 0 && !draft.sending
    }

    var body: some View {
        let border = HelixShape(20, .continuous)
        let lift = HelixStyle.current.lift
        VStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 8) {
                if !draft.files.isEmpty || draft.pendingPaste > 0 {
                    HelixDraftFiles(draft: draft) { path in
                        session.removeAttachment(path, from: draft)
                    }
                }
                ZStack(alignment: .topLeading) {
                    if draft.text.isEmpty {
                        Text("Message Helix").font(type.body).foregroundStyle(Color.helixPlaceholder)
                            .allowsHitTesting(false).accessibilityHidden(true)
                    }
                    HelixMessageEditor(draft: draft, slash: slash, height: $height, writing: $writing, focused: $focused,
                                       scope: "quickEntry", attach: attach, paste: { data in
                                           session.attachPaste(data, to: draft) { state.error = $0 }
                                       }) {
                                           if canSend { send() }
                                       }
                        .frame(height: height)
                }
                .padding(.horizontal, 4)
                if let message = state.error ?? blocker ?? speedNotice {
                    Text(message).font(type.regular(12)).foregroundStyle(Color.helixMuted)
                        .fixedSize(horizontal: false, vertical: true).padding(.horizontal, 4)
                }
                controls
            }
            .disabled(draft.sending)
            .helixLocalAccent(HelixStyle.current.colors.surfaceAccent)
            .padding(.horizontal, 10).padding(.top, 14).padding(.bottom, 9)
            .background {
                // Leave the space outside the card transparent. Only the backing
                // shape casts a shadow, keeping the AppKit editor on its own layer.
                border.fill(Color.helixCanvas)
                    .shadow(color: lift?.color ?? Color(nsColor: HelixTone.srgb(0, alpha: 0.22)),
                            radius: lift == nil ? 14 : 0, x: lift?.x ?? 0, y: lift?.y ?? 6)
                HelixBackdrop(color: .helixComposer).clipShape(border)
            }
            .overlay {
                let accent = hoveringFiles || (focused && HelixStyle.current.overridesAccent)
                border.strokeBorder(accent ? Color.helixSurfaceMint : .helixComposerLine,
                                    lineWidth: hoveringFiles ? 2 : max(1, HelixStyle.current.frame))
                    .allowsHitTesting(false)
            }
            .overlay { HelixFrameMark() }
            .dropDestination(for: URL.self) { urls, _ in
                guard !draft.sending, !urls.isEmpty, urls.allSatisfy(\.isFileURL) else { return false }
                attach(urls)
                return true
            } isTargeted: { hoveringFiles = $0 && !draft.sending }
            Spacer(minLength: 0)
        }
        .padding(24)
        .frame(width: Self.size.width, height: Self.size.height)
        .environment(\.helixType, type)
        .helixStandardSurface()
        .modifier(HelixInks())
        .id(HelixStyle.current.renderID)
        .onChange(of: draft.text) { state.error = nil }
        .onChange(of: draft.model) { state.error = nil }
        .onChange(of: draft.effort) { state.error = nil }
    }

    private var speedNotice: String? {
        draft.speedReset && draft.mode == "local" ? "The selected speed is unavailable. Using Standard." : nil
    }

    private var modelButton: some View {
        let model = session.quickEntryModel
        let name = HelixFormat.modelName(model.string("display_name", model.string("slug")))
        let effort = draft.effort.isEmpty ? model.string("default_effort") : draft.effort
        let speed = draft.mode == "local" ? HelixSpeed.offered(by: model).first { $0.id == draft.speed } : nil
        let summary = [name, HelixEffortPicker.label(effort), speed?.name].compactMap { $0 }.joined(separator: ", ")
        return Button { state.choosingModel = true } label: {
            HelixEffortLabel(model: name, effort: effort, levels: model.strings("effort_levels"),
                             presented: state.choosingModel, speed: speed)
        }
        .buttonStyle(.plain)
        .help("Choose a model and reasoning effort for this chat")
        .accessibilityLabel("Model and reasoning effort")
        .accessibilityValue(summary)
        .accessibilityIdentifier("helix.quickEntry.model")
        .accessibilityHint("Choose the model and effort for this chat.")
        .overlay(alignment: .trailing) {
            Color.clear.frame(width: HelixEffortLabel.anchorWidth).allowsHitTesting(false).accessibilityHidden(true)
                .popover(isPresented: $state.choosingModel, arrowEdge: .bottom) {
                    HelixEffortPicker(
                        model: model, models: session.provider.rows("models"), selection: $draft.effort,
                        speed: Binding(get: { draft.speed }, set: { draft.speed = $0; draft.speedReset = false }),
                        chooseModel: session.selectQuickEntryModel
                    )
                }
        }
        .onChange(of: state.choosingModel) { _, open in
            if open { session.refreshModels() } else { draft.focus += 1 }
        }
    }

    private var controls: some View {
        HStack(spacing: 8) {
            HelixIconButton("plus", "Attach files or folders", id: "quickEntry.attach",
                            hint: "Opens a file picker for this draft.", size: 28, action: choose)
            Menu {
                Picker("Project", selection: $state.project) {
                    Text("No project").tag(String?.none)
                    ForEach(session.projects, id: \.recordID) { Text($0.string("name")).tag(Optional($0.recordID)) }
                }
                .pickerStyle(.inline).labelsHidden()
            } label: {
                Label(project?.string("name") ?? "No project", systemImage: "folder").lineLimit(1).truncationMode(.middle)
            }
            .menuStyle(.borderlessButton)
            .frame(maxWidth: 225, alignment: .leading)
            .accessibilityLabel("Project")
            .accessibilityValue(project?.string("name") ?? "No project")
            .accessibilityIdentifier("helix.quickEntry.project")
            .accessibilityHint("Choose where to start the chat.")
            .help(project?.folderHint ?? "Start the chat without a project")
            Spacer(minLength: 8)
            modelButton.layoutPriority(1)
            Button(action: send) {
                HelixGlyph(.send)
                    .foregroundStyle(canSend ? Color.helixSendInk : .helixMuted)
                    .frame(width: 30, height: 30)
                    .background(canSend ? Color.helixSend : Color.helixTint, in: HelixShape(10, .continuous))
                    .contentShape(Rectangle())
            }
            .buttonStyle(HelixPressStyle())
            .disabled(!canSend)
            .accessibilityLabel(draft.sending ? "Starting" : "Start chat")
            .accessibilityIdentifier("helix.quickEntry.send")
            .accessibilityHint("Sends this message in a new chat.")
            .help("Return starts a chat. Shift-Return adds a line. Esc closes.")
        }
        .font(type.regular(13))
        .foregroundStyle(Color.helixMuted)
        .frame(height: 30)
    }

    private func attach(_ urls: [URL]) {
        guard !draft.sending else { return }
        state.error = nil
        draft.attach(urls, referencing: true)
    }
}
