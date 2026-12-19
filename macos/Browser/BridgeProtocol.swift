import Darwin
import Foundation
import Security

/// Unix socket shared only by the app and its bundled native messaging host.
/// The personal tab has no connection to the service command channel.
enum HelixTabWire {
    static let extensionID = "lgcaifamccigmkfafjjogmijnmkkphoc"
    static let origin = "chrome-extension://\(extensionID)/"
    static let name = "org.helix.desktop.tab"
    static let maxSize = 1_000_000
    static let helper = "helix-tab"
    static let socketPath = FileManager.default.homeDirectoryForCurrentUser
        .appendingPathComponent("Library/Caches/org.helix.desktop.tab/link").path
    enum Failure: LocalizedError {
        case endpoint, identity, frame
        var errorDescription: String? {
            switch self {
            case .endpoint: "Couldn’t open the local tab connection. Quit other copies of Helix and try again."
            case .identity: "The browser helper’s identity could not be verified."
            case .frame: "The browser sent an invalid response."
            }
        }
    }

    static func address<R>(_ path: String, _ body: (UnsafePointer<sockaddr>, socklen_t) throws -> R) throws -> R {
        var value = sockaddr_un()
        value.sun_family = sa_family_t(AF_UNIX)
        value.sun_len = UInt8(MemoryLayout<sockaddr_un>.size)
        try withUnsafeMutableBytes(of: &value.sun_path) { buffer in
            guard path.utf8.count < buffer.count else { throw Failure.endpoint }
            buffer.copyBytes(from: path.utf8)
        }
        return try withUnsafePointer(to: value) {
            try $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                try body($0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
    }

    static func socket() throws -> Int32 {
        let fd = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { throw Failure.endpoint }
        _ = fcntl(fd, F_SETFD, FD_CLOEXEC)
        var one: Int32 = 1
        _ = setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &one, socklen_t(MemoryLayout.size(ofValue: one)))
        return fd
    }

    private static func digest(_ code: SecStaticCode) -> Data? {
        var info: CFDictionary?
        guard SecCodeCopySigningInformation(code, [], &info) == errSecSuccess else { return nil }
        return (info as? [String: Any])?[kSecCodeInfoUnique as String] as? Data
    }

    // Compare the running peer against this copy of the app. Checking only the
    // UID or PID would also trust arbitrary same-user processes.
    static func verify(_ fd: Int32, peer expected: URL) throws {
        var uid = uid_t.max, gid = gid_t.max
        var token = audit_token_t()
        var size = socklen_t(MemoryLayout.size(ofValue: token))
        guard getpeereid(fd, &uid, &gid) == 0, uid == geteuid(),
              getsockopt(fd, SOL_LOCAL, LOCAL_PEERTOKEN, &token, &size) == 0,
              size == MemoryLayout.size(ofValue: token) else { throw Failure.identity }
        let attrs = [kSecGuestAttributeAudit: withUnsafeBytes(of: &token) { Data($0) }] as CFDictionary
        var peer: SecCode?, actual: SecStaticCode?, required: SecStaticCode?
        guard SecCodeCopyGuestWithAttributes(nil, attrs, [], &peer) == errSecSuccess, let peer,
              SecCodeCheckValidity(peer, [], nil) == errSecSuccess,
              SecCodeCopyStaticCode(peer, [], &actual) == errSecSuccess, let actual,
              SecStaticCodeCreateWithPath(expected as CFURL, [], &required) == errSecSuccess, let required,
              let signature = digest(actual), digest(required) == signature else { throw Failure.identity }
    }

    static func frame(_ message: [String: Any]) throws -> Data {
        let payload = try JSONSerialization.data(withJSONObject: message)
        guard payload.count <= maxSize else { throw Failure.frame }
        var length = UInt32(payload.count).littleEndian
        var result = withUnsafeBytes(of: &length) { Data($0) }
        result.append(payload)
        return result
    }

    static func decodeLength(_ bytes: Data) throws -> Int {
        guard bytes.count >= 4 else { throw Failure.frame }
        let length = bytes.withUnsafeBytes { Int($0.loadUnaligned(as: UInt32.self).littleEndian) }
        guard (2...maxSize).contains(length) else { throw Failure.frame }
        return length
    }
}
