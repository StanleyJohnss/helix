import SwiftUI

/// Path data on the icon grid. `M`, `L`, `C` and `Z` as in `HelixIcon`, plus
/// `O cx,cy,r` for a circle and `R x,y,w,h,r` for a rounded rectangle.
/// docs/design/icons/build.py reads this table, so keep one case per line.
private struct HelixStepArt {
    let stroke: String
    var fill = ""
}

private extension HelixStepKind {
    var art: HelixStepArt {
        switch self {
        case .terminal: HelixStepArt(stroke: "R2,2.75,12,10.5,2.5 M5,6 L7,8 L5,10 M8.75,10.25 L11.25,10.25")
        case .codeMode: HelixStepArt(stroke: "M5,4.5 L2,8 L5,11.5 M11,4.5 L14,8 L11,11.5 M9.25,3.25 L6.75,12.75")
        case .patch: HelixStepArt(stroke: "M3.5,13 L12.5,3 M2.5,5 L7.5,5 M5,2.5 L5,7.5 M8.5,11 L13.5,11")
        case .readFile: HelixStepArt(stroke: "M3.5,4 C3.5,3.2,4.2,2.5,5,2.5 L9,2.5 L12.5,6 L12.5,12 C12.5,12.8,11.8,13.5,11,13.5 L5,13.5 C4.2,13.5,3.5,12.8,3.5,12 Z M9,2.5 L9,6 L12.5,6 M5.75,8.5 L10.25,8.5 M5.75,11 L8.75,11")
        case .searchFiles: HelixStepArt(stroke: "M6,13.5 L4.5,13.5 C3.7,13.5,3,12.8,3,12 L3,4 C3,3.2,3.7,2.5,4.5,2.5 L9,2.5 L12,5.5 L12,6.5 M5,6 L7.5,6 M5,8.5 L6,8.5 O10,10.25,2.75 M12,12.25 L14,14.25")
        case .webSearch: HelixStepArt(stroke: "O7,7,4.75 M10.5,10.5 L14,14 M2.25,7 L11.75,7 M7,2.25 C9.5,5,9.5,9,7,11.75 C4.5,9,4.5,5,7,2.25 Z")
        case .findInPage: HelixStepArt(stroke: "M2.5,3.5 L13.5,3.5 M2.5,12.5 L10,12.5 M2.5,8 L3.5,8 M12.5,8 L13.5,8 R5,6,6,4,1.5")
        case .pageOpen: HelixStepArt(stroke: "M13.5,8.5 L13.5,11 C13.5,12.1,12.6,13,11.5,13 L4.5,13 C3.4,13,2.5,12.1,2.5,11 L2.5,5 C2.5,3.9,3.4,3,4.5,3 L7,3 M9.5,2.75 L13.25,2.75 L13.25,6.5 M13.25,2.75 L8,8")
        case .pageClick: HelixStepArt(stroke: "M6,6 L13,8.75 L10,10 L8.75,13 Z M6,2 L6,3.75 M2,6 L3.75,6 M3.25,3.25 L4.5,4.5 M8.75,3.25 L7.75,4.25 M3.25,8.75 L4.25,7.75")
        case .pageType: HelixStepArt(stroke: "R1.75,4.5,12.5,7,2 M4.25,8 L4.5,8 M6.5,8 L6.75,8 M9.5,2.75 L11.5,2.75 M10.5,2.75 L10.5,13.25 M9.5,13.25 L11.5,13.25")
        case .pageKey: HelixStepArt(stroke: "R1.75,3.75,12.5,8.5,2 M4.25,6.5 L4.5,6.5 M6.75,6.5 L7,6.5 M9.25,6.5 L9.5,6.5 M11.5,6.5 L11.75,6.5 M5.25,9.5 L10.75,9.5")
        case .pageScroll: HelixStepArt(stroke: "R4.5,1.75,7,12.5,3.5 M8,4.5 L8,7")
        case .pageRead: HelixStepArt(stroke: "R2,2.75,12,10.5,2.5 M2,5.75 L14,5.75 M4.5,8.25 L11.5,8.25 M4.5,10.75 L9,10.75")
        case .pageScript: HelixStepArt(stroke: "R2,2.75,12,10.5,2.5 M2,5.75 L14,5.75 M6.5,7.5 C5.4,7.5,6.2,9.25,5,9.5 C6.2,9.75,5.4,11.5,6.5,11.5 M9.5,7.5 C10.6,7.5,9.8,9.25,11,9.5 C9.8,9.75,10.6,11.5,9.5,11.5")
        case .screenshot: HelixStepArt(stroke: "M2.5,5 L2.5,4 C2.5,3.2,3.2,2.5,4,2.5 L5,2.5 M11,2.5 L12,2.5 C12.8,2.5,13.5,3.2,13.5,4 L13.5,5 M13.5,11 L13.5,12 C13.5,12.8,12.8,13.5,12,13.5 L11,13.5 M5,13.5 L4,13.5 C3.2,13.5,2.5,12.8,2.5,12 L2.5,11 O8,8,2.75")
        case .pageUpload: HelixStepArt(stroke: "M2.75,10 L2.75,11.5 C2.75,12.5,3.5,13.25,4.5,13.25 L11.5,13.25 C12.5,13.25,13.25,12.5,13.25,11.5 L13.25,10 M8,10 L8,3 M5,6 L8,3 L11,6")
        case .tabs: HelixStepArt(stroke: "R2,2.75,12,10.5,2.5 M2,6.25 L14,6.25 M8,2.75 L8,6.25 M4,4.5 L6,4.5")
        case .sharedChrome: HelixStepArt(stroke: "O8,8,5.75 O8,8,2.25 M8,5.75 L13,5.75 M6.05,9.1 L3.55,4.75 M9.95,9.1 L7.45,13.7")
        case .macControl: HelixStepArt(stroke: "R1.75,2.75,12.5,8.5,1.75 M6,13.75 L10,13.75 M8,11.25 L8,13.75 M6,4.75 L10.5,7 L8.5,7.5 L7.75,9.25 Z")
        case .gmail: HelixStepArt(stroke: "R2,3.5,12,9,2 M2.75,4.75 L8,8.75 L13.25,4.75")
        case .memory: HelixStepArt(stroke: "M2.75,8.25 L8,11 L13.25,8.25 M4.75,11.75 L8,13.5 L11.25,11.75 M8,2.25 L13.25,5 L8,7.75 L2.75,5 Z")
        case .subagent: HelixStepArt(stroke: "O8,3.75,1.75 M8,5.5 L8,8 M4,10.5 C4,7.5,12,8.5,12,10.5 M4,10.5 L4,10.5 O4,12.25,1.75 O12,12.25,1.75")
        case .schedule: HelixStepArt(stroke: "R2.5,3.5,11,10,2 M2.5,6.75 L13.5,6.75 M5.5,2 L5.5,4.5 M10.5,2 L10.5,4.5", fill: "O10,10.25,1.5")
        case .wait: HelixStepArt(stroke: "O8,8,5.75 M8,8 L10.5,8 M8,8 L8,4.5")
        case .question: HelixStepArt(stroke: "M2.5,4.5 C2.5,3.4,3.4,2.5,4.5,2.5 L11.5,2.5 C12.6,2.5,13.5,3.4,13.5,4.5 L13.5,9 C13.5,10.1,12.6,11,11.5,11 L7.5,11 L4.5,13.5 L4.5,11 C3.4,11,2.5,10.1,2.5,9 Z M6.25,5.5 C6.5,4,9.75,4,9.75,5.75 C9.75,6.9,8,6.9,8,8 M8,9.4 L8,9.5")
        case .artifact: HelixStepArt(stroke: "M2.5,2.5 L2.5,13.5 L13.5,13.5 M5.25,13.5 L5.25,8.5 M8.25,13.5 L8.25,4.5 M11.25,13.5 L11.25,6.5")
        case .extensionTool: HelixStepArt(stroke: "M2.5,6 L5,6 C4.2,3.2,8.8,3.2,8,6 L10,6 L10,8 C12.8,7.2,12.8,11.8,10,11 L10,13.5 L2.5,13.5 Z R10.5,2,3.5,3.5,1")
        case .snapshot: HelixStepArt(stroke: "R2.5,5.5,9,8,1.75 M5,3 L12,3 C13,3,13.75,3.75,13.75,4.75 L13.75,10.5")
        case .fork: HelixStepArt(stroke: "M5,4.5 L5,11.5 M5,9 C5,7,11,8,11,5.75 O5,3,1.5 O5,13,1.5 O11,4.25,1.5")
        case .download: HelixStepArt(stroke: "M2.75,10 L2.75,11.5 C2.75,12.5,3.5,13.25,4.5,13.25 L11.5,13.25 C12.5,13.25,13.25,12.5,13.25,11.5 L13.25,10 M8,2.5 L8,9.5 M5,6.5 L8,9.5 L11,6.5")
        case .image: HelixStepArt(stroke: "R2,2.75,12,10.5,2.5 M2.5,11.5 L6,8 L9,11 L11,9 L13.75,11.75", fill: "O10.75,6,1.35")
        case .video: HelixStepArt(stroke: "R1.75,3,12.5,10,2.5", fill: "M6.25,5.75 L10.75,8 L6.25,10.25 Z")
        case .document: HelixStepArt(stroke: "M3.5,4 C3.5,3.2,4.2,2.5,5,2.5 L11,2.5 C11.8,2.5,12.5,3.2,12.5,4 L12.5,12 C12.5,12.8,11.8,13.5,11,13.5 L5,13.5 C4.2,13.5,3.5,12.8,3.5,12 Z M5.75,5.75 L10.25,5.75 M5.75,8.25 L10.25,8.25 M5.75,10.75 L8.25,10.75")
        case .documentation: HelixStepArt(stroke: "M8,4.5 C6.5,2.9,3.8,2.9,2,3.5 L2,12.5 C3.8,11.9,6.5,11.9,8,13.5 C9.5,11.9,12.2,11.9,14,12.5 L14,3.5 C12.2,2.9,9.5,2.9,8,4.5 Z M8,4.5 L8,13.5")
        case .fileWatch: HelixStepArt(stroke: "M1.75,8 C3.2,5.3,5.4,3.9,8,3.9 C10.6,3.9,12.8,5.3,14.25,8 C12.8,10.7,10.6,12.1,8,12.1 C5.4,12.1,3.2,10.7,1.75,8 Z O8,8,2")
        case .config: HelixStepArt(stroke: "M2.5,5 L13.5,5 M2.5,11 L13.5,11", fill: "O10.25,5,2 O5.75,11,2")
        case .jobs: HelixStepArt(stroke: "M7.5,4.5 L13.5,4.5 M7.5,8 L13.5,8 M7.5,11.5 L13.5,11.5 M2.5,4.5 L3.5,5.5 L5.25,3.5 M2.5,11.5 L3.5,12.5 L5.25,10.5 O3.75,8,0.75")
        case .reasoning: HelixStepArt(stroke: "M7,3 C7.5,6,8.5,7.5,11.5,8 C8.5,8.5,7.5,10,7,13 C6.5,10,5.5,8.5,2.5,8 C5.5,7.5,6.5,6,7,3 Z M12,2 L12,5 M10.5,3.5 L13.5,3.5")
        case .tool: HelixStepArt(stroke: "M8,2.25 L13,5.1 L13,10.9 L8,13.75 L3,10.9 L3,5.1 Z O8,8,2")
        }
    }
}

extension HelixStepKind {
    static func of(_ event: HelixObject) -> Self {
        let data = event.object("data")
        return of(tool: data.string("tool", event.string("kind")), op: data.string("op"),
                  activity: data.string("activity"), surface: data.string("surface"),
                  action: data.string("action"), title: event.string("text"))
    }
}

struct HelixStepIcon: View {
    let kind: HelixStepKind
    var failed = false
    var color = Color.helixMuted
    var size: CGFloat = 16

    private static let cross = HelixIcon.path("M10.75,10.75 L14.25,14.25 M14.25,10.75 L10.75,14.25")

    var body: some View {
        Canvas { context, canvas in
            context.scaleBy(x: canvas.width / 16, y: canvas.width / 16)
            let art = kind.art, ink = failed ? Color.helixBad : color
            let style = StrokeStyle(lineWidth: 1.4, lineCap: .round, lineJoin: .round)
            var glyph = context
            if failed {
                glyph.clip(to: Path(ellipseIn: CGRect(x: 8.25, y: 8.25, width: 8.5, height: 8.5)), options: .inverse)
                context.stroke(Self.cross, with: .color(ink), style: style)
            }
            glyph.stroke(HelixIcon.path(art.stroke), with: .color(ink), style: style)
            if !art.fill.isEmpty { glyph.fill(HelixIcon.path(art.fill), with: .color(ink)) }
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
    }
}
