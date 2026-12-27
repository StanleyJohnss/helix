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
}

/// Carbon hot keys need no Accessibility or Input Monitoring permission.
@MainActor final class HelixQuickKeys: ObservableObject {
    static let shared = HelixQuickKeys()
    private static let setting = "QuickEntryKey"

    @Published private(set) var key = HelixQuickKey.off
    @Published private(set) var refused = false
    var action: () -> Void = {}
    private var registration: EventHotKeyRef?
    private var handler: EventHandlerRef?

    func restore() {
        #if !HELIX_UI_TESTING
        choose(UserDefaults.standard.string(forKey: Self.setting).flatMap(HelixQuickKey.init) ?? .off)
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

    private func listen() -> Bool {
        if handler != nil { return true }
        var event = EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed))
        return InstallEventHandler(GetApplicationEventTarget(), { _, event, _ in
            var key = EventHotKeyID()
            guard GetEventParameter(event, EventParamName(kEventParamDirectObject), EventParamType(typeEventHotKeyID),
                                    nil, MemoryLayout<EventHotKeyID>.size, nil, &key) == noErr,
                  key.signature == 0x484C_5851, key.id == 1 else { return OSStatus(eventNotHandledErr) }
            DispatchQueue.main.async { HelixQuickKeys.shared.action() }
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
            .accessibilityIdentifier("helix.settings.quickEntry")
            .accessibilityHint("Choose how to open Quick Entry from another app.")
        }
        if keys.refused { SettingsWarning(message: "macOS didn’t accept this shortcut. Choose another one.") }
    }
}
