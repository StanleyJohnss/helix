import Foundation

/// Rebuilds a complete chat or project list from the previous one and the rows
/// that changed since. Service rows carry `seq`, their insertion number, so the
/// result has exactly the order of a full list.
enum HelixListMerge {
    /// Most recently updated first, later insertions first among equals.
    static func threads(_ old: [[String: Any]], changed: [[String: Any]], removed: [String]) -> [[String: Any]] {
        merge(old, changed, removed, by: "updated", descending: true)
    }

    /// Oldest first, in insertion order among equals.
    static func projects(_ old: [[String: Any]], changed: [[String: Any]], removed: [String]) -> [[String: Any]] {
        merge(old, changed, removed, by: "created", descending: false)
    }

    private static func merge(_ old: [[String: Any]], _ changed: [[String: Any]], _ removed: [String],
                              by field: String, descending: Bool) -> [[String: Any]] {
        guard !changed.isEmpty || !removed.isEmpty else { return old }
        func number(_ row: [String: Any], _ key: String) -> Int64 { (row[key] as? NSNumber)?.int64Value ?? 0 }
        func place(_ row: [String: Any]) -> (Int64, Int64) { (number(row, field), number(row, "seq")) }
        let replaced = Set(removed).union(changed.compactMap { $0["id"] as? String })
        var result: [[String: Any]] = []
        result.reserveCapacity(old.count + changed.count)
        // Both sides are already in order.
        var fresh = changed[...]
        for row in old {
            if let id = row["id"] as? String, replaced.contains(id) { continue }
            while let next = fresh.first, descending ? place(next) > place(row) : place(next) < place(row) {
                result.append(next)
                fresh.removeFirst()
            }
            result.append(row)
        }
        result.append(contentsOf: fresh)
        return result
    }
}
