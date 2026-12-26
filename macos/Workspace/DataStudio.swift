import Foundation

/// One page can be reading the next window, profiling a column and preparing an
/// explicit selection for chat. Superseding one of those should not stop the others.
@MainActor final class HelixDataRequests {
    private struct Pending {
        let request: String
        let task: Task<Void, Never>
        let service: HelixDocumentService
    }
    private var pending: [String: Pending] = [:]

    func cancel(_ slot: String) {
        guard let job = pending.removeValue(forKey: slot) else { return }
        job.task.cancel()
        Task { _ = try? await job.service.send("document.data_cancel", ["request": job.request]) }
    }

    func cancelAll() {
        for slot in Array(pending.keys) { cancel(slot) }
    }

    func receive(_ message: HelixObject, tab: HelixDocumentTab, workspace: HelixWorkspace?,
                 reply: @escaping (HelixObject) -> Void) {
        let slot = message.string("slot")
        cancel(slot)
        guard message.string("type") == "data", var arguments = message["query"] as? HelixObject else { return }
        var response: HelixObject = ["slot": slot, "id": message.number("id"), "load": message.number("load")]
        guard let service = tab.service else {
            response["error"] = "Start Helix Service to read this file."
            return reply(response)
        }
        // Only the native tab supplies the path and request identity.
        let request = UUID().uuidString, thread = tab.thread(), revision = tab.revision
        arguments["path"] = tab.path
        arguments["request"] = request
        arguments["open"] = slot == "rows" && !tab.openedData
        let task = Task { [weak self, weak tab, weak workspace] in
            guard !Task.isCancelled else { return }
            do {
                let value = try await service.send("document.data", arguments)
                guard let tab, tab.revision == revision, self?.pending[slot]?.request == request else { return }
                guard let data = value as? HelixObject else { throw CocoaError(.coderReadCorrupt) }
                if slot == "rows" { tab.openedData = true }
                if slot == "ask" {
                    if workspace?.selected !== tab || tab.thread() != thread {
                        response["error"] = "The chat or file changed. Ask again when you return to it."
                    } else if let context = HelixDataSelection.context(path: tab.path, message: message, data: data) {
                        workspace?.ask(context, nil)
                    } else {
                        response["error"] = "The data changed. Reload and select the rows again."
                    }
                } else {
                    response["value"] = data
                }
            } catch {
                response["error"] = error.localizedDescription
            }
            guard self?.pending[slot]?.request == request else { return }
            self?.pending[slot] = nil
            reply(response)
        }
        pending[slot] = Pending(request: request, task: task, service: service)
    }
}

/// The chip carries an absolute path and a bounded quote. A result row is not a
/// physical file address, so its coordinates belong in the quote, not the link.
enum HelixDataSelection {
    static func context(path: String, message: HelixObject, data: HelixObject) -> HelixContext? {
        let columns = data.strings("columns"), types = data.strings("types")
        guard !data.string("revision").isEmpty, data.string("revision") == message.string("revision"),
              let query = message["query"] as? HelixObject, let bounds = message["selection"] as? HelixObject,
              let rows = data["rows"] as? [[Any]], !rows.isEmpty else { return nil }
        let first = Int(bounds.number("c1")), last = Int(bounds.number("c2"))
        let start = bounds.number("r1"), end = bounds.number("r2")
        guard columns.indices.contains(first), first <= last, last < columns.count,
              start == data.number("offset"), start >= 0, start <= end, end < data.number("total") else { return nil }

        let profiles = data.rows("profiles").map { profile in
            profile.filter { ["column", "type", "nulls", "distinct", "min", "max", "median"].contains($0.key) }
        }
        let view = query.filter { ["table", "header", "filter", "filters", "sort", "sql"].contains($0.key) }
        let sourceHeader = data.flag("header") && view.keys.allSatisfy { $0 == "header" || $0 == "table" }
        let base: Int64 = sourceHeader ? 2 : 1
        let range = "rows \(start + base)–\(end + base), columns \(first + 1)–\(last + 1)"
        var width = min(10, last - first + 1)
        var height = min(rows.count, Int(min(5, end - start + 1)))
        var length = 120

        // Shorten values before encoding, never cut through UTF-8 or JSON.
        // Prefer dropping trailing sample rows over losing selected fields.
        while width > 0 {
            var shortened = false
            func compact(_ value: Any, limit: Int) -> Any {
                if let string = value as? String {
                    let prefix = string.unicodeScalars.prefix(limit)
                    if prefix.endIndex == string.endIndex { return string }
                    shortened = true
                    return String(prefix) + "…"
                }
                if let object = value as? HelixObject {
                    return object.mapValues { compact($0, limit: limit) }
                }
                if let list = value as? [Any] {
                    if list.count > 10 { shortened = true }
                    return list.prefix(10).map { compact($0, limit: limit) }
                }
                return value
            }
            func describe(_ value: Any) -> String {
                guard let json = try? JSONSerialization.data(withJSONObject: value, options: [.sortedKeys, .withoutEscapingSlashes])
                else { return "null" }
                return String(decoding: json, as: UTF8.self)
            }
            let selected = first..<(first + width)
            let schema = selected.map { [columns[$0], types.indices.contains($0) ? types[$0] : ""] }
            let sample = rows.prefix(height).map { row in
                selected.map { i -> Any in row.indices.contains(i) ? row[i] : NSNull() }
            }
            var settings = view.filter { $0.key != "sql" }.mapValues { compact($0, limit: length) }
            if let sql = view["sql"] { settings["sql"] = compact(sql, limit: length * 8) }
            let details = [
                "View \(describe(settings))",
                "Fields (name, type) \(describe(compact(schema, limit: length)))",
                "Column statistics across the result (zero-based) \(describe(compact(profiles, limit: length)))",
                "Sample from the start of the selection \(describe(compact(sample, limit: length)))"
            ]
            let note = shortened ? " · shortened values" : ""
            let summary = "Data Studio · \(range) · \(data.number("total")) data rows · first \(height) × \(width)\(note)"
            let quote = ([summary] + details).joined(separator: "\n")
            if quote.unicodeScalars.count <= HelixContext.quoteLimit {
                return HelixContext(path: path, title: (path as NSString).lastPathComponent, at: "", quote: quote)
            }
            if height > 1 { height /= 2 }
            else if length > 8 { length /= 2 }
            else { width /= 2 }
        }
        return nil
    }
}
