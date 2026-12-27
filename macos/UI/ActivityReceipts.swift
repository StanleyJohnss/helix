import Foundation

enum HelixActivityReceipts {
    /// Match operation and background job receipts by stable ID. An early
    /// completion may have arrived before the response to the queue call.
    static func merge(_ events: [HelixObject]) -> [HelixObject] {
        var receipts: [String: HelixObject] = [:], jobs: [String: HelixObject] = [:]
        var tools = Set<String>(), workspace = Set<String>()
        for event in events {
            let kind = event.string("kind")
            if kind == "job" {
                let data = event.object("data")
                if !data.string("job").isEmpty { jobs[data.string("job")] = data }
                continue
            }
            guard kind == "tool" || kind == "result" else { continue }
            let data = event.object("data")
            let operation = data.string("operation_id")
            guard !operation.isEmpty else { continue }
            if kind == "result" {
                receipts[operation] = event
            } else {
                tools.insert(operation)
                if data.string("tool") == "workspace" { workspace.insert(operation) }
            }
        }
        return events.compactMap { event in
            switch event.string("kind") {
            case "result": return tools.contains(event.object("data").string("operation_id")) ? nil : event
            case "job": return workspace.contains(event.object("data").string("job")) ? nil : event
            case "tool": break
            default: return event
            }
            var data = event.object("data")
            let operation = data.string("operation_id")
            if data.string("tool") == "research" && receipts[operation] == nil { return nil }
            var merged = event
            if let receipt = receipts[operation] {
                if receipt.string("text") != "Result" {
                    merged["text"] = receipt.string("text") + " · " + event.string("text")
                } else if ["artifact", "ask", "wait", "research"].contains(data.string("tool")) { return nil }

                data.merge(receipt.object("data")) { prior, next in next is NSNull ? prior : next }
                if receipt.string("text").lowercased().contains("error") { data["status"] = "failed" }
            }
            if let job = jobs[operation] {
                // A queued job calls its executor "bash". Keep the tool record's
                // workspace identity and change only its live outcome fields.
                for field in ["job", "status", "output", "preview", "error", "duration_ms", "source_id", "exit_code", "path", "bytes"] {
                    if let value = job[field], !(value is NSNull) { data[field] = value }
                }
                if !job.string("error").isEmpty { data["status"] = "failed" }
            }
            merged["data"] = data
            return merged
        }
    }
}
