import Foundation
import SwiftUI

struct HelixPrompt: Identifiable, Equatable {
    let name: String
    let description: String
    let body: String
    let arguments: [String]
    let project: String?
    let version: String
    var id: String { (project ?? "") + "/" + name }

    init(_ value: HelixObject) {
        name = value.string("name")
        description = value.string("description")
        body = value.string("body")
        arguments = value.strings("arguments")
        project = value["project"] as? String
        version = value.string("version")
    }
}

/// Saved prompts and skills, read from the service when they are about to show.
@MainActor final class HelixPrompts: ObservableObject {
    @Published private(set) var prompts: [HelixPrompt] = []
    @Published private(set) var skills: [HelixObject] = []
    @Published var error: String?
    private var generation = 0

    private var project: String?

    func load(_ transport: Transport, project: String?, all: Bool = false) async {
        // Another project's prompts must not stand in for its own while it loads.
        if project != self.project { (prompts, skills) = ([], []) }
        self.project = project
        generation += 1
        let request = generation
        var args: HelixObject = [:]
        if let project, !project.isEmpty { args["project"] = project }
        if all { args["all"] = true }
        do {
            guard let reply = try await transport.send("prompt.list", args) as? HelixObject,
                  request == generation else { return }
            prompts = reply.rows("prompts").map(HelixPrompt.init)
            skills = reply.rows("skills")
            error = reply.strings("issues").first
        } catch {
            self.error = error.localizedDescription
        }
    }

    /// A project prompt stands in for a user prompt of the same name.
    var effective: [HelixPrompt] {
        let local = Set(prompts.filter { $0.project != nil }.map(\.name))
        return prompts.filter { $0.project != nil || !local.contains($0.name) }
    }

    func save(_ transport: Transport, name: String, description: String, body: String, project: String?,
              previous: HelixPrompt? = nil) async throws {
        var args: HelixObject = ["name": name, "body": body, "description": description]
        if let project, !project.isEmpty { args["project"] = project }
        if let previous {
            args["previous"] = previous.name
            args["version"] = previous.version
        }
        _ = try await transport.send("prompt.save", args)
    }

    func delete(_ transport: Transport, _ prompt: HelixPrompt) async throws {
        var args: HelixObject = ["name": prompt.name, "version": prompt.version]
        if let project = prompt.project { args["project"] = project }
        _ = try await transport.send("prompt.delete", args)
    }
}
