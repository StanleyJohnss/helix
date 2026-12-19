// A dedicated, disposable foreground app. The AX check never selects another app.
import AppKit

@main
@MainActor
final class FixtureForm: NSObject, NSApplicationDelegate {
    private var main: NSWindow!
    private var other: NSWindow!
    private let name = NSTextField(string: "Original")
    private let city = NSTextField(string: "Harbor")
    private let protected = NSSecureTextField(string: "fixture-hidden-value")
    private let second = NSTextField(string: "Second window")
    private let scratch = URL(fileURLWithPath: CommandLine.arguments[1])

    func applicationDidFinishLaunching(_ notification: Notification) {
        main = makeWindow([name, city, protected])
        other = makeWindow([second])
        main.makeKeyAndOrderFront(nil)
        main.makeFirstResponder(name)
        NSApp.activate(ignoringOtherApps: true)
        DispatchQueue.main.asyncAfter(deadline: .now() + 20) { exit(1) }
        checkSwap()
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
        if FileManager.default.fileExists(atPath: scratch.appendingPathComponent("switch").path) {
            main.orderOut(nil)
            other.makeKeyAndOrderFront(nil)
            other.makeFirstResponder(second)
            verify()
        } else { DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) { self.checkSwap() } }
    }

    private func verify() {
        if FileManager.default.fileExists(atPath: scratch.appendingPathComponent("done").path) {
            exit(name.stringValue == "Ada" && city.stringValue == "Harbor" &&
                 protected.stringValue == "fixture-hidden-value" && second.stringValue == "Second window" ? 0 : 1)
        } else { DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) { self.verify() } }
    }

    static func main() {
        let delegate = FixtureForm()
        NSApplication.shared.setActivationPolicy(.regular)
        NSApplication.shared.delegate = delegate
        withExtendedLifetime(delegate) { NSApplication.shared.run() }
    }
}
