import AppKit
import Darwin
import Foundation
import Security

@main
struct HelixTabHost {
    private static func browserParent() -> Bool {
        let parent = getppid()
        guard let app = NSRunningApplication(processIdentifier: parent),
              app.bundleIdentifier == "com.google.Chrome" else { return false }
        var code: SecCode?, requirement: SecRequirement?
        let identity = "anchor apple generic and identifier \"com.google.Chrome\" and certificate leaf[subject.OU] = \"EQHXZ8M8AV\""
        return SecRequirementCreateWithString(identity as CFString, [], &requirement) == errSecSuccess &&
            SecCodeCopyGuestWithAttributes(nil, [kSecGuestAttributePid: parent] as CFDictionary, [], &code) == errSecSuccess &&
            code.map { SecCodeCheckValidity($0, [], requirement) == errSecSuccess } == true
    }

    private static func read(_ count: Int, _ source: FileHandle) throws -> Data {
        var bytes = Data()
        while bytes.count < count {
            guard let chunk = try source.read(upToCount: count - bytes.count), !chunk.isEmpty
                else { throw HelixTabWire.Failure.frame }
            bytes.append(chunk)
        }
        return bytes
    }

    private static func relay(from: FileHandle, to: FileHandle) {
        do {
            while true {
                let header = try read(4, from)
                let body = try read(HelixTabWire.decodeLength(header), from)
                try to.write(contentsOf: header)
                try to.write(contentsOf: body)
            }
        } catch { exit(0) }
    }

    static func main() {
        do { try connectBrowser() } catch { exit(1) }
    }

    private static func connectBrowser() throws {
        guard CommandLine.arguments.count == 2, CommandLine.arguments[1] == HelixTabWire.origin,
              browserParent(), let this = Bundle.main.executableURL else { exit(1) }
        let fd = try HelixTabWire.socket()
        guard try HelixTabWire.address(HelixTabWire.socketPath, { connect(fd, $0, $1) }) == 0 else { exit(1) }
        try HelixTabWire.verify(fd, peer: this.deletingLastPathComponent().appendingPathComponent("Helix"))
        let socket = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        DispatchQueue.global().async { relay(from: .standardInput, to: socket) }
        relay(from: socket, to: .standardOutput)
    }
}
