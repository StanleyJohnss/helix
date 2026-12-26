import AppKit
import Carbon.HIToolbox
import SwiftUI

/// The shortcut that opens quick entry from any app. Off until chosen,
/// because every combination already means something to some app.
enum HelixQuickKey: String, CaseIterable, Identifiable {
    case off, option, shiftOption, shiftCommand

    var id: String { rawValue }
    var title: String {
        switch self {
        case .off: "Off"
        case .option: "⌥Space"
        case .shiftOption: "⇧⌥Space"
        case .shiftCommand: "⇧⌘Space"
        }
    }
    fileprivate var modifiers: Int {
        switch self {
        case .off: 0
        case .option: optionKey
        case .shiftOption: shiftKey | optionKey
        case .shiftCommand: shiftKey | cmdKey
        }
    }
    var voiceTitle: String { self == .off ? title : "⌃" + title }
}

/// Carbon hot keys need no Accessibility or Input Monitoring permission.
@MainActor final class HelixQuickKeys: ObservableObject {
    static let shared = HelixQuickKeys()
    private static let setting = "QuickEntryKey"
    private static let voiceSetting = "QuickEntryVoiceKey"

    @Published private(set) var key = HelixQuickKey.off
    @Published private(set) var refused = false
    @Published private(set) var voiceKey = HelixQuickKey.off
    @Published private(set) var voiceRefused = false
    var action: () -> Void = {}
    var dictate: () -> Void = {}
    private var registration: EventHotKeyRef?
    private var voiceRegistration: EventHotKeyRef?
    private var handler: EventHandlerRef?

    func restore() {
        #if !HELIX_UI_TESTING
        choose(UserDefaults.standard.string(forKey: Self.setting).flatMap(HelixQuickKey.init) ?? .off)
        chooseVoice(UserDefaults.standard.string(forKey: Self.voiceSetting).flatMap(HelixQuickKey.init) ?? .off)
        #endif
    }

    func choose(_ next: HelixQuickKey) {
        if let registration { UnregisterEventHotKey(registration) }
        registration = nil
        key = next
        refused = false
        #if !HELIX_UI_TESTING
        UserDefaults.standard.set(next.rawValue, forKey: Self.setting)
        guard next != .off else { return }
        refused = !listen() || RegisterEventHotKey(
            UInt32(kVK_Space), UInt32(next.modifiers), EventHotKeyID(signature: 0x484C_5851, id: 1),
            GetApplicationEventTarget(), 0, &registration) != noErr
        #endif
    }

    func chooseVoice(_ next: HelixQuickKey) {
        if let voiceRegistration { UnregisterEventHotKey(voiceRegistration) }
        voiceRegistration = nil
        voiceKey = next
        voiceRefused = false
        #if !HELIX_UI_TESTING
        UserDefaults.standard.set(next.rawValue, forKey: Self.voiceSetting)
        guard next != .off else { return }
        voiceRefused = !listen() || RegisterEventHotKey(
            UInt32(kVK_Space), UInt32(next.modifiers | controlKey), EventHotKeyID(signature: 0x484C_5851, id: 2),
            GetApplicationEventTarget(), 0, &voiceRegistration) != noErr
        #endif
    }

    private func listen() -> Bool {
        if handler != nil { return true }
        var event = EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed))
        return InstallEventHandler(GetApplicationEventTarget(), { _, event, _ in
            var key = EventHotKeyID()
            guard GetEventParameter(event, EventParamName(kEventParamDirectObject), EventParamType(typeEventHotKeyID),
                                    nil, MemoryLayout<EventHotKeyID>.size, nil, &key) == noErr,
                  key.signature == 0x484C_5851, key.id == 1 || key.id == 2 else { return OSStatus(eventNotHandledErr) }
            let voice = key.id == 2
            DispatchQueue.main.async {
                let shortcuts = HelixQuickKeys.shared
                if voice { shortcuts.dictate() } else { shortcuts.action() }
            }
            return noErr
        }, 1, &event, nil, &handler) == noErr
    }
}

struct HelixQuickKeySettings: View {
    @ObservedObject private var keys = HelixQuickKeys.shared

    var body: some View {
        SettingsRow("Shortcut from any app", detail: "Write a message to Helix without leaving the app you’re in.") {
            Picker("Quick entry shortcut", selection: Binding(get: { keys.key }, set: { keys.choose($0) })) {
                ForEach(HelixQuickKey.allCases) { Text($0.title).tag($0) }
            }
            .labelsHidden()
        }
        if keys.refused { SettingsWarning(message: "macOS didn’t accept this shortcut. Choose another one.") }
        SettingsRow("Dictate from any app", detail: "Start speaking in Quick Entry. Press again to finish, then review the message.") {
            Picker("Dictation shortcut", selection: Binding(get: { keys.voiceKey }, set: { keys.chooseVoice($0) })) {
                ForEach(HelixQuickKey.allCases) { Text($0.voiceTitle).tag($0) }
            }
            .labelsHidden()
        }
        if keys.voiceRefused { SettingsWarning(message: "macOS didn’t accept this dictation shortcut. Choose another one.") }
    }
}
