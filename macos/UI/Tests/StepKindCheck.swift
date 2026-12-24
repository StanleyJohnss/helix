@main
struct StepKindCheck {
    static func main() {
        // Browser actions stay tellable apart.
        let actions = ["open", "click", "type", "read", "snapshot"]
        let pages = actions.map { HelixStepKind.of(tool: "screen", surface: "browser", action: $0) }
        precondition(Set(pages).count == actions.count, "Each browser action has its own icon")
        precondition(HelixStepKind.of(tool: "screen", surface: "personal", action: "status") == .sharedChrome)
        precondition(HelixStepKind.of(tool: "screen", surface: "mac", action: "focus") == .macControl)
        // Events saved before surfaces were recorded.
        precondition(HelixStepKind.of(tool: "screen", title: "Mac app") == .macControl)
        precondition(HelixStepKind.of(tool: "workspace", op: "bash", activity: "read") == .readFile)
        precondition(HelixStepKind.of(tool: "workspace", op: "bash", activity: "command") == .terminal)
        precondition(HelixStepKind.of(tool: "workspace", op: "code") == .codeMode)
        precondition(HelixStepKind.of(tool: "web_search", activity: "open_page") == .pageOpen)
        precondition(HelixStepKind.of(tool: "document", op: "read") == .document)
        precondition(HelixStepKind.of(tool: "document", op: "edit") == .patch)
        precondition(HelixStepKind.of(tool: "help") == .documentation)
        precondition(HelixStepKind.of(tool: "job") == .terminal && HelixStepKind.of(tool: "fetch") == .download)
        print("Step kinds OK")
    }
}
