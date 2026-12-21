import Foundation

/// Pending approvals come only from the service snapshot.
enum HelixApprovals {
    static func pending(_ snapshot: HelixObject) -> [HelixObject] {
        snapshot.rows("approvals").filter { $0.string("status") == "pending" && !$0.recordID.isEmpty }
    }

    static func explanation(_ approval: HelixObject) -> String {
        switch approval.string("class") {
        case "fetch": "Downloads crates from crates.io over HTTPS. No project code runs."
        case "unconfined": "Runs outside the sandbox with your full files, network and keychain access."
        default: "Needs your approval before it can run."
        }
    }

    static func allowsTask(_ approval: HelixObject) -> Bool {
        approval.strings("scopes").contains("task")
    }
}
