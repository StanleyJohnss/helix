import SwiftUI

@main
struct AgentIconsCheck {
    static func main() {
        let icons = HelixAgentIcon.allCases
        precondition(icons.count == 20)
        let grid = CGRect(x: 0, y: 0, width: 16, height: 16)
        // The 14 pt version uses a slightly heavier stroke on the same grid.
        let style = StrokeStyle(lineWidth: 1.5, lineCap: .round, lineJoin: .round)
        var outlines = Set<String>()
        for icon in icons {
            let paths = icon.shapes
            precondition(!paths.line.isEmpty && outlines.insert(paths.line.description).inserted, icon.rawValue)
            for path in [paths.line.strokedPath(style), paths.fill, paths.faint.strokedPath(style)] where !path.isEmpty {
                let bounds = path.boundingRect
                precondition(!bounds.isEmpty && grid.contains(bounds), "\(icon) out of bounds: \(bounds)")
            }
        }

        let ids = ["agent"] + (0..<19).map { "child-\($0)" }
        var thread = HelixAgentIndex()
        var original: [HelixAgentIcon] = []
        for id in ids {
            thread.append(id)
            let agent = thread.identity(for: id, name: "")
            precondition(agent.name == agent.icon.rawValue.capitalized)
            original.append(agent.icon)
        }
        precondition(Set(original) == Set(icons))
        // A replayed update and the next group must leave older cards unchanged.
        thread.append(ids[0])
        thread.append("more")
        var reopened = HelixAgentIndex()
        for id in ids { reopened.append(id) }
        for (id, icon) in zip(ids, original) {
            precondition(thread.identity(for: id, name: "").icon == icon)
            precondition(reopened.identity(for: id, name: "Scout").icon == icon)
        }
        // These draws are also checked in the phone client.
        precondition(reopened.identity(for: "agent", name: " \n ").name == "Lantern")
        precondition(reopened.identity(for: "child-0", name: "").name == "Origami")
        precondition(reopened.identity(for: "agent", name: "Bright Star").name == "Bright Star")
        print("20 distinct agent emblems fit the grid and keep their identities across reloads.")
    }
}
