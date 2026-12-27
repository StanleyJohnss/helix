import AppKit
import Carbon.HIToolbox
import SwiftUI

private struct Failure: LocalizedError {
    let errorDescription: String?
    init(_ message: String) { errorDescription = message }
}

@main @MainActor struct TerminalCheck {
    static func main() {
        NSApplication.shared.setActivationPolicy(.prohibited)
        Task {
            do {
                try screen()
                try await shell(URL(fileURLWithPath: CommandLine.arguments[1]).resolvingSymlinksInPath())
                print("Terminal checks passed")
                exit(0)
            } catch {
                print(error.localizedDescription)
                exit(1)
            }
        }
        NSApplication.shared.run()
    }

    private static func wait(_ message: String, _ condition: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(5)
        while !condition() {
            if ContinuousClock.now > deadline { throw Failure(message) }
            try await Task.sleep(for: .milliseconds(15))
        }
    }

    private static func screen() throws {
        let screen = HelixTerminalScreen(rows: 4, columns: 20)
        for byte in "prompt\r\nold\r\u{1b}[2K\u{1b}[31mÉté\u{1b}[0m!".utf8 {
            _ = screen.receive(Data([byte]))
        }
        guard screen.lines[1].map(\.text).joined() == "Été!", screen.lines[1][0].style.foreground == 1,
              screen.lines[1][3].style.foreground == -1 else { throw Failure("Fragmented UTF-8, erase or color") }
        _ = screen.receive(Data("\u{1b}[?1049hfull screen\u{1b}[?1049l".utf8))
        guard screen.lines[1].map(\.text).joined() == "Été!" else { throw Failure("Alternate screen replaced the prompt") }
        _ = screen.receive(Data("\r\nrow three\r\nrow four\r\nrow five\u{1b}[2A".utf8))
        screen.resize(rows: 4, columns: 25)
        guard screen.lines.last?.map(\.text).joined() == "row five" else { throw Failure("Resizing lost rows below cursor") }
    }

    private static func shell(_ home: URL) async throws {
        let directory = home.appendingPathComponent("Work tree")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        try "PROMPT='fixture> '\nunsetopt PROMPT_SP\n".write(to: home.appendingPathComponent(".zshrc"),
                                                           atomically: true, encoding: .utf8)
        let env = ["HOME": home.path, "ZDOTDIR": home.path, "HISTFILE": "/dev/null",
                   "SHELL": "/bin/zsh", "LANG": "en_US.UTF-8", "PATH": "/usr/bin:/bin:/usr/sbin:/sbin"]
        let session = HelixTerminalSession(directory: directory.path, environment: env)
        defer { session.close() }
        guard let pid = session.process?.pid else { throw Failure("No PTY") }
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 540, height: 320),
                              styleMask: .borderless, backing: .buffered, defer: false)
        window.contentView = NSHostingView(rootView: HelixTerminalView(session: session))
        window.contentView?.layoutSubtreeIfNeeded()
        try await wait("The shell did not take the keyboard") {
            (window.firstResponder as? NSTextView)?.string.contains("fixture>") == true
        }
        guard let terminal = window.firstResponder as? NSTextView else { throw Failure("Missing terminal text") }
        func key(_ code: Int, _ text: String, flags: NSEvent.ModifierFlags = []) throws {
            guard let event = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags,
                                                timestamp: 0, windowNumber: window.windowNumber, context: nil,
                                                characters: text, charactersIgnoringModifiers: text, isARepeat: false,
                                                keyCode: UInt16(code)) else { throw Failure("Couldn’t make a key event") }
            terminal.keyDown(with: event)
        }
        let previous = session.screen.columns
        window.setContentSize(NSSize(width: 750, height: 490))
        window.contentView?.layoutSubtreeIfNeeded()
        try await wait("The terminal did not resize") { session.screen.columns > previous }
        let size = "\(session.screen.rows) \(session.screen.columns)"
        try key(kVK_ANSI_P, "p")
        session.paste("rint -r -- cwd=${PWD:t}; stty size; [[ -t 0 && -t 1 && -t 2 ]] && print is=tty")
        try key(kVK_Return, "\r")
        try await wait("The PTY lost shell input, working directory, terminal streams or resize") {
            terminal.string.contains("cwd=Work tree") && terminal.string.contains("\n\(size)\n") && terminal.string.contains("\nis=tty")
        }

        let childFile = directory.appendingPathComponent("child")
        func runChild(_ shell: HelixTerminalSession, ignoringHangup: Bool, background: Bool = false) async throws -> pid_t {
            try? FileManager.default.removeItem(at: childFile)
            let trap = ignoringHangup ? "trap \"\" HUP; " : ""
            let suffix = background ? " &" : ""
            shell.send("/bin/sh -c '\(trap)echo $$ > child; exec /bin/sleep 30'\(suffix)\r")
            var child: pid_t?
            try await wait("Missing foreground child") {
                child = (try? String(contentsOf: childFile, encoding: .utf8)).flatMap { pid_t($0.trimmingCharacters(in: .whitespacesAndNewlines)) }
                return child != nil
            }
            return child!
        }
        let foreground = try await runChild(session, ignoringHangup: false)
        try key(kVK_ANSI_C, "c", flags: .control)
        try await wait("Ctrl-C did not interrupt the foreground job") { kill(foreground, 0) == -1 }
        session.clear()
        try await wait("Clear left old output") { !terminal.string.contains("cwd=Work tree") }
        session.send("print final.$((3+4)); exit 7\r")
        try await wait("Exit lost output or failed to reap the shell") {
            terminal.string.contains("final.7") && session.status?.contains("7") == true && kill(pid, 0) == -1
        }

        let second = HelixTerminalSession(directory: directory.path, environment: env)
        defer { second.close() }
        guard let leader = second.process?.pid else { throw Failure("Missing second shell") }
        try await wait("No second prompt") { second.screen.bracketedPaste }
        let background = try await runChild(second, ignoringHangup: true, background: true)
        defer { if getsid(background) == leader { kill(background, SIGKILL) } }
        let child = try await runChild(second, ignoringHangup: true)
        defer { if getsid(child) == leader { kill(child, SIGKILL) } }
        second.close()
        second.close()
        try await wait("Tab close left a shell or a job running") {
            kill(leader, 0) == -1 && kill(child, 0) == -1 && kill(background, 0) == -1
        }

        let final = HelixTerminalSession(directory: directory.path, environment: env)
        guard let last = final.process?.pid else { throw Failure("Missing final shell") }
        NotificationCenter.default.post(name: NSApplication.willTerminateNotification, object: NSApp)
        guard kill(last, 0) == -1 else { throw Failure("Quit left a shell running") }
    }
}
