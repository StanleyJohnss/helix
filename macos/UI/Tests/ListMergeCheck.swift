import Foundation

/// Applies random edits to a list and compares each merge with a full sort.
@main struct ListMergeCheck {
    typealias Row = [String: Any]

    static func main() {
        var random = SystemRandomNumberGenerator()
        for descending in [true, false] {
            let field = descending ? "updated" : "created"
            for _ in 0..<200 {
                var store: [String: Row] = [:], seq = 0
                var shown: [Row] = []
                for _ in 0..<30 {
                    var changed = Set<String>(), removed = Set<String>()
                    for _ in 0..<Int.random(in: 0...6, using: &random) {
                        switch Int.random(in: 0...3, using: &random) {
                        case 0:
                            guard let id = store.keys.randomElement(using: &random) else { continue }
                            store[id] = nil
                            changed.remove(id)
                            removed.insert(id)
                        case 1:
                            guard let id = store.keys.randomElement(using: &random) else { continue }
                            // Few distinct times, so equal ones are common.
                            store[id]?[field] = Int.random(in: 0...4, using: &random)
                            store[id]?["title"] = "Edit \(Int.random(in: 0...999, using: &random))"
                            changed.insert(id)
                        default:
                            seq += 1
                            let id = "row-\(seq)"
                            store[id] = ["id": id, "seq": seq, "title": "New", field: Int.random(in: 0...4, using: &random)]
                            changed.insert(id)
                        }
                    }
                    let full = sorted(Array(store.values), field, descending)
                    let delta = full.filter { changed.contains($0["id"] as! String) }
                    shown = descending
                        ? HelixListMerge.threads(shown, changed: delta, removed: Array(removed))
                        : HelixListMerge.projects(shown, changed: delta, removed: Array(removed))
                    precondition(NSArray(array: shown).isEqual(to: full), "The merged list differs from a full one")
                }
            }
        }
        print("List merge check passed")
    }

    static func sorted(_ rows: [Row], _ field: String, _ descending: Bool) -> [Row] {
        rows.sorted {
            let a = ($0[field] as! Int, $0["seq"] as! Int), b = ($1[field] as! Int, $1["seq"] as! Int)
            return descending ? a > b : a < b
        }
    }
}
