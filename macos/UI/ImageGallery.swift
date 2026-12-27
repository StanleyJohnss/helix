import AppKit
import Carbon.HIToolbox
import SwiftUI

struct HelixGalleryImage {
    let title: String
    let load: @MainActor () async throws -> Data
    let openOriginal: (@MainActor () -> Void)?

    init(url: URL, title: String) {
        self.init(title: title) {
            try await Task.detached { try Data(contentsOf: url) }.value
        }
    }

    init(title: String, openOriginal: (@MainActor () -> Void)? = nil,
         load: @escaping @MainActor () async throws -> Data) {
        self.title = title
        self.openOriginal = openOriginal
        self.load = load
    }
}

@MainActor final class HelixImageGallery: NSWindow {
    private static let shared = HelixImageGallery()
    private var selection: GallerySelection?

    static func show(_ images: [HelixGalleryImage], at index: Int) {
        guard images.indices.contains(index) else { return }
        let window = shared
        let selection = GallerySelection(images, at: index, in: window)
        window.selection = selection
        let host = NSHostingView(rootView: GalleryView(selection: selection))
        host.sizingOptions = []
        window.contentView = host
        #if HELIX_UI_TESTING
        if ProcessInfo.processInfo.environment["HELIX_UI_SMOKE"] != nil {
            window.alphaValue = 0
            window.orderFront(nil)
            return
        }
        #endif
        // Quick Entry stays above regular windows while it holds a draft.
        window.level = NSApp.keyWindow is HelixQuickPanel ? .floating : .normal
        window.makeKeyAndOrderFront(nil)
    }

    private init() {
        let screen = NSScreen.main?.visibleFrame.size ?? CGSize(width: 960, height: 700)
        let size = NSSize(width: min(1100, screen.width * 0.82), height: min(850, screen.height * 0.8))
        super.init(contentRect: NSRect(origin: .zero, size: size),
                   styleMask: [.titled, .closable, .miniaturizable, .resizable], backing: .buffered, defer: false)
        isReleasedWhenClosed = false
        tabbingMode = .disallowed
        minSize = NSSize(width: 420, height: 300)
        identifier = .init("helix.dialog.image")
        center()
    }

    override func close() {
        contentView = nil
        selection = nil
        super.close()
    }

    // Handle Command +/- here before the application's text-size menu sees them.
    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        if event.modifierFlags.contains(.command), zoomKey(event) { return true }
        return super.performKeyEquivalent(with: event)
    }

    private func zoomKey(_ event: NSEvent) -> Bool {
        guard event.modifierFlags.isDisjoint(with: [.control, .option]), let selection else { return false }
        switch event.charactersIgnoringModifiers {
        case "+", "=": selection.canvas.zoomIn()
        case "-": selection.canvas.zoomOut()
        case "0": selection.canvas.fit()
        default: return false
        }
        return true
    }

    override func sendEvent(_ event: NSEvent) {
        if event.type == .scrollWheel, let selection, selection.images.count > 1,
           selection.canvas.magnification == 1, event.modifierFlags.isDisjoint(with: [.control, .option, .command]) {
            selection.scroll(event)
            return
        }
        if event.type == .keyDown, event.modifierFlags.isDisjoint(with: [.control, .option, .command]),
           let selection {
            switch Int(event.keyCode) {
            case kVK_Escape: performClose(nil); return
            case kVK_LeftArrow: selection.move(-1); return
            case kVK_RightArrow: selection.move(1); return
            default: if zoomKey(event) { return }
            }
        }
        super.sendEvent(event)
    }
}

@MainActor @Observable private final class GallerySelection {
    let images: [HelixGalleryImage]
    private(set) var index: Int
    let canvas = GalleryCanvas()
    private weak var window: NSWindow?
    private var swipe = NSPoint.zero
    private var paged = false

    init(_ images: [HelixGalleryImage], at index: Int, in window: NSWindow) {
        self.images = images
        self.index = index
        self.window = window
        window.title = images[index].title
    }

    // Mouse wheel notches page directly. A trackpad swipe should only turn
    // one page, not race through the gallery as momentum trails off.
    func scroll(_ event: NSEvent) {
        guard event.momentumPhase.isEmpty else { return }
        if event.phase.isEmpty || event.phase.contains(.began) {
            swipe = .zero
            paged = false
        }
        guard !paged, !event.phase.contains(.cancelled) else { return }
        swipe.x += event.scrollingDeltaX
        swipe.y += event.scrollingDeltaY
        let delta = abs(swipe.x) > abs(swipe.y) ? swipe.x : swipe.y
        guard delta != 0, event.phase.isEmpty || abs(delta) >= 24 else { return }
        move(delta < 0 ? 1 : -1)
        paged = true
    }

    func move(_ delta: Int) {
        guard images.indices.contains(index + delta) else { return }
        index += delta
        window?.title = images[index].title
    }
}

private struct GalleryView: View {
    let selection: GallerySelection
    @State private var image: NSImage?
    @State private var failed = false

    var body: some View {
        let item = selection.images[selection.index]
        let canvas = selection.canvas
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                if selection.images.count > 1 {
                    HelixIconButton("chevron.left", "Previous image", id: "image.previous",
                                    hint: "Press the left arrow.") { selection.move(-1) }
                        .disabled(selection.index == 0)
                    Text("\(selection.index + 1) of \(selection.images.count)").monospacedDigit()
                    HelixIconButton("chevron.right", "Next image", id: "image.next",
                                    hint: "Press the right arrow.") { selection.move(1) }
                        .disabled(selection.index == selection.images.count - 1)
                }
                Spacer()
                if let open = item.openOriginal {
                    Button("Open Original", action: open).accessibilityIdentifier("helix.image.original")
                }
                Group {
                    HelixIconButton("minus.magnifyingglass", "Zoom out", id: "image.zoomOut",
                                    hint: "Press minus.", action: canvas.zoomOut)
                    Button("Fit", action: canvas.fit).accessibilityLabel("Fit to window")
                        .accessibilityIdentifier("helix.image.fit")
                    HelixIconButton("plus.magnifyingglass", "Zoom in", id: "image.zoom",
                                    hint: "Press plus.", action: canvas.zoomIn)
                }
                .disabled(image == nil)
            }
            .padding(8)
            .foregroundStyle(Color.helixConversation)
            Divider()
            ZStack {
                Color.helixCanvas
                GalleryPicture(canvas: canvas, image: image, title: item.title)
                if failed {
                    ContentUnavailableView("Couldn’t open this image", systemImage: "photo")
                } else if image == nil {
                    ProgressView().helixStatus("image.loading", "Loading image").controlSize(.small)
                }
            }
        }
        .background(Color.helixCanvas)
        .task(id: selection.index) {
            image = nil
            failed = false
            do {
                let data = try await item.load()
                guard !Task.isCancelled else { return }
                if let decoded = NSImage(data: data), decoded.isValid { image = decoded }
                else { failed = true }
            } catch {
                if !Task.isCancelled { failed = true }
            }
        }
    }
}

private struct GalleryPicture: NSViewRepresentable {
    let canvas: GalleryCanvas
    let image: NSImage?
    let title: String

    func makeNSView(context: Context) -> GalleryCanvas { canvas }

    func updateNSView(_ view: GalleryCanvas, context: Context) {
        guard view.picture.image !== image else { return }
        view.picture.image = image
        view.picture.setAccessibilityLabel(title)
        view.fit()
    }
}

// Keep the short axis centered when the magnified image fills only the long axis.
private final class GalleryClip: NSClipView {
    override func constrainBoundsRect(_ proposedBounds: NSRect) -> NSRect {
        var rect = super.constrainBoundsRect(proposedBounds)
        guard let frame = documentView?.frame else { return rect }
        if rect.width > frame.width { rect.origin.x = frame.midX - rect.width / 2 }
        if rect.height > frame.height { rect.origin.y = frame.midY - rect.height / 2 }
        return rect
    }
}

private final class GalleryCanvas: NSScrollView {
    let picture = GalleryImageView()

    init() {
        super.init(frame: .zero)
        contentView = GalleryClip()
        drawsBackground = false
        allowsMagnification = true
        minMagnification = 1
        picture.imageScaling = .scaleProportionallyUpOrDown
        picture.setAccessibilityIdentifier("helix.image.preview")
        documentView = picture
    }

    required init?(coder: NSCoder) { fatalError() }

    override func layout() {
        super.layout()
        guard let size = picture.image?.size, size.width > 0, size.height > 0 else { return }
        let scale = min(contentSize.width / size.width, contentSize.height / size.height)
        guard scale > 0 else { return }
        let fitted = NSSize(width: size.width * scale, height: size.height * scale)
        if picture.frame.size != fitted {
            picture.setFrameSize(fitted)
            maxMagnification = max(16, 1 / scale)
            contentView.scroll(to: contentView.bounds.origin)
        }
    }

    func fit() {
        magnification = 1
        needsLayout = true
    }

    func zoomIn() { magnification = min(maxMagnification, magnification * 1.5) }
    func zoomOut() { magnification = max(1, magnification / 1.5) }
}

private final class GalleryImageView: NSImageView {
    private var dragStart = NSPoint.zero

    override func mouseDown(with event: NSEvent) {
        dragStart = convert(event.locationInWindow, from: nil)
        guard event.clickCount == 2, let canvas = enclosingScrollView as? GalleryCanvas else { return }
        if canvas.magnification > 1 { canvas.fit() }
        else { canvas.setMagnification(2, centeredAt: dragStart) }
    }

    override func mouseDragged(with event: NSEvent) {
        guard let clip = enclosingScrollView?.contentView else { return }
        let point = convert(event.locationInWindow, from: nil)
        let origin = clip.bounds.origin
        clip.scroll(to: NSPoint(x: origin.x + dragStart.x - point.x, y: origin.y + dragStart.y - point.y))
    }
}
