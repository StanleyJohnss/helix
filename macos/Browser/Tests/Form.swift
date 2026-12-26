// A dedicated, disposable foreground app. The AX check never selects another app.
import AppKit

private final class CityField: NSTextField {
    var suggestion: String?

    override func becomeFirstResponder() -> Bool {
        if let suggestion {
            self.suggestion = nil
            stringValue = suggestion
        }
        return super.becomeFirstResponder()
    }
}

private final class ScrollTarget: NSView {
    var received = false

    override func draw(_ dirtyRect: NSRect) {
        NSColor.green.setFill()
        NSRect(x: bounds.midX - 5, y: bounds.midY - 5, width: 10, height: 10).fill()
    }

    override func scrollWheel(with event: NSEvent) {
        let point = convert(event.locationInWindow, from: nil)
        received = abs(point.x - bounds.midX) < 1 && abs(point.y - bounds.midY) < 1 &&
            event.scrollingDeltaY == -48 && event.scrollingDeltaX == 12
    }
}

@main
@MainActor
final class FixtureForm: NSObject, NSApplicationDelegate {
    private var main: NSWindow!
    private var other: NSWindow!
    private let name = NSTextField(string: "Original")
    private let city = CityField(string: "Harbor")
    private let contact = NSTextField(string: "Visitor")
    private let protected = NSSecureTextField(string: "fixture-hidden-value")
    private let checkbox = NSButton(checkboxWithTitle: "Confirm", target: nil, action: nil)
    private let radio = NSButton(radioButtonWithTitle: "Walk-in", target: nil, action: nil)
    private let second = NSTextField(string: "Second window")
    private let keyboard = NSTextField(string: "Replace me")
    private let target = ScrollTarget(frame: NSRect(x: 18, y: 23, width: 264, height: 44))
    private let scratch = URL(fileURLWithPath: CommandLine.arguments[1])
    private let receipt = NSTextField(labelWithString: "Waiting for preview")
    private var previews = 0
    private let multiple = CommandLine.arguments.contains("--live-fields")

    func applicationDidFinishLaunching(_ notification: Notification) {
        let bar = NSMenu()
        let items = NSMenu(title: "Edit")
        items.addItem(withTitle: "Select All", action: #selector(NSText.selectAll(_:)), keyEquivalent: "a")
        bar.addItem(withTitle: "Edit", action: nil, keyEquivalent: "").submenu = items
        NSApp.mainMenu = bar
        city.placeholderString = "City"
        if CommandLine.arguments.contains("--live") || multiple {
            name.setAccessibilityLabel("Exhibit")
            contact.setAccessibilityLabel("Contact")
            main = makeWindow(multiple ? [name, city, contact] : [name])
            let button = NSButton(title: "Preview", target: self, action: #selector(preview))
            button.frame = NSRect(x: 18, y: multiple ? 10 : 80, width: 104, height: 36)
            receipt.frame = multiple ? NSRect(x: 124, y: 15, width: 172, height: 24) :
                NSRect(x: 18, y: 30, width: 264, height: 24)
            main.contentView?.addSubview(button)
            main.contentView?.addSubview(receipt)
            main.orderBack(nil)
            main.makeFirstResponder(name)
            try? Data().write(to: scratch.appendingPathComponent("ready"))
            return
        }
        main = makeWindow([name, city, protected])
        checkbox.frame = NSRect(x: 18, y: 12, width: 130, height: 24)
        radio.frame = NSRect(x: 150, y: 12, width: 130, height: 24)
        main.contentView?.addSubview(checkbox)
        main.contentView?.addSubview(radio)
        other = makeWindow([second, keyboard])
        other.contentView?.addSubview(target)
        // Plenty of real accessibility entries to exercise large-window capture.
        for i in 0..<340 {
            let label = NSTextField(labelWithString: "Row \(i)")
            label.frame = NSRect(x: 18 + i % 200, y: 4 + i / 200, width: 1, height: 1)
            other.contentView?.addSubview(label)
        }
        main.orderBack(nil)
        main.makeFirstResponder(name)
        try? Data().write(to: scratch.appendingPathComponent("ready"))
        DispatchQueue.main.asyncAfter(deadline: .now() + 20) { exit(1) }
        checkSwap()
    }

    @objc private func preview() {
        previews += 1
        let valid = name.stringValue == "North Hall" &&
            (!multiple || (city.stringValue == "Split" && contact.stringValue == "Ada"))
        let value = valid ? "DEMO-\(Int.random(in: 100000...999999))" : "Invalid"
        receipt.stringValue = value
        try? "\(previews) \(value)".write(to: scratch.appendingPathComponent("preview"), atomically: true, encoding: .utf8)
    }

    private func makeWindow(_ fields: [NSTextField]) -> NSWindow {
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 300, height: 180),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.title = "Helix Test Form"
        for (i, field) in fields.enumerated() {
            field.frame = NSRect(x: 18, y: 135 - 40 * i, width: 264, height: 28)
            window.contentView?.addSubview(field)
        }
        window.center()
        return window
    }

    private func checkSwap() {
        let toggle = scratch.appendingPathComponent("toggle")
        if FileManager.default.fileExists(atPath: toggle.path) {
            checkbox.state = .on
            radio.state = .on
            city.suggestion = "Suggested"
            try? FileManager.default.moveItem(at: toggle, to: scratch.appendingPathComponent("toggled"))
        }
        if FileManager.default.fileExists(atPath: scratch.appendingPathComponent("switch").path) {
            main.orderOut(nil)
            other.makeKeyAndOrderFront(nil)
            other.makeFirstResponder(second)
            verify()
        } else { DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) { self.checkSwap() } }
    }

    private func verify() {
        if FileManager.default.fileExists(atPath: scratch.appendingPathComponent("done").path) {
            exit(target.received && checkbox.state == .on && name.stringValue == "Ada" && city.stringValue == "Split" &&
                 protected.stringValue == "fixture-hidden-value" && second.stringValue == "Second window" &&
                 keyboard.stringValue == "Résumé · 日本語" ? 0 : 1)
        } else { DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) { self.verify() } }
    }

    static func main() {
        let delegate = FixtureForm()
        NSApplication.shared.setActivationPolicy(.regular)
        NSApplication.shared.delegate = delegate
        withExtendedLifetime(delegate) { NSApplication.shared.run() }
    }
}
