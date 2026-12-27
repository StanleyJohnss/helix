import Foundation

typealias HelixObject = [String: Any]

extension Dictionary where Key == String, Value == Any {
    func string(_ key: String, _ fallback: String = "") -> String { self[key] as? String ?? fallback }
    func flag(_ key: String) -> Bool { self[key] as? Bool == true }
    func number(_ key: String) -> Int64 { (self[key] as? NSNumber)?.int64Value ?? 0 }
    func object(_ key: String) -> HelixObject { self[key] as? HelixObject ?? [:] }
    func rows(_ key: String) -> [HelixObject] { self[key] as? [HelixObject] ?? [] }
    func strings(_ key: String) -> [String] { self[key] as? [String] ?? [] }
    var recordID: String { string("id") }
    var answeredAt: Int64 {
        let completed = object("data").number("completed_at")
        return completed > 0 ? completed : number("at")
    }
    var isActive: Bool { ["ready", "running", "waiting", "paused"].contains(string("status")) }
}
