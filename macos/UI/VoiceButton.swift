import AppKit
import Carbon.HIToolbox
import SwiftUI

/// The same control in Quick Entry and the chat. The active state belongs to
/// the draft, never to the screen position SwiftUI might reuse for another chat.
@MainActor struct HelixVoiceButton: View {
    let session: HelixSession
    let draft: HelixDraft
    let slash: HelixSlashController
    @Binding var quickRequest: Bool
    @ObservedObject private var voice = HelixVoiceInput.shared
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.helixType) private var type
    @State private var hovering = false
    @State private var press: Date?
    @State private var began = false
    @GestureState private var tracking = false

    init(session: HelixSession, draft: HelixDraft, slash: HelixSlashController,
         quickRequest: Binding<Bool> = .constant(false)) {
        self.session = session
        self.draft = draft
        self.slash = slash
        _quickRequest = quickRequest
    }

    private var quick: Bool { draft === session.quick.draft }
    private var phase: HelixVoiceInput.Phase { voice.owns(draft) ? voice.phase : .idle }
    private var issue: HelixVoiceIssue? {
        if case .failed(let problem) = phase { return problem }
        return nil
    }
    private var label: String {
        switch phase {
        case .listening: "Finish dictation"
        case .requesting: "Cancel microphone request"
        case .transcribing: "Cancel transcription"
        default: "Dictate a message"
        }
    }
    private var symbol: String {
        switch phase {
        case .requesting: "mic.badge.plus"
        case .listening: "waveform"
        case .transcribing: "ellipsis"
        default: "mic"
        }
    }

    var body: some View {
        Image(systemName: symbol)
            .font(.system(size: 15, weight: .medium))
            .symbolEffect(.pulse, isActive: phase.busy && !reduceMotion)
            .foregroundStyle(phase.busy ? Color.helixMint : hovering ? .helixConversation : .helixMuted)
            .frame(width: 28, height: 28)
            .background(phase.busy ? Color.helixMint.opacity(0.10) : hovering ? .helixTint : .clear,
                        in: HelixShape(8, .continuous))
            .contentShape(Rectangle())
            .onHover { hovering = $0 }
            .gesture(activation)
            .focusable()
            .onKeyPress(keys: [.space, .return], phases: .down) { _ in toggle(); return .handled }
            .accessibilityElement(children: .ignore)
            .accessibilityAddTraits(.isButton)
            .accessibilityLabel(label)
            .accessibilityValue(phase == .listening ? "Listening" : phase == .transcribing ? "Transcribing" : "")
            .accessibilityAction { toggle() }
            .help(phase.busy ? label : "Click to dictate or hold while you speak")
            .popover(isPresented: Binding(get: { issue != nil }, set: { if !$0 { voice.cancel(for: draft) } })) {
                if let issue { hint(issue) }
            }
            .onChange(of: quickRequest, initial: true) { _, requested in
                guard requested else { return }
                DispatchQueue.main.async {
                    guard quickRequest else { return }
                    quickRequest = false
                    toggle()
                }
            }
            .onChange(of: tracking) { _, down in
                if !down {
                    // A cancelled drag may never get onEnded.
                    DispatchQueue.main.async {
                        if press != nil && !tracking { release(held: true) }
                    }
                }
            }
            .onChange(of: session.settingsOpen) { _, open in
                if open && !quick { voice.cancel(for: draft) }
            }
            .onDisappear { voice.cancel(for: draft) }
    }

    /// Start on pointer down so a push-to-talk gesture catches the first
    /// syllable. A short click leaves recording active until the next click.
    private var activation: some Gesture {
        DragGesture(minimumDistance: 0)
            .updating($tracking) { _, state, _ in state = true }
            .onChanged { value in
                guard press == nil else { return }
                press = value.time
                began = !phase.busy
                toggle()
            }
            .onEnded { value in
                guard let press else { return }
                release(held: value.time.timeIntervalSince(press) >= 0.35)
            }
    }

    private func release(held: Bool) {
        press = nil
        if began && held { voice.finish(for: draft) }
        began = false
    }

    private func toggle() {
        guard !draft.sending else { return }
        if phase == .transcribing || phase == .requesting { voice.cancel(for: draft); return }
        if phase == .listening { voice.finish(for: draft); return }
        guard let editor = slash.voiceEditor(for: draft), let window = editor.window,
              window.makeFirstResponder(editor) else { return }
        let panel = quick
        let thread = session.threadID
        let project = panel ? session.projects.first { $0.recordID == session.quick.project } : session.project
        let broker = HelixBrowserBroker.shared
        let tabs = broker.workspace.documents.map(\.name) + broker.tabs.map(\.title)
        let settings = HelixVoicePreferences.current
        let locale = settings.language.locale(keyboard: Self.keyboardLanguage)
        let request = HelixVoiceRequest(settings: settings, locale: locale,
                                       localNames: draft.files + tabs + [project?.string("name") ?? ""],
                                       folders: project?.folderPaths ?? [])
        voice.begin(for: draft, editor: editor, request: request) { [weak session, weak draft, weak editor, weak slash] in
            guard let session, let draft, let editor, editor.window?.firstResponder === editor,
                  slash?.voiceEditor(for: draft) === editor, !draft.sending, !session.restarting,
                  editor.string == draft.text else { return false }
            if panel { return draft === session.quick.draft }
            return session.threadID == thread && session.current && !session.settingsOpen
        }
    }

    private static var keyboardLanguage: String? {
        guard let source = TISCopyCurrentKeyboardInputSource()?.takeRetainedValue(),
              let raw = TISGetInputSourceProperty(source, kTISPropertyInputSourceLanguages)
        else { return nil }
        return (Unmanaged<CFArray>.fromOpaque(raw).takeUnretainedValue() as? [String])?.first
    }

    private func hint(_ issue: HelixVoiceIssue) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(issue.message).font(type.regular(13)).foregroundStyle(Color.helixConversation)
                .fixedSize(horizontal: false, vertical: true)
            HStack {
                if let destination = settingsLink(issue) {
                    Button("Open System Settings…") {
                        voice.cancel(for: draft)
                        NSWorkspace.shared.open(destination)
                    }
                } else if issue == .whisperSetup || issue == .whisper {
                    Button("Voice Settings…") {
                        voice.cancel(for: draft)
                        session.openWindow()
                        session.openSettings("background")
                    }
                }
                Spacer()
                Button("Dismiss") { voice.cancel(for: draft) }
            }.buttonStyle(.link)
        }
        .padding(14).frame(width: 320)
        .background(Color.helixSurface)
    }

    private func settingsLink(_ issue: HelixVoiceIssue) -> URL? {
        let page: String
        switch issue {
        case .microphone: page = "com.apple.preference.security?Privacy_Microphone"
        case .speech: page = "com.apple.preference.security?Privacy_SpeechRecognition"
        case .offline: page = "com.apple.Keyboard-Settings.extension?Dictation"
        case .audio: page = "com.apple.Sound-Settings.extension?input"
        default: return nil
        }
        return URL(string: "x-apple.systempreferences:" + page)
    }
}
