import AppKit
import Carbon.HIToolbox
import SwiftUI

@MainActor final class HelixTerminalSession: ObservableObject {
    private static let sessions = NSHashTable<HelixTerminalSession>.weakObjects()
    private static let quit = NotificationCenter.default.addObserver(
        forName: NSApplication.willTerminateNotification, object: nil, queue: .main
    ) { _ in
        MainActor.assumeIsolated {
            for session in sessions.allObjects { session.close() }
            HelixTerminalPTY.finishClosing()
        }
    }

    let directory: String
    let shell: String
    private let environment: [String: String]
    private(set) var screen = HelixTerminalScreen()
    private(set) var process: HelixTerminalPTY?
    @Published private(set) var status: String?
    fileprivate weak var display: HelixTerminalText?

    init(directory: String, environment: [String: String] = ProcessInfo.processInfo.environment) {
        self.directory = directory
        self.environment = environment
        shell = environment["SHELL"].flatMap { $0.isEmpty ? nil : $0 } ?? "/bin/zsh"
        _ = Self.quit
        Self.sessions.add(self)
        start()
    }

    fileprivate func start() {
        guard process == nil else { return }
        screen = HelixTerminalScreen(rows: screen.rows, columns: screen.columns)
        status = nil
        do {
            let terminal = try HelixTerminalPTY(shell: shell, directory: directory, environment: environment,
                                                rows: screen.rows, columns: screen.columns)
            process = terminal
            terminal.output = { [weak self] data in
                guard let self else { return }
                let reply = self.screen.receive(data)
                if !reply.isEmpty { self.send(reply) }
                self.display?.refresh()
            }
            terminal.ended = { [weak self] result in
                guard let self else { return }
                self.process = nil
                let code = result >> 8
                self.status = result & 127 != 0 ? "Shell stopped." : code == 0 ? "Shell exited." : "Shell exited with status \(code)."
                self.display?.refresh()
            }
        } catch {
            status = "Couldn’t start the shell. \(error.localizedDescription)"
        }
        display?.refresh(focus: true)
    }

    func resize(rows: Int, columns: Int) {
        guard rows > 0, columns > 0, screen.rows != rows || screen.columns != columns else { return }
        screen.resize(rows: rows, columns: columns)
        process?.resize(rows: rows, columns: columns)
        display?.refresh()
    }

    func send(_ text: String) { process?.send(text) }

    func paste(_ text: String) {
        let value = text.replacingOccurrences(of: "\r\n", with: "\n")
        send(screen.bracketedPaste ? "\u{1B}[200~" + value + "\u{1B}[201~" : value.replacingOccurrences(of: "\n", with: "\r"))
    }

    func clear() {
        screen.clear()
        display?.refresh(focus: true)
    }

    func close() {
        process?.close()
        process = nil
    }

}

struct HelixTerminalView: View {
    @ObservedObject var session: HelixTerminalSession
    @Environment(\.helixType) private var type

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Text(verbatim: (session.shell as NSString).lastPathComponent).fontWeight(.medium)
                Text(verbatim: (session.directory as NSString).abbreviatingWithTildeInPath)
                    .lineLimit(1).truncationMode(.middle).foregroundStyle(Color.helixMuted)
                    .help("Started in \(session.directory)")
                Spacer(minLength: 0)
                Button("Clear", action: session.clear).buttonStyle(.helixSoft)
                    .accessibilityLabel("Clear Terminal")
            }
            .padding(.leading, 14).padding(.trailing, 8).frame(height: 36)
            Divider()
            HelixTerminalHost(session: session, type: type)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            if let status = session.status {
                HStack {
                    Text(verbatim: status)
                    Spacer()
                    Button("Restart", action: session.start).buttonStyle(.helixSoft)
                        .accessibilityLabel("Restart Terminal")
                }
                .padding(8)
            }
        }
        .font(.system(size: 12.5)).foregroundStyle(Color.helixConversation)
        .background(Color.helixCanvas)
    }
}

private struct HelixTerminalHost: NSViewRepresentable {
    let session: HelixTerminalSession
    let type: HelixTypography

    func makeNSView(context: Context) -> HelixTerminalScroll {
        let scroll = HelixTerminalScroll()
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        scroll.drawsBackground = false
        let text = HelixTerminalText(frame: .zero)
        text.drawsBackground = false
        text.isEditable = false
        text.isSelectable = true
        text.isVerticallyResizable = true
        text.isHorizontallyResizable = false
        text.autoresizingMask = [.width]
        text.textContainerInset = NSSize(width: 12, height: 10)
        text.textContainer?.lineFragmentPadding = 0
        text.textContainer?.widthTracksTextView = true
        text.setAccessibilityLabel("Terminal")
        text.session = session
        session.display = text
        scroll.documentView = text
        return scroll
    }

    func updateNSView(_ scroll: HelixTerminalScroll, context: Context) {
        (scroll.documentView as? HelixTerminalText)?.configure(type: type)
    }
}

private final class HelixTerminalScroll: NSScrollView {
    override func layout() {
        super.layout()
        guard let text = documentView as? HelixTerminalText else { return }
        let size = contentSize
        text.minSize = size
        if text.frame.width != size.width || text.frame.height < size.height {
            text.setFrameSize(NSSize(width: size.width, height: max(text.frame.height, size.height)))
        }
        let columns = Int((size.width - 2 * text.textContainerInset.width) / text.advance)
        let rows = Int((size.height - 2 * text.textContainerInset.height) / text.lineHeight)
        text.session?.resize(rows: rows, columns: columns)
    }
}

/// AppKit owns selection, copying, accessibility and scrolling. Only the PTY
/// writes the text, including input echo. Password prompts can disable echo.
private final class HelixTerminalText: NSTextView {
    weak var session: HelixTerminalSession?
    private var type = HelixTypography()
    private var theme = ""
    private var starts: [Int] = []
    private var scheduled = false
    private(set) var advance: CGFloat = 8
    private(set) var lineHeight: CGFloat = 16

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if window != nil { refresh(focus: true) }
    }

    func configure(type: HelixTypography) {
        guard self.type != type || theme != HelixStyle.current.renderID else { return }
        self.type = type
        theme = HelixStyle.current.renderID
        let face = type.nativeCode(type.size - 1)
        advance = ("M" as NSString).size(withAttributes: [.font: face]).width
        lineHeight = ceil(layoutManager?.defaultLineHeight(for: face) ?? type.size + 2)
        starts.removeAll()
        enclosingScrollView?.needsLayout = true
        refresh()
    }

    func refresh(focus: Bool = false) {
        if focus {
            DispatchQueue.main.async { [weak self] in
                guard let self, let window = self.window else { return }
                window.makeFirstResponder(self)
            }
        }
        guard !scheduled else { return }
        scheduled = true
        DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(12)) { [weak self] in
            self?.render()
        }
    }

    private func render() {
        scheduled = false
        guard let session, let storage = textStorage, window != nil else { return }
        let screen = session.screen
        let follow = visibleRect.maxY >= bounds.maxY - 2
        var selection = selectedRange()
        let change = screen.changes()
        // Reuse the attributed scrollback. Trimming the front shouldn't redraw
        // thousands of untouched rows while a command is streaming output.
        if change.removed > 0 {
            if change.removed < starts.count {
                let cut = starts[change.removed] + 1
                storage.deleteCharacters(in: NSRange(location: 0, length: cut))
                starts = [0] + starts.dropFirst(change.removed + 1).map { $0 - cut }
                if selection.location >= cut { selection.location -= cut }
                else { selection.length = 0 }
            } else { starts.removeAll() }
        }
        let first = min(change.first, starts.count)
        let offset = first < starts.count ? starts[first] : starts.isEmpty ? 0 : storage.length
        starts.removeSubrange(first...)
        let tail = NSMutableAttributedString()
        let last = max(screen.row, screen.lines.lastIndex(where: { !$0.isEmpty }) ?? 0)
        let normal = attributes(.init(), cursor: false)
        var styles = [HelixTerminalScreen.Style(): normal]
        for index in first...last {
            starts.append(offset + tail.length)
            if index > 0 { tail.append(NSAttributedString(string: "\n", attributes: normal)) }
            let cells = screen.lines[index]
            let cursor = screen.cursorVisible && session.process != nil && screen.row == index
                ? min(screen.column, screen.columns - 1) : -1
            var start = 0
            while start < cells.count {
                let style = cells[start].style
                var end = start + 1
                var text = cells[start].text
                while end < cells.count && cells[end].style == style && end != cursor && start != cursor {
                    text += cells[end].text
                    end += 1
                }
                let paint: [NSAttributedString.Key: Any]
                if start == cursor { paint = attributes(style, cursor: true) }
                else if let known = styles[style] { paint = known }
                else {
                    paint = attributes(style, cursor: false)
                    styles[style] = paint
                }
                tail.append(NSAttributedString(string: text, attributes: paint))
                start = end
            }
            if cursor >= cells.count {
                tail.append(NSAttributedString(string: String(repeating: " ", count: cursor - cells.count), attributes: normal))
                tail.append(NSAttributedString(string: " ", attributes: attributes(.init(), cursor: true)))
            }
        }
        storage.replaceCharacters(in: NSRange(location: offset, length: storage.length - offset), with: tail)
        if selection.length > 0, NSMaxRange(selection) <= storage.length { setSelectedRange(selection) }
        if follow { scrollToEndOfDocument(nil) }
    }

    private func attributes(_ style: HelixTerminalScreen.Style, cursor: Bool) -> [NSAttributedString.Key: Any] {
        let font = type.nativeCode(type.size - 1, strong: style.bold)
        let paragraph = NSMutableParagraphStyle()
        paragraph.minimumLineHeight = lineHeight
        paragraph.maximumLineHeight = lineHeight
        paragraph.lineBreakMode = .byCharWrapping
        var ink = color(style.foreground, fallback: style.dim ? .helixMuted : .helixConversation)
        var paper = color(style.background, fallback: .helixCanvas)
        if style.inverse { swap(&ink, &paper) }
        var result: [NSAttributedString.Key: Any] = [
            .font: style.italic ? NSFontManager.shared.convert(font, toHaveTrait: .italicFontMask) : font,
            .paragraphStyle: paragraph, .ligature: 0,
            .foregroundColor: cursor ? NSColor(Color.helixSendInk) : ink
        ]
        if cursor { result[.backgroundColor] = NSColor(Color.helixSend) }
        else if style.inverse || style.background >= 0 { result[.backgroundColor] = paper }
        if style.underline { result[.underlineStyle] = NSUnderlineStyle.single.rawValue }
        if style.strike { result[.strikethroughStyle] = NSUnderlineStyle.single.rawValue }
        return result
    }

    private func color(_ code: Int, fallback: Color) -> NSColor {
        guard code >= 0 else { return NSColor(fallback) }
        if code < 16 {
            let palette: [Color] = [.helixMuted, .helixBad, .helixMoss, .helixAmber, .helixAzure, .helixIris,
                                    .helixMint, .helixConversation, .helixOutput, .helixRose, .helixMoss, .helixAmber,
                                    .helixAzure, .helixIris, .helixMint, .helixConversation]
            return NSColor(palette[code])
        }
        if code >= 256 { return HelixTone.srgb(code - 256) }
        if code >= 232 { return HelixTone.srgb((8 + 10 * (code - 232)) * 0x010101) }
        let value = code - 16
        let levels = [0, 95, 135, 175, 215, 255]
        return HelixTone.srgb(levels[value / 36] * 65_536 + levels[value / 6 % 6] * 256 + levels[value % 6])
    }

    override func validateMenuItem(_ item: NSMenuItem) -> Bool {
        if item.action == #selector(paste(_:)) { return session?.process != nil }
        return super.validateMenuItem(item)
    }

    override func paste(_ sender: Any?) {
        if let text = NSPasteboard.general.string(forType: .string) { session?.paste(text) }
    }

    override func insertText(_ text: Any, replacementRange: NSRange) {
        if let value = (text as? NSAttributedString)?.string ?? text as? String { session?.send(value) }
    }

    override func keyDown(with event: NSEvent) {
        guard let session, session.process != nil, !event.modifierFlags.contains(.command) else {
            return super.keyDown(with: event)
        }
        if visibleRect.maxY < bounds.maxY - 2 { scrollToEndOfDocument(nil) }
        let escape = "\u{1B}"
        let arrow = session.screen.applicationKeys ? escape + "O" : escape + "["
        let code = Int(event.keyCode)
        let flags = event.modifierFlags
        let input: String
        switch code {
        case kVK_Return, kVK_ANSI_KeypadEnter: input = "\r"
        case kVK_Escape: input = escape
        case kVK_Tab: input = flags.contains(.shift) ? escape + "[Z" : "\t"
        case kVK_Delete: input = flags.contains(.option) ? escape + "\u{7F}" : "\u{7F}"
        case kVK_ForwardDelete: input = escape + "[3~"
        case kVK_UpArrow: input = arrow + "A"
        case kVK_DownArrow: input = arrow + "B"
        case kVK_RightArrow: input = flags.contains(.option) ? escape + "f" : arrow + "C"
        case kVK_LeftArrow: input = flags.contains(.option) ? escape + "b" : arrow + "D"
        case kVK_Home: input = arrow + "H"
        case kVK_End: input = arrow + "F"
        case kVK_PageUp: input = escape + "[5~"
        case kVK_PageDown: input = escape + "[6~"
        case kVK_ANSI_C where flags.contains(.control): input = "\u{3}"
        default:
            if flags.contains(.control), let key = event.charactersIgnoringModifiers?.uppercased().utf8.first, key < 128 {
                input = String(Unicode.Scalar(key & 31))
            } else {
                interpretKeyEvents([event])
                return
            }
        }
        session.send(input)
    }
}
