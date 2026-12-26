import AppKit
import Carbon.HIToolbox

/// Events go to the process that owns the selected foreground window.
/// Each down/up pair is complete before the next cancellation point.
@MainActor struct HelixMacEvents {
    let pid: pid_t
    let windowID: CGWindowID?

    private let source = CGEventSource(stateID: .privateState)
    private let eventError = HelixBrowserError("macOS couldn’t create an input event.")

    private static func flags(_ request: [String: Any]) throws -> CGEventFlags {
        guard let raw = request.screenOption("modifiers") else { return [] }
        guard let names = raw as? [String] else { throw HelixBrowserError("Supply a list of modifiers.") }
        var flags: CGEventFlags = []
        for name in names {
            switch name.lowercased() {
            case "control", "ctrl": flags.insert(.maskControl)
            case "command", "cmd": flags.insert(.maskCommand)
            case "option", "alt": flags.insert(.maskAlternate)
            case "shift": flags.insert(.maskShift)
            case "fn": flags.insert(.maskSecondaryFn)
            default: throw HelixBrowserError("Use command, option, control, shift or fn as a modifier.")
            }
        }
        return flags
    }

    private static let keyCodes: [String: Int] = [
        "a": kVK_ANSI_A, "b": kVK_ANSI_B, "c": kVK_ANSI_C, "d": kVK_ANSI_D, "e": kVK_ANSI_E,
        "f": kVK_ANSI_F, "g": kVK_ANSI_G, "h": kVK_ANSI_H, "i": kVK_ANSI_I, "j": kVK_ANSI_J,
        "k": kVK_ANSI_K, "l": kVK_ANSI_L, "m": kVK_ANSI_M, "n": kVK_ANSI_N, "o": kVK_ANSI_O,
        "p": kVK_ANSI_P, "q": kVK_ANSI_Q, "r": kVK_ANSI_R, "s": kVK_ANSI_S, "t": kVK_ANSI_T,
        "u": kVK_ANSI_U, "v": kVK_ANSI_V, "w": kVK_ANSI_W, "x": kVK_ANSI_X, "y": kVK_ANSI_Y, "z": kVK_ANSI_Z,
        "0": kVK_ANSI_0, "1": kVK_ANSI_1, "2": kVK_ANSI_2, "3": kVK_ANSI_3, "4": kVK_ANSI_4,
        "5": kVK_ANSI_5, "6": kVK_ANSI_6, "7": kVK_ANSI_7, "8": kVK_ANSI_8, "9": kVK_ANSI_9,
        "-": kVK_ANSI_Minus, "=": kVK_ANSI_Equal, "[": kVK_ANSI_LeftBracket, "]": kVK_ANSI_RightBracket,
        "\\": kVK_ANSI_Backslash, ";": kVK_ANSI_Semicolon, "'": kVK_ANSI_Quote, ",": kVK_ANSI_Comma,
        ".": kVK_ANSI_Period, "/": kVK_ANSI_Slash, "`": kVK_ANSI_Grave,
        "return": kVK_Return, "enter": kVK_Return, "tab": kVK_Tab, "space": kVK_Space, " ": kVK_Space,
        "escape": kVK_Escape, "esc": kVK_Escape, "backspace": kVK_Delete, "delete": kVK_Delete,
        "forwarddelete": kVK_ForwardDelete, "home": kVK_Home, "end": kVK_End,
        "pageup": kVK_PageUp, "pagedown": kVK_PageDown, "up": kVK_UpArrow, "down": kVK_DownArrow,
        "right": kVK_RightArrow, "left": kVK_LeftArrow, "arrowup": kVK_UpArrow, "arrowdown": kVK_DownArrow,
        "arrowright": kVK_RightArrow, "arrowleft": kVK_LeftArrow,
        "f1": kVK_F1, "f2": kVK_F2, "f3": kVK_F3, "f4": kVK_F4, "f5": kVK_F5, "f6": kVK_F6,
        "f7": kVK_F7, "f8": kVK_F8, "f9": kVK_F9, "f10": kVK_F10, "f11": kVK_F11, "f12": kVK_F12
    ]

    static func key(_ request: [String: Any]) throws -> (name: String, code: CGKeyCode, flags: CGEventFlags) {
        guard let name = (request["key"] as? String)?.lowercased(), let code = keyCodes[name] else {
            throw HelixBrowserError("Supply a key name. Use type for text.")
        }
        return (name, CGKeyCode(code), try flags(request))
    }

    /// The key that produces a character in a keyboard layout. Key codes name
    /// positions on a US keyboard: code 0 is A there and Q on a French one.
    private static func code(for character: String, in layout: Data, holding modifiers: Int) -> CGKeyCode? {
        layout.withUnsafeBytes { bytes in
            guard let keys = bytes.baseAddress?.assumingMemoryBound(to: UCKeyboardLayout.self) else { return nil }
            let keyboard = UInt32(LMGetKbdType())
            var text = [UniChar](repeating: 0, count: 4)
            return (0..<CGKeyCode(128)).first { code in
                var dead: UInt32 = 0, length = 0
                let status = UCKeyTranslate(keys, code, UInt16(kUCKeyActionDown), UInt32(modifiers >> 8),
                                            keyboard, OptionBits(kUCKeyTranslateNoDeadKeysMask),
                                            &dead, text.count, &length, &text)
                return status == noErr && String(utf16CodeUnits: text, count: length) == character
            }
        }
    }

    /// The key for a character, with Shift or Option where a layout needs them.
    static func code(for character: String, in layouts: [Data], flags: CGEventFlags) -> (code: CGKeyCode, flags: CGEventFlags)? {
        // Some layouts switch to other letters while Command is down, and
        // some have no punctuation there.
        let held = flags.contains(.maskCommand) ? [cmdKey, 0] : [0]
        // A shortcut takes a plain key of any layout before an added modifier:
        // Control-C on a Russian PC layout must not become Control-Option-C.
        if flags.contains(.maskCommand) || flags.contains(.maskControl) {
            for layout in layouts {
                for held in held {
                    if let code = code(for: character, in: layout, holding: held) { return (code, flags) }
                }
            }
        }
        for layout in layouts {
            for held in held {
                for (extra, added) in [(0, []), (shiftKey, .maskShift), (optionKey, .maskAlternate),
                                       (shiftKey | optionKey, [.maskShift, .maskAlternate])] as [(Int, CGEventFlags)] {
                    if let code = code(for: character, in: layout, holding: held | extra) { return (code, flags.union(added)) }
                }
            }
        }
        return nil
    }

    /// The current layout, then the Latin one that macOS uses for shortcuts in
    /// layouts without Latin letters.
    private static var layouts: [Data] {
        [TISCopyCurrentKeyboardLayoutInputSource, TISCopyCurrentASCIICapableKeyboardLayoutInputSource].compactMap { current in
            guard let source = current()?.takeRetainedValue(),
                  let raw = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData) else { return nil }
            return Unmanaged<CFData>.fromOpaque(raw).takeUnretainedValue() as Data
        }
    }

    func press(_ request: [String: Any]) throws {
        let key = try Self.key(request)
        guard key.name.count == 1, key.name != " " else { return try keyboard(code: key.code, flags: key.flags, text: []) }
        guard let typed = Self.code(for: key.name, in: Self.layouts, flags: key.flags) else {
            throw HelixBrowserError("The keyboard layout has no key for \(key.name). Use type for text or a menu for a command.")
        }
        try keyboard(code: typed.code, flags: typed.flags, text: [])
    }

    func insert(_ text: String) throws {
        try keyboard(code: 0, flags: [], text: Array(text.utf16))
    }

    private func keyboard(code: CGKeyCode, flags: CGEventFlags, text: [UInt16]) throws {
        guard let down = CGEvent(keyboardEventSource: source, virtualKey: code, keyDown: true),
              let up = CGEvent(keyboardEventSource: source, virtualKey: code, keyDown: false) else { throw eventError }
        for event in [down, up] {
            event.flags = flags
            if !text.isEmpty { event.keyboardSetUnicodeString(stringLength: text.count, unicodeString: text) }
            event.postToPid(pid)
        }
    }

    /// WindowServer lists the frontmost matching window first, even when
    /// two windows in the foreground app occupy the same frame.
    private func windowNumber(in frame: CGRect) throws -> Int {
        if let windowID { return Int(windowID) }
        guard let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
                  as? [[String: Any]],
              let match = windows.first(where: { item in
                  guard item[kCGWindowOwnerPID as String] as? pid_t == pid,
                        let bounds = item[kCGWindowBounds as String] as? NSDictionary else { return false }
                  return CGRect(dictionaryRepresentation: bounds) == frame
              }),
              let id = match[kCGWindowNumber as String] as? Int else {
            throw HelixBrowserError("The window moved. Read it again.")
        }
        return id
    }

    /// Plain pointer events posted to a PID arrive with window number zero.
    /// Bind the event to the intended window before sending it to the process.
    private func pointer(_ point: CGPoint, in frame: CGRect) throws -> (id: Int, location: CGPoint) {
        guard let screen = NSScreen.screens.first else { throw eventError }
        let id = try windowNumber(in: frame)
        // NSEvent flips Y against the primary display for a remote window.
        return (id, CGPoint(x: point.x - frame.minX, y: screen.frame.maxY - (point.y - frame.minY)))
    }

    func scroll(_ point: CGPoint, in frame: CGRect, request: [String: Any]) throws {
        let (id, location) = try pointer(point, in: frame)
        func delta(_ axis: String) throws -> Int32 {
            guard let value = request.screenOption(axis) else { return 0 }
            // The tool's positive directions are down and right. Quartz uses up and left.
            guard let amount = value as? NSNumber, CFGetTypeID(amount) != CFBooleanGetTypeID(),
                  let delta = Int32(exactly: -amount.doubleValue.rounded()) else {
                throw HelixBrowserError("Specify the scroll distance in points.")
            }
            return delta
        }
        let dy = try delta("dy"), dx = try delta("dx")
        guard dy != 0 || dx != 0 else { throw HelixBrowserError("Supply a nonzero dy or dx to scroll.") }
        guard let wheel = CGEvent(scrollWheelEvent2Source: source, units: .pixel, wheelCount: 2,
                                  wheel1: dy, wheel2: dx, wheel3: 0),
              let event = NSEvent.mouseEvent(with: .mouseMoved, location: location, modifierFlags: [],
                timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: id, context: nil,
                eventNumber: 0, clickCount: 0, pressure: 0)?.cgEvent?.copy() else { throw eventError }
        // AppKit has no window-targeted wheel constructor. Keep the window and
        // position on the template and copy the Quartz wheel's point and line deltas.
        event.type = .scrollWheel
        event.flags = try Self.flags(request)
        for field in [CGEventField.scrollWheelEventIsContinuous, .scrollWheelEventDeltaAxis1,
                      .scrollWheelEventDeltaAxis2, .scrollWheelEventPointDeltaAxis1, .scrollWheelEventPointDeltaAxis2,
                      .scrollWheelEventFixedPtDeltaAxis1, .scrollWheelEventFixedPtDeltaAxis2] {
            event.setIntegerValueField(field, value: wheel.getIntegerValueField(field))
        }
        event.postToPid(pid)
    }

    func click(_ point: CGPoint, in frame: CGRect, request: [String: Any]) throws -> Int {
        let (id, location) = try pointer(point, in: frame)
        let flags = try Self.flags(request)
        let right: Bool
        switch request["button"] as? String ?? "left" {
        case "left": right = false
        case "right": right = true
        default: throw HelixBrowserError("Use left or right for the mouse button.")
        }
        let count = request["count"] as? Int ?? 1
        guard (1...3).contains(count) else { throw HelixBrowserError("Specify a single, double or triple click.") }
        func event(_ type: NSEvent.EventType, n: Int) throws -> CGEvent {
            guard let result = NSEvent.mouseEvent(with: type, location: location, modifierFlags: [],
                timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: id, context: nil,
                eventNumber: n, clickCount: n, pressure: 1)?.cgEvent else { throw eventError }
            result.flags = flags
            return result
        }
        for n in 1...count {
            let down = try event(right ? .rightMouseDown : .leftMouseDown, n: n)
            let up = try event(right ? .rightMouseUp : .leftMouseUp, n: n)
            down.postToPid(pid)
            up.postToPid(pid)
        }
        return id
    }
}

/// Only native Mac clicks need a separate window. Keep it in the clicked
/// Space, at normal window level, and out of mouse and keyboard routing.
@MainActor
final class HelixMacPointerPanel: NSPanel {
    private let pointer = HelixAgentPointer(frame: NSRect(x: 0, y: 0, width: 56, height: 56))
    private var expiry: Task<Void, Never>?
    private(set) var revision: UInt = 0
    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }

    init() {
        super.init(contentRect: pointer.bounds, styleMask: [.borderless, .nonactivatingPanel],
                   backing: .buffered, defer: false)
        isOpaque = false
        backgroundColor = .clear
        hasShadow = false
        hidesOnDeactivate = false
        ignoresMouseEvents = true
        isExcludedFromWindowsMenu = true
        level = .normal
        animationBehavior = .none
        collectionBehavior = [.moveToActiveSpace, .transient, .ignoresCycle, .fullScreenAuxiliary]
        contentView = pointer
        setAccessibilityElement(false)
        let center = NSWorkspace.shared.notificationCenter
        for name in [NSWorkspace.didDeactivateApplicationNotification, NSWorkspace.activeSpaceDidChangeNotification] {
            center.addObserver(self, selector: #selector(workspaceChanged), name: name, object: nil)
        }
    }

    required init?(coder: NSCoder) { nil }

    func show(at point: CGPoint) {
        guard let display = NSScreen.screens.first(where: { $0.frame.contains(point) })?.frame else { return }
        revision &+= 1
        // At an edge, keep the marker on this display. The arrow turns inward.
        let x = min(max(point.x - frame.width / 2, display.minX), display.maxX - frame.width)
        let y = min(max(point.y - frame.height / 2, display.minY), display.maxY - frame.height)
        setFrameOrigin(CGPoint(x: x, y: y))
        pointer.show(at: CGPoint(x: point.x - frame.minX, y: frame.maxY - point.y))
        orderFrontRegardless()
        expiry?.cancel()
        expiry = Task { [weak self] in
            try? await Task.sleep(for: .seconds(HelixAgentPointer.lifetime))
            if !Task.isCancelled { self?.dismiss() }
        }
    }

    @objc private func workspaceChanged(_ notification: Notification) { dismiss() }

    func dismiss() {
        expiry?.cancel()
        expiry = nil
        pointer.dismiss()
        if isVisible { orderOut(nil) }
    }
}
