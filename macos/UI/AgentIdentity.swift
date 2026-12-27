import SwiftUI

/// Assign in immutable run order, independent of the current page and Activity's sort order.
struct HelixAgentIndex {
    private var marks: [String: (icon: HelixAgentIcon, hue: HelixHue)] = [:]
    private var remaining = HelixAgentIcon.allCases

    // Swift's Hasher changes between launches. Mobile Remote uses the same FNV-1a
    // draw without replacement to name agents that predate callsigns.
    private func slot(_ id: String, count: Int) -> Int {
        let hash = id.utf8.reduce(UInt32(2166136261)) { ($0 ^ UInt32($1)) &* 16777619 }
        return Int(hash) % count
    }

    mutating func append(_ id: String) {
        guard marks[id] == nil else { return }
        if remaining.isEmpty { remaining = HelixAgentIcon.allCases }
        let icon = remaining.remove(at: slot(id, count: remaining.count))
        marks[id] = (icon, .agent(marks.count))
    }

    func identity(for id: String, name: String) -> HelixAgentIdentity {
        let mark = marks[id] ?? (HelixAgentIcon.allCases[slot(id, count: HelixAgentIcon.allCases.count)], .azure)
        let name = name.trimmingCharacters(in: .whitespacesAndNewlines)
        return HelixAgentIdentity(icon: mark.icon, hue: mark.hue, name: name.isEmpty ? mark.icon.rawValue.capitalized : name)
    }
}

struct HelixAgentIdentity {
    let icon: HelixAgentIcon
    let hue: HelixHue
    let name: String
}

/// The emblem stays still. Only the separate strand changes with the state of the run.
struct HelixAgentEmblem: View {
    let agent: HelixAgentIdentity
    var size: CGFloat = 16
    var badge = false
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.helixOnSelection) private var onSelection

    var body: some View {
        let ink = onSelection ?? agent.hue.color
        let increased = contrast == .increased
        HelixGlyph.drawing(agent.icon.shapes, size: size)
            .foregroundStyle(ink)
            .shadow(color: HelixStyle.current.glow && !increased ? ink.opacity(0.45) : .clear, radius: 2)
            .padding(badge ? 6 : 0)
            .background {
                if badge {
                    let shape = HelixShape(8, .continuous)
                    if increased { shape.strokeBorder(ink) }
                    else { shape.fill(ink.opacity(0.1)) }
                }
            }
            .accessibilityHidden(true)
    }
}
