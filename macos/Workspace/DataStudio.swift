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

        // Fit local sample rows and schema into the same 4,000 characters as other
        // selections. Use JSON for values so delimiters and newlines stay unambiguous.
        func clipped(_ value: String, _ limit: Int) -> String {
            value.utf8.count <= limit ? value : String(decoding: value.utf8.prefix(limit), as: UTF8.self) + "…"
        }
        func describe(_ value: Any, _ limit: Int) -> String {
            guard let json = try? JSONSerialization.data(withJSONObject: value, options: [.sortedKeys, .withoutEscapingSlashes])
            else { return "" }
            return clipped(String(decoding: json, as: UTF8.self), limit)
        }
        let selected = Array((first...last).prefix(10))
        let schema = selected.map { [clipped(columns[$0], 60), types.indices.contains($0) ? types[$0] : ""] }
        let profiles = data.rows("profiles").map { profile in
            profile.filter { ["column", "type", "nulls", "distinct", "min", "max", "median"].contains($0.key) }
        }
        let view = query.filter { ["table", "header", "filter", "filters", "sort", "sql"].contains($0.key) }
        let sample = rows.prefix(Int(min(5, end - start + 1))).map { row in
            selected.map { i -> Any in
                guard row.indices.contains(i), let string = row[i] as? String else { return NSNull() }
                return clipped(string, 100)
            }
        }
        let lines = [
            "Data Studio · rows \(start + 1)–\(end + 1) of \(data.number("total")), columns \(first + 1)–\(last + 1)",
            "View \(describe(view, 900))",
            "Fields (name, type) \(describe(schema, 560))",
            "Column statistics across the result (zero-based) \(describe(profiles, 640))",
            "Sample from the start of the selection \(describe(sample, 1500))"
        ]
        return HelixContext(path: path, title: (path as NSString).lastPathComponent, at: "",
                            quote: lines.joined(separator: "\n"))
    }
}
