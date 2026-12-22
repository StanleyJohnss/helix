import Foundation

/// Pending approvals come only from the service snapshot.
enum HelixApprovals {
    static func pending(_ snapshot: HelixObject) -> [HelixObject] {
        snapshot.rows("approvals").filter { $0.string("status") == "pending" && !$0.recordID.isEmpty }
    }

    static func explanation(_ approval: HelixObject) -> String {
        switch approval.string("class") {
        case "fetch": "Downloads these crates from crates.io. Nothing else is reachable and no project code runs."
        default: "Needs your approval before it can run."
        }
    }

    static func allowsTask(_ approval: HelixObject) -> Bool {
        approval.strings("scopes").contains("task")
    }
}
