import SwiftUI

/// Original emblems on the same 16 pt grid as the toolbar and step icons.
/// Changing the case order would reassign emblems to existing runs.
enum HelixAgentIcon: String, CaseIterable, Sendable {
    case compass, prism, lantern, anchor, owl, fox, anvil, telescope, origami, key
    case lighthouse, crystal, feather, orbit, sprout, acorn, beetle, kite, sailboat, summit

    private var data: (line: String, fill: String, faint: String) {
        switch self {
        case .compass:
            ("O8,8,5.75 M10.75,5.25 L9.25,9.25 L5.25,10.75 L6.75,6.75 Z",
             "M10.75,5.25 L9.25,9.25 L6.75,6.75 Z", "")
        case .prism:
            ("M7,2.5 L12,12.75 L2,12.75 Z M1.5,8 L4.25,8 M14.25,4.5 L9.25,7 L14.25,9.75",
             "", "M4.25,8 L9.25,7")
        case .lantern:
            ("M5.75,4.75 C5.75,1,10.25,1,10.25,4.75 M3.5,4.75 L12.5,4.75 M5.5,4.75 C5.25,8,2,9.25,5.5,13.25 M10.5,4.75 C10.75,8,14,9.25,10.5,13.25 M3.5,13.25 L12.5,13.25",
             "M8.5,6.75 C8.75,8,9.5,8.75,9.5,9.75 C9.5,11.75,6.5,11.75,6.5,9.75 C6.5,8.5,7.5,7.5,8.5,6.75 Z", "")
        case .anchor:
            ("O8,4,1.75 M8,5.75 L8,13.75 M5.25,8 L10.75,8 M2.25,9.5 C2.75,11.75,5,13,8,13.75 C11,13,13.25,11.75,13.75,9.5 M2.25,9.5 L4,10.5 M13.75,9.5 L12,10.5",
             "", "")
        case .owl:
            ("M2.5,3 C5.25,3.25,7,4,8,5.5 C9,4,10.75,3.25,13.5,3 L13.25,8.5 C13,15.5,3,15.5,2.75,8.5 Z",
             "O5.5,7.25,1.25 O10.5,7.25,1.25 M6.75,9.25 L9.25,9.25 L8,11.25 Z", "")
        case .fox:
            ("M2.25,2.25 L6.25,5 L9.75,5 L13.75,2.25 L13,7 L14,8.75 C11,9.25,10,11.5,8,13.75 C6,11.5,5,9.25,2,8.75 L3,7 Z",
             "O5.5,7.75,0.9 O10.5,7.75,0.9 M6.5,10 L9.5,10 L8,11.75 Z", "")
        case .anvil:
            ("M1.5,4.5 L6,4.5 L6,3 L14.25,3 L14.25,6.25 C9.5,7.25,10,10.5,12.75,12.75 L5,12.75 C7.25,10.5,7.5,8.75,5.75,8.25 C3.25,7.5,2,6.5,1.5,4.5 Z",
             "", "M6,6.25 L14.25,6.25")
        case .telescope:
            ("M3.75,6.5 L12,2.25 L14,6.5 L5.25,9.5 Z M2,9 L4.5,8 M8,8.5 L4.75,13.75 M8,8.5 L11.25,13.75",
             "", "M7,4.75 L8.75,8.25")
        case .origami:
            ("M1.5,5.5 L4.5,4.25 L7,8.5 L13.75,2.5 L10.25,9.5 L14.25,9.5 L7,13.5 L4,9.25 L4.5,4.25",
             "", "M7,8.5 L7,13.5")
        case .key:
            ("O10.5,5.5,3.5 M8,8 L2.25,13.75 M3.5,12.5 L5,14 M5.5,10.5 L6.5,11.5",
             "O11.25,4.75,0.9", "")
        case .lighthouse:
            ("M4.75,4.5 L8,2 L11.25,4.5 M6,4.25 L6,7.25 L4.25,13.75 L11.75,13.75 L10,7.25 L10,4.25 M5,7.25 L11,7.25 M1.5,5.75 L3,5.75 M13,5.75 L14.5,5.75",
             "", "M5,11.25 L10.25,9")
        case .crystal:
            ("M1.75,6.25 L4.5,2.75 L11.5,2.75 L14.25,6.25 L8,13.5 Z M1.75,6.25 L14.25,6.25",
             "", "M8,2.75 L5.5,6.25 L8,13.5 L10.5,6.25 Z")
        case .feather:
            ("M3.75,11.75 C3,7,6.25,2.25,13.5,2.25 C13.5,4.5,13,6.75,11.5,8 L10,8 L10.5,9.5 C8.5,11.25,6,12.25,3.75,11.75 Z M2,13.5 L8,7.5",
             "", "")
        case .orbit:
            ("O8,8,4.5 M3.5,7.75 C1,9.75,0.75,11.75,3.25,11.5 C8.75,11,15,6.75,14.25,5 C14,4.25,12.75,4.5,11,4.75",
             "", "")
        case .sprout:
            ("M8,13.5 L8,8 C8,4.25,10.25,2.75,14,2.5 C14,6.25,11.75,8,8,8 M8,11 C4,11,2,9.25,2,5.5 C5.75,5.5,8,7.25,8,11",
             "", "")
        case .acorn:
            ("M3,5.25 C4.5,1,14.75,5.5,12.75,9.25 L3,5.25 Z M4,5.75 C2.5,9.75,3.75,11.5,5.5,13.75 C8.75,13.5,10.75,12.25,11.75,8.75 M9.25,4 L10.75,2",
             "", "")
        case .beetle:
            ("R4,5.5,8,8.5,4 M5.5,5.75 C5,1,11,1,10.5,5.75 M8,5.5 L8,14 M4.5,7.25 L2.25,5.5 M4,10 L1.75,10 M4.5,12 L2.75,13.5 M11.5,7.25 L13.75,5.5 M12,10 L14.25,10 M11.5,12 L13.25,13.5",
             "", "")
        case .kite:
            ("M2.25,4.75 L8.25,1.75 L13.75,6 L6.75,11.75 Z M6.75,11.75 C8.25,15.5,10.75,11.25,13,13.75",
             "", "M2.25,4.75 L13.75,6 M8.25,1.75 L6.75,11.75")
        case .sailboat:
            ("M2,10.5 L14,10.5 L11.5,13.5 L4.5,13.5 Z M8.5,2 L8.5,10.5 M8.5,2 L3,8 L8.5,8",
             "M10.5,4.5 L13.75,8.5 L10.5,8.5 Z", "")
        case .summit:
            ("M1.5,12.75 L7,3 L10.5,9.25 L12,7.25 L14.5,12.75 Z M4.5,7.5 L6.5,8.5 L8,7 L9.75,8",
             "O11.75,3.75,1.4", "")
        }
    }

    private static let shapes: [Self: (line: Path, fill: Path, faint: Path)] =
        Dictionary(uniqueKeysWithValues: allCases.map { icon in
            let data = icon.data
            return (icon, (HelixIcon.path(data.line), HelixIcon.path(data.fill), HelixIcon.path(data.faint)))
        })

    var shapes: (line: Path, fill: Path, faint: Path) { Self.shapes[self]! }
}

struct HelixAgentGlyph: View {
    let icon: HelixAgentIcon
    let size: CGFloat

    init(_ icon: HelixAgentIcon, size: CGFloat = 16) {
        self.icon = icon
        self.size = size
    }

    var body: some View { HelixGlyph.drawing(icon.shapes, size: size) }
}
