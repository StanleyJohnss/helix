import AppKit
import Carbon.HIToolbox

/// Events go to the process that owns the selected foreground window.
/// Each down/up pair is complete before the next cancellation point.
@MainActor struct HelixMacEvents {
    let pid: pid_t

    private let source = CGEventSource(stateID: .privateState)
    private let eventError = HelixBrowserError("macOS couldn’t create an input event.")

    private func flags(_ request: [String: Any]) throws -> CGEventFlags {
        guard let raw = request["modifiers"] else { return [] }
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

    func press(_ request: [String: Any]) throws {
        guard let name = request["key"] as? String, let code = Self.keyCodes[name.lowercased()] else {
            throw HelixBrowserError("Supply a key name. Use type for text.")
        }
        try keyboard(code: CGKeyCode(code), flags: flags(request), text: [])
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
    func windowNumber(in frame: CGRect) throws -> Int {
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

    /// Quartz delivers a plain mouse event posted to a PID with window number
    /// zero. Use an AppKit event to encode the destination window, then post
    /// the resulting CGEvent to that process only.
    func click(_ point: CGPoint, in frame: CGRect, request: [String: Any]) throws {
        guard let screen = NSScreen.screens.first else { throw eventError }
        let id = try windowNumber(in: frame)
        let flags = try flags(request)
        let right: Bool
        switch request["button"] as? String ?? "left" {
        case "left": right = false
        case "right": right = true
        default: throw HelixBrowserError("Use left or right for the mouse button.")
        }
        let count = request["count"] as? Int ?? 1
        guard (1...3).contains(count) else { throw HelixBrowserError("Specify a single, double or triple click.") }
        // NSEvent flips Y against the primary display when the window lives
        // in another process. The receiving window needs a top-left offset.
        let location = CGPoint(x: point.x - frame.minX, y: screen.frame.maxY - (point.y - frame.minY))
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
    }
}
