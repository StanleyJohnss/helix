/// What a run step is doing. Derived from the metadata the service records;
/// older events without it fall back to their title. Keep this file free of
/// SwiftUI so the mapping can be checked on its own.
enum HelixStepKind: String, CaseIterable {
    case terminal, codeMode, patch, readFile, searchFiles, webSearch, findInPage
    case pageOpen, pageClick, pageType, pageKey, pageScroll, pageRead, pageScript, screenshot, pageUpload, tabs
    case sharedChrome, macControl, gmail, memory, subagent, schedule, wait, question
    case artifact, extensionTool, snapshot, fork, download, image, video, document
    case documentation, fileWatch, config, jobs, reasoning, tool

    static func of(tool: String, op: String = "", activity: String = "", surface: String = "",
                   action: String = "", title: String = "") -> Self {
        let tool = tool.lowercased()
        switch tool {
        case "workspace":
            switch op {
            case "code": return .codeMode
            case "patch": return .patch
            case "snapshot": return .snapshot
            case "fork": return .fork
            case "image": return .image
            case "wait_file": return .fileWatch
            case "fetch": return .download
            default: break
            }
            switch activity {
            case "read": return .readFile
            case "search": return .searchFiles
            case "edit": return .patch
            case "image": return .image
            case "wait": return .fileWatch
            default: return .terminal
            }
        // Background job events carry the operation as their tool.
        case "bash", "job": return .terminal
        case "code": return .codeMode
        case "fetch": return .download
        case "wait_file": return .fileWatch
        case "web_search":
            return activity == "open_page" ? .pageOpen : activity == "find_in_page" ? .findInPage : .webSearch
        case "research": return .webSearch
        case "screen": return screen(surface: surface, action: action, title: title)
        case "browser", "personal": return .sharedChrome
        case "document":
            switch op {
            case "search": return .searchFiles
            case "edit", "restore": return .patch
            case "image": return .image
            default: return .document
            }
        case "gmail": return .gmail
        case "memory": return .memory
        case "agent": return .subagent
        case "schedule": return .schedule
        case "wait", "status": return .wait
        case "ask": return .question
        case "artifact": return .artifact
        case "extensions": return .extensionTool
        case "video_read_call", "video_metadata_call": return .video
        case "help": return .documentation
        case "config": return .config
        case "jobs": return .jobs
        default:
            if tool.contains("mail") { return .gmail }
            if tool.contains("image") { return .image }
            if tool.contains("search") || tool == "source" { return .webSearch }
            if tool.contains("patch") { return .patch }
            if tool.contains("file") { return .document }
            if tool.contains("memory") { return .memory }
            if tool.contains("agent") { return .subagent }
            if tool.contains("wait") { return .wait }
            return .tool
        }
    }

    private static func screen(surface: String, action: String, title: String) -> Self {
        let mac = surface == "mac" || (surface.isEmpty && title.hasPrefix("Mac"))
        switch action {
        case "open", "navigate", "reload": return .pageOpen
        case "click", "drag": return .pageClick
        case "type", "fill", "set_value": return .pageType
        case "key": return .pageKey
        case "scroll": return .pageScroll
        case "read", "inspect", "sample", "console", "network": return .pageRead
        case "js": return .pageScript
        case "snapshot": return .screenshot
        case "upload": return .pageUpload
        case "select" where title == "Choose an option": return .pageType
        case "tabs", "select", "close": return .tabs
        default:
            if mac { return .macControl }
            return surface == "personal" ? .sharedChrome : .tabs
        }
    }
}
