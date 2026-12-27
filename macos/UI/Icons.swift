import SwiftUI

/// Helix icons on one 16 pt grid with a 1.4 pt line. The outlines come from
/// docs/design/instrument/kit.js as absolute lines and curves.
enum HelixIcon: String, CaseIterable {
    case workspace
    case sidebar, panel, compose, search, contrast, plus, x, chevr, chevl, chevd, chevu, updown, check, copy, send, stop, reset, folder, chat, clock, globe, inbox, file, term, edit, split, merge, strand, goal, memory, fold, evidence, wait, resume, moon, ask, archive, power, bolt, gear, gauge, pin, eye, lid, grip, tune, ring

    /// Stroked outline, filled shape and quieter outline.
    private var data: (line: String, fill: String, faint: String) {
        switch self {
        case .workspace: ("M4,2.75 L12,2.75 C13.1,2.75,14,3.65,14,4.75 L14,11.25 C14,12.35,13.1,13.25,12,13.25 L4,13.25 C2.9,13.25,2,12.35,2,11.25 L2,4.75 C2,3.65,2.9,2.75,4,2.75 Z M7.25,2.75 L7.25,13.25 M7.25,8 L14,8", "", "")
        case .sidebar: ("M4.5,3 L11.5,3 C12.88,3,14,4.12,14,5.5 L14,10.5 C14,11.88,12.88,13,11.5,13 L4.5,13 C3.12,13,2,11.88,2,10.5 L2,5.5 C2,4.12,3.12,3,4.5,3 Z M6.25,3 L6.25,13", "", "")
        case .panel: ("M4.5,3 L11.5,3 C12.88,3,14,4.12,14,5.5 L14,10.5 C14,11.88,12.88,13,11.5,13 L4.5,13 C3.12,13,2,11.88,2,10.5 L2,5.5 C2,4.12,3.12,3,4.5,3 Z M9.75,3 L9.75,13", "", "")
        case .compose: ("M8.25,3 L5,3 C3.9,3,3,3.9,3,5 L3,11 C3,12.1,3.9,13,5,13 L11,13 C12.1,13,13,12.1,13,11 L13,7.75 M7,9 L7.35,7.25 L12.05,2.55 C12.45,2.25,13.01,2.29,13.36,2.64 C13.71,2.99,13.75,3.55,13.45,3.95 L8.75,8.65 Z", "", "")
        case .search: ("M2.75,7 C2.75,4.65,4.65,2.75,7,2.75 C9.35,2.75,11.25,4.65,11.25,7 C11.25,9.35,9.35,11.25,7,11.25 C4.65,11.25,2.75,9.35,2.75,7 Z M10.25,10.25 L13.25,13.25", "", "")
        case .contrast: ("M2.75,8 C2.75,5.1,5.1,2.75,8,2.75 C10.9,2.75,13.25,5.1,13.25,8 C13.25,10.9,10.9,13.25,8,13.25 C5.1,13.25,2.75,10.9,2.75,8 Z", "M8,2.75 C10.9,2.75,13.25,5.1,13.25,8 C13.25,10.9,10.9,13.25,8,13.25 Z", "")
        case .plus: ("M8,3.25 L8,12.75 M3.25,8 L12.75,8", "", "")
        case .x: ("M4.25,4.25 L11.75,11.75 M11.75,4.25 L4.25,11.75", "", "")
        case .chevr: ("M6.25,4 L10,8 L6.25,12", "", "")
        case .chevl: ("M9.75,4 L6,8 L9.75,12", "", "")
        case .chevd: ("M4,6.25 L8,10 L12,6.25", "", "")
        case .chevu: ("M4,9.75 L8,6 L12,9.75", "", "")
        case .updown: ("M5,6.25 L8,3.25 L11,6.25 M5,9.75 L8,12.75 L11,9.75", "", "")
        case .check: ("M3.5,8.5 L6.5,11.5 L12.5,4.5", "", "")
        case .copy: ("M7.5,5.5 L11,5.5 C12.1,5.5,13,6.4,13,7.5 L13,11 C13,12.1,12.1,13,11,13 L7.5,13 C6.4,13,5.5,12.1,5.5,11 L5.5,7.5 C5.5,6.4,6.4,5.5,7.5,5.5 Z M10.5,3 L5,3 C3.9,3,3,3.9,3,5 L3,10.5", "", "")
        case .send: ("M8,12.75 L8,3.25 M4,7.25 L8,3.25 L12,7.25", "", "")
        case .stop: ("", "M6.25,4.25 L9.75,4.25 C10.85,4.25,11.75,5.15,11.75,6.25 L11.75,9.75 C11.75,10.85,10.85,11.75,9.75,11.75 L6.25,11.75 C5.15,11.75,4.25,10.85,4.25,9.75 L4.25,6.25 C4.25,5.15,5.15,4.25,6.25,4.25 Z", "")
        case .reset: ("M3.25,8 C3.24,10.25,4.82,12.2,7.03,12.66 C9.23,13.13,11.46,11.97,12.36,9.91 C13.25,7.84,12.58,5.43,10.74,4.13 C8.89,2.83,6.39,3.01,4.75,4.55 M3.25,2.75 L3.25,5.75 L6.25,5.75", "", "")
        case .folder: ("M2.5,5 C2.5,3.9,3.4,3,4.5,3 L6.1,3 C6.52,3,6.92,3.17,7.2,3.48 L7.9,4.25 L11.5,4.25 C12.6,4.25,13.5,5.15,13.5,6.25 L13.5,11 C13.5,12.1,12.6,13,11.5,13 L4.5,13 C3.4,13,2.5,12.1,2.5,11 Z", "", "")
        case .chat: ("M3,5 C3,3.9,3.9,3,5,3 L11,3 C12.1,3,13,3.9,13,5 L13,9 C13,10.1,12.1,11,11,11 L7.25,11 L4.5,13.25 L4.5,11 C3.59,10.77,2.97,9.94,3,9 Z", "", "")
        case .clock: ("M2.75,8 C2.75,5.1,5.1,2.75,8,2.75 C10.9,2.75,13.25,5.1,13.25,8 C13.25,10.9,10.9,13.25,8,13.25 C5.1,13.25,2.75,10.9,2.75,8 Z M8,5 L8,8 L10,9.25", "", "")
        case .globe: ("M2.75,8 C2.75,5.1,5.1,2.75,8,2.75 C10.9,2.75,13.25,5.1,13.25,8 C13.25,10.9,10.9,13.25,8,13.25 C5.1,13.25,2.75,10.9,2.75,8 Z M2.75,8 L13.25,8 M8,2.75 C11,5.85,11,10.15,8,13.25 C5,10.15,5,5.85,8,2.75 Z", "", "")
        case .inbox: ("M3,9.25 L5.6,9.25 L6.5,10.75 L9.5,10.75 L10.4,9.25 L13,9.25 M3,9.25 L4.4,4.4 C4.66,3.57,5.43,3,6.3,3 L9.7,3 C10.57,3,11.34,3.57,11.6,4.4 L13,9.25 L13,11 C13,12.1,12.1,13,11,13 L5,13 C3.9,13,3,12.1,3,11 Z", "", "")
        case .file: ("M4,5 C4,3.9,4.9,3,6,3 L8.75,3 L12,6.25 L12,11 C12,12.1,11.1,13,10,13 L6,13 C4.9,13,4,12.1,4,11 Z M8.5,3 L8.5,5.25 C8.5,5.94,9.06,6.5,9.75,6.5 L12,6.5", "", "")
        case .term: ("M3.25,4.75 L6.5,8 L3.25,11.25 M8.75,11.25 L12.75,11.25", "", "")
        case .edit: ("M3.25,12.75 L3.8,10.3 L10.4,3.7 C10.94,3.26,11.72,3.3,12.21,3.79 C12.7,4.28,12.74,5.06,12.3,5.6 L5.7,12.2 Z M9.25,4.85 L11.15,6.75", "", "")
        case .split: ("M8,13 L8,9.5 C8,6.8,4,7,4,3.5 M8,9.5 C8,6.8,12,7,12,3.5 M2.5,4.75 L4,3.25 L5.5,4.75 M10.5,4.75 L12,3.25 L13.5,4.75", "", "")
        case .merge: ("M4,3 L4,4.5 C4,7.5,8,7.2,8,10 L8,13 M12,3 L12,4.5 C12,7.5,8,7.2,8,10 M6.25,11.25 L8,13 L9.75,11.25", "", "")
        case .strand: ("M4.5,2.75 C4.5,6.25,11.5,6.25,11.5,8 C11.5,9.75,4.5,9.75,4.5,13.25", "", "M11.5,2.75 C11.5,6.25,4.5,6.25,4.5,8 C4.5,9.75,11.5,9.75,11.5,13.25")
        case .goal: ("M4,13.25 L4,3.25 C6.7,1.95,9,4.55,12,3.25 L12,9.25 C9,10.55,6.7,7.95,4,9.25", "", "")
        case .memory: ("M8,2.75 L13.25,5.5 L8,8.25 L2.75,5.5 Z M2.75,8.25 L8,11 L13.25,8.25", "", "M4.75,11.75 L8,13.5 L11.25,11.75")
        case .fold: ("M3,8 L13,8 M5.75,2.75 L8,5 L10.25,2.75 M5.75,13.25 L8,11 L10.25,13.25", "", "")
        case .evidence: ("M3,5.5 L3,5 C3,3.9,3.9,3,5,3 L5.5,3 M10.5,3 L11,3 C12.1,3,13,3.9,13,5 L13,5.5 M13,10.5 L13,11 C13,12.1,12.1,13,11,13 L10.5,13 M5.5,13 L5,13 C3.9,13,3,12.1,3,11 L3,10.5 M5.75,8.25 L7.35,9.85 L10.35,6.25", "", "")
        case .wait: ("M2.5,8 L8.75,8 M9,8 C9,6.76,10.01,5.75,11.25,5.75 C12.49,5.75,13.5,6.76,13.5,8 C13.5,9.24,12.49,10.25,11.25,10.25 C10.01,10.25,9,9.24,9,8 Z", "", "")
        case .resume: ("M2.5,11.75 L13.5,11.75 M8,9.25 L8,3.25 M5.5,5.5 L8,3 L10.5,5.5", "", "")
        case .moon: ("M12.75,9.5 C10.99,9.97,9.11,9.47,7.82,8.18 C6.53,6.89,6.03,5.01,6.5,3.25 C4.11,3.89,2.53,6.16,2.74,8.62 C2.96,11.09,4.91,13.04,7.38,13.26 C9.84,13.47,12.11,11.89,12.75,9.5 Z", "", "")
        case .ask: ("", "M4.5,8 C4.5,6.07,6.07,4.5,8,4.5 C9.93,4.5,11.5,6.07,11.5,8 C11.5,9.93,9.93,11.5,8,11.5 C6.07,11.5,4.5,9.93,4.5,8 Z", "")
        case .archive: ("M3.5,3 L12.5,3 C13.05,3,13.5,3.45,13.5,4 L13.5,5 C13.5,5.55,13.05,6,12.5,6 L3.5,6 C2.95,6,2.5,5.55,2.5,5 L2.5,4 C2.5,3.45,2.95,3,3.5,3 Z M3.5,6 L3.5,11 C3.5,12.1,4.4,13,5.5,13 L10.5,13 C11.6,13,12.5,12.1,12.5,11 L12.5,6 M6.5,8.75 L9.5,8.75", "", "")
        case .power: ("M8,2.75 L8,7.25 M4.9,4.6 C3.4,5.9,2.86,7.99,3.55,9.85 C4.24,11.71,6.01,12.95,8,12.95 C9.99,12.95,11.76,11.71,12.45,9.85 C13.14,7.99,12.6,5.9,11.1,4.6", "", "")
        case .gear: ("M6.9,2.75 L9.1,2.75 L9.45,4.3 L10.65,5 L12.15,4.5 L13.25,6.45 L12.1,7.5 L12.1,8.5 L13.25,9.55 L12.15,11.5 L10.65,11 L9.45,11.7 L9.1,13.25 L6.9,13.25 L6.55,11.7 L5.35,11 L3.85,11.5 L2.75,9.55 L3.9,8.5 L3.9,7.5 L2.75,6.45 L3.85,4.5 L5.35,5 L6.55,4.3 Z M6.1,8 C6.1,6.95,6.95,6.1,8,6.1 C9.05,6.1,9.9,6.95,9.9,8 C9.9,9.05,9.05,9.9,8,9.9 C6.95,9.9,6.1,9.05,6.1,8 Z", "", "")
        case .gauge: ("M4.3,12 C1.7,9.6,2.5,5,5.9,3.75 C9.3,2.5,13.25,5,13.25,8.6 C13.25,9.9,12.7,11.1,11.7,12 M8,9 L10.25,6.25", "", "")
        case .pin: ("M5.5,2.75 L10.5,2.75 M6.25,2.75 L6.25,6.5 L4.25,9.25 L11.75,9.25 L9.75,6.5 L9.75,2.75 M8,9.25 L8,13.25", "", "")
        case .eye: ("M1.75,8 C3.2,5.3,5.4,3.9,8,3.9 C10.6,3.9,12.8,5.3,14.25,8 C12.8,10.7,10.6,12.1,8,12.1 C5.4,12.1,3.2,10.7,1.75,8 Z M6.1,8 C6.1,6.95,6.95,6.1,8,6.1 C9.05,6.1,9.9,6.95,9.9,8 C9.9,9.05,9.05,9.9,8,9.9 C6.95,9.9,6.1,9.05,6.1,8 Z", "", "")
        case .lid: ("M2,6.25 C3.3,8.6,5.4,9.9,8,9.9 C10.6,9.9,12.7,8.6,14,6.25 M8,9.9 L8,12 M4.6,9 L3.5,10.8 M11.4,9 L12.5,10.8", "", "")
        case .grip: ("", "M5.2,4 L6.8,4 L6.8,5.6 L5.2,5.6 Z M9.2,4 L10.8,4 L10.8,5.6 L9.2,5.6 Z M5.2,7.2 L6.8,7.2 L6.8,8.8 L5.2,8.8 Z M9.2,7.2 L10.8,7.2 L10.8,8.8 L9.2,8.8 Z M5.2,10.4 L6.8,10.4 L6.8,12.0 L5.2,12.0 Z M9.2,10.4 L10.8,10.4 L10.8,12.0 L9.2,12.0 Z", "")
        case .tune: ("M2.5,5 L8.5,5 M12,5 L13.5,5 M2.5,11 L4,11 M7.5,11 L13.5,11 M8.5,5 C8.5,4.03,9.28,3.25,10.25,3.25 C11.22,3.25,12,4.03,12,5 C12,5.97,11.22,6.75,10.25,6.75 C9.28,6.75,8.5,5.97,8.5,5 Z M4,11 C4,10.03,4.78,9.25,5.75,9.25 C6.72,9.25,7.5,10.03,7.5,11 C7.5,11.97,6.72,12.75,5.75,12.75 C4.78,12.75,4,11.97,4,11 Z", "", "")
        case .ring: ("M4,8 C4,5.79,5.79,4,8,4 C10.21,4,12,5.79,12,8 C12,10.21,10.21,12,8,12 C5.79,12,4,10.21,4,8 Z", "", "")
        case .bolt: ("", "M9.1,1.75 L3.9,9 L7.5,9 L6.9,14.25 L12.1,7 L8.5,7 Z", "")
        }
    }

    private static let shapes: [HelixIcon: (line: Path, fill: Path, faint: Path)] =
        Dictionary(uniqueKeysWithValues: allCases.map { icon in
            (icon, (path(icon.data.line), path(icon.data.fill), path(icon.data.faint)))
        })
    var shapes: (line: Path, fill: Path, faint: Path) { Self.shapes[self]! }

    static func path(_ data: String) -> Path {
        var path = Path()
        for part in data.split(separator: " ") {
            let v = part.dropFirst().split(separator: ",").compactMap { Double($0) }
            switch part.first {
            case "M": path.move(to: CGPoint(x: v[0], y: v[1]))
            case "L": path.addLine(to: CGPoint(x: v[0], y: v[1]))
            case "C": path.addCurve(to: CGPoint(x: v[4], y: v[5]), control1: CGPoint(x: v[0], y: v[1]),
                                    control2: CGPoint(x: v[2], y: v[3]))
            case "O": path.addEllipse(in: CGRect(x: v[0] - v[2], y: v[1] - v[2], width: 2 * v[2], height: 2 * v[2]))
            case "R": path.addRoundedRect(in: CGRect(x: v[0], y: v[1], width: v[2], height: v[3]),
                                          cornerSize: CGSize(width: v[4], height: v[4]))
            default: path.closeSubpath()
            }
        }
        return path
    }

    /// The Helix drawing for a system symbol, where one exists. Callers keep
    /// naming symbols, so an icon without a drawing falls back to the system.
    init?(symbol: String) {
        switch symbol {
        case "rectangle.3.group": self = .workspace
        case "sidebar.left": self = .sidebar
        case "sidebar.right": self = .panel
        case "square.and.pencil": self = .compose
        case "magnifyingglass": self = .search
        case "plus": self = .plus
        case "xmark": self = .x
        case "chevron.right": self = .chevr
        case "chevron.left": self = .chevl
        case "chevron.down": self = .chevd
        case "chevron.up": self = .chevu
        case "chevron.up.chevron.down": self = .updown
        case "checkmark": self = .check
        case "doc.on.doc": self = .copy
        case "arrow.up": self = .send
        case "stop.fill": self = .stop
        case "arrow.counterclockwise": self = .reset
        case "folder": self = .folder
        case "bubble.left": self = .chat
        case "calendar", "clock": self = .clock
        case "globe": self = .globe
        case "doc.text": self = .file
        case "terminal": self = .term
        case "book": self = .file
        case "pencil": self = .edit
        case "books.vertical": self = .memory
        case "questionmark.bubble": self = .ask
        case "gearshape": self = .gear
        case "slider.horizontal.3": self = .tune
        case "eye": self = .eye
        case "eye.slash": self = .lid
        case "moon": self = .moon
        case "archivebox": self = .archive
        case "arrow.up.to.line": self = .resume
        case "bolt.fill": self = .bolt
        case "circle.lefthalf.filled": self = .contrast
        default: return nil
        }
    }
}

/// Draws a Helix icon, or the system symbol of that name when there is none.
struct HelixGlyph: View {
    private let icon: HelixIcon?
    private let symbol: String
    var size: CGFloat = 16

    init(_ icon: HelixIcon, size: CGFloat = 16) {
        self.icon = icon
        symbol = ""
        self.size = size
    }

    init(_ symbol: String, size: CGFloat = 16) {
        icon = HelixIcon(symbol: symbol)
        self.symbol = symbol
        self.size = size
    }

    var body: some View {
        if let icon {
            Self.drawing(icon.shapes, size: size)
        } else {
            Image(systemName: symbol).font(.system(size: size * 0.8, weight: .medium))
                .frame(minWidth: size, minHeight: size)
                .accessibilityHidden(true)
        }
    }

    static func drawing(_ shapes: (line: Path, fill: Path, faint: Path), size: CGFloat) -> some View {
        Canvas { context, canvas in
            let scale = canvas.width / 16
            context.scaleBy(x: scale, y: scale)
            // Small sizes keep the same visual weight.
            let style = StrokeStyle(lineWidth: size < 13 ? 1.7 : size < 15 ? 1.5 : 1.4, lineCap: .round, lineJoin: .round)
            context.stroke(shapes.line, with: .foreground, style: style)
            context.fill(shapes.fill, with: .foreground)
            context.opacity = 0.55
            context.stroke(shapes.faint, with: .foreground, style: style)
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
    }
}
